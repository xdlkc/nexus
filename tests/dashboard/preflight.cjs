// Node 24 imports the same config helpers used by the Toolchain tab.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { createRequire } = require('node:module');
const { join } = require('node:path');
const { compileFunction } = require('node:vm');

const api = import('../../web/src/api/preflight.ts');
const web = createRequire(join(__dirname, '../../web/package.json'));
const ts = web('typescript');
const { createElement } = web('react');
const { renderToStaticMarkup } = web('react-dom/server');

async function render(file, name, props) {
  const preflight = await api;
  const filename = web.resolve(`./src/components/${file}.tsx`);
  const { outputText } = ts.transpileModule(readFileSync(filename, 'utf8'), {
    compilerOptions: {
      jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022,
      esModuleInterop: true,
    },
  });
  const component = {};
  compileFunction(outputText, ['exports', 'require'], { filename })(
    component, id => id === '../api/preflight' ? preflight : web(id),
  );
  return renderToStaticMarkup(createElement(component[name], props));
}

const legacy = {
  github: { repos: ['acme/widget', 'other/widget'] },
  repositories: { 'acme/widget': '/checkout', widget: '/checkout', 'local/service': '/service' },
  default_repo: 'acme/widget',
};

test('legacy repositories default to disabled and never show duplicate short aliases', async () => {
  const { workspaceRepositories, profileFor } = await api;
  assert.deepEqual(workspaceRepositories(legacy), ['acme/widget', 'local/service', 'other/widget']);
  assert.deepEqual(profileFor(legacy, 'acme/widget'), { profile: 'disabled' });
  const html = await render('WorkspaceProfiles', 'WorkspaceProfiles', { config: legacy });
  assert.equal(html.match(/<select /g).length, 3);
  assert.equal(html.match(/value="disabled" selected=""/g).length, 3);
  assert.doesNotMatch(html, /type="checkbox"/);
});

test('two owners can select different profiles and only the edited repository is sent', async t => {
  const { profileFor, saveWorkspaceProfile } = await api;
  const config = { ...legacy, workspace_profiles: {
    'acme/widget': { profile: 'rust-locked' },
    'other/widget': { profile: 'rust-web', bootstrap: true },
  } };
  const html = await render('WorkspaceProfiles', 'WorkspaceProfiles', { config });
  assert.match(html, /acme\/widget 启动检查.*value="rust-locked" selected=""/);
  assert.match(html, /other\/widget 启动检查.*value="rust-web" selected=""/);
  assert.equal(html.match(/type="checkbox"/g).length, 1);
  assert.match(html, /other\/widget 自动安装 Web 依赖" checked=""/);
  const fetch = t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/config');
    assert.equal(options.method, 'POST');
    assert.deepEqual(JSON.parse(options.body), {
      workspace_profiles: { 'other/widget': { profile: 'rust-web', bootstrap: true } },
    });
    return Response.json({ ok: true, config });
  });
  await saveWorkspaceProfile('other/widget', profileFor(config, 'other/widget'));
  await assert.rejects(saveWorkspaceProfile('widget', { profile: 'disabled' }));
  assert.equal(fetch.mock.callCount(), 1);
  assert.equal(profileFor(config, 'acme/widget').profile, 'rust-locked');
});

test('failed and unconfirmed saves preserve the selected bootstrap option for retry', async t => {
  const { saveWorkspaceProfile } = await api;
  const draft = { profile: 'rust-web', bootstrap: true };
  const before = structuredClone(draft);
  const replies = [
    Response.json({ ok: false, error: 'write failed' }, { status: 500 }),
    Response.json({ ok: false }), new Response('invalid JSON'), Response.json({ ok: true }),
    Response.json({ ok: true, config: { workspace_profiles: {
      'acme/widget': { profile: 'rust-web', bootstrap: false },
    } } }),
    Response.json({ ok: true, config: { workspace_profiles: { 'acme/widget': before } } }),
  ];
  const fetch = t.mock.method(globalThis, 'fetch', async () => replies.shift());
  while (replies.length > 1) {
    await assert.rejects(saveWorkspaceProfile('acme/widget', draft));
    assert.deepEqual(draft, before);
  }
  await saveWorkspaceProfile('acme/widget', draft);
  assert.equal(fetch.mock.calls[0].arguments[1].body, fetch.mock.calls.at(-1).arguments[1].body);
});

test('failed preflight steps display the fix and expand long diagnostics', async () => {
  const step = {
    seq: 2, assignment_id: 'asg-1', kind: 'preflight', title: 'rust-locked · Cargo.lock',
    detail: JSON.stringify({
      check: 'Cargo.lock', profile: 'rust-locked', passed: false,
      message: 'Check the workspace. '.repeat(15) + 'Restore Cargo.lock in <worktree>.',
    }),
  };
  const html = await render('StepBadge', 'StepTimelineItem', { step });
  assert.match(html, /启动检查失败/);
  assert.match(html, /Restore Cargo\.lock in &lt;worktree&gt;/);
  assert.doesNotMatch(html, /&quot;passed&quot;|<worktree>/);
});
