// Exercise the production client and render the Memory tab's repository panel offline.
const { test, before } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { createRequire } = require('node:module');
const { join } = require('node:path');
const { compileFunction } = require('node:vm');

const web = createRequire(join(__dirname, '../../web/package.json'));
const ts = web('typescript');
const { createElement } = web('react');
const { renderToStaticMarkup } = web('react-dom/server');
const component = {};
let api;

before(async () => {
  api = await import('../../web/src/api/lessons.ts');
  const filename = web.resolve('./src/components/RepoLessons.tsx');
  const { outputText } = ts.transpileModule(readFileSync(filename, 'utf8'), {
    compilerOptions: {
      jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022,
    },
  });
  compileFunction(outputText, ['exports', 'require'], { filename })(component, name => {
    if (name === '../api/lessons') return api;
    if (name === '../api/usePolling') return { usePolling: () => ({ data: [] }) };
    return web(name);
  });
});

const repo = 'acme/widget';
const base = {
  repo, fingerprint: 'acme~widget~example', category: 'verification',
  successes: 4, failures: 7, updated_at: '2026-12-01T00:00:00Z', muted: false,
  guidance: 'Use the <alternative> check', evidence_assignment_ids: ['asg-1'],
};

function render(lessons, tickets = []) {
  return renderToStaticMarkup(createElement(component.LessonList, { lessons, tickets, repo, saving: '' }));
}

test('panel preserves ranked API order and highlights only the first three unmuted hints', async t => {
  const lessons = [7, 6, 5, 4, 3].map((count, i) => ({
    ...base, fingerprint: String(i), guidance: `rank-${i}`, failures: count, muted: i === 1,
  }));
  const { signal } = new AbortController();
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/memory/lessons?repo=acme%2Fwidget');
    assert.equal(options.signal, signal);
    assert.equal(options.cache, 'no-store');
    return Response.json({ ok: true, repo, lessons });
  });
  const html = render(await api.getRepoLessons(repo, signal));
  assert.match(html, /恢复 4 次 · 失败 7 次/);
  assert.match(html, /下次提示.*rank-0.*已静音.*恢复提示.*rank-1.*下次提示.*rank-2.*下次提示.*rank-3.*rank-4/);
  assert.equal(html.match(/下次提示/g).length, 3);
});

test('links resolve the exact historical assignment, never a different repository or the latest attempt', () => {
  const ticket = { repo, id: 'tkt +1', assignments: [{ id: 'asg-1' }, { id: 'asg-2' }] };
  const other = { repo: 'other/widget', id: 'tkt-2', assignments: [{ id: 'foreign' }] };
  const html = render([{ ...base, evidence_assignment_ids: ['asg-1', 'foreign', 'deleted'] }], [ticket, other]);
  assert.match(html, /href="\/api\/worker\/trace\?ticket_id=tkt\+%2B1&amp;assignment_id=asg-1"/);
  assert.equal(html.match(/href=/g).length, 1);
  assert.match(html, /foreign（不可用）.*deleted（不可用）/);
  assert.match(html, /Use the &lt;alternative&gt; check/);
  assert.doesNotMatch(html, /asg-2|<alternative>/);
});

test('missing configuration and an empty repository are distinct and aliases are ignored', () => {
  const config = { repositories: { widget: '/local' }, github: { repos: [] } };
  const panel = tickets => renderToStaticMarkup(createElement(component.RepoLessons, { config, tickets }));
  assert.match(panel([]), /暂无仓库/);
  assert.match(panel([{ repo }]), /acme\/widget.*该仓库暂无经验/);
  assert.deepEqual(api.lessonRepositories(config, [{ repo }, { repo: 'other/widget' }]), [repo, 'other/widget']);
});

test('reject a mismatched repository response before showing any lessons', async t => {
  const replies = [
    Response.json({ ok: true, repo: 'other/widget', lessons: [] }),
    Response.json({ ok: true, repo, lessons: [{ ...base, repo: 'other/widget' }] }),
  ];
  t.mock.method(globalThis, 'fetch', async () => replies.shift());
  while (replies.length) await assert.rejects(api.getRepoLessons(repo), /无法核对/);
});

test('failed and unconfirmed mute requests leave the original lesson available for retry', async t => {
  const lesson = structuredClone(base);
  const replies = [
    Response.json({ error: 'write failed' }, { status: 500 }),
    Response.json({ ok: false }), new Response('invalid JSON'),
    Response.json({ ok: true }), Response.json({ ok: true, lesson }),
    Response.json({ ok: true, lesson: { ...lesson, muted: true, repo: 'other/widget' } }),
    Response.json({ ok: true, lesson: { ...lesson, muted: true } }),
  ];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/memory/lessons/acme~widget~example/mute');
    assert.equal(options.method, 'POST');
    assert.deepEqual(JSON.parse(options.body), { repo, muted: true });
    return replies.shift();
  });
  while (replies.length > 1) {
    await assert.rejects(api.setLessonMuted(lesson, true));
    assert.deepEqual(lesson, base);
    assert.doesNotMatch(render([lesson]), /已静音/);
  }
  await api.setLessonMuted(lesson, true);
});
