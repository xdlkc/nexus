// Exercise the same local splitting, preview, and receipt checks as the React workbench.
const { before, test } = require('node:test');
const assert = require('node:assert/strict');
let api;
before(async () => { api = await import('../../web/src/api/plans.ts'); });

const target = { harness: 'pi-native', model: 'quick', provider: 'test', think_effort: 'medium' };
const preset = { id: 'quick_code', target };
const repo = 'demo/export';
const draft = () => api.preparePlan(api.planId(), '交接', '未拆分的原话', api.splitItems('修导出，写讲稿，整理反馈'));
const saved = () => {
  const req = draft();
  return { ...req, revision: 1, items: req.items.map(i => ({
    current: { ...i, note: '', done: false }, history: [], ticket_id: null,
  })) };
};

test('local splitting preserves quoted punctuation, nested text, numbers and the tail', t => {
  const requests = t.mock.method(globalThis, 'fetch', () => assert.fail('unexpected request'));
  const split = text => api.splitItems(text).map(i => i.brief);
  assert.deepEqual(split(' 维护“导出（手机，桌面）；重试”，汇总 1,000 条\r\n\n写讲稿。'), ['维护“导出（手机，桌面）；重试”','汇总 1,000 条','写讲稿']);
  assert.deepEqual(split('做周报顺便排查导出再帮我写稿'), ['做周报','顺便排查导出','再帮我写稿']);
  assert.deepEqual(split('a; b, c; "p, q"'), ['a','b','c','"p, q"']);
  assert.deepEqual(split('甲，乙，丙，丁，戊，己，庚，辛，壬，癸'), ['甲','乙','丙','丁','戊','己','庚','辛，壬，癸']);
  assert.equal(split(api.sampleSource).length, 3);
  assert.deepEqual(split('   '),[]);
  assert.equal(requests.mock.callCount(),0);
});

test('merge keeps the earlier slot and does not mutate the remaining dates', () => {
  const items = api.splitItems('周五演示。写讲稿；回收反馈');
  items[1].revisit_on = '2027-01-05';
  items[2].revisit_on = '2027-02-01';
  assert.deepEqual(api.mergePrevious(items, 1), [
    { brief: '周五演示，写讲稿', revisit_on: '2027-01-05' }, items[2],
  ]);
  assert.equal(items[0].brief, '周五演示');
  assert.equal(api.mergePrevious(items, 0), items);
});

test('follow-up dates use local calendar days across Sundays, Mondays and years', () => {
  assert.equal(api.localDay(new Date(2026,11,27,23,59),true),'2026-12-28');
  assert.equal(api.localDay(new Date(2026,11,28,0,1),true),'2027-01-04');
  assert.equal(api.when('2026-12-27','2026-12-27'),'今天跟进');
  assert.match(api.when('2026-12-27','2027-01-01'),/已到期/);
  assert.equal(api.when(null,'2027-01-01'),'未定日期');
});

test('plan limits accept Unicode but reject blank entries, invalid days and overlong text', () => {
  const req = draft();
  assert.match(req.id,/^[a-f0-9]{32}$/);
  assert.notEqual(req.id,draft().id);
  const make = items => api.preparePlan(req.id, req.title, req.source, items);
  assert.throws(() => make(req.items.slice(1,2)),/2 到 8/);
  assert.throws(() => make(Array(9).fill(req.items[0])),/2 到 8/);
  for (const brief of ['  ', '🌟'.repeat(1001)]) assert.throws(() => make([...req.items, {brief,revisit_on:null}]),/1000/);
  for (const day of ['2027-02-29','2027-2-01','0000-01-01','junk']) {
    assert.throws(() => make([{brief:'test',revisit_on:day},...req.items]), /日期/);
  }
  assert.equal(make([{brief:'🌟'.repeat(1000),revisit_on:'2028-02-29'},...req.items]).items.length,4);
});

