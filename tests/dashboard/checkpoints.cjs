// Node 24, after npm ci in web/. Exercise the actual selection and API helpers.
const { before, test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { createRequire } = require('node:module');
const { join } = require('node:path');
const { compileFunction } = require('node:vm');

const web = createRequire(join(__dirname, '../../web/package.json'));
const ts = web('typescript');
const { createElement } = web('react');
const { renderToStaticMarkup } = web('react-dom/server');
const component = {};
let api;

before(async () => {
  api = await import('../../web/src/api/checkpoints.ts');
  const filename = web.resolve('./src/components/CheckpointBar.tsx');
  const { outputText } = ts.transpileModule(readFileSync(filename, 'utf8'), {
    compilerOptions: {
      jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022,
    },
  });
  compileFunction(outputText, ['exports', 'require'], { filename })(component, name =>
    name === '../api/checkpoints' ? api : web(name));
});

const ticket = {
  id: 'tkt-1', origin_thread_key: 'github:issue:example/widget#7',
  assignments: [{ id: 'asg-1', status: 'ended' }, { id: 'asg-2', status: 'ended' }],
};
const saved = {
  id: 'cp-1', ticket_id: ticket.id, assignment_id: 'asg-1', description: 'Before <handoff>',
  commit_oid: 'a'.repeat(40), created_at: '2026-12-01T00:00:00Z',
};
const history = {
  ok: true, ticket_id: ticket.id, assignment_id: 'asg-2', head_oid: 'b'.repeat(40),
  checkpoints: [{ ...saved, id: 'cp-2', commit_oid: 'c'.repeat(40) }, saved],
  clean: true, can_save: true, can_restore: true, compare: saved.id,
  comparison: { files: [{ path: 'deleted', additions: 1, deletions: 0 }], truncated: false },
};

function render(props) {
  return renderToStaticMarkup(createElement(component.CheckpointBar, {
    ticket, history, view: api.selectCheckpoint(history, saved.id), ...props,
  }));
}

test('selects an older assignment on the same ticket and compares in restore direction', async t => {
  const view = api.selectCheckpoint(history, saved.id);
  assert.equal(view.checkpoint, saved);
  assert.equal(view.expected_head, history.head_oid);
  assert.equal(view.assignment_id, 'asg-2');
  assert.equal(api.selectCheckpoint(history, 'unknown'), null);
  assert.equal(api.selectCheckpoint({ ...history, ticket_id: 'other' }, saved.id), null);
  assert.equal(api.selectCheckpoint(history, ''), null);
  assert.equal(api.selectCheckpoint(history, 'staged'), 'staged');
  const html = render({ view });
  assert.match(html, /value="cp-1" selected="".*Before &lt;handoff&gt;/);
  assert.match(html, /HEAD bbbbbbbb.*→.*aaaaaaaa.*恢复预览/);
  assert.doesNotMatch(html, /<button[^>]* disabled=/);
  assert.match(render({ view: 'staged' }), /HEAD bbbbbbbb.*→.*暂存区/);

  const signal = new AbortController().signal;
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/tickets/tkt-1/checkpoints?compare=cp-1');
    assert.equal(options.signal, signal);
    assert.equal(options.cache, 'no-store');
    return Response.json({ ...history, compare: undefined });
  });
  const preview = await api.getCheckpoints(ticket.id, signal, saved.id);
  assert.equal(preview.compare, saved.id);
  assert.equal(api.restoreBlockReason(ticket, preview, view), '');
});

test('a stale HEAD, assignment, or different pending preview disables restoration before POST', async t => {
  const selection = api.selectCheckpoint(history, saved.id);
  const fetch = t.mock.method(globalThis, 'fetch', () => assert.fail('unexpected request'));
  for (const change of [
    { head_oid: 'd'.repeat(40) }, { assignment_id: 'asg-3' }, { compare: 'cp-2' },
    { checkpoints: [] }, { clean: false }, { can_restore: false }, { comparison: null },
    { comparison: { files: [], truncated: false } },
  ]) {
    const updated = { ...history, ...change };
    assert.match(render({ history: updated }), /<button[^>]* disabled=/);
    await assert.rejects(api.restoreCheckpoint(ticket, updated, selection));
  }
  assert.match(render({ history: { ...history, head_oid: 'e'.repeat(40) } }), /HEAD.*请重新选择检查点/);
  assert.equal(fetch.mock.callCount(), 0);
});

test('a running, queued, stopped or interrupted worker overrides an older idle history response', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', () => assert.fail('unexpected request'));
  for (const state of [
    { status: 'running' }, { status: 'pending' }, { interrupted_by_restart: true },
    { stopped: true },
  ]) {
    const updated = {
      ...ticket, ended: state.stopped ? { by_person_stop: true } : null,
      assignments: [{ ...ticket.assignments.at(-1), ...state }],
    };
    assert.match(render({ ticket: updated }), /<button[^>]* disabled=/);
    await assert.rejects(api.restoreCheckpoint(updated, history, api.selectCheckpoint(history, saved.id)));
  }
  assert.equal(fetch.mock.callCount(), 0);
});

test('a restore conflict requires a fresh selection and never silently retries on the new HEAD', async t => {
  const sent = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/tickets/tkt-1/checkpoints/cp-1/restore');
    assert.equal(options.method, 'POST');
    sent.push(JSON.parse(options.body));
    if (sent.length === 1) return Response.json({ error: 'HEAD changed' }, { status: 409 });
    return Response.json({ ok: true, staged: true, head_oid: 'f'.repeat(40), checkpoint_id: saved.id });
  });
  const first = api.selectCheckpoint(history, saved.id);
  await assert.rejects(api.restoreCheckpoint(ticket, history, first), /重新选择检查点.*HEAD changed/);
  const next = { ...history, head_oid: 'f'.repeat(40) };
  await assert.rejects(api.restoreCheckpoint(ticket, next, first), /HEAD/);
  assert.equal(sent.length, 1);
  await api.restoreCheckpoint(ticket, next, api.selectCheckpoint(next, saved.id));
  assert.deepEqual(sent, [
    { assignment_id: 'asg-2', expected_head: history.head_oid },
    { assignment_id: 'asg-2', expected_head: next.head_oid },
  ]);
});

test('saves a trimmed description against the displayed assignment and HEAD', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/tickets/tkt-1/checkpoints');
    assert.equal(options.method, 'POST');
    assert.deepEqual(JSON.parse(options.body), {
      description: 'Snapshot', expected_head: history.head_oid, assignment_id: 'asg-2',
    });
    return Response.json({ ok: true, checkpoint: { ...saved, assignment_id: 'asg-2', commit_oid: history.head_oid } });
  });
  await assert.rejects(api.saveCheckpoint(history, '   '));
  await assert.rejects(api.saveCheckpoint({ ...history, clean: false }, 'Snapshot'));
  await api.saveCheckpoint(history, '  Snapshot ');
  assert.equal(fetch.mock.callCount(), 1);
});
