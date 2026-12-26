// Node 24 runs the same API helpers and React cards used by Action Inbox.
const { test, before } = require('node:test');
const assert = require('node:assert/strict');
const { randomBytes } = require('node:crypto');
const { readFileSync } = require('node:fs');
const { createRequire } = require('node:module');
const { join } = require('node:path');
const { compileFunction } = require('node:vm');
const web = createRequire(join(__dirname, '../../web/package.json'));
const { createElement } = web('react');
const { renderToStaticMarkup } = web('react-dom/server');
const ts = web('typescript');
const component = {};
let api;

before(async () => {
  api = await import('../../web/src/api/approvals.ts');
  const filename = web.resolve('./src/components/ApprovalInbox.tsx');
  const { outputText } = ts.transpileModule(readFileSync(filename, 'utf8'), {
    compilerOptions: {
      jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022,
    },
  });
  compileFunction(outputText, ['exports', 'require'], { filename })(
    component, name => name === '../api/approvals' ? api : web(name));
});

const request = {
  id: 'apr-' + '1'.repeat(32), repo: 'acme/widget', pr: 7, tag: 'v1.2.3', commit_oid: 'a'.repeat(40),
  status: 'pending', web_enabled: true, expires_at: new Date(Date.now() + 3600000).toISOString(),
  risk_reasons: ['Protected command push-tag', 'Protected path prefix ci/<build>/', 'Incomplete PR file list'],
  decided_by: null, decided_at: null, consumed_at: null,
};
const operator = () => randomBytes(32).toString('hex');
const approved = { ...request, status: 'approved', decided_by: 'web:alice', decided_at: new Date().toISOString() };
const ack = (approval = approved) => Response.json({ ok: true, approval });

function render(changes) {
  return renderToStaticMarkup(createElement(component.ApprovalInbox, {
    requests: [{ ...request, ...changes }], onResolved() {},
  }));
}

test('Inbox explains the operation, protected prefixes and missing evidence beside the exact release', () => {
  const html = render();
  assert.match(html, /push-tag v1\.2\.3/);
  assert.match(html, /href="https:\/\/github.com\/acme\/widget\/pull\/7"/);
  assert.ok(html.includes(request.id) && html.includes(request.commit_oid) && html.includes(request.expires_at));
  assert.match(html, /人工批准 push-tag.*受保护的路径前缀 ci\/&lt;build&gt;\/.*文件列表不完整/);
  assert.doesNotMatch(html, /<build>/);
  assert.match(html, /type="password"/);
  assert.match(html, /拒绝.*批准创建标签/);
  assert.equal(html.match(/<button [^>]*disabled/g).length, 2);
});

test('pending or granted entries expire even with polling paused and cannot be decided', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', () => assert.fail('must not submit'));
  const expires_at = new Date(Date.now() - 1000).toISOString();
  assert.equal(api.approvalStatus(request, Date.parse(request.expires_at)), 'expired');
  for (const entry of [{ ...request, expires_at }, { ...approved, expires_at },
    { ...request, expires_at: 'invalid' }, { ...request, status: 'expired' }]) {
    const html = render(entry);
    assert.match(html, /已过期/);
    assert.doesNotMatch(html, /<button|password|待使用/);
    await assert.rejects(api.decideApproval(entry, 'approve', operator()), /已过期/);
  }
  assert.equal(fetch.mock.callCount(), 0);
});

test('history shows the recorded reviewer and distinguishes approval from consumption', () => {
  assert.match(render(approved), /已批准 · 待使用.*web:alice.*--allow-tag/);
  for (const [status, label] of [['consumed', '授权已使用'], ['rejected', '已拒绝'], ['superseded', '已被新请求替代']]) {
    const html = render({ ...approved, status });
    assert.ok(html.includes(label) && html.includes('web:alice'));
    assert.doesNotMatch(html, /<button|password|--allow-tag/);
  }
});

test('IM-only approvals explain where to reply without prompting for credentials', async t => {
  const entry = { ...request, web_enabled: false, destination: { source_kind: 'dingtalk', conversation_id: 'release' } };
  const html = render(entry);
  assert.match(html, /未配置.*钉钉群.*release/);
  assert.doesNotMatch(html, /<button|password/);
  t.mock.method(globalThis, 'fetch', () => assert.fail('must not submit'));
  await assert.rejects(api.decideApproval(entry, 'approve', operator()), /未配置/);
});

test('list requests use no credentials and reject missing risk information', async t => {
  const { signal } = new AbortController();
  const data = [request, { ...request, risk_reasons: [] }];
  const get = t.mock.method(globalThis, 'fetch', async () => Response.json({ approvals: [data.shift()] }));
  assert.deepEqual(await api.getApprovals('approvals', signal), [request]);
  assert.deepEqual(get.mock.calls[0].arguments, ['/api/approvals', { signal, cache: 'no-store' }]);
  await assert.rejects(api.getApprovals('approvals', signal), /不完整/);
});

test('only a bearer-authenticated decision is sent and simultaneous clicks cannot race it', async t => {
  const token = operator();
  const { promise, resolve } = Promise.withResolvers();
  const post = t.mock.method(globalThis, 'fetch', async () => promise);
  await assert.rejects(api.decideApproval(request, 'approve', ''), /凭据/);
  assert.equal(post.mock.callCount(), 0);
  const first = api.decideApproval(request, 'approve', token);
  const second = api.decideApproval(request, 'approve', token);
  await assert.rejects(api.decideApproval(request, 'reject', token), /正在处理/);
  assert.equal(post.mock.callCount(), 1);
  const [url, options] = post.mock.calls[0].arguments;
  assert.equal(url, `/api/approvals/${request.id}/decide`);
  assert.equal(options.method, 'POST');
  assert.equal(options.redirect, 'error');
  assert.equal(options.headers.Authorization, `Bearer ${token}`);
  assert.deepEqual(JSON.parse(options.body), { decision: 'approve' });
  resolve(ack());
  assert.deepEqual(await first, approved);
  assert.equal(await first, await second);
});

test('failed authentication and mismatched acknowledgements never display success or prevent a retry', async t => {
  const rejected = { ...approved, status: 'rejected' };
  const replies = [
    Response.json({ ok: false, error: '未授权' }, { status: 401 }),
    ack({ ...rejected, commit_oid: 'b'.repeat(40) }), ack({ ...rejected, id: 'other' }),
    ack(approved), ack(rejected),
  ];
  const post = t.mock.method(globalThis, 'fetch', async () => replies.shift());
  await assert.rejects(api.decideApproval(request, 'reject', operator()), /未授权/);
  for (let i = 0; i < 3; i++) {
    await assert.rejects(api.decideApproval(request, 'reject', operator()), /未确认/);
  }
  assert.deepEqual(await api.decideApproval(request, 'reject', operator()), rejected);
  assert.equal(post.mock.callCount(), 5);
  assert.deepEqual(JSON.parse(post.mock.calls[4].arguments[1].body), { decision: 'reject' });
});
