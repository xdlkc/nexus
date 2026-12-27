// Node 24 imports the same helpers used by the workspace.
const { before, test } = require('node:test');
const assert = require('node:assert/strict');

let api;
before(async () => { api = await import('../../web/src/api/briefing.ts'); });

const first = 'a'.repeat(64);
const second = 'b'.repeat(64);
const question = '保留多久？\nA. 一天\nB. 一周';
const thread = key => ({
  key, title: 'Title', repo: 'test/Repo', sourceLabel: '飞书',
  ticket: { assignments: [{latest_report: { question, summary: 'Sensitive report' }}] },
});
const item = (kind, day = 1) => ({
  kind, revision: first, can_answer: kind === 'question', at: `2026-12-0${day}T00:00:00Z`,
});
const row = apiRef => apiRef.briefRows([thread('tkt-1')], {'tkt-1':item('question')}, new Map())[0];

test('only indexed tickets appear, prioritizing decisions over newer deliveries and ignoring stale questions', () => {
  const rows = api.briefRows(['old','review','new','ask','blocked','idle'].map(thread), {
    old: item('merged',3), new: item('completed',4), ask: item('question'), review: item('review'),
    blocked: item('blocked'), missing: item('delivery_error'),
  }, new Map([['ask',first]]));
  assert.deepEqual(rows.map(r=>r.key), ['ask','blocked','review','new','old']);
  assert.deepEqual(rows.filter(api.needsAction).map(r=>r.key), ['ask','blocked','review']);
  assert.equal(rows[0].read,true);
  assert.deepEqual(api.filterBrief(rows,' 一周 ').map(r=>r.key), ['ask']);
  assert.equal(api.filterBrief(rows,'TEST/repo').length,5);
  assert.equal(api.filterBrief(rows,'飞书').length,5);
});

test('read and undo are private browser operations, a new report returns and cannot be cleared by an old tab', t => {
  let value = '{broken';
  global.window = { localStorage: {getItem: () => value, setItem: (key,v) => { assert.equal(key,api.readKey); value=v; }} };
  t.after(() => { delete global.window; });
  t.mock.method(globalThis,'fetch',()=>assert.fail('read must never call the daemon'));
  const old = row(api);
  assert.equal(api.loadRead().size,0);
  api.setRead([old],true);
  assert.deepEqual(JSON.parse(value),{'tkt-1':first});
  const current = api.briefRows([thread(old.key)], {[old.key]:{...item('question'),revision:second}},api.loadRead())[0];
  assert.equal(current.read,false);
  api.setRead([current],true);
  api.setRead([old],false);
  assert.equal(api.loadRead().get(old.key),second);
  api.setRead([current],false);
  assert.equal(api.loadRead().size,0);
  window.localStorage.setItem = () => { throw Error('disabled'); };
  assert.throws(()=>api.setRead([old],true), /disabled/);
  assert.equal(api.loadRead().size,0);
});

test('bulk read includes only unread completed deliveries and merged PRs', () => {
  const rows = ['completed','merged','closed','blocked','review','question','delivery_error'].map(kind=>item(kind));
  assert.deepEqual(api.unreadDeliveries([...rows, {...item('completed'), read:true}]),rows.slice(0,2));
});

test('draft choices require explicit ordered options, switching preserves typed conditions', () => {
  const options = api.questionOptions(question);
  assert.deepEqual(options,['A. 一天','B. 一周']);
  for (const text of ['A. 合并\nB. 发布','批准吗？','选一个\nA. 1\nA. 2','问题\nA. abc\nC. def','问题\nA. 1\nB. 2\n更多说明']) {
    assert.deepEqual(api.questionOptions(text),[]);
  }
  const draft = api.fillOption('不要保留原始明细',options,options[0]);
  assert.equal(draft,'A. 一天\n不要保留原始明细');
  assert.equal(api.fillOption(draft,options,options[1]),'B. 一周\n不要保留原始明细');
});

