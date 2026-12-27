const { before, test } = require('node:test');
const assert = require('node:assert/strict');

let api;
before(async () => { api = await import('../../web/src/api/feedback.ts'); });

const id = 'ab'.repeat(16);
const report = { ticket_id: 'tkt-1', origin_id: 'start', origin: '群 A', quote: '导出重复' };
const delivery = { revision: 'a', can_verify: true, can_return: true, prs: ['a/b/pull/41'] };
const round = { version: 'v3', steps: '请再点一次', evidence: '私有环境', recurrence: { text: '原回复' }, delivery };
const detail = { item: { id, revision: 2, report, rounds: [round] }, stage: 'verified', delivery };

test('only same source, thread and human replies newer than contact are offered', () => {
  const start = { id: 'start', actor_id: 'alice', actor_is_bot: false, text: report.quote, thread_key: 'topic',
    source_kind: 'feishu', source_id: 'office', at: '2026-12-26T14:30:00Z' };
  const next = { ...start, id: 'next', text: '这次好了', at: '2026-12-27T16:05:01+08:00' };
  const triggers = { start, next };
  const excluded = [{ source_id: 'personal' }, { source_kind: 'dingtalk' }, { actor_id: 'bob' },
    { thread_key: 'private' }, { actor_is_bot: true }, { text: '  ' }, { at: 'bad' }, { at: '2026-12-27T08:05:00Z' }];
  excluded.forEach((fields, i) => { triggers[i] = { ...next, ...fields, id: String(i) }; });
  const state = { triggers, tickets: { 'tkt-1': { origin_trigger_id: 'start', origin_thread_key: 'topic' } } };
  const read = data => api.recentReplies(state, data, '2026-12-27T08:05:00Z');
  assert.deepEqual(read(report), [next]);
  for (const fields of [{ origin_id: null }, { ticket_id: 'other' }, { quote: '不同原话' }]) {
    assert.deepEqual(read({ ...report, ...fields }), []);
  }
});

test('the proposed follow-up carries version and steps, never the private evidence or reply', () => {
  const text = api.returnText(round);
  assert.match(text, /v3/);
  assert.match(text, /请再点一次/);
  assert.doesNotMatch(text, /私有环境|原回复/);
});

test('a draft needs another check when the linked delivery, merge or eligibility changes', () => {
  assert.equal(api.checkChanged(detail), false);
  for (const fields of [{ revision: 'b' }, { can_verify: false }, { can_return: false }, { prs: ['a/b/pull/42'] }]) {
    assert.equal(api.checkChanged({ ...detail, delivery: { ...delivery, ...fields } }), true);
  }
  assert.equal(api.checkChanged({ ...detail, delivery: null }), true);
});

test('real feedback sends only the targeted action and validates the returned id and revision', async t => {
  const action = { kind: 'save', body: '编辑后的回访稿' };
  const receipts = [{ id: 'bc'.repeat(16), revision: 3 }, { id, revision: 2 }, { id, revision: 3 }];
  t.mock.method(globalThis, 'fetch', async (path, init) => {
    assert.equal(path, '/api/feedback/' + id);
    assert.deepEqual(JSON.parse(init.body), { revision: 2, action });
    return Response.json({ ok: true, detail: { ...detail, item: { ...detail.item, ...receipts.shift() } } });
  });
  await assert.rejects(api.updateFeedback(detail, action), /核对/);
  await assert.rejects(api.updateFeedback(detail, action), /核对/);
  assert.equal((await api.updateFeedback(detail, action)).item.revision, 3);
});

test('example feedback cannot use the persistence endpoint', async t => {
  t.mock.method(globalThis, 'fetch', () => assert.fail('no real write allowed'));
  await assert.rejects(api.updateFeedback({ ...detail, sample: round }, { kind: 'contact', body: '测试' }), /演练/);
  await assert.rejects(api.updateFeedback({ ...detail, item: { ...detail.item, id: 'retry' } }, {}), /演练/);
});
