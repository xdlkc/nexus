// Run with Node 24 after npm ci in web/.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { createRequire } = require('node:module');
const { join } = require('node:path');
const { compileFunction } = require('node:vm');

const changes = import('../../web/src/api/changes.ts');
const web = createRequire(join(__dirname, '../../web/package.json'));
const ts = web('typescript');
const { createElement } = web('react');
const { renderToStaticMarkup } = web('react-dom/server');
const filename = web.resolve('./src/components/WorktreeReview.tsx');
const { outputText } = ts.transpileModule(readFileSync(filename, 'utf8'), {
  compilerOptions: {
    jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022,
  },
});
const loadReview = compileFunction(outputText, ['exports', 'require'], { filename });

// Render the real drawer component with a fixed poll result and no HTTP server.
async function render(diff, ticketFields = {}, draft = null) {
  const api = await changes;
  const component = {};
  loadReview(component, name => {
    if (name === './EvidenceCard') return {
      EvidenceCard: ({ ticketId, assignmentId, diffHead }) => `evidence(${ticketId},${assignmentId},${diffHead})`,
    };
    if (name === '../api/changes') return api;
    if (name === '../api/checkpoints') return {};
    if (name === './CheckpointBar') return { CheckpointBar: () => null };
    if (name === '../api/usePolling') return { usePolling: () => ({ data: diff }) };
    return web(name);
  });
  return renderToStaticMarkup(createElement(component.WorktreeReview, {
    ticket: {
      id: 'tkt-1', short_name: 'work-1', origin_thread_key: 'github:issue:example/widget#7',
      assignments: [{ id: diff.assignment_id, status: 'running' }],
      follows: [], ...ticketFields,
    },
    autoRefresh: false, editor: { ...component.emptyReview, draft },
  }));
}

const file = {
  path: 'src/view.ts', additions: 1, deletions: 1, binary: false, untracked: false,
  hunks: [{
    header: '@@ -12,2 +18,2 @@',
    lines: [
      { old_line: 12, new_line: 18, text: 'common' },
      { old_line: 13, new_line: null, text: 'old' },
      { old_line: null, new_line: 19, text: '<new>' },
      { old_line: null, new_line: null, text: '\\ No newline at end of file' },
    ],
  }],
};
const diff = {
  assignment_id: 'asg-1', base_oid: 'abcdef01', head_oid: 'abcdef02', revision: 'r1',
  truncated: false, files: [file],
};

