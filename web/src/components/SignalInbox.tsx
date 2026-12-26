import { useState } from 'react';
import { Check, ChevronDown, Cpu, Inbox, RefreshCw } from 'lucide-react';
import {
  approvalError, editDraft, getSignals, newDraft, resolveSignal,
  type Signal, type SignalDraft, type SignalList,
} from '../api/signals';
import { usePolling } from '../api/usePolling';

const sources: Record<string, string> = { feishu: '飞书', dingtalk: '钉钉', github: 'GitHub' };
const field = 'mt-1 w-full rounded-lg border border-slate-700/80 bg-[#070a10] px-3 py-2 text-slate-100 focus:outline-indigo-400';
const time = (at: string) => new Date(at).toLocaleString('zh-CN', { dateStyle: 'short', timeStyle: 'short' });

export function SignalInbox({ autoRefresh, onResolved }: {
  autoRefresh: boolean;
  onResolved: (ticketId: string | null) => void;
}) {
  const { data, loading, error, refresh } = usePolling('signals', getSignals, autoRefresh);
  const pending = data?.signals.filter(signal => signal.status === 'pending') ?? [];
  const resolved = data?.signals.filter(signal => signal.status !== 'pending') ?? [];

  return (
    <section aria-label="信号收件箱" className="rounded-2xl border border-slate-800/90 bg-[#0b0f17] text-xs text-slate-300">
      <div className="flex items-start justify-between gap-3 p-4 sm:p-5">
        <div>
          <h2 className="flex flex-wrap items-center gap-2 text-base font-semibold text-white">
            <Inbox className="h-4 w-4 text-indigo-300" /> 信号收件箱
            {data && <span className="rounded-full bg-indigo-500/15 px-2 py-0.5 text-xs text-indigo-300">{pending.length} 待决策</span>}
          </h2>
          <p className="mt-1 text-slate-400">观察模式下命中主动规则的对话。确认规格并批准后才会创建工单。</p>
        </div>
        <button type="button" onClick={refresh} aria-label="刷新信号" className="rounded-lg border border-slate-700 p-2 hover:bg-slate-800">
          <RefreshCw className="h-3.5 w-3.5" />
        </button>
      </div>
      {loading && <p role="status" className="px-5 pb-4">正在加载信号…</p>}
      {error && <p role="alert" className="px-5 pb-4 text-amber-300">同步信号失败。{error}</p>}
      {data && !pending.length && <p className="px-5 pb-4 text-slate-400">暂无待决策的信号</p>}
      {data && pending.map((signal, index) => (
        <SignalReview key={signal.decision_id} signal={signal} list={data} startOpen={index === 0}
          onResolved={ticketId => { onResolved(ticketId); void refresh(); }} />
      ))}
      {resolved.length > 0 && (
        <details className="border-t border-slate-800 px-5 py-3 text-slate-400">
          <summary className="cursor-pointer">已处理 · {resolved.length}</summary>
          {resolved.map(signal => (
            <div key={signal.decision_id} className="mt-3 flex flex-wrap items-center gap-x-3 gap-y-1">
              <span className="font-mono">{signal.decision_id}</span>
              {signal.status === 'approved'
                ? <span className="text-emerald-300">已批准 · {signal.ticket_id} · {signal.repo}</span>
                : <span>已忽略</span>}
              <span className="break-all text-slate-300">{signal.spec?.goal || signal.conversation[0]?.text.slice(0, 80)}</span>
            </div>
          ))}
        </details>
      )}
    </section>
  );
}

