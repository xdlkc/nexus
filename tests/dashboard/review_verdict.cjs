// Node 24 loads the production TypeScript helper and renders the actual history.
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
  api = await import('../../web/src/api/review.ts');
  const filename = web.resolve('./src/components/ReviewVerdict.tsx');
  const { outputText } = ts.transpileModule(readFileSync(filename, 'utf8'), {
    compilerOptions: {
      jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022,
    },
  });
  const load = compileFunction(outputText, ['exports', 'require'], { filename });
  load(component, name => name === '../api/review' ? api : web(name));
});

const head = 'a'.repeat(40);
const next = 'b'.repeat(40);
const bundle = {
  assignment_id: 'asg-1', head_oid: head, base_oid: 'c'.repeat(40),
  pr_url: 'https://github.com/example/widget/pull/8',
};
const review = {
  ...bundle, provider: 'local', model: 'independent', think_effort: 'high',
  verdict: 'approve', rationale: 'Tests cover missing names', findings: [],
  incomplete: false, at: '2026-12-01T12:12:15Z',
};
const blocked = {
  ...review, verdict: 'block', rationale: 'Missing <guard>',
  findings: [{ path: 'src/widget.rs', new_line: 12, comment: 'Handle <empty>' }, 'Add tests'],
};
const current = { bundle, assignment_id: 'asg-1', local_head_oid: head, stale: false };

function render(reviews, overrides = {}, diffHead = head, onUseFinding = () => {}) {
  const data = { ...current, reviews, ...overrides };
  return renderToStaticMarkup(createElement(component.ReviewVerdict, {
    data, assignmentId: data.assignment_id, diffHead, onUseFinding,
  }));
}

test('an approval identifies the reviewer, assignment and full commit and grants no merge action', () => {
  assert.equal(render([]), '');
  const html = render([review]);
  assert.match(html, /独立审阅.*审阅通过.*PR #8/);
  assert.ok(html.includes(`title="${head}">aaaaaaaa`));
  assert.ok(html.includes(review.at));
  assert.match(html, /local\/independent · high · asg-1/);
  assert.match(html, /Tests cover missing names/);
  assert.doesNotMatch(html, /已过期|合并|<button/);
});

test('flag, failed review and block are distinct, with escaped and actionable findings', () => {
  assert.match(render([{ ...review, verdict: 'flag' }]), /待人工决定/);
  const timeout = render([{ ...review, verdict: 'flag', incomplete: true, rationale: 'timed out' }]);
  assert.match(timeout, /审阅未完成，待人工决定.*timed out/);
  assert.doesNotMatch(timeout, /审阅通过/);
  const html = render([blocked]);
  assert.match(html, /阻止交付.*Missing &lt;guard&gt;.*src\/widget.rs:12.*Handle &lt;empty&gt;.*Add tests/);
  assert.equal(html.match(/填入修改意见/g).length, 2);
  assert.doesNotMatch(html, /<guard>|<empty>|合并/);
  assert.doesNotMatch(render([blocked], {}, head, null), /填入修改意见/);
});

test('rework invalidates the previous assignment even before its first new commit or evidence', () => {
  for (const bundle of [null, { ...current.bundle, assignment_id: 'asg-2' }]) {
    const html = render([blocked], { bundle, assignment_id: 'asg-2' });
    assert.match(html, /历史 · 阻止交付.*asg-1.*role="alert".*审阅已过期/);
    assert.doesNotMatch(html, /填入修改意见/);
  }
  const updated = { ...bundle, assignment_id: 'asg-2', head_oid: next };
  const html = render([blocked, { ...review, ...updated }],
    { bundle: updated, assignment_id: 'asg-2', local_head_oid: next }, next);
  assert.match(html, /审阅通过.*bbbbbbbb.*历史审阅 · 1 条.*阻止交付.*aaaaaaaa.*审阅已过期/);
  assert.equal(html.match(/审阅已过期/g).length, 1);
  assert.doesNotMatch(html, /填入修改意见/);
});

test('a changed PR, base, local commit or live diff never inherits the original approval', () => {
  assert.equal(api.isReviewStale(review, current, 'asg-1', head), false);
  for (const [data, diffHead] of [
    [{ stale: true }, head], [{ local_head_oid: next }, head], [{}, next],
    [{ bundle: { ...bundle, head_oid: next } }, next],
    [{ bundle: { ...bundle, base_oid: next } }, head],
    [{ bundle: { ...bundle, pr_url: bundle.pr_url + '0' } }, head],
  ]) {
    const html = render([review], data, diffHead);
    assert.match(html, /历史 · 审阅通过.*aaaaaaaa.*审阅已过期/);
    assert.doesNotMatch(html, /text-emerald|填入修改意见/);
  }
});
