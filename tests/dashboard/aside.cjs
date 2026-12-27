// Exercise the production helpers, including what can leave the browser.
const { before, test } = require('node:test');
const assert = require('node:assert/strict');

let api, briefing;
before(async () => {
  api = await import('../../web/src/api/aside.ts');
  briefing = await import('../../web/src/api/briefing.ts');
});

const config = {provider:'demo', model:'test', max_turns:4, think_effort:'medium'};
const row = {
  key:'tkt-7', revision:'a'.repeat(64), kind:'question', can_answer:true,
  question:'文件保留多久？\nA. 一天\nB. 一周', summary:'已支持断线重试。删除文件后无法重试。',
  ticket: {origin_trigger_id:'root', origin_thread_key:'topic', inputs:[
    {kind:{type:'trigger_fan_out', trigger_id:'root', thread_key:'topic', text_preview:'原始需求，包含客户名'}},
    {kind:{type:'trigger_fan_out', trigger_id:'other', thread_key:'topic', text_preview:'同话题其他内容'}},
    {id:'answer:123', from_person:true, kind:{type:'question_answer', answer:'只保留一天'}},
    {id:'review:7', from_person:true, kind:{type:'router_note', text:'行内返工'}},
    {id:'answer:456', from_person:true, handed_back_reason:'wrong', kind:{type:'question_answer', answer:'退回内容'}},
  ]},
};
const passage = {source:'summary', quote:'删除文件后无法重试'};
const target = {row, passage};
const reply = {answer:'需要保留文件才能重试。', evidence:'无法重试', unknown:'没有时限要求', draft:'请保留一天。'};
const result = {ok:true,ticket_id:row.key,revision:row.revision,quote:passage.quote,evidence_source:'summary',reply};
const signal = new AbortController().signal;

test('tap targets preserve exact question options and Unicode chunks from the correct field', () => {
  assert.deepEqual(api.passages(row).map(p=>p.quote), ['文件保留多久？','A. 一天','B. 一周','已支持断线重试。','删除文件后无法重试。']);
  const long = '🌏'.repeat(502);
  const slots = api.passages({...row,question:'',summary:long});
  assert.deepEqual(slots.map(p=>[p.source,[...p.quote].length]),[['summary',500],['summary',2]]);
  assert.equal(slots.map(p=>p.quote).join(''),long);
  assert.deepEqual(api.passages({...row,kind:'delivery_error'}),[]);
});

test('only accept a selection within one marked paragraph of this card', () => {
  const end = {};
  const para = {contains:n=>n===end, getAttribute:()=>passage.source};
  const selection = {rangeCount:1, anchorNode:{parentElement:{closest:()=>para}},focusNode:end,toString:()=>passage.quote};
  const root = {contains:p=>p===para};
  assert.deepEqual(api.selectedPassage(row,root,selection),passage);
  for (const bad of [null, {...selection,rangeCount:2}, {...selection,focusNode:{}}, {...selection,isCollapsed:true},
    {...selection,toString:()=>row.question}, {...selection,toString:()=>''}]) {
    assert.equal(api.selectedPassage(row,root,bad),undefined);
  }
  assert.equal(api.selectedPassage(row,{contains:()=>false},selection),undefined);
});

test('local answers and example never call a provider or read neighboring inputs', async t => {
  const fetch = t.mock.method(globalThis,'fetch',()=>assert.fail('no network'));
  const [origin, last, status] = api.lookups.map(q=>api.lookup(target,q));
  assert.equal(origin.evidence,'原始需求，包含客户名');
  assert.equal(last.evidence,'只保留一天');
  assert.equal(status.evidence,row.question);
  assert.ok(status.draft.includes(passage.quote));
  const empty = {row:{...row,ticket:{}}, passage};
  assert.equal(api.lookup(empty,api.lookups[1]).evidence,'');
  const example = {row:api.example, passage:api.passages(api.example)[0]};
  assert.match(api.lookup(example,api.lookups[1]).draft,/24 小时/);
  await assert.rejects(api.askModel(example,config,'旁问',undefined,signal));
  await assert.rejects(briefing.answerQuestion(api.example,'模拟确认'));
  await assert.rejects(briefing.followUp(api.example,'模拟确认'));
  assert.equal(fetch.mock.callCount(),0);
});

