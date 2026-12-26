import { postAction } from './client.ts';

export interface BudgetPolicy {
  ticket_credit_cap: number | null;
  repo_daily_cap: number | null;
  global_daily_cap: number | null;
  max_attempts: number | null;
  max_ticket_age_seconds: number | null;
  native_max_turns: number;
  target_weights: Record<string, number>;
}

export interface Allocation {
  used: number;
  cap: number | null;
  remaining: number | null;
}

export interface BudgetSnapshot {
  usage: {
    policy: BudgetPolicy | null;
    day_start_ms: number;
    global: Allocation;
    repositories: { repo: string; credits: Allocation }[];
    top_tickets: { ticket_id: string; attempts: number; credits: Allocation }[];
  };
  breakers: { ticket_id: string; reason: string; at: string }[];
}

export function utilization({ used, cap }: Allocation) {
  if (cap === null) return { percent: null, level: 'unlimited' };
  if (used >= cap) return { percent: 100, level: 'exhausted' };
  const percent = Math.floor(100 * used / cap);
  return { percent, level: percent >= 80 ? 'warning' : 'normal' };
}

export async function getBudgetUsage(_key: string, signal: AbortSignal): Promise<BudgetSnapshot> {
  const response = await fetch('/api/budgets/usage', { signal, cache: 'no-store' });
  const data = await response.json();
  const usage = data?.usage;
  if (!response.ok || data?.ok !== true) throw new Error(data?.error || `HTTP ${response.status}`);
  if (data.unit !== 'estimated_credits' || !usage?.global || usage.policy === undefined ||
      !Array.isArray(usage.repositories) || !Array.isArray(usage.top_tickets) || !Array.isArray(data.breakers)) {
    throw new Error('预算用量数据不完整');
  }
  return data;
}

export const budgetFields = [
  ['global_daily_cap', '全局每日积分', 0],
  ['repo_daily_cap', '每个仓库每日积分', 0],
  ['ticket_credit_cap', '每个工单总积分', 0],
  ['max_attempts', '每个工单最多尝试次数', 1],
  ['max_ticket_age_seconds', '工单最长存续时间（秒）', 1],
  ['native_max_turns', 'Pi Native 最大轮次', 1],
] as const;

function integer(value: FormDataEntryValue | null, min: number) {
  const text = String(value ?? '').trim();
  const number = Number(text);
  if (!/^\d+$/.test(text) || number < min || number > 0xffffffff) {
    throw new Error(`请输入 ${min} 至 4294967295 之间的整数`);
  }
  return number;
}

export function readBudgetPolicy(form: FormData): BudgetPolicy | null {
  if (!form.has('enabled')) return null;
  const limits = Object.fromEntries(budgetFields.map(([key, , min]) => {
    const value = form.get(key);
    return [key, value === '' && key !== 'native_max_turns' ? null : integer(value, min)];
  })) as Omit<BudgetPolicy, 'target_weights'>;
  const weights = form.getAll('weight');
  const targets = new Map<string, number>();
  form.getAll('target').forEach((value, index) => {
    const key = String(value).trim();
    if (!key || targets.has(key)) throw new Error('请填写执行目标并删除重复项');
    targets.set(key, integer(weights[index], 1));
  });
  return { ...limits, target_weights: Object.fromEntries(targets) };
}

export async function saveBudgetPolicy(policy: BudgetPolicy | null) {
  const result = await postAction('/api/settings/budgets', { policy });
  const saved = result.policy as BudgetPolicy | null | undefined;
  const confirmed = policy === null ? saved === null :
    saved?.target_weights && budgetFields.every(([key]) => saved[key] === policy[key]) &&
    Object.keys(saved.target_weights).length === Object.keys(policy.target_weights).length &&
    Object.entries(policy.target_weights).every(([key, value]) => saved.target_weights[key] === value);
  if (!confirmed) throw new Error('服务未确认所提交的执行预算');
}