test('save retries the same id, preserves the original, and rejects incorrect receipts', async t => {
  const req=draft();
  const returned={ ...saved(), id:req.id };
  let calls=0;
  t.mock.method(globalThis, 'fetch', async (url,opts) => {
    assert.equal(url,'/api/plans');
    assert.deepEqual(JSON.parse(opts.body), req);
    if (!calls++) throw new Error('offline');
    return Response.json({ok:true,plan:returned});
  });
  await assert.rejects(api.savePlan(req),/offline/);
  assert.deepEqual(await api.savePlan(req), returned);
  returned.items[1].current.brief='其他事项';
  await assert.rejects(api.savePlan(req), /回执/);
});

test('editing one item sends only its entry and revision; stale edits do not discard the draft', async t => {
  const plan=saved();
  const change={...plan.items[0].current,note:'讲稿待定',revisit_on:'2027-01-05'};
  const result=structuredClone(plan);
  result.revision++;
  result.items[0].current=change;
  let calls=0;
  t.mock.method(globalThis,'fetch',async (url,opts) => {
    assert.equal(url,'/api/plans/'+plan.id);
    assert.deepEqual(JSON.parse(opts.body), {action:'edit',index:0,revision:1,entry:change});
    if (calls++) return Response.json({ok:false,error:'旧窗口'},{status:409});
    return Response.json({ok:true,plan:result});
  });
  assert.deepEqual(await api.editItem(plan,0,change),result);
  await assert.rejects(api.editItem(plan,0,change),/旧窗口/);
  assert.equal(change.note,'讲稿待定');
  assert.equal(plan.items[0].current.note,'');
  plan.items[0].ticket_id='tkt-1';
  await assert.rejects(api.editItem(plan,0,{...change,brief:'替换任务'}),/已派发/);
  assert.equal(calls,2);
});

test('dispatch preview excludes other items, notes, dates, history and the unsplit message', t => {
  const spy=t.mock.method(globalThis,'fetch',()=>assert.fail('unexpected request'));
  const plan=saved();
  plan.items[0].current.note='本机备忘';
  plan.items[0].current.revisit_on='2026-12-27';
  plan.items[0].history.push({brief:'已经作废'});
  plan.items[1].ticket_id='tkt-1';
  plan.items[2].current.done=true;
  for (const indexes of [[],[0,0],[1],[0,2],[4]]) assert.throws(()=>api.previewDispatch(plan,indexes,repo,preset));
  const preview=api.previewDispatch(plan,[0],repo,preset);
  plan.items[0].current.brief='新稿';
  assert.deepEqual(preview, {action:'dispatch',revision:1,repo,preset_id:'quick_code',target,items:[{index:0,brief:'修导出'}]});
  assert.equal(spy.mock.callCount(),0);
});

test('all and only selected ticket IDs must be confirmed with the next plan version', async t => {
  const plan=saved();
  const preview=api.previewDispatch(plan,[0,2],repo,preset);
  const result=structuredClone(plan);
  result.revision++;
  const send=()=>api.dispatchItems(plan,preview);
  t.mock.method(globalThis,'fetch',async (url,opts)=>{
    assert.equal(url,'/api/plans/'+plan.id);
    assert.deepEqual(JSON.parse(opts.body),preview);
    return Response.json({ok:true,plan:result});
  });
  result.items[0].ticket_id='tkt-1';
  await assert.rejects(send(),/回执/);
  result.items[2].ticket_id='tkt-1';
  await assert.rejects(send(),/回执/);
  result.items[2].ticket_id='tkt-2';
  result.items[1].ticket_id='tkt-3';
  await assert.rejects(send(),/回执/);
  result.items[1].ticket_id=null;
  assert.deepEqual(await send(),result);
  result.revision++;
  await assert.rejects(send(),/回执/);
});