function SignalReview({ signal, list, startOpen, onResolved }: {
  signal: Signal;
  list: SignalList;
  startOpen: boolean;
  onResolved: (ticketId: string | null) => void;
}) {
  const { decision_id: id, suggested_target: target, source_repo: sourceRepo } = signal;
  const [expanded, setExpanded] = useState(startOpen);
  // A stable decision key keeps drafts isolated across polls and list reordering.
  const [draft, setDraft] = useState(() => newDraft(sourceRepo ?? list.default_repo ?? ''));
  const [busy, setBusy] = useState<'approve' | 'dismiss' | null>(null);
  const [error, setError] = useState('');
  const [saved, setSaved] = useState('');
  const repositories = list.repositories.filter(repo => !sourceRepo || repo === sourceRepo);
  const repo = repositories.includes(draft.repo) ? draft.repo : '';
  const issue = signal.blocked_reason || (!repositories.length
    ? `请先配置${sourceRepo ? ` ${sourceRepo} ` : ''}本地仓库`
    : approvalError({ ...draft, repo }));

  function change(changes: Partial<SignalDraft>) {
    setDraft(current => editDraft(current, changes));
    setError('');
  }

  async function resolve(action: 'approve' | 'dismiss') {
    if (busy || saved || (action === 'approve' && issue)) return;
    if (action === 'dismiss' && !window.confirm('忽略该信号后将无法再批准。确定忽略吗？')) return;
    setBusy(action);
    setError('');
    try {
      const result = await resolveSignal(id, action, draft);
      setSaved(result.ticket_id ? `已批准 · ${result.ticket_id}` : '已忽略');
      onResolved(result.ticket_id);
    } catch (err) {
      setError(err instanceof Error ? err.message : '请检查服务状态');
    } finally {
      setBusy(null);
    }
  }

  return (
    <article className="border-t border-slate-800">
      <button type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}
        className="flex w-full items-center gap-3 px-4 py-3 text-left hover:bg-slate-800/40 sm:px-5">
        <span className="shrink-0 rounded-md bg-slate-800 px-2 py-1 text-slate-200">{sources[signal.source_kind] || signal.source_kind}</span>
        <span className="min-w-0 flex-1 truncate font-medium text-slate-100">{signal.conversation[0]?.text || signal.thread_key}</span>
        {signal.blocked_reason && <span className="shrink-0 text-amber-300">不可批准</span>}
        <span className="hidden font-mono text-slate-400 sm:block">{time(signal.created_at)} · {id}</span>
        <ChevronDown className={`h-4 w-4 shrink-0 ${expanded ? 'rotate-180' : ''}`} />
      </button>
      {expanded && (
        <div className="grid min-w-0 gap-5 px-4 pb-5 sm:px-5 xl:grid-cols-2">
          <div className="min-w-0 space-y-3">
            <div className="break-all font-mono text-[11px] text-slate-400">{signal.source_id} · {signal.thread_key}</div>
            <ol aria-label="来源会话" className="max-h-64 space-y-3 overflow-y-auto rounded-xl border border-slate-800 bg-[#080b12] p-3.5">
              {signal.conversation.map(message => (
                <li key={message.id}>
                  <div className="mb-1 flex flex-wrap justify-between gap-1 text-[11px]">
                    <span className="break-all font-semibold text-indigo-300">{message.actor_id}</span>
                    <time dateTime={message.at} className="text-slate-400">{time(message.at)}</time>
                  </div>
                  <p className="whitespace-pre-wrap break-words leading-relaxed text-slate-200">{message.text}</p>
                </li>
              ))}
            </ol>
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-slate-400">命中规则</span>
              {signal.matched_rule_ids.map(rule => <code key={rule} className="break-all text-cyan-300">{rule}</code>)}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <span className="inline-flex items-center gap-1 text-slate-400"><Cpu className="h-3.5 w-3.5" /> 建议执行目标</span>
              <code className="break-all">{target.harness} · {target.provider}/{target.model} · {target.think_effort}</code>
            </div>
          </div>

          {saved ? <p role="status" className="text-emerald-300">{saved}</p> : (
            <form onSubmit={event => { event.preventDefault(); void resolve('approve'); }}>
              <fieldset disabled={!!busy} className="grid min-w-0 gap-3">
                <div className="grid gap-3 sm:grid-cols-[2fr_3fr]">
                  <label className="min-w-0">执行仓库
                    <select className={field} value={repo} onChange={e => change({ repo: e.target.value })} required>
                      <option value="">选择仓库</option>
                      {repositories.map(name => <option key={name} value={name}>{name}</option>)}
                    </select>
                  </label>
                  <label>目标
                    <input className={field} required placeholder="要解决的具体问题" value={draft.goal}
                      onChange={e => change({ goal: e.target.value })} />
                  </label>
                </div>
                <label>验收标准
                  <textarea className={field} rows={2} required placeholder="每行一个可观察的结果，如重试后只生成一个文件"
                    value={draft.acceptance_criteria} onChange={e => change({ acceptance_criteria: e.target.value })} />
                </label>
                <div className="grid gap-3 sm:grid-cols-2">
                  <label>假设（可选）
                    <textarea className={field} rows={2} placeholder="每行一条待确认的前提" value={draft.assumptions}
                      onChange={e => change({ assumptions: e.target.value })} />
                  </label>
                  <label>非目标（可选）
                    <textarea className={field} rows={2} placeholder="每行一项不做的工作" value={draft.non_goals}
                      onChange={e => change({ non_goals: e.target.value })} />
                  </label>
                </div>
                {draft.assumptions.trim() && (
                  <label className="flex items-center gap-2">
                    <input type="checkbox" className="accent-indigo-500" checked={draft.assumptions_confirmed}
                      onChange={e => change({ assumptions_confirmed: e.target.checked })} />
                    我已确认上述所有假设
                  </label>
                )}
                {error && <p role="alert" className="break-words text-rose-300">处理失败。{error}</p>}
                <div className="flex flex-wrap items-center justify-end gap-2">
                  <span aria-live="polite" className={`mr-auto ${signal.blocked_reason ? 'text-amber-300' : 'text-slate-400'}`}>{issue}</span>
                  <button type="button" onClick={() => void resolve('dismiss')} className="rounded-lg border border-slate-700 px-3 py-2 hover:bg-slate-800">
                    {busy === 'dismiss' ? '正在忽略…' : '忽略'}
                  </button>
                  <button type="submit" disabled={!!issue || !!busy}
                    className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-600 px-3 py-2 font-semibold text-white enabled:hover:bg-indigo-500">
                    <Check className="h-3.5 w-3.5" /> {busy === 'approve' ? '正在批准…' : '批准并创建工单'}
                  </button>
                </div>
              </fieldset>
            </form>
          )}
        </div>
      )}
    </article>
  );
}
