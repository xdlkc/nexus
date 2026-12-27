// Node 24, same reducer, routing guard, and filter predicates as the workbench.
const { before, test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { createRequire } = require('node:module');
const { join } = require('node:path');
const { compileFunction } = require('node:vm');
const web = createRequire(join(__dirname, '../../web/package.json'));

let api, guardDialogNavigation, watchHash;
before(async () => {
  api = await import('../../web/src/workspaceState.ts');
  ({ guardDialogNavigation, watchHash } = await import('../../web/src/dialogNavigation.ts'));
});

const alpha = 'alpha/shop', beta = 'beta/shop';
const edit = (repo, text, options = {}) => ({ type: 'edit', repo, patch: { text, ...options } });

test('repo drafts isolate text, execution options, failures and late send receipts', () => {
  const a = edit(alpha, '修复测试', { harness: 'codex', model: 'chosen', think: 'high' });
  const first = api.taskReducer(new Map(), a);
  const snapshot = first.get(alpha).draft;
  const sending = api.taskReducer(first, { type: 'sending', repo: alpha });
  const both = api.taskReducer(sending, edit(beta, '修复测试'));
  assert.deepEqual(both.get(alpha).draft, a.patch);
  assert.equal(both.get(alpha).sending, true);
  assert.equal(both.get(beta).draft.harness, '');
  const finish = { type: 'finish', repo: alpha, snapshot };
  const failed = api.taskReducer(both, { ...finish, error: '离线' });
  assert.equal(failed.get(alpha).error, '离线');
  assert.equal(failed.get(beta).error, undefined);
  const sent = api.taskReducer(both, finish);
  assert.equal(sent.has(alpha), false);
  assert.equal(sent.get(beta).draft.text, '修复测试');
  const later = api.taskReducer(api.taskReducer(both, edit(alpha, '新输入')), finish);
  assert.equal(later.get(alpha).draft.text, '新输入');
  assert.ok(!later.get(alpha).sending);
});

test('split completion consumes only its originating draft even if the saved source changed', () => {
  const original = edit(alpha, '整理日志，修复导出');
  const first = api.taskReducer(new Map(), original);
  const finish = { type: 'finish', repo: alpha, snapshot: first.get(alpha).draft };
  assert.equal(api.taskReducer(first, finish).size, 0);
  const changed = api.taskReducer(first, edit(alpha, '单独的新任务'));
  assert.equal(api.taskReducer(changed, finish).get(alpha).draft.text, '单独的新任务');
  const retyped = api.taskReducer(changed, original);
  assert.ok(api.taskReducer(retyped, finish).has(alpha));
});

test('ready filter accepts only open reviews and channel choices have matching states', async () => {
  const { deriveTicketStatus } = await import('../../web/src/ticketViews.ts');
  const ready = { assignments: [{ latest_report: { status: 'ready' } }] };
  const ended = Array.from({ length: 10 }, () => ({ ...ready, ended: { outcome: 'completed' } }));
  const matches = (tickets, filter) => tickets.filter(t => api.matchesStatus(deriveTicketStatus(t), filter));
  assert.deepEqual(matches(ended, 'ready'), []);
  assert.deepEqual(matches([...ended, ready], 'ready'), [ready]);
  assert.deepEqual(matches(ended, 'all'), ended);
  const ids = kind => api.channelFilters(kind).map(f => f.id);
  assert.deepEqual(ids('active'), ['all', 'running']);
  assert.deepEqual(ids('inbox'), ['all', 'ready', 'blocked']);
  for (const kind of ['general', 'repo', 'source']) assert.deepEqual(ids(kind), ['all','running','ready','blocked']);
  assert.deepEqual(['running','queued','ready_review','needs_decision','completed'].filter(api.inInbox), ['ready_review','needs_decision']);
});

test('same-name repositories have full visible and accessible names in the shared rail', () => {
  const ts = web('typescript');
  const filename = web.resolve('./src/components/WorkspaceShell.tsx');
  const { outputText } = ts.transpileModule(readFileSync(filename, 'utf8'), { compilerOptions: {
    jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022,
  } });
  const component = {};
  compileFunction(outputText, ['exports','require'], { filename })(component, web);
  const html = web('react-dom/server').renderToStaticMarkup(web('react').createElement(component.WorkspaceRail, {
    overview: { config: { feishu: {} } }, repos: [alpha, beta], channel: { kind: 'general' },
    stats: { repoInboxCounts: { [alpha]: 2 }, repoActiveCounts: {} },
  }));
  for (const repo of [alpha, beta]) {
    assert.ok(html.includes('aria-label="' + repo + '"'));
    assert.ok(html.includes('>' + repo + '</span>'));
    assert.ok(html.includes('#workspace/repo/' + encodeURIComponent(repo)));
  }
});

function historyFixture() {
  const browser = new EventTarget();
  browser.location = { href: '#workspace' };
  browser.navigation = { currentEntry: { index: 2 } };
  const moves = [];
  browser.history = { go: delta => moves.push(delta), pushState: (_, __, url) => moves.push(url) };
  let closes = 0, navigations = 0, allow = false;
  watchHash(browser, () => navigations++);
  const release = guardDialogNavigation(browser, () => allow, () => closes++);
  watchHash(browser, () => navigations++);
  function visit(href, index) {
    browser.location.href = href;
    if (browser.navigation) browser.navigation.currentEntry.index = index;
    browser.dispatchEvent(new Event('hashchange'));
  }
  return { browser, visit, release, moves, allow: () => { allow = true; }, counts: () => [closes, navigations] };
}

test('annotation navigation cancels back and forward before either router unmounts the editor', () => {
  const f = historyFixture();
  f.visit('#workspace/general', 1);
  f.visit('#workspace', 2);
  f.visit('#workspace/inbox', 3);
  f.visit('#workspace', 2);
  assert.deepEqual(f.moves, [1, -1]);
  assert.deepEqual(f.counts(), [0, 0]);
  f.allow();
  f.visit('#workspace/general', 1);
  assert.deepEqual(f.counts(), [1, 2]);
});

test('dirty plan navigation to settings can be cancelled without Navigation API and guards detach on close', () => {
  const f = historyFixture();
  delete f.browser.navigation;
  f.visit('#admin/settings');
  assert.deepEqual(f.moves, ['#workspace']);
  assert.deepEqual(f.counts(), [0, 0]);
  f.release();
  f.visit('#admin/settings');
  assert.deepEqual(f.counts(), [0, 2]);
});

test('bounded pages cover all filtered results in both feed orders and clamp after shrink', () => {
  for (const fromEnd of [true, false]) {
    for (const n of [0, 1, 25, 26, 1999, 2000]) {
      const items = Array.from({length:n}, (_, i) => i);
      const {count} = api.pageRange(n, 0, fromEnd);
      const visited = [];
      for (let i = 0; i < count; i++) {
        const {start, end} = api.pageRange(n, i, fromEnd);
        assert.ok(end - start <= 25);
        if (i === 0 && fromEnd) assert.equal(end, n);
        visited[fromEnd ? 'unshift' : 'push'](...items.slice(start, end));
      }
      assert.deepEqual(visited, items);
      assert.equal(api.pageRange(n, 999, fromEnd).index, count - 1);
    }
  }
});

test('the composer alone subscribes to tab-local drafts and late results survive unmount', () => {
  const store = api.createTaskStore();
  let renders = 0;
  const unsubscribe = store.subscribe(() => renders++);
  store.dispatch(edit(alpha, 'first'));
  const snapshot = store.getSnapshot().get(alpha).draft;
  unsubscribe();
  store.dispatch(edit(alpha, 'second'));
  store.dispatch({ type: 'finish', repo: alpha, snapshot });
  assert.equal(renders, 1);
  assert.equal(store.getSnapshot().get(alpha).draft.text, 'second');
  assert.equal(api.createTaskStore().getSnapshot().size, 0);
});

test('ticket editors survive workspace unmount and clear only the addressed draft', () => {
  const reviews = api.createTicketStore({ draft: null, sending: false });
  const children = api.createTicketStore({ brief: '', selected: [], pending: false });
  const draft = { anchor: { path: 'chart.ts', new_line: 6, revision: 'rev-1' }, comment: '调整图例' };
  let updates = 0;
  const unsubscribe = reviews.subscribe(() => updates++);
  reviews.update('tkt-1', { draft });
  children.update('tkt-1', { brief: '核对颜色', selected: ['tkt-2'] });
  unsubscribe();
  assert.equal(reviews.get('tkt-2').draft, null);
  assert.equal(children.get('tkt-2').brief, '');
  reviews.update('tkt-2', { sending: true });
  assert.equal(updates, 1);
  assert.equal(reviews.get('tkt-1').draft, draft);
  children.update('tkt-1', { pending: true });
  assert.deepEqual(children.get('tkt-1'), { brief: '核对颜色', selected: ['tkt-2'], pending: true });
  children.update('tkt-1', null);
  assert.equal(children.get('tkt-1').brief, '');
  assert.equal(reviews.get('tkt-1').draft, draft);
  reviews.update('tkt-1', null);
  assert.equal(reviews.get('tkt-1').draft, null);
  assert.equal(reviews.get('tkt-2').sending, true);
});
