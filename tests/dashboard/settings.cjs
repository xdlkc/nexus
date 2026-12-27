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

test('GitHub URLs normalize once and aliases only link to one known checkout', async () => {
  const {normalizeRepository, githubRepositoryLink} = await settings;
  for (const name of ['Lab/tool','https://github.com/Lab/tool',' https://github.com/Lab/tool.git/ ',
    'https://github.com/Lab/tool?tab=readme','http://www.github.com/Lab/tool#top']) {
    assert.equal(normalizeRepository(name),'Lab/tool');
    assert.equal(githubRepositoryLink(name,{}),'https://github.com/Lab/tool');
  }
  assert.equal(normalizeRepository('my_alias'),'my_alias');
  const repos = { local:'/checkout', 'Lab/tool':'/checkout' };
  assert.equal(githubRepositoryLink('local',repos),'https://github.com/Lab/tool');
  assert.equal(githubRepositoryLink('local',{...repos,'Other/tool':'/checkout'}),null);
  assert.equal(githubRepositoryLink('other',repos),null);
});

test('invalid repository values and emails identify the input to correct before saving', async () => {
  const {validateSettings,githubRepositoryLink} = await settings;
  const email = '123+bot@users.noreply.github.com';
  const repositories = {my_alias:'/checkout'};
  assert.equal(validateSettings(email,'',['my_alias','Lab/name'],repositories),null);
  assert.equal(validateSettings(email,' my_alias ',[],repositories),null);
  assert.equal(validateSettings(email,undefined,[],repositories),null);
  assert.equal(validateSettings(email,'unknown_alias',[],repositories).name,'defaultRepo');
  assert.equal(validateSettings(email,'constructor',[],repositories).name,'defaultRepo');
  for (const value of ['https://example.invalid/owner/demo','https://github.com/org/repo/issues',
    '../repo','x//y','owner/','https://github.com/only','a b','git@github.com:a/b','https://github.com.evil/a/b']) {
    assert.equal(validateSettings(email,value,[],repositories).name,'defaultRepo');
    const issue = validateSettings(email,'Lab/name',['ok/name',value],repositories);
    assert.equal(issue.name,'githubRepos');
    assert.match(issue.message,/第 2 项/);
    assert.equal(githubRepositoryLink(value,{}),null);
  }
  for (const value of ['','qa-not-an-email','a@','a b@example.org','a@b@c','a@-test.org','a..b@dev.org','a@test..com','a@b\n[core]']) {
    assert.equal(validateSettings(value,'Lab/tool',[],repositories).name,'gitUserEmail');
  }
});
