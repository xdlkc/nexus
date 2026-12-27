export { when, localDay } from './briefing.ts';
import { postAction } from './client.ts';
import type { ExecutionTarget, Ticket } from '../types/nexus';
import type { BriefRow } from './briefing';

export interface PlanDigest {
  revision: number;
  remaining: number;
  next_on: string | null;
}
export interface PlanSummary extends PlanDigest {
  id: string;
  title: string;
  total: number;
  updated_at: string;
  archived?: boolean;
  sample?: boolean;
  same_source?: boolean;
}
export interface Draft {
  brief: string;
  revisit_on: string | null;
}
export interface Entry extends Draft {
  note: string;
  done: boolean;
}
export interface PlanItem {
  current: Entry;
  ticket_id: string | null;
  history: Entry[];
}
export interface Plan {
  id: string;
  title: string;
  source: string;
  revision: number;
  updated_at: string;
  archived?: boolean;
  items: PlanItem[];
}

export const sampleSource = '修好导出重试时的重复下载，准备一分钟的演示讲稿，整理上周的试用反馈。';

// Only suggest boundaries. Keep quoted text and numeric commas intact, and
// never drop a tail just because a request contains more than eight clauses.
export function splitItems(source: string): Draft[] {
  const clauses: Draft[] = [];
  const pairs: Record<string, string> = { '“': '”', '「': '」', '‘': '’', '（': '）', '(': ')', '"': '"', '`': '`' };
  const stack: string[] = [];
  let start = 0;
  function add(end: number, skip = 1) {
    const brief = source.slice(start, end).trim();
    if (brief) clauses.push({ brief, revisit_on: null });
    start = end + skip;
  }
  for (let i = 0; i < source.length && clauses.length < 7; i++) {
    const c = source[i];
    if (c === '\n') {
      add(i);
      stack.length = 0;
    } else if (stack.at(-1) === c) stack.pop();
    else if (pairs[c]) stack.push(pairs[c]);
    else if (!stack.length && ('，；;。'.includes(c) || (c === ',' && /\s/.test(source[i + 1])))) add(i);
    else if (!stack.length && ['顺便', '另外帮我', '再帮我'].some(word => source.startsWith(word, i))
      && source.slice(start, i).trim().length >= 2) add(i, 0);
  }
  add(source.length);
  return clauses;
}

export function mergePrevious(items: Draft[], i: number) {
  if (i <= 0 || !items[i]) return items;
  const before = items[i - 1], after = items[i];
  return [...items.slice(0, i - 1), {
    brief: [before.brief, after.brief].filter(Boolean).join('，'),
    revisit_on: before.revisit_on || after.revisit_on,
  }, ...items.slice(i + 1)];
}

export function planId() {
  return [...crypto.getRandomValues(new Uint8Array(16))].map(n => n.toString(16).padStart(2, '0')).join('');
}

export function briefError(brief: string, index?: number) {
  const length = [...brief.trim()].length;
  const label = index === undefined ? '事项' : '第 ' + (index + 1) + ' 件';
  return length > 0 && length <= 1000 ? '' : label + '当前 ' + length + ' 字，请填写 1 到 1000 字';
}

function checkItem(item: Draft, index?: number) {
  const error = briefError(item.brief, index);
  if (error) throw new Error(error);
  const day = item.revisit_on;
  if (day !== null && (!/^(?!0000)\d{4}-\d\d-\d\d$/.test(day) || !Number.isFinite(Date.parse(day)) ||
      new Date(day).toISOString().slice(0, 10) !== day)) throw new Error('请核对跟进日期');
  return { brief: item.brief.trim(), revisit_on: day };
}

function checkedTitle(title: string) {
  if (!title.trim() || [...title.trim()].length > 80 || title.includes('\0')) throw new Error('名称请填写 1 到 80 字');
  return title.trim();
}

export function preparePlan(id: string, title: string, source: string, items: Draft[]) {
  if (!source.trim() || [...source].length > 4000) throw new Error('原话请填写 1 到 4000 字');
  if (items.length < 2 || items.length > 8) throw new Error('每份托付可跟进 2 到 8 件事');
  return { id, title: checkedTitle(title), source, items: items.map(checkItem) };
}

export function previewDispatch(plan: Plan, selected: number[], repo: string, preset: { id: string; target: ExecutionTarget }) {
  if (!repo || !preset?.target || !selected.length || new Set(selected).size !== selected.length) {
    throw new Error('请核对仓库、执行预设和选中的事项');
  }
  const items = selected.map(index => {
    const item = plan.items[index];
    if (!item || item.current.done || item.ticket_id) throw new Error('只能派发未完成且未派发的事项');
    return { index, brief: item.current.brief };
  });
  return { action: 'dispatch' as const, revision: plan.revision, items, repo, preset_id: preset.id, target: { ...preset.target } };
}
export type Dispatch = ReturnType<typeof previewDispatch>;

function sameDraft(a: Draft, b: Draft) {
  return a.brief === b.brief && a.revisit_on === b.revisit_on;
}
export function sameEntry(a: Entry, b: Entry) {
  return sameDraft(a, b) && a.note === b.note && a.done === b.done;
}
const unconfirmed = '未能核对托付回执，请重新打开确认';
const root = '/api/plans';

function checkedPlan(data: unknown, id: string, revision?: number): Plan {
  const plan = data as Plan;
  if (!plan || plan.id !== id || !Number.isInteger(plan.revision) || (revision !== undefined && plan.revision !== revision) ||
      !Array.isArray(plan.items) || plan.items.length < 2 || plan.items.length > 8 ||
      plan.items.some(i => !i?.current || typeof i.current.brief !== 'string' || !Array.isArray(i.history))) {
    throw new Error(unconfirmed);
  }
  return plan;
}