test('the copied progress excludes old versions and only includes ticket material when requested', () => {
  const plan=saved();
  plan.items[0].history.push({brief:'作废要求'});
  plan.items[0].current.done=true;
  plan.items[0].ticket_id='tkt-1';
  plan.items[1].current.revisit_on='2027-01-04';
  plan.items[1].current.note='进展';
  const simple=api.progressText(plan);
  assert.match(simple,/已完成 1\/3/);
  assert.match(simple,/2027-01-04 跟进/);
  assert.match(simple,/进展/);
  assert.doesNotMatch(simple,/作废|原话|确认|工单已交付/);
  const tickets={'tkt-1':{inputs:[
    {from_person:true,kind:{type:'question_answer',answer:'过时答复'}},
    {from_person:true,id:'follow-up:tkt-1',kind:{type:'router_note',text:'最终决定'}},
    {from_person:true,handed_back_reason:'unrelated',kind:{type:'question_answer',answer:'误投'}},
  ]}};
  const rows=new Map([['tkt-1',{kind:'completed',summary:'一份文件'}],['tkt-5',{summary:'别人的工单'}]]);
  const full=api.progressText(plan,{tickets,rows});
  assert.match(full,/上次确认 · 最终决定/);
  assert.match(full,/工单已交付 · 一份文件/);
  assert.doesNotMatch(full,/过时答复|误投|别人的工单|作废/);
});

test('pending, running and halted tickets are distinct from a personal completion mark', () => {
  assert.equal(api.ticketStatus({assignments:[{status:'pending'}]}),'已排队');
  assert.equal(api.ticketStatus({assignments:[{status:'running'}]}),'执行中');
  assert.equal(api.ticketStatus({ended:{by_person_stop:true}}),'已停止');
  assert.equal(api.ticketStatus(undefined),'等待同步');
});

test('plan management binds name and archive changes to a revision and checks the entire receipt', async t => {
  const plan = { ...saved(), archived: false };
  plan.items[0].ticket_id = 'tkt-1';
  plan.items[1].history.push({ ...plan.items[1].current, note: '先前进展' });
  let result = { ...plan, title: '周五演示', revision: 2 };
  const requests = [];
  t.mock.method(globalThis, 'fetch', async (path, opts) => {
    assert.equal(path, '/api/plans/' + plan.id);
    requests.push(JSON.parse(opts.body));
    return Response.json({ ok: true, plan: result });
  });
  for (const title of ['  ', '文'.repeat(81)]) await assert.rejects(api.managePlan(plan, { action: 'rename', title }), /名称/);
  const renamed = await api.managePlan(plan, { action: 'rename', title: ' 周五演示 ' });
  const archive = { action: 'archive', archived: true };
  result = { ...result, revision: 3, archived: true };
  assert.deepEqual(await api.managePlan(renamed, archive), result);
  assert.deepEqual(requests, [{ action: 'rename', title: '周五演示', revision: 1 }, { ...archive, revision: 2 }]);
  result = structuredClone(result);
  result.items[1].history[0].note = '被覆盖';
  await assert.rejects(api.managePlan(renamed, archive), /回执/);
  result = { ...renamed, revision: 3 };
  await assert.rejects(api.managePlan(renamed, archive), /回执/);
});

test('invalid plan entries report their one-based positions and trimmed Unicode counts', () => {
  const items = api.splitItems('一，二，三，四，五，六，七，八');
  items[7].brief = ' ' + '文'.repeat(1020) + ' ';
  items[5].brief = '  ';
  const errors = items.map((item, i) => api.briefError(item.brief, i)).filter(Boolean);
  assert.equal(errors.length, 2);
  assert.match(errors[0], /第 6 件.*0 字.*1 到 1000/);
  assert.match(errors[1], /第 8 件.*1020 字.*1 到 1000/);
  assert.throws(() => api.preparePlan('id', '标题', '原话', items), /第 6 件/);
  items[5].brief = '🍊'.repeat(1000);
  assert.throws(() => api.preparePlan('id', '标题', '原话', items), /第 8 件.*1020/);
  assert.equal(items[7].brief.trim().length, 1020);
});
