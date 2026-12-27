import { postAction } from './client.ts';
import type { Ticket } from '../types/nexus';

export type BriefKind = 'question' | 'delivery_error' | 'blocked' | 'review' | 'completed' | 'merged' | 'closed';
export interface BriefItem {
  kind: BriefKind;
  revision: string;
  at: string;
  can_answer: boolean;
  can_follow_up?: boolean;
  can_annotate?: boolean;
}

interface Source {
  key: string;
  title: string;
  repo: string;
  sourceLabel: string;
  ticket?: Ticket;
  prUrl?: string | null;
}

export interface BriefRow extends BriefItem, Source {
  question: string;
  summary: string;
  read: boolean;
}

export const readKey = 'nexus.briefing.v1';

export function loadRead(): Map<string, string> {
  try {
    const stored = JSON.parse(window.localStorage.getItem(readKey) || '{}');
    return new Map(Object.entries(stored).filter((pair): pair is [string, string] =>
      typeof pair[1] === 'string' && /^[a-f0-9]{64}$/.test(pair[1])));
  } catch {
    return new Map();
  }
}

// Only ticket IDs and revisions are stored, never report text or answers.
export function setRead(rows: BriefRow[], read: boolean) {
  const saved = loadRead();
  for (const row of rows) {
    if (read) saved.set(row.key, row.revision);
    else if (saved.get(row.key) === row.revision) saved.delete(row.key);
  }
  window.localStorage.setItem(readKey, JSON.stringify(Object.fromEntries(saved)));
  return saved;
}

const priority: Record<BriefKind, number> = {
  question: 0, delivery_error: 1, blocked: 1, review: 2, closed: 3, completed: 3, merged: 3,
};

export function needsAction(row: BriefRow) {
  return priority[row.kind] < 3;
}

export function unreadDeliveries(rows: BriefRow[]) {
  return rows.filter(row => !row.read && (row.kind === 'completed' || row.kind === 'merged'));
}

export function briefRows(threads: Source[], index: Record<string, BriefItem>, saved: Map<string, string>) {
  const rows: BriefRow[] = [];
  for (const thread of threads) {
    const item = index[thread.key];
    if (!item || !thread.ticket) continue;
    const report = thread.ticket.assignments.at(-1)?.latest_report;
    rows.push({
      ...thread, ...item,
      question: item.kind === 'question' ? report?.question?.trim() || '' : '',
      summary: (item.kind === 'delivery_error' ? thread.ticket.delivery_error : report?.summary)?.trim() || '',
      read: saved.get(thread.key) === item.revision,
    });
  }
  return rows.sort((a, b) => priority[a.kind] - priority[b.kind] ||
    Date.parse(b.at) - Date.parse(a.at) || a.key.localeCompare(b.key));
}

export function filterBrief(rows: BriefRow[], query: string) {
  const q = query.trim().toLowerCase();
  return !q ? rows : rows.filter(row =>
    [row.key, row.title, row.sourceLabel, row.repo, row.summary, row.question, row.prUrl]
      .join(' ').toLowerCase().includes(q));
}

// Only recognize an explicit, contiguous A–D list at the end. The entire
// question stays visible and a choice is always an editable draft.
export function questionOptions(question: string) {
  const lines = question.trim().split(/\r?\n/).map(line => line.trim());
  const start = lines.findIndex(line => /^[A-Z][.、:：)]\s*\S/.test(line));
  if (start < 1 || lines.length - start < 2 || lines.length - start > 4) return [];
  const options = lines.slice(start);
  return options.every((line, i) => line[0] === 'ABCD'[i] && /^[A-D][.、:：)]\s*\S/.test(line))
    ? options : [];
}

export function fillOption(text: string, options: string[], choice: string) {
  const prior = options.find(option => text.startsWith(option));
  if (prior) return choice + text.slice(prior.length);
  return text.trim() ? choice + '\n' + text : choice;
}

// Keep the original suggestion separate from edits returned by the answer
// dialog. Remove only the known passage, never guess how much the user added.
export function asideOption(text: string, options: string[], choice: string, carried: string) {
  const prior = options.find(option => text.startsWith(option));
  const content = prior && !text.startsWith(carried) ? text.slice(prior.length) : text;
  if (carried && content.includes(carried)) {
    const rest = content.replace(carried, '').trim();
    const replace = rest ? choice + '\n' + rest : choice;
    const keep = carried === choice ? replace : choice + '\n' + content.trim();
    return { replace, keep, unresolved: false };
  }
  const keep = fillOption(text, options, choice);
  if (!text.trim() || prior) {
    return { replace: keep, keep, unresolved: false };
  }
  // The user edited the suggestion itself. Do not drop the edited text or
  // silently include it as a condition of a different decision.
  return { replace: choice, keep, unresolved: true };
}

export async function answerQuestion(row: BriefRow, text: string) {
  if (!row.can_answer || row.kind !== 'question') throw new Error('请选择待答问题');
  await confirmReply(row, text, 'answer');
}

export async function followUp(row: BriefRow, text: string) {
  if (!row.can_follow_up || row.kind === 'question') throw new Error('此汇报暂时无法续办');
  await confirmReply(row, text, 'follow-up');
}

async function confirmReply(row: BriefRow, text: string, action: 'answer' | 'follow-up') {
  const answer = text.trim();
  if (!answer || [...answer].length > 4000) throw new Error('请填写 1 到 4000 个字符');
  const result = await postAction(`/api/tickets/${encodeURIComponent(row.key)}/${action}`, {
    revision: row.revision, answer,
  });
  if (result.ticket_id !== row.key || result.revision !== row.revision) {
    throw new Error('服务未确认此工单的回复，请刷新后核对');
  }
}

export function localDay(now = new Date(), nextMonday = false) {
  const day = new Date(now);
  if (nextMonday) day.setDate(day.getDate() + 8 - (day.getDay() || 7));
  return [day.getFullYear(), String(day.getMonth() + 1).padStart(2, '0'), String(day.getDate()).padStart(2, '0')].join('-');
}

export function when(day: string | null, today = localDay()) {
  if (!day) return '未定日期';
  if (day === today) return '今天跟进';
  return day < today ? day + ' · 已到期' : day + ' 跟进';
}

// Reading a question is not a decision. The default queue includes read items
// above deliveries. A new result is still visible when other tickets await a decision.
export function briefQueue(rows: BriefRow[], query: string, selected: string | null) {
  const matches = filterBrief(rows, query);
  const tabs = [
    { label: '全部', items: matches },
    { label: '待处理', items: matches.filter(needsAction) },
    { label: '未读', items: matches.filter(row => !row.read) },
    { label: '交付', items: matches.filter(row => !needsAction(row)) },
    { label: '已读', items: matches.filter(row => row.read) },
  ];
  const current = tabs.find(tab => tab.label === selected) ?? tabs[0];
  return { tabs, current, pendingRead: tabs[1].items.filter(row => row.read).length };
}