async function get(path: string, signal?: AbortSignal) {
  const res = await fetch(path, { signal, cache: 'no-store' });
  const data = await res.json();
  if (!res.ok || !data?.ok) throw new Error(data?.error || '未能读取托付，请重试');
  return data;
}

export async function listPlans(signal: AbortSignal): Promise<PlanSummary[]> {
  const { plans } = await get(root, signal);
  if (!Array.isArray(plans)) throw new Error(unconfirmed);
  return plans;
}

const url = (id: string) => root + '/' + encodeURIComponent(id);
export async function readPlan(id: string) {
  return checkedPlan((await get(url(id))).plan, id);
}

export async function savePlan(request: ReturnType<typeof preparePlan>) {
  const result = checkedPlan((await postAction(root, request)).plan, request.id, 1);
  if (result.title !== request.title || result.source !== request.source || result.items.length !== request.items.length ||
      result.items.some((item, i) => item.ticket_id || !sameDraft(item.current, request.items[i]))) throw new Error(unconfirmed);
  return result;
}

export async function managePlan(plan: Plan, change: { action: 'rename'; title: string } | { action: 'archive'; archived: boolean }) {
  const title = change.action === 'rename' ? checkedTitle(change.title) : plan.title;
  const archived = change.action === 'archive' ? change.archived : !!plan.archived;
  const request = change.action === 'rename' ? { action: change.action, title } : change;
  const response = await postAction(url(plan.id), { ...request, revision: plan.revision });
  const result = checkedPlan(response.plan, plan.id, plan.revision + 1);
  if (result.title !== title || result.archived !== archived || result.source !== plan.source ||
      result.items.length !== plan.items.length || result.items.some((item, i) => {
        const prior = plan.items[i];
        return item.ticket_id !== prior.ticket_id || !sameEntry(item.current, prior.current) ||
          item.history.length !== prior.history.length || item.history.some((entry, n) => !sameEntry(entry, prior.history[n]));
      })) throw new Error(unconfirmed);
  return result;
}

export async function editItem(plan: Plan, index: number, value: Entry) {
  const item = plan.items[index];
  const entry = { ...checkItem(value), note: value.note.trim(), done: value.done };
  if (!item || (item.ticket_id && entry.brief !== item.current.brief)) throw new Error('已派发的需求请在对应工单上补充');
  if ([...entry.note].length > 2000) throw new Error('进展限 2000 字');
  if (sameEntry(item.current, entry)) throw new Error('还没有修改');
  const response = await postAction(url(plan.id), { action: 'edit', revision: plan.revision, index, entry });
  const result = checkedPlan(response.plan, plan.id, plan.revision + 1);
  if (result.items.length !== plan.items.length || result.items.some((i, n) =>
    i.ticket_id !== plan.items[n].ticket_id || !sameEntry(i.current, n === index ? entry : plan.items[n].current))) throw new Error(unconfirmed);
  return result;
}

export async function dispatchItems(plan: Plan, request: Dispatch) {
  const selected = new Set(request.items.map(i => i.index));
  const result = checkedPlan((await postAction(url(plan.id), request)).plan, plan.id, plan.revision + 1);
  const ids = result.items.map(i => i.ticket_id).filter(Boolean);
  if (new Set(ids).size !== ids.length || result.items.length !== plan.items.length || result.items.some((i, n) =>
    !sameEntry(i.current, plan.items[n].current) || (selected.has(n) ?
      typeof i.ticket_id !== 'string' || !i.ticket_id.trim() : i.ticket_id !== plan.items[n].ticket_id))) throw new Error(unconfirmed);
  return result;
}

export function ticketStatus(ticket?: Ticket, row?: BriefRow) {
  if (!ticket) return '等待同步';
  if (row) return { question: '等你回答', blocked: '受阻', delivery_error: '投递异常', review: '待验收',
    closed: '关闭未合并', merged: '已合并', completed: '已交付' }[row.kind];
  if (ticket.ended) return ticket.ended.by_person_stop ? '已停止' : '已结束';
  const latest = ticket.assignments.at(-1);
  return latest?.status === 'pending' ? '已排队' : latest?.status === 'running' ? '执行中' : '等待中';
}

export function lastDecision(ticket?: Ticket) {
  const input = ticket?.inputs?.slice().reverse().find(i => i.from_person && !i.handed_back_reason &&
    (i.kind.type === 'question_answer' || (i.kind.type === 'router_note' && i.id.startsWith('follow-up:'))));
  return input?.kind.answer || input?.kind.text;
}

// Older versions and the unsplit request stay in the plan. Ticket material is opt-in.
export function progressText(plan: Plan, context?: { tickets: Record<string, Ticket>; rows: Map<string, BriefRow> }) {
  const done = plan.items.filter(item => item.current.done).length;
  return [plan.title + ' · 已完成 ' + done + '/' + plan.items.length, ...plan.items.map(({ current: c, ticket_id }, i) => {
    const state = c.done ? '完成' : c.revisit_on ? c.revisit_on + ' 跟进' : '待跟进';
    const lines = [(i + 1) + '. [' + state + '] ' + c.brief + (ticket_id ? ' · ' + ticket_id : '')];
    if (c.note) lines.push(c.note);
    if (context && ticket_id) {
      const ticket = context.tickets[ticket_id];
      const row = context.rows.get(ticket_id);
      const decision = lastDecision(ticket);
      if (decision) lines.push('上次确认 · ' + decision);
      lines.push('工单' + ticketStatus(ticket, row) + (row?.summary ? ' · ' + row.summary : ''));
      if (row?.question) lines.push('待答 · ' + row.question);
    }
    return lines.join('\n   ');
  })].join('\n');
}
