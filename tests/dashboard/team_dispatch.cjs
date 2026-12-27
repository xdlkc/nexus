// Node 24 exercises the same plan, submission and receipt helpers as TeamDispatch.
const { before, test } = require('node:test');
const assert = require('node:assert/strict');

let api;
before(async () => { api = await import('../../web/src/api/dependencies.ts'); });

const repo = 'acme/widget';
const targets = {
  issue_worker: { harness: 'codex', provider: 'local', model: 'configured', think_effort: 'high' },
  quick_code: { harness: 'pi-native', provider: 'local', model: 'quick', think_effort: 'medium' },
  hard_debug: { harness: 'codex', provider: 'local', model: 'debug', think_effort: 'xhigh' },
  deep_refactor: { harness: 'claude-code', provider: 'local', model: 'deep', think_effort: 'high' },
};
const draft = [
  { brief: '  Update schema ', preset_id: 'issue_worker' },
  { brief: 'Update client', preset_id: 'quick_code' },
  { brief: ' Check compatibility\n', preset_id: 'hard_debug' },
];
const preview = (tasks = draft) => api.previewTeamDispatch(repo, tasks, api.teamPresets(targets));
const ids = { specialist_ids: ['tkt-4', 'tkt-12'], integration_id: 'tkt-20' };

test('only watched, configured repository channels enable team dispatch', () => {
  const config = { github: { repos: [repo, 'acme/unbound', 'widget'] }, repositories: {
    [repo]: '/checkout', 'acme/unwatched': '/checkout', widget: '/checkout',
  }};
  assert.equal(api.canDispatchTeam(config, repo), true);
  for (const name of ['acme/unbound', 'acme/unwatched', 'widget']) {
    assert.equal(api.canDispatchTeam(config, name), false);
  }
});

test('incomplete briefs, extra specialists and invalid presets cannot reach confirmation', t => {
  const fetch = t.mock.method(globalThis, 'fetch', () => assert.fail('unexpected request'));
  for (let i = 0; i < draft.length; i++) {
    const tasks = structuredClone(draft);
    tasks[i].brief = ' \t\n';
    assert.throws(() => preview(tasks), /填写/);
  }
  assert.throws(() => preview(draft.slice(1)));
  assert.throws(() => preview([...draft, draft[0]]));
  assert.throws(() => preview([{ ...draft[0], preset_id: 'gws_workspace' }, ...draft.slice(1)]), /预设/);
  assert.equal(fetch.mock.callCount(), 0);
});

test('preview uses server targets in role order and keeps target overrides out of the request', () => {
  const { tasks, request } = preview();
  assert.deepEqual(tasks.map(t => t.role), ['开发 A', '开发 B', '集成验收']);
  assert.deepEqual(tasks.map(t => t.target), [targets.issue_worker, targets.quick_code, targets.hard_debug]);
  assert.deepEqual(api.teamPresets({ ...targets, issue_worker: undefined, gws_workspace: targets.quick_code })
    .map(item => item.id), ['quick_code', 'deep_refactor', 'hard_debug']);
  assert.ok(request.request_id);
  assert.deepEqual(request, {
    request_id: request.request_id, repo,
    specialists: [{ brief: 'Update schema', preset_id: 'issue_worker' }, draft[1]],
    integration: { brief: 'Check compatibility', preset_id: 'hard_debug' },
  });
});

test('changed or withdrawn presets invalidate the preview without allocating a second request ID', () => {
  const plan = preview();
  assert.equal(api.targetsChanged(plan, api.teamPresets(structuredClone(targets))), false);
  assert.equal(api.targetsChanged(plan, api.teamPresets({ ...targets, issue_worker: undefined })), true);
  const next = api.teamPresets({ ...targets, issue_worker: { ...targets.issue_worker, model: 'updated' } });
  assert.equal(api.targetsChanged(plan, next), true);
  const revised = api.previewTeamDispatch(repo, draft, next, plan.request.request_id);
  assert.equal(revised.tasks[0].target.model, 'updated');
  assert.deepEqual(revised.request, plan.request);
  assert.equal(api.targetsChanged(revised, next), false);
});

test('lost response retries the reviewed plan with one ID and opens all three tickets', async t => {
  const entries = structuredClone(draft);
  const plan = preview(entries);
  const sent = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/team-dispatches');
    assert.equal(options.method, 'POST');
    sent.push(JSON.parse(options.body));
    if (sent.length === 1) throw new Error('lost response');
    return Response.json({ ok: true, request_id: sent[0].request_id, ...ids });
  });
  await assert.rejects(api.submitTeamDispatch(plan), /lost response/);
  entries[0].brief = 'An unrelated change';
  const receipt = await api.submitTeamDispatch(plan);
  assert.deepEqual(sent[0], sent[1]);
  assert.equal(sent[1].specialists[0].brief, 'Update schema');
  assert.notEqual(preview(entries).request.request_id, sent[0].request_id);
  const opened = [];
  const links = api.teamTicketLinks(receipt, id => opened.push(id));
  for (const link of links) link.open();
  assert.deepEqual(opened, ['tkt-4', 'tkt-12', 'tkt-20']);
  assert.deepEqual(links.map(link => link.role), plan.tasks.map(task => task.role));
});

test('a mismatched or partial receipt never offers a misleading ticket link', async t => {
  const plan = preview();
  const errors = [
    { request_id: 'another-request' }, { specialist_ids: ['one'] },
    { specialist_ids: ['one', 'one'] }, { integration_id: ids.specialist_ids[0] },
    { integration_id: '' },
  ];
  t.mock.method(globalThis, 'fetch', async () =>
    Response.json({ ok: true, request_id: plan.request.request_id, ...ids, ...errors.shift() }));
  while (errors.length) await assert.rejects(api.submitTeamDispatch(plan), /三张工单/);
});

test('rehearsal uses only PR states and transfers editable text without dispatching', async t => {
  const signal = new AbortController().signal;
  const progress = { state: 'waiting', satisfied: 1, total: 2 };
  const fetch = t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/team-dispatches/rehearsal?first=merged&second=open');
    assert.deepEqual(options, { signal });
    return Response.json({ progress });
  });
  const briefs = [' Custom API ', 'UI', 'Verify'];
  assert.deepEqual(await api.rehearseTeam('first=merged&second=open', signal), progress);
  const transferred = api.rehearsalDraft(briefs,'quick_code');
  const plan = preview(transferred);
  assert.equal(plan.request.specialists[0].brief, 'Custom API');
  assert.equal(plan.request.integration.brief, 'Verify');
  assert.equal(plan.request.repo, repo);
  assert.throws(() => api.rehearsalDraft(['', 'UI', 'Verify'],'quick_code'), /补全/);
  assert.equal(fetch.mock.callCount(), 1);
});
