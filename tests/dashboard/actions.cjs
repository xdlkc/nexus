// Run from the repository root with node --test tests/dashboard/*.cjs.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const vm = require('node:vm');
const script = readFileSync('src/dashboard.html', 'utf8').match(/<script>([\s\S]*)<\/script>/)[1];

function dashboard(fetch) {
  const notices = [];
  const editor = { value: 'notes' };
  const context = vm.createContext({
    fetch, notices,
    document: {
      addEventListener() {},
      getElementById() { return editor; },
    },
  });
  vm.runInContext(script, context);
  vm.runInContext('memoryDirty = true; showToast = msg => notices.push(msg); fetchOverview = () => {};', context);
  return { context, editor, notices, dirty: () => vm.runInContext('memoryDirty', context) };
}

test('write errors never show success or discard an unsaved draft', async () => {
  for (const reply of [
    { ok: false, status: 500, json: async () => ({ error: 'write failed' }) },
    { ok: true, status: 200, json: async () => ({ ok: false }) },
    { ok: true, status: 200, json: async () => { throw Error('invalid JSON'); } },
  ]) {
    const { context, notices, dirty } = dashboard(async () => reply);
    await context.saveMemory();
    await context.stopTicket('sample');
    await context.setAcceptMode('off');
    assert.equal(dirty(), true);
    assert.equal(notices.length, 3);
    for (const notice of notices) assert.match(notice, /失败/);
  }
});

test('typing during a save leaves the latest draft dirty', async () => {
  let finish;
  const { context, editor, dirty } = dashboard(() => new Promise(resolve => { finish = resolve; }));
  const request = context.saveMemory();
  editor.value = 'new draft';
  finish({ ok: true, json: async () => ({ ok: true }) });
  await request;
  assert.equal(dirty(), true);
  assert.equal(editor.value, 'new draft');
});

test('embedded console submits only the displayed question version and retains the draft on conflict', async () => {
  const calls = [];
  const { context } = dashboard(async (url, opts) => {
    calls.push([url, JSON.parse(opts.body)]);
    return Response.json({error:'已回答'}, { status: 409 });
  });
  const fields = {};
  context.document.getElementById = id => fields[id] ||= { showModal() {}, close() { assert.fail('unexpected close'); } };
  vm.runInContext("latestOverview = {briefing:{ticket:{revision:'current'}}}",context);
  context.openAnswer('ticket','old','旧问题');
  fields['answer-text'].value = 'A';
  await fields['answer-submit'].onclick();
  assert.equal(calls.length,0);
  assert.match(fields['answer-error'].textContent, /已变化/);
  context.openAnswer('ticket','current','新问题');
  fields['answer-text'].value = '  B  ';
  await fields['answer-submit'].onclick();
  assert.deepEqual(calls,[['/api/tickets/ticket/answer',{revision:'current',answer:'B'}]]);
  assert.equal(fields['answer-text'].value,'  B  ');
  assert.equal(fields['answer-submit'].disabled,false);
});

test('embedded settings protect the original draft across polling and conflicts', async () => {
  const requests = [];
  const {context} = dashboard(async (url, options) => {
    requests.push(JSON.parse(options.body));
    return Response.json({ok:false,conflicts:{'agent_identity.git_user_name':'new'}}, {status:409});
  });
  const fields = {};
  context.document.getElementById = id => fields[id] ||= {value:'',reportValidity:()=>true};
  context.confirm = () => false;
  vm.runInContext("latestOverview={config:{}}; configBase=readSettings(); configDirty=true;", context);
  fields['cfg-git-user-name'].value = 'mine';
  vm.runInContext("latestOverview={config:{default_repo:'lab/changed'}}",context);
  await context.saveConfig();
  assert.deepEqual(Object.keys(requests[0].edits), ['agent_identity.git_user_name']);
  assert.equal(fields['cfg-git-user-name'].value, 'mine');
  assert.equal(vm.runInContext('configDirty',context), true);
});

test('embedded blocked briefing resumes only the selected assignment revision', async () => {
  const calls = [];
  const {context} = dashboard(async (url,options) => {
    calls.push([url,JSON.parse(options.body)]);
    return Response.json({ok:true,ticket_id:'ticket',revision:'current'});
  });
  const fields = {};
  context.document.getElementById = id => fields[id] ||= {showModal(){}, close(){}};
  vm.runInContext("latestOverview={briefing:{ticket:{revision:'current'}}}",context);
  context.openAnswer('ticket','current','启动失败',true);
  fields['answer-text'].value = '请重试';
  await fields['answer-submit'].onclick();
  assert.deepEqual(calls,[['/api/tickets/ticket/follow-up',{revision:'current',answer:'请重试'}]]);
});

test('embedded briefing keeps completed deliveries distinct from open review reports', () => {
  const { context } = dashboard(() => assert.fail('briefing rendering is local'));
  const fields = {};
  context.document.getElementById = id => fields[id] ||= {};
  context.document.createElement = () => ({ dataset: {}, querySelector: () => ({}) });
  const rows = [];
  fields['brief-list'] = { replaceChildren: (...children) => rows.push(...children) };
  const ticket = { title: '交付', assignments: [{ latest_report: { status: 'ready', summary: '完成' } }] };
  context.renderBriefing({
    state: { tickets: { open: ticket, done: { ...ticket, ended: { outcome: 'completed' } } } },
    briefing: { open: { kind: 'review', revision: 'one' }, done: { kind: 'completed', revision: 'two' } },
  });
  assert.equal(rows.length, 2);
  assert.match(rows.find(row => row.dataset.kind === 'review').innerHTML, /待验收 · open/);
  assert.match(rows.find(row => row.dataset.kind === 'completed').innerHTML, /已交付 · done/);
});
