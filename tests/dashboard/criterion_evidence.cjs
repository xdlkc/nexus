// Render the production component with the snapshots returned by /evidence.
const { before, test } = require('node:test');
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

before(async () => {
  const api = await import('../../web/src/api/review.ts');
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
const commit = {
  assignment_id: 'asg-1', head_oid: head, base_oid: 'c'.repeat(40),
  pr_url: 'https://github.com/example/widget/pull/8',
};
const file = {
  criterion_id: 1, status: 'supported', text: 'Handle <empty> names', reason: 'Uses a fallback.',
  citations: [{ kind: 'file', id: 'F1', path: 'src/<widget>.rs' }],
};
const check = {
  ...file, criterion_id: 2, reason: 'Test covers <missing>.',
  citations: [{ kind: 'check', id: 'C1', name: 'CI / <unit>', detail: 'SUCCESS' }],
};
const review = {
  ...commit, provider: 'local', model: 'review', think_effort: 'high', verdict: 'approve',
  rationale: 'Verified', findings: [], incomplete: false, at: '2026-12-01T12:12:15Z',
  criteria: [file, check],
};

function render(record = review, overrides = {}, diffHead = head) {
  const data = {
    assignment_id: commit.assignment_id, local_head_oid: head, stale: false,
    reviews: [record], bundle: commit, ...overrides,
  };
  return renderToStaticMarkup(createElement(component.ReviewVerdict, {
    data, assignmentId: data.assignment_id, diffHead,
  }));
}

test('identical criteria retain separate IDs, reasons and original server citations', () => {
  const html = render(review, { bundle: {
    ...commit, changed_files: { paths: ['different.rs'] },
    checks: { items: [{ name: 'rerun', detail: 'FAILURE' }] },
  } });
  assert.match(html, /验收标准.*已验证 2\/2/);
  assert.equal(html.match(/Handle &lt;empty&gt; names/g).length, 2);
  assert.match(html, /#1 · 有证据支持.*Uses a fallback.*F1 · 文件 src\/&lt;widget&gt;.rs/);
  assert.match(html, /#2 · 有证据支持.*Test covers &lt;missing&gt;.*C1 · 检查 CI \/ &lt;unit&gt; · SUCCESS/);
  assert.doesNotMatch(html, /<widget>|<unit>|<missing>|<empty>|different.rs|rerun|FAILURE|已过期/);
});

test('missing coverage names the precise item left to verify and legacy reviews have no matrix', () => {
  const missing = {
    ...check, text: 'Test rollback', reason: 'No rollback test was provided.',
    status: 'unknown', citations: [],
  };
  const html = render({ ...review, verdict: 'flag', incomplete: true, criteria: [file, missing] });
  assert.match(html, /待人工决定.*已验证 1\/2.*#2 · 待人工核实.*Test rollback.*No rollback test.*未引用证据/);
  assert.doesNotMatch(html, /审阅通过|SUCCESS/);
  assert.doesNotMatch(render({ ...review, criteria: undefined }), /验收标准|已验证|未引用证据/);
});

test('a contradiction remains blocked and shows the recorded failing check even with incomplete coverage', () => {
  const failed = {
    ...check, status: 'contradicted', reason: 'Fallback test failed.',
    citations: [{ ...check.citations[0], detail: 'FAILURE' }],
  };
  const html = render({ ...review, verdict: 'block', incomplete: true, criteria: [file, failed] });
  assert.match(html, /阻止交付.*#2 · 与证据矛盾.*Fallback test failed.*FAILURE/);
  assert.doesNotMatch(html, /审阅通过|待人工决定/);
});

test('live edits and a new assignment mark the old coverage stale under the original commit', () => {
  for (const html of [
    render(review, {}, next),
    render(review, { bundle: null, assignment_id: 'asg-2', local_head_oid: null }),
    render(review, { bundle: { ...commit, head_oid: next }, local_head_oid: next }, next),
  ]) {
    assert.match(html, /历史 · 审阅通过.*aaaaaaaa.*审阅已过期.*历史 · 验收标准.*F1 · 文件.*C1 · 检查/);
    assert.doesNotMatch(html, /text-emerald|bbbbbbbb/);
  }
});