test('model asks send one explicit quote, no ticket history, and at most one previous model turn', async t=>{
  const calls=[];
  t.mock.method(globalThis,'fetch',async (url,opts)=>{
    assert.equal(url,'/api/tickets/tkt-7/aside');
    assert.equal(opts.method,'POST');
    assert.equal(opts.signal,signal);
    calls.push(JSON.parse(opts.body));
    return Response.json(result);
  });
  const local = api.lookup(target,api.lookups[0]);
  const first = await api.askModel(target,config,'  有什么影响？ ',local,signal);
  assert.equal(first.model,true);
  assert.equal(first.draft,reply.draft);
  await api.askModel(target,config,'能否再解释下？',first,signal);
  const base={...passage,provider:'demo',model:'test',revision:row.revision};
  assert.deepEqual(calls,[{...base,question:'有什么影响？'},
    {...base,question:'能否再解释下？',previous:{question:'有什么影响？',answer:reply.answer}}]);
});

test('reject mismatched responses, invented citations, stale selections and oversized questions',async t=>{
  const responses = [
    ...[{ticket_id:'other'},{revision:'old'},{quote:'wrong'},{evidence_source:'question'},
      {reply:{...reply,evidence:'虚构内容'}},{reply:{...reply,draft:''}}].map(data=>Response.json({...result,...data})),
    Response.json({error:'简报已变化'},{status:409}),
  ];
  const fetch = t.mock.method(globalThis,'fetch',async()=>responses.shift());
  for (const q of ['', '文'.repeat(501)]) await assert.rejects(api.askModel(target,config,q,undefined,signal));
  await assert.rejects(api.askModel({row,passage:{...passage,quote:'错选'}},config,'?',undefined,signal));
  assert.equal(fetch.mock.callCount(),0);
  while (responses.length>1) await assert.rejects(api.askModel(target,config,'?',undefined,signal),/不符/);
  await assert.rejects(api.askModel(target,config,'?',undefined,signal),/已变化/);
});

test('confirmation sends only final edited text and revision to the matching route',async t=>{
  const report = {...row,kind:'completed',can_answer:false,can_follow_up:true,question:''};
  const calls=[];
  t.mock.method(globalThis,'fetch',async (url,opts)=>{
    calls.push([url,JSON.parse(opts.body)]);
    return Response.json({ok:true, ticket_id:row.key, revision:row.revision});
  });
  await assert.rejects(briefing.followUp(row,'补充'));
  await assert.rejects(briefing.answerQuestion(report,'答复'));
  await assert.rejects(briefing.followUp(report,'文'.repeat(4001)));
  await briefing.followUp(report,'  只检查移动端 ');
  await briefing.answerQuestion(row,' A. 一天 ');
  assert.deepEqual(calls,[
    ['/api/tickets/tkt-7/follow-up',{revision:row.revision,answer:'只检查移动端'}],
    ['/api/tickets/tkt-7/answer',{revision:row.revision,answer:'A. 一天'}],
  ]);
});

test('a new revision or revoked follow-up closes the carry-back path without resetting read versions', () => {
  const report = {...row,kind:'review',can_answer:false,can_follow_up:true};
  assert.equal(api.isCurrent(report,{...report}),true);
  assert.equal(api.isCurrent(report,undefined),false);
  assert.equal(api.isCurrent(report,{...report,revision:'b'.repeat(64)}),false);
  assert.equal(api.isCurrent(report,{...report,can_follow_up:false}),false);
  assert.equal(api.isCurrent(row,{...row,can_answer:false}),false);
  assert.equal(api.isCurrent(api.example,undefined),true);
});

test('earlier answers keep their own question visible when the current decision differs', () => {
  const current = structuredClone(row);
  current.ticket.inputs[2].kind.question = '谁可以下载？';
  const answer = api.lookup({row:current,passage},api.lookups[1]);
  assert.match(answer.answer,/谁可以下载/);
  current.ticket.inputs.push({id:'follow-up:7:2',from_person:true,kind:{type:'router_note',text:'只做移动端'}});
  assert.equal(api.lookup({row:current,passage},api.lookups[1]).draft,'只做移动端');
});