test('aside drafts require a choice about carried text and preserve separately typed conditions', async () => {
  const { example, lookup, lookups, passages } = await import('../../web/src/api/aside.ts');
  const { draft: carried } = lookup({ row: example, passage: passages(example)[0] }, lookups[1]);
  const options = api.questionOptions(example.question);
  const condition = '记录清理时间。';
  const draft = { text: condition, carried };
  const pending = api.selectAnswerOption(draft, options, options[1]);
  assert.equal(pending.pendingOption, options[1]);
  assert.equal(api.answerDraftText(pending), `${condition}\n${carried}`);

  // Returning to the aside keeps the draft, including the unresolved choice.
  const reopened = { ...pending };
  const replaced = api.selectAnswerOption(reopened, options, reopened.pendingOption, 'replace');
  assert.equal(replaced.pendingOption, undefined);
  assert.equal(api.answerDraftText(replaced), `${options[1]}\n${condition}`);
  assert.equal(api.answerDraftText(api.selectAnswerOption({ ...replaced }, options, options[0])), `${options[0]}\n${condition}`);

  const kept = api.selectAnswerOption(reopened, options, reopened.pendingOption, 'keep');
  assert.equal(api.answerDraftText(kept), `${options[1]}\n${condition}\n${carried}`);
  const switched = api.selectAnswerOption({ ...kept }, options, options[0]);
  assert.equal(switched.pendingOption, options[0]);
  assert.equal(api.answerDraftText(switched), api.answerDraftText(kept));
  assert.equal(api.answerDraftText(api.selectAnswerOption(switched, options, options[0], 'replace')), `${options[0]}\n${condition}`);
});

test('only the exact version and answer go to the intended ticket, and receipts must match',async t=>{
  const target=row(api);
  const calls=[];
  const receipt={ok:true,ticket_id:target.key,revision:first};
  const replies=[Response.json({error:'已更新'},{status:409}), Response.json({...receipt,ticket_id:'other'}),
    Response.json({...receipt,revision:second}),Response.json(receipt)];
  t.mock.method(globalThis,'fetch',async (path, options)=>{
    calls.push([path,options.method,JSON.parse(options.body)]);
    return replies.shift();
  });
  for(const answer of ['  ','文'.repeat(4001)]) await assert.rejects(api.answerQuestion(target,answer));
  await assert.rejects(api.answerQuestion({...target,can_answer:false}, 'B'));
  assert.equal(calls.length,0);
  await assert.rejects(api.answerQuestion(target,'A'), /已更新/);
  for(let i=0;i<2;i++) await assert.rejects(api.answerQuestion(target,'A'),/未确认/);
  await api.answerQuestion(target,' A ');
  for(const call of calls) assert.deepEqual(call,['/api/tickets/tkt-1/answer','POST',{revision:first,answer:'A'}]);
});

test('the default queue keeps read decisions ahead of new deliveries and shows blocked work', () => {
  const rows = api.briefRows(['review','ask','done','blocked'].map(thread), {
    review:item('review',3), ask:item('question'), done:item('merged',5), blocked:item('blocked',2),
  }, new Map([['ask',first]]));
  const queue = api.briefQueue(rows, '', null);
  assert.deepEqual(queue.current.items.map(row => row.key), ['ask','blocked','review','done']);
  assert.equal(queue.pendingRead, 1);
  assert.deepEqual(api.briefQueue(rows, '', '待处理').current.items.map(row => row.key), ['ask','blocked','review']);
  assert.deepEqual(api.briefQueue(rows, '', '未读').current.items.map(row => row.key), ['blocked','review','done']);
  assert.deepEqual(api.briefQueue(rows, '', '已读').current.items.map(row => row.key), ['ask']);
});

test('briefing filters respect a deliberate empty selection and update all counts together', () => {
  const rows = api.briefRows(['todo','done'].map(thread), {
    todo:item('question'), done:item('completed'),
  }, new Map());
  const queue = api.briefQueue(rows, 'DONE', '待处理');
  assert.deepEqual(queue.current.items, []);
  assert.deepEqual(queue.tabs.map(tab => [tab.label,tab.items.length]), [
    ['全部',1],['待处理',0],['未读',1],['交付',1],['已读',0],
  ]);
  assert.equal(api.briefQueue(rows, 'DONE', null).current.items[0].key, 'done');
});
