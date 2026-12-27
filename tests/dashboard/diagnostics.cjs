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
