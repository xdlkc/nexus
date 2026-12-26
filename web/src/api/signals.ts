import type { ExecutionTarget, Trigger } from '../types/nexus';

interface SpecBrief {
  goal: string;
  assumptions: string[];
  acceptance_criteria: string[];
  non_goals: string[];
}

export interface Signal {
  decision_id: string;
  source_id: string;
  source_kind: string;
  source_repo: string | null;
  thread_key: string;
  trigger_ids: string[];
  conversation: Pick<Trigger, 'id' | 'actor_id' | 'text' | 'at'>[];
  suggested_target: ExecutionTarget;
  matched_rule_ids: string[];
  created_at: string;
  status: 'pending' | 'approved' | 'dismissed';
  blocked_reason?: string | null;
  ticket_id?: string;
  repo?: string;
  spec?: SpecBrief;
}

export interface SignalList {
  signals: Signal[];
  repositories: string[];
  default_repo: string | null;
}

export interface SignalDraft {
  repo: string;
  goal: string;
  assumptions: string;
  acceptance_criteria: string;
  non_goals: string;
  assumptions_confirmed: boolean;
}

export function newDraft(repo: string): SignalDraft {
  return { repo, goal: '', assumptions: '', acceptance_criteria: '', non_goals: '', assumptions_confirmed: false };
}

export function editDraft(draft: SignalDraft, changes: Partial<SignalDraft>): SignalDraft {
  const next = { ...draft, ...changes };
  if (next.assumptions !== draft.assumptions) next.assumptions_confirmed = false;
  return next;
}

const lines = (value: string) => value.split('\n').map(line => line.trim()).filter(Boolean);
const missing = (value: string) => !/[\p{L}\p{N}]/u.test(value) || /^(todo|tbd|n\/a|待定|待补充)$/i.test(value);

export function approvalError(draft: SignalDraft): string | null {
  if (!draft.repo.trim()) return '请选择已配置的仓库';
  if (missing(draft.goal.trim())) return '请填写明确的目标';
  const criteria = lines(draft.acceptance_criteria);
  if (!criteria.length || criteria.some(missing)) return '请至少填写一条可验证的验收标准';
  if (draft.assumptions.trim() && !draft.assumptions_confirmed) return '请先确认所有假设';
  return null;
}

export async function getSignals(_key: string, signal: AbortSignal): Promise<SignalList> {
  const response = await fetch('/api/signals', { signal });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const data = await response.json();
  if (!Array.isArray(data?.signals) || !Array.isArray(data.repositories)) {
    throw new Error('信号列表格式无效');
  }
  return data;
}

type Action = 'approve' | 'dismiss';
type Resolution = { decision_id: string; ticket_id: string | null };

async function submit(id: string, action: Action, draft: SignalDraft): Promise<Resolution> {
  if (action === 'approve') {
    const error = approvalError(draft);
    if (error) throw new Error(error);
  }
  const payload = action === 'dismiss' ? { action } : {
    action,
    repo: draft.repo.trim(),
    assumptions_confirmed: draft.assumptions_confirmed,
    spec: {
      goal: draft.goal.trim(),
      assumptions: lines(draft.assumptions),
      acceptance_criteria: lines(draft.acceptance_criteria),
      non_goals: lines(draft.non_goals),
    },
  };
  const response = await fetch(`/api/signals/${encodeURIComponent(id)}/resolve`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
  const result = await response.json().catch(() => null);
  const confirmed = action === 'approve'
    ? typeof result?.ticket_id === 'string' && result.ticket_id.trim()
    : result?.ticket_id === null;
  if (!response.ok || result?.ok !== true || result.decision_id !== id || !confirmed) {
    throw new Error(result?.error || (response.ok ? '服务未确认处理结果' : `HTTP ${response.status}`));
  }
  return result;
}

// A second click can arrive before React commits the disabled button.
const pending = new Map<string, Promise<Resolution>>();

export function resolveSignal(id: string, action: Action, draft: SignalDraft): Promise<Resolution> {
  const existing = pending.get(id);
  if (existing) return existing;
  const request = submit(id, action, draft).finally(() => pending.delete(id));
  pending.set(id, request);
  return request;
}
