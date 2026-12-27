// Run with node --test tests/dashboard/ticket_views.cjs after installing web dependencies.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { createRequire } = require('node:module');
const { join } = require('node:path');
const { compileFunction } = require('node:vm');

const web = createRequire(join(__dirname, '../../web/package.json'));
const ts = web('typescript');
const filename = web.resolve('./src/ticketViews.ts');
const { outputText } = ts.transpileModule(readFileSync(filename, 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
});
const loadModule = compileFunction(outputText, ['exports', 'window'], { filename });

function dashboard(localStorage) {
  const helpers = {};
  loadModule(helpers, { localStorage });
  return helpers;
}

function memoryStorage() {
  const values = new Map();
  return {
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, value),
  };
}

const { filterTickets, DEFAULT_TICKET_FILTERS: defaults } = dashboard();
const assignment = (harness) => ({ target: { harness } });
const ticket = (id, overrides = {}) => ({
  id, title: 'Repair sync', repo: 'acme/widget', subscriptions: [],
  assignments: [assignment('codex')], ...overrides,
});
const queue = { search: 'SYNC', repo: 'acme/widget', status: 'open', harness: 'codex' };

test('text, repository, status and harness all constrain the same queue, and reset shows every ticket', () => {
  const tickets = [
    ticket('title'),
    ticket('other-repo', { repo: 'acme/other' }),
    ticket('closed', { status: 'closed', ended: null }),
    ticket('ended', { status: 'open', ended: { outcome: 'done' } }),
    ticket('other-harness', { assignments: [assignment('pi-native')] }),
    ticket('no-text', { title: 'Review' }),
    ticket('subscription', { title: 'Review', subscriptions: ['github:issue:acme/sync#7'] }),
  ];
  const ids = (filters) => filterTickets(tickets, filters).map((t) => t.id);
  assert.deepEqual(ids(queue), ['title', 'subscription']);
  assert.deepEqual(ids({ ...queue, status: 'closed' }), ['closed', 'ended']);
  assert.deepEqual(ids({ ...defaults, search: 'NO-TEXT' }), ['no-text']);
  assert.deepEqual(ids({ ...defaults, search: 'ACME/OTHER' }), ['other-repo']);
  assert.deepEqual(filterTickets(tickets, defaults), tickets);
});

test('unassigned tickets appear with all harnesses and never inherit a default or earlier harness', () => {
  const tickets = [
    ticket('empty', { assignments: [] }),
    ticket('missing', { assignments: undefined }),
    ticket('missing-target', { assignments: [assignment('codex'), {}] }),
  ];
  assert.deepEqual(filterTickets(tickets, { ...queue, harness: 'all' }), tickets);
  assert.deepEqual(filterTickets(tickets, queue), []);
});

test('a refreshed overview uses the last assignment, including a pending handoff', () => {
  const before = ticket('handoff');
  const after = ticket('handoff', { assignments: [
    { ...assignment('codex'), status: 'ended' },
    { ...assignment('claude-code'), status: 'pending' },
  ] });
  const added = ticket('new');
  assert.deepEqual(filterTickets([before], queue), [before]);
  assert.deepEqual(filterTickets([added, after], queue), [added]);
  assert.deepEqual(filterTickets([added, after], { ...queue, harness: 'claude-code' }), [after]);
});

test('named filters survive reload, can be applied, updated by name and deleted independently', () => {
  const storage = memoryStorage();
  const { updateTicketView } = dashboard(storage);
  assert.equal(updateTicketView('  ', queue).size, 0);
  updateTicketView('  Triage  ', queue);
  updateTicketView('All', defaults);

  const reloaded = dashboard(storage);
  const views = reloaded.loadTicketViews();
  assert.deepEqual(views.get('Triage'), queue);
  const fresh = ticket('fresh');
  assert.deepEqual(filterTickets([fresh, ticket('closed', { status: 'closed' })], views.get('Triage')), [fresh]);
  const closed = { ...queue, status: 'closed' };
  assert.equal(reloaded.updateTicketView('Triage', closed).size, 2);
  assert.deepEqual(reloaded.loadTicketViews().get('Triage'), closed);
  reloaded.updateTicketView('Triage', null);
  assert.deepEqual(reloaded.loadTicketViews(), new Map([['All', defaults]]));
});

test('edits preserve additions and deletions made since another tab loaded', () => {
  const storage = memoryStorage();
  const first = dashboard(storage);
  const second = dashboard(storage);
  first.updateTicketView('Original', defaults);
  assert.equal(second.loadTicketViews().size, 1);
  first.updateTicketView('Triage', queue);
  first.updateTicketView('Original', null);
  second.updateTicketView('All', defaults);
  assert.deepEqual(first.loadTicketViews(), new Map([['Triage', queue], ['All', defaults]]));
});

test('corrupt or inaccessible storage leaves filtering usable and failed writes preserve saved views', () => {
  const read = (value) => dashboard({ getItem: () => value }).loadTicketViews();
  assert.equal(read('{').size, 0);
  assert.equal(read('null').size, 0);
  const views = read(JSON.stringify({
    valid: queue, invalid: null, ' ': queue, badSearch: { ...queue, search: 1 },
    badStatus: { ...queue, status: 'pending' }, badHarness: { ...queue, harness: 'unknown' },
  }));
  assert.deepEqual(views, new Map([['valid', queue]]));
  const blocked = dashboard({ getItem() { throw Error('disabled'); } });
  assert.equal(blocked.loadTicketViews().size, 0);
  assert.throws(() => blocked.updateTicketView('Triage', queue), /disabled/);

  const storage = memoryStorage();
  const { loadTicketViews, updateTicketView } = dashboard(storage);
  updateTicketView('Triage', queue);
  storage.setItem = () => { throw Error('quota'); };
  assert.throws(() => updateTicketView('Triage', null), /quota/);
  assert.deepEqual(loadTicketViews().get('Triage'), queue);
});

test('failed launches appear in the briefing with a retry path and leave the active count', async () => {
  const { deriveTicketStatus, isTicketActive } = dashboard();
  const { briefRows, needsAction } = await import('../../web/src/api/briefing.ts');
  for (const status of ['failed', 'blocked']) {
    const summary = '无法启动 codex CLI。修复后请回复或补充续办以重试。';
    const t = ticket('t', { assignments: [{ status: 'ended', latest_report: { status, summary } }] });
    assert.equal(deriveTicketStatus(t), 'blocked');
    assert.equal(isTicketActive(t), false);
    const [row] = briefRows([{key:'t', ticket:t}], { t:{kind:'blocked', can_follow_up:true} }, new Map());
    assert.equal(row.summary, summary);
    assert.equal(needsAction(row), true);
    assert.equal(row.can_follow_up, true);
  }
});
