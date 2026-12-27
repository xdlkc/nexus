const { before, test } = require('node:test');
const assert = require('node:assert/strict');

let api;
before(async () => { api = await import('../../web/src/api/retest.ts'); });

const repo = 'demo/export';
const format = { version: 2, enabled: true, pattern: '请复测 {{任务}}\n{{PR}}' };
const draft = {
  ticket_id: 'tkt-5', title: '下载', number: '41', body: '原稿', revision: 1,
  format_version: 2, merged_at: '2026-12-27T01:00:00Z', reviewed: false,
};

test('retest history protects both editor tabs until their own changes are saved or reverted', async () => {
  const { guardDialogNavigation, watchHash } = await import('../../web/src/dialogNavigation.ts');
  const browser = new EventTarget();
  browser.location = { href: '#workspace' };
  browser.history = { pushState: (_, __, href) => { browser.location.href = href; } };
  let closes = 0, navigations = 0;
  let pattern = '更新 {{任务}}', body = '新稿', saved = format;
  watchHash(browser, () => navigations++);
  guardDialogNavigation(browser, () => !api.retestEdits(repo, saved, pattern, draft, body).dirty, () => closes++);
  function leave(route) {
    browser.location.href = route;
    browser.dispatchEvent(new Event('hashchange'));
    return [browser.location.href, closes, navigations];
  }
  assert.deepEqual(leave('#workspace/general'), ['#workspace', 0, 0]);
  body = draft.body;
  assert.deepEqual(leave('#admin/settings'), ['#workspace', 0, 0]);
  body = '新稿';
  saved = { ...format, pattern, version: 3, enabled: false };
  assert.deepEqual(leave('#workspace/general'), ['#workspace', 0, 0]);
  body = draft.body;
  assert.deepEqual(leave('#admin/settings'), ['#admin/settings', 1, 1]);
  assert.deepEqual(leave('#workspace'), ['#workspace', 1, 2]);
  assert.equal(api.retestEdits(repo, null, api.initialPattern, undefined, '').dirty, false);
  assert.equal(api.retestEdits('', null, pattern, draft, '示例演练').dirty, false);
});

test('previewing the next merge replaces all four fields without network or recursive substitution', t => {
  const fetch = t.mock.method(globalThis, 'fetch', () => assert.fail('preview must stay local'));
  const text = sample => api.preview('仅手机\n' + api.initialPattern, sample).map(p => p.text).join('');
  const first = text(api.examples[0]);
  const second = text(api.examples[1]);
  assert.match(first, /导出超时.*重复下载/);
  assert.match(first, /pull\/41/);
  assert.match(second, /仅手机/);
  assert.match(second, /390 像素/);
  assert.match(second, /issues\/23/);
  assert.doesNotMatch(second, /pull\/41|导出超时/);
  const input = { ...api.examples[0], summary: '文本 {{来源}}' };
  assert.deepEqual(api.preview('{{汇报}}', input), [{ field: '汇报', text: input.summary }]);
  assert.equal(fetch.mock.callCount(), 0);
});

test('invalid fields, malformed braces and excessive size block preview and persistence', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', () => assert.fail('invalid pattern'));
  for (const pattern of ['', 'plain', '{{}}', '{{PR', '{{PR}}}}', '}}{{PR}}', '{{来源}}{{私聊}}',
    '\0{{任务}}', '{{PR}}'.repeat(13), '🎉'.repeat(1195) + '{{PR}}']) {
    assert.equal(api.preview(pattern, api.examples[0]), null);
    await assert.rejects(api.saveFormat(repo, { ...format, pattern }));
  }
  assert.ok(api.preview('🎉'.repeat(1194) + '{{PR}}', api.examples[0]));
  assert.ok(api.preview('{{PR}}'.repeat(12), api.examples[0]));
  assert.equal(fetch.mock.callCount(), 0);
});

test('field buttons replace just the selected UTF-16 range and preserve the surrounding copy', () => {
  const result = api.insertField('🎉复测原文！', '任务', 4, 6);
  assert.equal(result.pattern, '🎉复测{{任务}}！');
  assert.equal(result.cursor, result.pattern.indexOf('！'));
  assert.equal(api.insertField(result.pattern, '来源', result.cursor, result.cursor).pattern, '🎉复测{{任务}}{{来源}}！');
});

