const { test } = require('node:test');
const assert = require('node:assert/strict');
const settings = import('../../web/src/api/settings.ts');

test('editing a name after another tab saves the repository submits only the changed leaf', async () => {
  const { configFields, configEdits } = await settings;
  const base = configFields({
    feishu: {}, github: {repos:['lab/alpha']}, default_repo:'lab/alpha', proactive_rules:[],
    agent_identity: {git_user_name:'old',git_user_email:'one@lab.dev',github_agent_token:'private'},
  });
  const draft = {default_repo:'lab/alpha',github_repos:['lab/alpha'],
    agent_identity:{git_user_name:'QA Check',git_user_email:'one@lab.dev'}};
  const edits = configEdits(base,draft);
  assert.deepEqual(edits, {'agent_identity.git_user_name':{before:'old',after:'QA Check'}});
  assert.deepEqual(configEdits(base,{...draft,agent_identity:base.agent_identity}),{});
});

test('a conflict preserves the draft and requires a decision before comparing again', async t => {
  const { saveEdits } = await settings;
  const changes = {default_repo:{before:'lab/old',after:'lab/mine'}};
  const requests = [];
  const replies = ['other','other','third'];
  t.mock.method(globalThis, 'fetch', async (url,options) => {
    assert.equal(url,'/api/config');
    requests.push(JSON.parse(options.body).edits);
    return Response.json({ok:false,conflicts:{default_repo:'lab/'+replies.shift()},error:'冲突'},{status:409});
  });
  assert.equal(await saveEdits(changes, message => {
    assert.match(message,/默认仓库.*lab\/other.*lab\/mine/);
    return false;
  }),null);
  assert.equal(requests.length,1);
  await assert.rejects(saveEdits(changes,()=>true), /冲突/);
  assert.equal(requests.length,3);
  assert.deepEqual(requests[2].default_repo,{before:'lab/other',after:'lab/mine'});
  assert.deepEqual(changes.default_repo,{before:'lab/old',after:'lab/mine'});
});
