import { useState, type FormEvent } from 'react';
import { Gauge, Plus, RefreshCw, Trash2 } from 'lucide-react';
import {
  budgetFields, getBudgetUsage, readBudgetPolicy, saveBudgetPolicy, utilization,
  type Allocation, type BudgetPolicy, type BudgetSnapshot,
} from '../api/budgets';
import { usePolling } from '../api/usePolling';
import { TICKET_HARNESSES } from '../ticketViews';
import type { Ticket } from '../types/nexus';

const input = 'min-w-0 rounded-lg border border-slate-700 bg-[#070a10] px-3 py-2 text-slate-100 focus:outline-indigo-400';
const button = 'rounded-lg border border-slate-700 px-3 py-2 hover:bg-slate-800';

export function BudgetGovernor({ autoRefresh, tickets }: {
  autoRefresh: boolean;
  tickets?: Record<string, Ticket>;
}) {
  const { data, loading, error, refresh } = usePolling('budgets', getBudgetUsage, autoRefresh);
  // Freeze the edited policy across polls. Only the confirmed snapshot drives the meters.
  const [editing, setEditing] = useState<BudgetPolicy | null | undefined>();
  const [saved, setSaved] = useState(false);
  const policy = data?.usage.policy;
  return (
    <section aria-label="执行预算" className="space-y-4 rounded-2xl border border-slate-800/90 bg-[#0b0f17] p-5 text-xs text-slate-300">
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="flex items-center gap-2 text-base font-semibold text-white">
          <Gauge className="h-4 w-4 text-indigo-300" /> 执行预算
        </h2>
        {data && <span className={policy ? 'text-emerald-300' : 'text-slate-400'}>{policy ? '已启用' : '未启用'}</span>}
        <div className="ml-auto flex items-center gap-2">
          {saved && !error && <span role="status" className="text-emerald-300">预算已保存</span>}
          <button type="button" className={button} aria-label="刷新预算用量" onClick={refresh}>
            <RefreshCw className="h-3.5 w-3.5" />
          </button>
          {data && editing === undefined && (
            <button type="button" className={button} onClick={() => { setEditing(policy); setSaved(false); }}>
              {policy ? '编辑预算' : '设置预算'}
            </button>
          )}
        </div>
      </div>
      <p className="leading-relaxed text-slate-400">
        预估执行积分用于分配资源，实际费用以服务商账单为准。每次启动、自动续跑和 CLI 回退分别计入。每日额度在 00:00 UTC 重置。
      </p>
      {loading && <p role="status">正在读取执行预算…</p>}
      {error && <p role="alert" className="text-amber-300">预算同步失败。{error}{data && ' 当前显示上次同步结果。'}</p>}
      {editing !== undefined && (
        <PolicyEditor initial={editing} onCancel={() => setEditing(undefined)}
          onSaved={async () => { await refresh(); setEditing(undefined); setSaved(true); }} />
      )}
      {data && <Usage snapshot={data} tickets={tickets} />}
    </section>
  );
}

function Meter({ name, credits, detail }: { name: string; credits: Allocation; detail?: string }) {
  const { percent, level } = utilization(credits);
  const warning = level === 'warning';
  const exhausted = level === 'exhausted';
  const color = exhausted ? 'text-rose-300' : warning ? 'text-amber-300' : 'text-slate-300';
  return (
    <div className="space-y-1.5 tabular-nums">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
        <span className="min-w-0 truncate font-medium text-slate-100" title={name}>{name}</span>
        <span className={color}>
          {credits.used}{credits.cap === null ? ' · 无上限' : ` / ${credits.cap} · 剩余 ${credits.remaining} · ${percent}%`}
          {warning && ' · 接近上限'}{exhausted && ' · 已耗尽'}
        </span>
      </div>
      {percent !== null && (
        <div className="h-1.5 overflow-hidden rounded-full bg-slate-800" role="meter"
          aria-label={name} aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent}>
          <div className={`h-full rounded-full ${exhausted ? 'bg-rose-400' : warning ? 'bg-amber-400' : 'bg-indigo-400'}`}
            style={{ width: `${percent}%` }} />
        </div>
      )}
      {detail && <div className="text-slate-400">{detail}</div>}
    </div>
  );
}