test('open pending repositories first and scope the fetched book to its repository', async t => {
  const index = { repos: {
    'aaa/repo': { pending: 0, enabled: false }, 'zzz/repo': { pending: 0, enabled: true },
    [repo]: { pending: 1 }, 'aaa/another': { pending: 2 },
  } };
  assert.deepEqual(api.repositories(index), ['aaa/another', repo, 'zzz/repo', 'aaa/repo']);
  const signal = new AbortController().signal;
  const book = { ok: true, repo, format, drafts: [draft], sources: [] };
  const changes = [{}, { repo: 'other/repo' }, { sources: [api.examples[0]] }, { drafts: [{...draft, number: '../1'}] }];
  t.mock.method(globalThis, 'fetch', async (url, opts) => {
    assert.equal(url, '/api/retest?repo=demo%2Fexport');
    assert.equal(opts.cache, 'no-store');
    assert.equal(opts.signal, signal);
    return Response.json({ ...book, ...changes.shift() });
  });
  assert.deepEqual(await api.readBook(repo, signal), book);
  while (changes.length) await assert.rejects(api.readBook(repo, signal), /来源/);
});

test('format writes carry only the reusable text and explicit mode, and validate the receipt', async t => {
  const expected = { ...format, version: 3 };
  const responses = [{}, { repo: 'other/repo' }, { format }, { format: { ...expected, enabled: false } }];
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, opts) => {
    calls.push([url, opts.method, JSON.parse(opts.body)]);
    return Response.json({ ok: true, repo, format: expected, ...responses.shift() });
  });
  for (const name of ['', 'demo/..', 'DEMO/repo']) await assert.rejects(api.saveFormat(name, format));
  assert.deepEqual(await api.saveFormat(repo, format), expected);
  assert.deepEqual(calls, [['/api/retest/format', 'POST', {repo, format}]]);
  await assert.rejects(api.saveFormat(repo, format), /未确认/);
  assert.deepEqual(await api.saveFormat(repo, format), format); // identical retry
  await assert.rejects(api.saveFormat(repo, format), /未确认/);
});

test('review and reopen a single copy without transmitting history or changing its format', async t => {
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, opts) => {
    const data = JSON.parse(opts.body);
    calls.push([url, data]);
    const { edit } = data;
    return Response.json({ ok: true, repo, edit: { ...edit, revision: edit.revision + 1 } });
  });
  for (const body of ['', ' ', '测试\0', '🎉'.repeat(6001)]) {
    await assert.rejects(api.saveDraft(repo, draft, body, true));
  }
  await assert.rejects(api.saveDraft('', draft, '示例', true));
  await assert.rejects(api.saveDraft(repo, {...draft,revision:0}, '示例', true));
  const saved = await api.saveDraft(repo, draft, '只改这一份', true);
  assert.equal(saved.format_version, 2);
  assert.equal(saved.reviewed, true);
  const reopened = await api.saveDraft(repo, saved, saved.body, false);
  assert.equal(reopened.reviewed, false);
  assert.equal(reopened.revision, 3);
  assert.deepEqual(calls, [true, false].map((reviewed, i) => ['/api/retest/draft',
    {repo, edit:{number:'41',revision:i + 1,body:'只改这一份',reviewed}}]));
});

test('a stale or unrelated receipt cannot mark a previous draft as reviewed', async t => {
  const edit = {number:'41',revision:2,body:'旧稿',reviewed:true};
  const results = [
    Response.json({error:'这份草稿已变化'}, {status:409}),
    ...[{number:'42'}, {body:'新稿'}, {revision:0}, {reviewed:false}].map(patch =>
      Response.json({ok:true,repo,edit:{...edit,...patch}})),
  ];
  t.mock.method(globalThis, 'fetch', async () => results.shift());
  await assert.rejects(api.saveDraft(repo, draft, '旧稿', true), /已变化/);
  while (results.length) await assert.rejects(api.saveDraft(repo, draft, '旧稿', true), /未确认/);
  assert.equal(draft.reviewed, false);
});
