// Node 24 imports the same dependency helpers as the workspace thread panel.
const { before, test } = require('node:test');
const assert = require('node:assert/strict');

let api;
before(async () => {
  api = await import('../../web/src/api/dependencies.ts');
});

const repo = 'acme/widget';
const tickets = {
  parent: { id: 'parent', repo, created_at: '2026-12-01' },
  api: { id: 'api', repo, created_at: '2026-12-02' },
  foreign: { id: 'foreign', repo: 'acme/other', created_at: '2026-12-03' },
  unknown: { id: 'unknown', repo: null, created_at: '2026-12-04' },
};
const parent = { ticket_id: 'parent', repo, candidate_ids: ['api'] };

test('multi-parent progress distinguishes merged PRs from satisfied prerequisites', async t => {
  const child = {
    ok: true, ticket_id: 'client', repo, children: [], candidate_ids: [],
    progress: { state: 'waiting', satisfied: 1, total: 2 },
    prerequisites: [
      { ticket_id: 'parent', state: 'satisfied', reason: 'merged', merged_prs: 1, total_prs: 1 },
      { ticket_id: 'api', state: 'waiting', reason: 'awaiting_merge', merged_prs: 1, total_prs: 2 },
    ],
  };
  const signal = new AbortController().signal;
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/tickets/client/dependencies');
    assert.equal(options.signal, signal);
    return Response.json(child);
  });
  const view = await api.getTicketDependencies('client', signal);
  assert.equal(api.progressLabel(view.progress), '等待中 · 1/2');
  assert.deepEqual(view.prerequisites.map(api.prerequisiteLabel), ['已合并 · 1/1 PR', '等待合并 · 1/2 PR']);
  Object.assign(child.prerequisites[1], { merged_prs: 2, reason: 'unread_input' });
  const reviewed = await api.getTicketDependencies('client', signal);
  assert.equal(api.prerequisiteLabel(reviewed.prerequisites[1]), '有未处理的回复 · 2/2 PR');
  assert.equal(api.progressLabel(reviewed.progress), '等待中 · 1/2');
  assert.equal(api.progressLabel({ state: 'satisfied', satisfied: 2, total: 2 }), '已满足 · 2/2');
});

test('failed prerequisites retain the reason and partial progress', () => {
  assert.equal(api.progressLabel({ state: 'failed', satisfied: 1, total: 3 }), '依赖受阻 · 1/3');
  assert.equal(api.prerequisiteLabel({ reason: 'closed_without_merge', merged_prs: 1, total_prs: 2 }), 'PR 关闭未合并 · 1/2 PR');
  assert.equal(api.prerequisiteLabel({ reason: 'stopped', total_prs: 0 }), '已终止');
  assert.equal(api.prerequisiteLabel({ reason: 'dropped', total_prs: 0 }), '已放弃');
  assert.equal(api.prerequisiteLabel({ reason: 'no_owned_pr', total_prs: 0 }), '等待创建 PR');
});

test('rejects cross-repository, stale, unbound and self selections before submission', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', () => assert.fail('unexpected request'));
  const stale = { ...parent, candidate_ids: ['api', 'parent', 'foreign', 'missing', 'unknown'] };
  assert.deepEqual(api.prerequisiteChoices(stale, tickets), [tickets.api]);
  for (const id of ['foreign', 'missing', 'unknown', 'parent']) {
    await assert.rejects(api.createChildTicket(stale, tickets, 'Client', [id], 'one'), /同一仓库/);
  }
  await assert.rejects(api.createChildTicket({ ...parent, candidate_ids: [] }, tickets, 'Client', ['api'], 'one'));
  await assert.rejects(api.createChildTicket({ ...parent, repo: null }, tickets, 'Client', [], 'one'));
  await assert.rejects(api.createChildTicket(parent, tickets, '  ', [], 'one'));
  assert.equal(fetch.mock.callCount(), 0);
});

test('child submission reuses a retry key and sends only the brief and additional IDs', async t => {
  const sent = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/tickets/parent/children');
    assert.equal(options.method, 'POST');
    sent.push(JSON.parse(options.body));
    if (sent.length === 1) throw Error('connection lost');
    return Response.json({ ok: true, child_id: 'client' });
  });
  const submit = () => api.createChildTicket(parent, tickets, '  Client  ', ['api', 'api'], 'draft-1');
  await assert.rejects(submit(), /connection lost/);
  assert.equal(await submit(), 'client');
  assert.deepEqual(sent[0], { brief: 'Client', prerequisite_ids: ['api'], idempotency_key: 'draft-1' });
  assert.deepEqual(sent[1], sent[0]);
});
