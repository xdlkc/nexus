// Node 24 loads the exact TypeScript module used by both dashboard views.
const { test, before } = require('node:test');
const assert = require('node:assert/strict');

let watchWorkerTrace, matchesTraceKind, traceStepKey;
before(async () => {
  ({ watchWorkerTrace, matchesTraceKind, traceStepKey } = await import('../../web/src/api/traceStream.ts'));
});

const flush = () => new Promise(resolve => setImmediate(resolve));
const snapshot = (ticket, assignment, cursor = 100) => ({
  ok: true, ticket_id: ticket,
  live: assignment ? { assignment_id: assignment, cursor } : null,
  steps: [{ assignment_id: 'prior', seq: 1, kind: 'finish', detail: 'history' }],
});

function dashboard(t) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const streams = [], published = [], failures = [], sessions = [];
  globalThis.document = new EventTarget();
  globalThis.EventSource = class extends EventTarget {
    static CLOSED = 2;
    constructor(url) {
      super();
      this.url = new URL(url, 'http://localhost');
      this.readyState = 1;
      streams.push(this);
    }
    close() { this.readyState = 2; }
    send(cursor, kind = 'file_change', assignment = this.url.searchParams.get('assignment_id')) {
      const delta = {
        assignment_id: assignment, cursor, kind, title: '文件变更', at: '2026-10-03T12:00:00Z',
        tool: 'edit_file', path: 'src/lib.rs', exit_code: null,
      };
      this.onmessage({ data: JSON.stringify(delta), lastEventId: String(cursor) });
    }
    end() { this.dispatchEvent(new Event('end')); }
  };
  t.after(() => {
    sessions.forEach(session => session.close());
    delete globalThis.EventSource;
    delete globalThis.document;
  });
  function watch(ticket, read, enabled = true) {
    const session = watchWorkerTrace(ticket, enabled, read,
      trace => published.push(trace), message => failures.push(message));
    sessions.push(session);
    return session;
  }
  return { streams, published, failures, watch };
}

test('snapshot cursor and native reconnect deduplicate by assignment and byte offset', async t => {
  const { watch, streams, published } = dashboard(t);
  watch('t +1', async id => snapshot(id, 'a/1'));
  await flush();
  const [stream] = streams;
  assert.equal(stream.url.pathname, '/api/worker/trace/stream');
  assert.deepEqual(Object.fromEntries(stream.url.searchParams), {
    ticket_id: 't +1', assignment_id: 'a/1', cursor: '100',
  });
  stream.send(100);
  stream.send(125);
  stream.readyState = 0;
  stream.onerror();
  t.mock.timers.tick(3500);
  stream.onopen();
  stream.send(125);
  stream.send(119);
  stream.send(999, 'file_change', 'foreign');
  stream.send(146, 'verification');
  t.mock.timers.tick(12000);
  await flush();
  assert.equal(streams.length, 1);
  assert.equal(published.length, 3);
  const [history, file, check] = published.at(-1).steps;
  assert.equal(history.detail, 'history');
  assert.equal(file.delta.cursor, 125);
  assert.equal(check.delta.cursor, 146);
  assert.ok(matchesTraceKind(file, 'file_change'));
  assert.ok(matchesTraceKind({ ...check, kind: 'tool_result' }, 'verification'));
  assert.notEqual(traceStepKey({ ...file, seq: 1 }), traceStepKey({ ...check, seq: 1 }));
});

test('switching tickets closes the old stream and discards stale events and late snapshots', async t => {
  const { watch, streams, published } = dashboard(t);
  const old = watch('old', async id => snapshot(id, 'a'));
  await flush();
  old.close();
  let complete;
  const pending = watch('pending', () => new Promise(resolve => { complete = resolve; }));
  pending.close();
  watch('new', async id => snapshot(id, 'b', 0));
  await flush();
  assert.equal(streams[0].readyState, EventSource.CLOSED);
  streams[0].send(550);
  streams[0].end();
  complete(snapshot('pending', 'c'));
  streams[1].send(10);
  await flush();
  assert.equal(streams.length, 2);
  assert.deepEqual(published.map(value => value.ticket_id), ['old', 'new', 'new']);
  assert.equal(published.at(-1).steps.at(-1).assignment_id, 'b');
});