function Usage({ snapshot: { usage, breakers }, tickets }: {
  snapshot: BudgetSnapshot;
  tickets?: Record<string, Ticket>;
}) {
  const { policy, global, repositories, top_tickets } = usage;
  const ticketName = (id: string) => tickets?.[id]?.title ? `${id} · ${tickets[id].title}` : id;
  const attempts = policy?.max_attempts;
  return (
    <>
      {!policy && <p className="text-slate-400">新执行不计入用量，历史积分保留。Pi Native 默认最多执行 28 轮。</p>}
      {breakers.length > 0 && (
        <div className="space-y-2 rounded-xl border border-amber-500/30 bg-amber-500/5 p-3 text-amber-200">
          <h3 className="font-semibold">预算熔断 · {breakers.length} 个工单等待回复</h3>
          {breakers.map(b => (
            <p key={b.ticket_id} className="break-words leading-relaxed">
              <strong>{ticketName(b.ticket_id)}</strong> · {b.reason}
            </p>
          ))}
          <p>请在额度恢复或调整限制后回复对应工单，继续执行。</p>
        </div>
      )}
      {(policy || top_tickets.length > 0) && (
        <div className="space-y-4 rounded-xl border border-slate-800 bg-[#080b12] p-4">
          <Meter name={`全局 · ${new Date(usage.day_start_ms).toISOString().slice(0, 10)} UTC`} credits={global} />
          <div className="grid gap-5 border-t border-slate-800 pt-4 lg:grid-cols-2">
            <div className="min-w-0">
              <h3 className="mb-3 font-semibold text-slate-400">仓库 · 今日用量</h3>
              <div className="max-h-56 space-y-4 overflow-y-auto pr-1">
                {repositories.map(row => <Meter key={row.repo} name={row.repo || '未绑定仓库'} credits={row.credits} />)}
                {!repositories.length && <p className="text-slate-500">今日暂无执行记录</p>}
              </div>
            </div>
            <div className="min-w-0">
              <h3 className="mb-3 font-semibold text-slate-400">工单 · 累计用量前 10 名</h3>
              <div className="max-h-56 space-y-4 overflow-y-auto pr-1">
                {top_tickets.map(row => (
                  <Meter key={row.ticket_id} name={ticketName(row.ticket_id)} credits={row.credits}
                    detail={`已尝试 ${row.attempts}${attempts ? ' / ' + attempts : ''} 次${attempts && row.attempts >= attempts ? ' · 已达次数上限' : ''}`} />
                ))}
                {!top_tickets.length && <p className="text-slate-500">暂无工单用量</p>}
              </div>
            </div>
          </div>
        </div>
      )}
    </>
  );
}

function PolicyEditor({ initial, onCancel, onSaved }: {
  initial: BudgetPolicy | null; onCancel: () => void; onSaved: () => Promise<void>;
}) {
  const [enabled, setEnabled] = useState(true);
  const [rows, setRows] = useState(() => Object.entries(initial?.target_weights ?? {})
    .map(([target, weight]) => ({ target, weight: String(weight) })));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (saving) return;
    setError('');
    try {
      const policy = readBudgetPolicy(new FormData(event.currentTarget));
      setSaving(true);
      await saveBudgetPolicy(policy);
      await onSaved();
    } catch (err) {
      setError(err instanceof Error ? err.message : '请检查服务状态');
    } finally {
      setSaving(false);
    }
  }

  return (
    <form onSubmit={submit} className="border-t border-slate-800 pt-4">
      <fieldset disabled={saving} className="min-w-0 space-y-4">
        <label className="flex items-center gap-2 font-medium text-slate-100">
          <input type="checkbox" name="enabled" checked={enabled} onChange={event => setEnabled(event.target.checked)} />
          启用执行预算
        </label>
        {!enabled && <p className="text-amber-300">停用后将停止计入积分并清除限制，历史用量保留。</p>}
        <fieldset disabled={!enabled} hidden={!enabled} className="min-w-0 space-y-3">
          <p className="leading-relaxed text-slate-400">留空表示无限制。积分上限设为 0 可暂停启动。保存后从下一次启动开始生效。</p>
          <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
            {budgetFields.map(([key, label, min]) => (
              <label key={key} className="flex flex-col gap-1.5">
                {label}
                <input name={key} type="number" min={min} max={4294967295} step={1}
                  defaultValue={initial?.[key] ?? (key === 'native_max_turns' ? 28 : '')}
                  required={key === 'native_max_turns'} placeholder="无限制" className={input} />
              </label>
            ))}
          </div>
          <div className="flex items-center justify-between gap-3 pt-1">
            <h3 className="font-medium text-slate-100">每次启动的预估积分</h3>
            <button type="button" className={`flex items-center gap-1 ${button}`}
              onClick={() => setRows([...rows, { target: '', weight: '1' }])}>
              <Plus className="h-3.5 w-3.5" /> 添加目标
            </button>
          </div>
          <p className="leading-relaxed text-slate-400">
            可填写引擎名或 <code>harness:provider/model:effort</code>，可省略思考等级。优先匹配更具体的目标，默认每次 1 积分。
          </p>
          <datalist id="budget-harnesses">{TICKET_HARNESSES.map(h => <option key={h} value={h} />)}</datalist>
          {rows.map((row, i) => (
            <div key={i} className="flex gap-2">
              <input name="target" aria-label={`执行目标 ${i + 1}`} required list="budget-harnesses"
                placeholder="pi-native" className={`flex-1 font-mono ${input}`} value={row.target}
                onChange={e => setRows(rows.map((r, j) => j === i ? { ...row, target: e.target.value } : r))} />
              <input name="weight" aria-label={`目标积分 ${i + 1}`} required type="number" min={1} max={4294967295}
                value={row.weight} className={`w-24 ${input}`}
                onChange={e => setRows(rows.map((r, j) => j === i ? { ...row, weight: e.target.value } : r))} />
              <button type="button" aria-label={`移除目标 ${i + 1}`} className={button}
                onClick={() => setRows(rows.filter((_, index) => index !== i))}>
                <Trash2 className="h-3.5 w-3.5" />
              </button>
            </div>
          ))}
        </fieldset>
        {error && <p role="alert" className="text-rose-300">保存失败。{error}</p>}
        <div className="flex justify-end gap-2">
          <button type="button" className={button} onClick={onCancel}>取消</button>
          <button type="submit" className="rounded-lg bg-indigo-600 px-4 py-2 font-medium text-white hover:bg-indigo-500">
            {saving ? '保存中…' : '保存预算'}
          </button>
        </div>
      </fieldset>
    </form>
  );
}
