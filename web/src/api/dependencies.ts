import { postAction } from './client.ts';
import { fullName } from './preflight.ts';
import type { ExecutionTarget, NexusConfig, TeamTickets, Ticket } from '../types/nexus';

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
  invalid_pr: 'PR 编号无效',
  duplicate_pr: '两项开发任务关联了同一 PR',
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

export const teamRoles = ['开发 A', '开发 B', '集成验收'] as const;
const presetLabels = {
  issue_worker: '已配置的 Issue Worker',
  quick_code: '快速开发',
  deep_refactor: '深度重构',
  hard_debug: '疑难调试',
};

export function canDispatchTeam(config: NexusConfig, repo: string) {
  return fullName(repo) && config.github.repos.includes(repo) && Boolean(config.repositories[repo]?.trim());
}

export function teamPresets(targets: Record<string, ExecutionTarget>) {
  return Object.entries(presetLabels)
    .filter(([id]) => targets[id])
    .map(([id, label]) => ({ id, label, target: targets[id] }));
}

export interface TeamTask {
  brief: string;
  preset_id: string;
}

// Create the ID once, when entering preview. A retry submits this same snapshot.
export function previewTeamDispatch(
  repo: string, draft: TeamTask[], presets: ReturnType<typeof teamPresets>, requestId?: string,
) {
  if (!fullName(repo) || draft.length !== 3 || draft.some(task => !task.brief.trim())) {
    throw new Error('请填写两项开发任务和一项集成验收任务');
  }
  const tasks = draft.map(({ brief, preset_id }, index) => {
    const preset = presets.find(item => item.id === preset_id);
    if (!preset) throw new Error('执行预设不可用，请重新选择');
    return { role: teamRoles[index], task: { brief: brief.trim(), preset_id }, target: preset.target };
  });
  return {
    tasks,
    request: {
      request_id: requestId ?? crypto.randomUUID(),
      repo,
      specialists: [tasks[0].task, tasks[1].task],
      integration: tasks[2].task,
    },
  };
}

export type TeamPreview = ReturnType<typeof previewTeamDispatch>;

export function targetsChanged(plan: TeamPreview, presets: ReturnType<typeof teamPresets>) {
  return plan.tasks.some(({ task, target }) => {
    const current = presets.find(preset => preset.id === task.preset_id)?.target;
    return !current || current.harness !== target.harness || current.provider !== target.provider ||
      current.model !== target.model || current.think_effort !== target.think_effort;
  });
}

export async function submitTeamDispatch(plan: TeamPreview): Promise<TeamTickets> {
  const result = await postAction('/api/team-dispatches', plan.request);
  const { specialist_ids: roots, integration_id: join } = result;
  if (result.request_id !== plan.request.request_id || !Array.isArray(roots) || roots.length !== 2 ||
      typeof join !== 'string' || !join.trim() || roots.some(id => typeof id !== 'string' || !id.trim()) ||
      new Set([...roots, join]).size !== 3) {
    throw new Error('服务未确认全部三张工单，请重试');
  }
  return { specialist_ids: [roots[0], roots[1]], integration_id: join };
}

export function teamTicketLinks(receipt: TeamTickets, onOpen: (id: string) => void) {
  return [...receipt.specialist_ids, receipt.integration_id].map((id, i) => ({
    id, role: teamRoles[i], open: () => onOpen(id),
  }));
}

export type SamplePr = 'open' | 'merged' | 'closed';

export async function rehearseTeam(query: string, signal: AbortSignal): Promise<DependencyProgress> {
  const res = await fetch(`/api/team-dispatches/rehearsal?${query}`, { signal });
  const { progress } = await res.json();
  if (!res.ok || progress?.total !== 2 || ![0, 1, 2].includes(progress.satisfied) ||
      !['waiting', 'satisfied', 'failed'].includes(progress.state)) {
    throw new Error('演练暂时不可用，请重试');
  }
  return progress;
}

export function rehearsalDraft(briefs: string[], preset: string): TeamTask[] {
  if (briefs.length !== 3 || briefs.some(text => !text.trim()) || !preset) {
    throw new Error('请补全三项任务并选择可用的仓库');
  }
  return briefs.map(brief => ({ brief: brief.trim(), preset_id: preset }));
}
