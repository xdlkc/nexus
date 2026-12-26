// Node 24 runs the production API helpers and server-renders the drawer's evidence details.
const { test, before } = require('node:test');
const assert = require('node:assert/strict');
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
  api = await import('../../web/src/api/evidence.ts');
  const filename = web.resolve('./src/components/EvidenceCard.tsx');
  const { outputText } = ts.transpileModule(readFileSync(filename, 'utf8'), {
    compilerOptions: {
      jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022,
    },
  });
  const load = compileFunction(outputText, ['exports', 'require'], { filename });
  load(component, name => {
    if (name === './ReviewVerdict') return { ReviewVerdict: () => null };
    return name === '../api/evidence' ? api : web(name);
  });
});

const head = 'a'.repeat(40);
const next = 'b'.repeat(40);
const bundle = {
  ticket_id: 'tkt-1', assignment_id: 'asg-1', issue_number: 7,
  pr_url: 'https://github.com/example/widget/pull/8',
  head_oid: head, base_oid: 'c'.repeat(40), is_draft: false,
  checks: { outcome: 'success', items: [{ name: 'unit', outcome: 'success', detail: 'SUCCESS' }] },
  changed_files: { total: 1, paths: ['src/lib.rs'], incomplete: false }, risk_reasons: [],
  collected_at: '2026-11-02T15:16:17Z',
};
const current = { bundle, local_head_oid: head, stale: false };

function render(fields = {}, response = {}, diffHead = head) {
  const data = { ...current, bundle: { ...bundle, ...fields }, ...response };
  return renderToStaticMarkup(createElement(component.EvidenceDetails, { data, diffHead }));
}

test('missing CI never displays a pass, and draft state and PR identity stay visible', () => {
  const html = render({ is_draft: true, checks: { outcome: 'missing', items: [] } });
  assert.match(html, /GitHub 未报告 CI 检查/);
  assert.doesNotMatch(html, /通过/);
  assert.match(html, /草稿/);
  assert.match(html, /href="https:\/\/github.com\/example\/widget\/pull\/8"/);
  assert.ok(html.includes(bundle.collected_at));
  assert.ok(html.includes(bundle.base_oid) && html.includes(bundle.head_oid));
});

test('mixed checks preserve names, individual conclusions and failure precedence', () => {
  const html = render({ checks: { outcome: 'failed', items: [
    ...bundle.checks.items,
    { name: 'build <linux>', outcome: 'failed', detail: 'FAILURE' },
    { name: 'integration', outcome: 'pending', detail: 'IN_PROGRESS' },
    { name: 'docs', outcome: 'success', detail: 'SKIPPED' },
    { name: 'lint', outcome: 'success', detail: 'NEUTRAL' },
  ] } });
  assert.match(html, /CI 失败.*5 项检查/);
  assert.match(html, /1 通过.*1 失败.*1 等待结果.*1 已跳过.*1 中性.*<\/summary>/);
  assert.match(html, /unit.*通过.*SUCCESS/);
  assert.match(html, /build &lt;linux&gt;.*失败.*FAILURE/);
  assert.match(html, /integration.*等待结果.*IN_PROGRESS/);
  assert.match(html, /docs.*已跳过.*SKIPPED.*lint.*中性.*NEUTRAL/);
  assert.doesNotMatch(html, /<linux>/);
});

test('SOP-accepted skipped and neutral jobs do not imply a successful run', () => {
  const html = render({ checks: { outcome: 'success', items: [
    { name: 'docs', outcome: 'success', detail: 'SKIPPED' },
    { name: 'lint', outcome: 'success', detail: 'NEUTRAL' },
  ] } });
  assert.match(html, /CI 结果.*1 已跳过.*1 中性.*<\/summary>/);
  assert.doesNotMatch(html, /通过/);
});

test('incomplete file lists distinguish listed paths from the total and explain review risks', () => {
  const path = 'db/migrations/<change>.sql';
  const html = render({
    changed_files: { total: 130, paths: [path], incomplete: true },
    risk_reasons: [{ kind: 'migration', path }],
  });
  assert.match(html, /130 个文件/);
  assert.match(html, /文件列表不完整.*仅覆盖已列出的 1 个文件/);
  assert.match(html, /重点审阅.*数据库迁移.*回滚.*db\/migrations\/&lt;change&gt;\.sql/);
  assert.doesNotMatch(html, /<change>/);
  const unknown = render({ changed_files: { total: null, paths: [], incomplete: true } });
  assert.match(unknown, /总数未知.*文件列表不完整/);
  assert.doesNotMatch(render(), /不完整|重点审阅/);
});

test('the server and a newer live diff can each mark evidence stale without rebinding it', () => {
  assert.equal(api.isEvidenceStale(current, head), false);
  assert.equal(api.isEvidenceStale({ ...current, bundle: null }, next), false);
  assert.doesNotMatch(render(), /已过期/);
  assert.match(render({}, {}, next), /证据已过期.*aaaaaaaa.*bbbbbbbb/);
  for (const html of [
    render({}, { stale: true }), render({}, { local_head_oid: next }), render({}, {}, next),
  ]) {
    assert.match(html, /role="alert".*证据已过期.*aaaaaaaa.*历史 CI 通过/);
    assert.ok(html.includes(`title="${head}"`));
  }
});

test('only explicit refresh posts, without client-supplied PR or branch details', async t => {
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    calls.push([url, options.method, options.body, options.signal, options.cache]);
    return Response.json({ ...current, bundle: { ...bundle, ticket_id: 't +1' } });
  });
  const { signal } = new AbortController();
  await api.getEvidence('t +1', signal);
  await api.refreshEvidence('t +1', signal);
  assert.deepEqual(calls, [
    ['/api/tickets/t%20%2B1/evidence', 'GET', undefined, signal, 'no-store'],
    ['/api/tickets/t%20%2B1/evidence/refresh', 'POST', undefined, signal, 'no-store'],
  ]);
});

test('a rejected refresh or a different ticket cannot be presented as new evidence', async t => {
  const responses = [
    Response.json({ error: 'PR changed' }, { status: 409 }),
    Response.json(current),
    Response.json({ bundle: null }),
  ];
  t.mock.method(globalThis, 'fetch', async () => responses.shift());
  await assert.rejects(api.refreshEvidence('tkt-1'), /PR changed/);
  await assert.rejects(api.getEvidence('other'), /无法核对/);
  await assert.rejects(api.refreshEvidence('tkt-1'), /无法核对/);
});