test('terminal events refresh full history once and ended assignments stop polling', async t => {
  const { watch, streams, published } = dashboard(t);
  let reads = 0;
  watch('ticket', async id => {
    if (++reads === 1) return snapshot(id, 'a');
    const ended = snapshot(id, null);
    ended.steps.push({ assignment_id: 'a', kind: 'finish', detail: 'full report' });
    return ended;
  });
  await flush();
  streams[0].send(200, 'terminal');
  streams[0].end();
  await flush();
  t.mock.timers.tick(15000);
  assert.equal(reads, 2);
  assert.equal(streams.length, 1);
  assert.equal(streams[0].readyState, EventSource.CLOSED);
  assert.equal(published.at(-1).steps.at(-1).detail, 'full report');
});

test('an engine handoff refreshes the binding and resets the byte cursor', async t => {
  const { watch, streams, published } = dashboard(t);
  let current = snapshot('ticket', 'old', 800);
  watch('ticket', async () => current);
  await flush();
  current = snapshot('ticket', 'next', 0);
  streams[0].end();
  await flush();
  streams[1].send(55);
  assert.equal(streams[1].url.searchParams.get('assignment_id'), 'next');
  assert.equal(streams[1].url.searchParams.get('cursor'), '0');
  assert.equal(published.at(-1).steps.at(-1).delta.cursor, 55);
});

test('missing EventSource falls back to visible polls, manual refresh works while paused', async t => {
  const { watch, published, failures } = dashboard(t);
  delete globalThis.EventSource;
  let reads = 0;
  const read = async id => {
    if (++reads === 2) throw Error('offline');
    return snapshot(id, 'a');
  };
  const session = watch('ticket', read);
  await flush();
  t.mock.timers.tick(3000);
  await flush();
  assert.deepEqual(failures, ['offline']);
  assert.equal(published.length, 1);
  document.hidden = true;
  t.mock.timers.tick(9000);
  assert.equal(reads, 2);
  document.hidden = false;
  document.dispatchEvent(new Event('visibilitychange'));
  await flush();
  assert.equal(reads, 3);
  session.close();
  const paused = watch('ticket', read, false);
  await flush();
  t.mock.timers.tick(9000);
  assert.equal(reads, 4);
  await paused.refresh();
  assert.equal(reads, 5);
});

test('persistent reconnect failure and a closed source recover through fresh snapshots', async t => {
  const { watch, streams } = dashboard(t);
  let cursor = 0;
  watch('ticket', async id => snapshot(id, 'a', ++cursor));
  await flush();
  streams[0].readyState = 0;
  streams[0].onerror();
  t.mock.timers.tick(6000);
  assert.equal(streams[0].readyState, EventSource.CLOSED);
  t.mock.timers.tick(3000);
  await flush();
  assert.equal(streams[1].url.searchParams.get('cursor'), '2');
  streams[1].close();
  streams[1].onerror();
  t.mock.timers.tick(3000);
  await flush();
  assert.equal(streams[2].url.searchParams.get('cursor'), '3');
});

test('a harness error can refresh and continue the same assignment without repeating a step', async t => {
  const { watch, streams, published } = dashboard(t);
  let current = snapshot('ticket', 'a');
  watch('ticket', async () => current);
  await flush();
  current = snapshot('ticket', 'a', 240);
  current.steps.push({ assignment_id: 'a', kind: 'error', seq: 1, delta: { cursor: 200 } });
  streams[0].send(200, 'terminal');
  await flush();
  assert.equal(streams[1].url.searchParams.get('cursor'), '240');
  streams[1].send(200, 'terminal');
  streams[1].send(310);
  assert.equal(published.at(-1).live.cursor, 310);
  assert.deepEqual(published.at(-1).steps.map(step => step.kind), ['finish', 'error', 'file_change']);
  assert.equal(streams.length, 2);
});

test('a malformed frame cannot advance the cursor or publish arbitrary trace content', async t => {
  const { watch, streams, published } = dashboard(t);
  watch('ticket', async id => snapshot(id, 'a'));
  await flush();
  streams[0].send(900, 'thinking');
  assert.equal(streams[0].readyState, EventSource.CLOSED);
  assert.equal(published.length, 1);
  t.mock.timers.tick(3000);
  await flush();
  streams[1].onmessage({ data: '{', lastEventId: '900' });
  assert.equal(streams[1].readyState, EventSource.CLOSED);
  assert.equal(published.at(-1).live.cursor, 100);
});
