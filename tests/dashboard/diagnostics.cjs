const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { createRequire } = require('node:module');
const { join } = require('node:path');
const { compileFunction } = require('node:vm');

const web = createRequire(join(__dirname, '../../web/package.json'));
const ts = web('typescript');
const { createElement } = web('react');
const { renderToStaticMarkup } = web('react-dom/server');

function load(file) {
  const filename = web.resolve(`./src/components/${file}.tsx`);
  const { outputText } = ts.transpileModule(readFileSync(filename, 'utf8'), {
    compilerOptions: { jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.CommonJS,
      target: ts.ScriptTarget.ES2022, esModuleInterop: true },
  });
  const component = {};
  compileFunction(outputText, ['exports', 'require'], { filename })(
    component, id => id === '../api/client' ? {} : web(id),
  );
  return component;
}

const { Toolchain, ToolRows } = load('Toolchain');

test('base overview resolves while the independent tool request waits, with explicit refresh', async t => {
  const api = await import('../../web/src/api/client.ts');
  const {signal} = new AbortController();
  const requests = [];
  let finish;
  t.mock.method(globalThis, 'fetch', async path => {
    requests.push(path);
    if (path.includes('toolchain?')) return new Promise(resolve => { finish = () => resolve(Response.json([])); });
    return Response.json({ state: {} });
  });
  for (const refresh of [false, true]) {
    const pending = api.getToolchain(refresh,signal);
    assert.deepEqual(await api.getOverview(false,signal), {state:{}});
    finish();
    await pending;
  }
  assert.deepEqual(requests, ['/api/toolchain?refresh=false','/api/overview?toolchain=false',
    '/api/toolchain?refresh=true','/api/overview?toolchain=false']);
  assert.match(renderToStaticMarkup(createElement(Toolchain)), /正在探测/);
});

test('tool rows distinguish missing, failed, timed out and ready binaries', () => {
  const html = renderToStaticMarkup(createElement(ToolRows, {tools:[
    {binary:'dws',installed:false,status:'failed',version_or_note:'退出码 1'},
    {binary:'git',installed:true,status:'ready',version_or_note:'git 2.4'},
    {binary:'pi',installed:false,status:'missing',version_or_note:'not found'},
    {binary:'lark-cli',installed:false,status:'timeout',version_or_note:'2000 ms'},
  ]}));
  assert.match(html,/dws.*?探测失败.*?退出码 1/);
  assert.match(html,/git.*?已就绪.*?git 2.4/);
  assert.match(html,/pi.*?未安装/);
  assert.match(html,/lark-cli.*?探测超时/);
  assert.equal(html.match(/已就绪/g).length, 1);
});

const { IdentityMatrix } = load('IdentityMatrix');
const base = {
  ok: true, workspace: {}, git: {}, github: {},
  feishu: { isolated:false, verification:'unconfigured' },
  dws: { isolated:true, chat_ids:[], verification:'unconfigured' },
  gws: { isolated:true, verification:'unconfigured' },
};
function renderIdentity(status, error = null) {
  return renderToStaticMarkup(createElement(IdentityMatrix, {status,error,loading:false,onRefresh(){}}));
}
const card = (html,name) => html.split(`aria-label="${name}"`)[1].split('</section>')[0];

test('unconfigured identities never fabricate a profile, group, login or isolation', () => {
  const html = renderIdentity(base);
  for (const name of ['飞书 CLI','钉钉 DWS','Google Workspace (GWS)']) {
    assert.match(card(html,name), /未配置/);
    assert.doesNotMatch(card(html,name), /已隔离|已就绪|已登录|已验证|>ou_|>cid|>dingzt/);
  }
  assert.match(renderIdentity(null),/未探测/);
});

test('partial identity configuration separates an unprobed profile from a failed account', () => {
  const html = renderIdentity({...base,
    dws:{ profile:'team', verification:'unprobed' },
    gws:{ account:'me@example.org', verification:'failed' },
  });
  assert.match(card(html,'钉钉 DWS'),/未探测.*team/);
  assert.match(card(html,'Google Workspace (GWS)'),/探测失败.*me@example.org/);
  const failed = renderIdentity({...base,feishu:{bot_open_id:'old-id'}}, 'offline');
  assert.match(failed,/身份探测失败/);
  assert.doesNotMatch(failed,/old-id/);
});

test('verified services show only returned identifiers and independent badges', () => {
  const html = renderIdentity({...base,
    feishu:{ profile:'app', isolated:true, bot_open_id:'test-bot', verification:'verified' },
    dws:{ profile:'ops', chat_ids:['test-chat'], verification:'verified' },
    gws:{ account:'me@example.org', verification:'verified' },
  });
  assert.match(card(html,'飞书 CLI'), /已验证.*test-bot/);
  assert.match(card(html,'钉钉 DWS'), /已验证.*test-chat/);
  assert.match(card(html,'Google Workspace (GWS)'), /已验证.*me@example.org/);
});

test('overview validators retain snapshot identity and ignore aborted, failed and other tool variants', async t => {
  const { getOverview } = await import('../../web/src/api/client.ts');
  const cache = {}, abort = new AbortController();
  const read = (tools = false, signal = new AbortController().signal) => getOverview(tools, signal, cache);
  const requests = [];
  const replies = [
    Response.json({ state: 1 }, { headers: { ETag: '"one"' } }),
    new Response(null, {status: 503}),
    Response.json({ state: 2 }, { headers: { ETag: '"stale"' } }),
    new Response(null, {status: 304}),
    Response.json({ state: 3 }),
    new Response(null, {status: 304}),
  ];
  t.mock.method(globalThis, 'fetch', async (_, opts) => {
    requests.push(opts.headers?.['If-None-Match']);
    if (opts.signal === abort.signal) abort.abort();
    return replies.shift();
  });
  const first = await read();
  await assert.rejects(read(), /503/);
  await assert.rejects(read(false, abort.signal), {name:'AbortError'});
  assert.equal(await read(), first);
  assert.deepEqual(await read(true), {state:3});
  await assert.rejects(read(), /304/);
  assert.deepEqual(requests, [undefined, '"one"', '"one"', '"one"', undefined, undefined]);
});