test('the Changes drawer scopes evidence to the current issue assignment and one owned PR', async () => {
  const owned = { own: true, thread_key: 'github:pr:example/widget#8' };
  const follows = [owned];
  assert.match(await render(diff, { follows }), /evidence\(tkt-1,asg-1,abcdef02\)/);
  for (const ticket of [
    { follows: [{ ...owned, own: false }] },
    { follows: [owned, { ...owned, thread_key: 'github:pr:example/widget#9' }] },
    { follows, origin_thread_key: 'chat:1' },
    { follows, assignments: [{ id: 'asg-2' }] },
  ]) {
    assert.doesNotMatch(await render(diff, ticket), /evidence\(/);
  }
});

test('unified rows show old and new numbers, with only additions selectable', async () => {
  const html = await render(diff);
  assert.match(html, /@@ -12,2 \+18,2 @@/);
  const text = html.replace(/<[^>]+>/g, '');
  assert.match(text, /1218 common13-old19\+&lt;new&gt;\\ No newline/);
  assert.equal(html.match(/aria-pressed=/g).length, 1);
  assert.match(html, /添加修改意见 · src\/view.ts:19/);
  assert.doesNotMatch(html, /<new>/);
});

test('binary and untracked files only show metadata, with no line actions', async () => {
  const html = await render({ ...diff, files: [
    { ...file, path: 'logo.bin', binary: true },
    { ...file, path: 'notes.txt', untracked: true },
  ] });
  assert.match(html, /logo\.bin.*二进制文件/);
  assert.match(html, /notes\.txt.*未跟踪.*仅显示文件名/);
  assert.doesNotMatch(html, /添加修改意见|&lt;new&gt;/);
});

test('large hunks page without losing a line or changing the anchor', async () => {
  const { diffPages, isCurrentAddition, selectAddition } = await changes;
  const lines = Array.from({ length: 1200 }, (_, i) => ({
    old_line: null, new_line: i + 1, text: String(i + 1),
  }));
  const large = { ...file, hunks: [{ header: '@@ -0,0 +1,1200 @@', lines }] };
  const pages = diffPages([large]);
  assert.ok(pages.length > 1);
  assert.deepEqual(pages.flat().flatMap(f => f.hunks.flatMap(h => h.lines)), lines);
  const snapshot = { ...diff, files: [large] };
  const draft = selectAddition(snapshot, file.path, 1200, null);
  assert.equal(isCurrentAddition(snapshot, draft.anchor), true);
  const html = await render(snapshot);
  assert.match(html, /下一页/);
  assert.doesNotMatch(html, /添加修改意见 · src\/view.ts:1200/);
});

test('remounting a review opens the selected page only for a current addition', async () => {
  const { selectAddition } = await changes;
  const lines = Array.from({ length: 600 }, (_, i) => ({ old_line: null, new_line: i + 1, text: 'line' }));
  const large = { ...diff, files: [{ ...file, hunks: [{ header: '@@ -0,0 +1,600 @@', lines }] }] };
  const draft = selectAddition(large, file.path, 580, null);
  const restored = await render(large, {}, draft);
  assert.match(restored, /aria-pressed="true" title="添加修改意见 · src\/view.ts:580"/);
  assert.doesNotMatch(restored, /添加修改意见 · src\/view.ts:1"/);
  const stale = await render({ ...large, revision: 'r2' }, {}, draft);
  assert.match(stale, /原位置已失效/);
  assert.match(stale, /添加修改意见 · src\/view.ts:1"/);
  assert.doesNotMatch(stale, /aria-pressed="true"/);
});

test('a 409 preserves the draft but requires a fresh selection and request ID', async t => {
  const { selectAddition, sendForRework, isCurrentAddition } = await changes;
  const draft = selectAddition(diff, file.path, 19, null);
  draft.comment = 'Handle an empty widget';
  const newer = { ...diff, assignment_id: 'asg-2', revision: 'r2' };
  assert.equal(isCurrentAddition(newer, draft.anchor), false);
  const requests = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/tickets/tkt-1/rework');
    assert.equal(options.method, 'POST');
    requests.push(JSON.parse(options.body));
    return requests.length === 1 ? { status: 409 } : Response.json({ ok: true });
  });

  const stale = await sendForRework('tkt-1', diff, draft);
  assert.equal(stale.comment, draft.comment);
  assert.equal(stale.anchor, null);
  await assert.rejects(sendForRework('tkt-1', newer, stale));
  const selected = selectAddition(newer, file.path, 19, stale);
  assert.equal(await sendForRework('tkt-1', newer, selected), null);
  assert.equal(requests.length, 2);
  assert.notEqual(requests[0].request_id, requests[1].request_id);
  assert.deepEqual(requests[1], {
    assignment_id: 'asg-2', revision: 'r2', request_id: selected.request_id,
    path: file.path, new_line: 19, comment: draft.comment,
  });
});

test('a truncated patch disables selection and cannot submit an existing anchor', async t => {
  const { selectAddition, sendForRework, isCurrentAddition } = await changes;
  const draft = selectAddition(diff, file.path, 19, null);
  draft.comment = 'Still here';
  const partial = { ...diff, truncated: true };
  const html = await render(partial);
  assert.match(html, /128 KiB.*截断/);
  assert.doesNotMatch(html, /添加修改意见/);
  const fetch = t.mock.method(globalThis, 'fetch', () => assert.fail('unexpected request'));
  for (const snapshot of [
    partial, { ...diff, revision: 'r2' }, { ...diff, assignment_id: 'asg-2' },
    { ...diff, files: [] }, { ...diff, files: [{ ...file, binary: true }] },
  ]) {
    assert.equal(isCurrentAddition(snapshot, draft.anchor), false);
    await assert.rejects(sendForRework('tkt-1', snapshot, draft));
  }
  assert.equal(fetch.mock.callCount(), 0);
});

test('a retry after an unconfirmed result reuses the exact review request', async t => {
  const { selectAddition, sendForRework } = await changes;
  const draft = selectAddition(diff, file.path, 19, null);
  draft.comment = 'Please add a test';
  const requests = [];
  t.mock.method(globalThis, 'fetch', async (_, { body }) => {
    requests.push(body);
    if (requests.length === 1) throw Error('connection interrupted');
    return Response.json({ ok: true });
  });
  await assert.rejects(sendForRework('tkt-1', diff, draft), /connection interrupted/);
  assert.equal(await sendForRework('tkt-1', diff, draft), null);
  assert.equal(requests[0], requests[1]);
});

test('restored review keeps the comment but requires a new anchor on revision or assignment changes', async () => {
  const api = await changes;
  const draft = { ...api.selectAddition(diff, file.path, 19, null), comment: '请调整折线图颜色' };
  const restored = await render(diff, {}, draft);
  assert.match(restored, /请调整折线图颜色/);
  assert.match(restored, /aria-pressed="true"/);
  assert.doesNotMatch(restored, /原位置已失效/);
  for (const [next, ticket] of [
    [{ ...diff, revision: 'r2' }, {}],
    [{ ...diff, assignment_id: 'other' }, {}],
    [diff, { assignments: [{ id: 'newer' }] }],
  ]) {
    const stale = await render(next, ticket, draft);
    assert.match(stale, /请调整折线图颜色/);
    assert.match(stale, /原位置已失效/);
    assert.doesNotMatch(stale, /aria-pressed="true"/);
    assert.match(stale, /title="Send for Rework"[^>]*disabled/);
  }
});
