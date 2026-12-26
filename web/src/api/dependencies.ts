import { postAction } from './client.ts';
import type { Ticket } from '../types/nexus';

type DependencyState = 'waiting' | 'satisfied' | 'failed';

interface DependencyProgress {
  state: DependencyState;
  satisfied: number;
  total: number;
}

interface Prerequisite {
  ticket_id: string;
  title: string;
  state: DependencyState;
  reason: string;
  merged_prs: number;
  total_prs: number;
}

export interface TicketDependencyView {
  ticket_id: string;
  repo: string | null;
  progress: DependencyProgress;
  candidate_ids: string[];
  prerequisites: Prerequisite[];
  children: { ticket_id: string; title: string; progress: DependencyProgress }[];
}

const reasons: Record<string, string> = {
  stopped: '已终止',
  dropped: '已放弃',
  closed_without_merge: 'PR 关闭未合并',
  no_owned_pr: '等待创建 PR',
  awaiting_merge: '等待合并',
  unread_input: '有未处理的回复',
  incomplete: '工单未完成',
  merged: '已合并',
  missing_ticket: '工单不存在',
  repository_mismatch: '仓库不匹配',
};

export function prerequisiteLabel(item: Prerequisite) {
  const reason = reasons[item.reason] || '状态未知';
  return item.total_prs ? `${reason} · ${item.merged_prs}/${item.total_prs} PR` : reason;
}

export function progressLabel(progress: DependencyProgress) {
  const state = { waiting: '等待中', satisfied: '已满足', failed: '依赖受阻' }[progress.state];
  return `${state} · ${progress.satisfied}/${progress.total}`;
}

export async function getTicketDependencies(ticketId: string, signal: AbortSignal): Promise<TicketDependencyView> {
  const response = await fetch(`/api/tickets/${encodeURIComponent(ticketId)}/dependencies`, { signal });
  const data = await response.json();
  if (!response.ok || !data.ok || data.ticket_id !== ticketId) {
    throw new Error(data.error || '无法获取此工单的依赖');
  }
  return data;
}

// The overview and the dependency snapshot can refresh at different times.
export function prerequisiteChoices(view: TicketDependencyView, tickets: Record<string, Ticket>) {
  if (!view.repo) return [];
  return view.candidate_ids
    .map(id => tickets[id])
    .filter(t => t && t.id !== view.ticket_id && t.repo === view.repo)
    .sort((a, b) => b.created_at.localeCompare(a.created_at));
}

export async function createChildTicket(
  view: TicketDependencyView,
  tickets: Record<string, Ticket>,
  brief: string,
  selected: string[],
  key: string,
): Promise<string> {
  const choices = new Set(prerequisiteChoices(view, tickets).map(t => t.id));
  if (!view.repo || selected.some(id => !choices.has(id))) {
    throw new Error('只能选择同一仓库中的已有工单，请重新选择');
  }
  if (!brief.trim()) throw new Error('请填写子工单任务');
  const result = await postAction(`/api/tickets/${encodeURIComponent(view.ticket_id)}/children`, {
    brief: brief.trim(),
    prerequisite_ids: [...new Set(selected)],
    idempotency_key: key,
  });
  if (typeof result.child_id !== 'string' || !result.child_id) throw new Error('服务未返回子工单编号');
  return result.child_id;
}
