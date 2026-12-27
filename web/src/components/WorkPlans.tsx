import { useEffect, useRef, useState } from 'react';
import { ArrowLeft, ArrowRight, Check, ChevronRight, Copy, ListChecks, PencilLine, Plus, Send, Undo2, X } from 'lucide-react';
import type { BriefRow } from '../api/briefing';
import { canDispatchTeam, teamPresets } from '../api/dependencies';
import { dispatchItems, editItem, lastDecision, listPlans, localDay, managePlan, previewDispatch, progressText, readPlan,
  ticketStatus, when, type Dispatch, type Plan, type PlanSummary } from '../api/plans';
import { usePolling } from '../api/usePolling';
import type { NexusOverview } from '../types/nexus';
import { action, CreatePlan, EditPlanItem, input, panel, primary, RenamePlan, small } from './PlanEditor';
import type { PlanRequest } from './WorkspaceTools';
import { useDialog } from './useDialog';
import { useDialogGuard } from './useDialogGuard';

interface Props {
  initial: PlanRequest;
  overview: NexusOverview;
  rows: Map<string, BriefRow>;
  onClose: () => void;
  onOpen: (id: string) => void;
  onConverted: () => void;
  onRefresh: () => Promise<void>;
  onAnswer: (row: BriefRow, opener: HTMLElement) => void;
}

type Page = 'new' | 'list' | 'view' | 'dispatch' | 'summary' | 'rename' | number;

export default function WorkPlans({ initial, overview, rows, onClose, onConverted, onOpen, onAnswer, onRefresh }: Props) {
  const dialog = useDialog(initial.opener);
  const body = useRef<HTMLDivElement>(null);
  const [page, setPage] = useState<Page>(initial.source !== undefined ? 'new' : 'list');
  const [source, setSource] = useState(initial.source ?? '');
  const [query, setQuery] = useState('');
  const [archived, setArchived] = useState(false);
  const [plan, setPlan] = useState<Plan>();
  const [busy, setBusy] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const digest = overview.plans;
  const { data, error: listError, refresh } = usePolling(page === 'new' ? null : String(digest?.revision), loadList, false);
  const stale = plan && page !== 'list' && page !== 'new' && data?.some(p => p.id === plan.id && p.revision > plan.revision);
  const canLeave = useDialogGuard(busy, dirty, '还有未保存的修改，确定放弃吗？', onClose);
  const close = () => { if (canLeave()) onClose(); };
  const go = (next: Page) => {
    if (!canLeave()) return;
    setPage(next);
    setDirty(false);
    setNotice('');
    setError('');
    if (next === 'new') setSource('');
  };

  async function load(id: string) {
    if (!canLeave()) return;
    setBusy(true);
    setError('');
    try {
      setPlan(await readPlan(id));
      setDirty(false);
      setNotice('');
      setPage('view');
    } catch (e) {
      setError(e instanceof Error ? e.message : '无法读取托付');
    } finally {
      setBusy(false);
    }
  }

  const opened = useRef(false);
  useEffect(() => {
    if (!opened.current && initial.id) void load(initial.id);
    opened.current = true;
  }, []);
  const complete = plan?.items.every(item => item.current.done);
  useEffect(() => { body.current?.scrollTo({ top: 0 }); }, [page, error, plan?.id, complete, plan?.archived]);
  useEffect(() => {
    if (stale) body.current?.scrollTo({ top: 0 });
  }, [stale]);

  async function save(task: () => Promise<Plan>, message: string) {
    if (busy || stale) return;
    setBusy(true);
    setError('');
    try {
      const saved = await task();
      // Only the initial split belongs to the composer. A fresh plan started
      // from the list is independent, even when it has the same text.
      if (page === 'new' && source) onConverted();
      setPlan(saved);
      setNotice(message);
      setDirty(false);
      setPage('view');
      void onRefresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : '保存失败，请重试');
      void refresh();
      void onRefresh();
    } finally {
      setBusy(false);
    }
  }

  const title = typeof page === 'number' ? '改期与进展' :
    { list: '多件托付', new: '一句话托付多件事', view: '多件托付', dispatch: '选择派发', summary: '进展清单', rename: '修改托付名称' }[page];
  const back = page === 'view' || page === 'new' ? 'list' : 'view';
  const hasBack = page !== 'list' && (page !== 'new' || !!digest?.revision);

  return <dialog ref={dialog} aria-labelledby="plans-title" onCancel={e => { e.preventDefault(); close(); }}
    className="fixed inset-0 m-auto max-h-[94dvh] w-[min(96vw,860px)] max-w-[96vw] overflow-hidden rounded-2xl border border-slate-700 bg-overlay text-slate-100 backdrop:bg-black/65">
    <div className="flex max-h-[93dvh] flex-col [overflow-wrap:anywhere]">
      <header className="flex shrink-0 items-center gap-2 border-b border-slate-800 px-2 py-2 sm:px-4">
        {hasBack ? <button type="button" className={action} disabled={busy} onClick={() => go(back)}>
          <ArrowLeft className="size-4" />{back === 'list' ? '全部托付' : '返回'}
        </button> : <ListChecks className="ml-2 size-5 text-indigo-200" />}
        <h2 id="plans-title" className="text-sm font-semibold text-white sm:text-base">{title}</h2>
        {busy && <span role="status" className={small}>同步中…</span>}
        <button type="button" aria-label="关闭多件托付" disabled={busy} className={action + ' ml-auto'} onClick={close}><X className="size-5" /></button>
      </header>
      <div className="min-h-0 overflow-y-auto p-3 sm:p-5" ref={body}>
        {error && <p role="alert" className="mb-3 text-sm text-rose-200">{error}</p>}
        {listError && page !== 'new' && <p role="alert" className="mb-3 text-sm text-amber-200">{listError} <button type="button" className={action} onClick={() => void refresh()}>重试</button></p>}
        {stale && plan && <div role="alert" className="mb-3 flex flex-wrap items-center justify-between gap-2 rounded-lg bg-amber-300/10 px-3 py-2 text-sm text-amber-100">
          托付已在别处更新。{dirty && '请先复制修改，再读取最新记录。'}
          <button type="button" className={action} disabled={busy} onClick={() => void load(plan.id)}>重新读取</button>
        </div>}
        <fieldset className="min-w-0" disabled={busy}>
          {page === 'list' && <PlanList plans={data} query={query} onQuery={setQuery} archived={archived} onArchived={setArchived}
            onNew={() => go('new')} onRead={id => void load(id)} />}
          {page === 'new' && <CreatePlan initial={source} onDirty={setDirty} onSave={save} />}
          {plan && page === 'view' && <PlanView plan={plan} rows={rows} overview={overview} notice={notice}
            onOpen={onOpen} onAnswer={onAnswer} go={go} save={save} stale={!!stale} />}
          {plan && page === 'rename' && <RenamePlan plan={plan} onDirty={setDirty} onSave={save} stale={!!stale} />}
          {plan && typeof page === 'number' && <EditPlanItem plan={plan} index={page} onDirty={setDirty} onSave={save} stale={!!stale} />}
          {plan && page === 'dispatch' && <DispatchPlan plan={plan} overview={overview} stale={!!stale}
            onSend={request => void save(() => dispatchItems(plan, request), '已为选中的 ' + request.items.length + ' 件事分别建单，执行进度见下方工单。')} />}
          {plan && page === 'summary' && <Progress plan={plan} overview={overview} rows={rows} stale={!!stale} />}
        </fieldset>
      </div>
    </div>
  </dialog>;
}

const loadList = (_: string, signal: AbortSignal) => listPlans(signal);

function PlanList({ plans, query, onQuery, archived, onArchived, onRead, onNew }: {
  plans: PlanSummary[] | null; query: string; onQuery: (query: string) => void;
  archived: boolean; onArchived: (archived: boolean) => void; onRead: (id: string) => void; onNew: () => void;
}) {
  const filtered = plans?.filter(p => !!p.archived === archived && p.title.toLowerCase().includes(query.trim().toLowerCase()));
  return <div className="space-y-4">
    <div className="flex items-center gap-2">
      <input className={input + ' flex-1'} aria-label="查找托付" placeholder="按名称查找托付" value={query} onChange={e => onQuery(e.target.value)} />
      <button type="button" className={primary} onClick={onNew}><Plus className="size-4" />新建托付</button>
    </div>
    <div role="group" aria-label="归档筛选" className="flex gap-1">
      {[false, true].map(value => <button key={String(value)} type="button" aria-pressed={value === archived}
        className={action + ' aria-pressed:bg-selected aria-pressed:text-accent'} onClick={() => onArchived(value)}>
        {value ? '已归档' : '未归档'}
      </button>)}
    </div>
    {filtered?.length === 0 && <p className={small}>{query ? '没找到这份托付' : archived ? '暂无已归档托付' : '暂无未归档托付'}</p>}
    {[false, true].map(finished => {
      const group = filtered?.filter(p => (p.remaining === 0) === finished);
      return group?.length ? <section key={String(finished)} className="space-y-2">
        <h3 className={small}>{finished ? '已完成' : archived ? '未完成' : '跟进中 · 按最近跟进日排序'}</h3>
        {group.map(p => <button key={p.id} type="button" className={panel + ' flex w-full items-center gap-3 text-left hover:border-indigo-400/70'}
          onClick={() => onRead(p.id)}>
          <span className="min-w-0 flex-1">
            <span className="block text-sm font-semibold text-white">{p.title}</span>
            <span className={'block ' + small}>
              {p.sample && '示例原话 · '}{p.same_source && '有相同原话 · '}
              更新于 {new Date(p.updated_at).toLocaleString('zh-CN')} · {p.id.slice(-8)}
            </span>
            {!archived && !finished && <span className={p.next_on && p.next_on <= localDay() ? 'text-xs text-amber-200' : small}>
              {when(p.next_on)}
            </span>}
          </span>
          <span className="text-xs text-indigo-200">{p.total - p.remaining}/{p.total} 完成</span>
          <ChevronRight className="size-4 text-slate-400" />
        </button>)}
      </section> : null;
    })}
  </div>;
}

function Progress({ plan, overview, rows, stale }: Pick<Props, 'overview' | 'rows'> & { plan: Plan; stale: boolean }) {
  const [status, setStatus] = useState('');
  // Freeze the preview so a polling update cannot change the text during copy.
  const [withReports, setWithReports] = useState<string | null>(null);
  const text = withReports ?? progressText(plan);
  return <div className="space-y-3">
    <p className={small}>默认汇总当前事项、日期、进展和工单号。分享前请检查内容。</p>
    {plan.items.some(item => item.ticket_id) && <label className="flex min-h-10 items-center gap-2 text-sm">
      <input type="checkbox" className="size-4 accent-indigo-200" checked={withReports !== null} onChange={e => {
        setStatus('');
        setWithReports(e.target.checked ? progressText(plan, { tickets: overview.state.tickets, rows }) : null);
      }} />附上勾选时的工单简报和上次答复
    </label>}
    <textarea aria-label="进展清单正文" readOnly className={input} rows={10} value={text} />
    <div className="flex flex-wrap items-center gap-3">
      <button className={primary} type="button" disabled={stale} onClick={async () => {
        try { await navigator.clipboard.writeText(text); setStatus('已复制进展清单'); }
        catch { setStatus('无法读写剪贴板，请在上方手动复制。'); }
      }}><Copy className="size-4" />复制清单</button>
      <span role="status" className="text-sm text-indigo-200">{status}</span>
    </div>
  </div>;
}

function availableRepos(overview: NexusOverview) {
  return overview.config.github.repos.filter(repo => canDispatchTeam(overview.config, repo));
}

function PlanView({ plan, rows, overview, onOpen, onAnswer, go, save, notice, stale }:
  Pick<Props, 'overview' | 'rows' | 'onOpen' | 'onAnswer'> & {
    plan: Plan; go: (next: Page) => void; notice: string; stale: boolean;
    save: (task: () => Promise<Plan>, message: string) => void;
  }) {
  const done = plan.items.filter(item => item.current.done).length;
  const available = plan.items.some(item => !item.current.done && !item.ticket_id);
  const canSend = availableRepos(overview).length > 0 && teamPresets(overview.team_dispatch_presets ?? {}).length > 0;
  const today = localDay();
  return <div className="space-y-3">
    <div className="flex flex-wrap items-center gap-2">
      <h3 className="mr-auto text-lg font-semibold text-white">{plan.title}</h3>
      {plan.archived && <span className={small}>已归档</span>}
      <span className="text-sm font-medium text-indigo-200">{done === plan.items.length ? '全部完成' : '已完成'} {done}/{plan.items.length}</span>
    </div>
    <div className="flex gap-1.5" aria-hidden>{plan.items.map((item, i) => <span key={i}
      className={'h-1 flex-1 rounded-full ' + (item.current.done ? 'bg-indigo-300' : 'bg-slate-700')} />)}</div>
    <div className="flex flex-wrap items-center gap-1">
      <details className="mr-auto text-sm text-slate-300 open:w-full">
        <summary className="cursor-pointer py-2 text-indigo-200">查看原话</summary>
        <p className="whitespace-pre-wrap border-l-2 border-indigo-600 pl-3 leading-6">{plan.source}</p>
      </details>
      <button type="button" className={action} disabled={stale} onClick={() => go('rename')}>改名</button>
      <button type="button" className={action} disabled={stale}
        onClick={() => save(() => managePlan(plan, { action: 'archive', archived: !plan.archived }),
          plan.archived ? '已恢复托付。' : '已归档，不再提醒跟进。关联工单及历史保持原样。')}>
        {plan.archived ? '恢复托付' : '归档'}
      </button>
      <button type="button" className={action} disabled={stale} onClick={() => go('summary')}><Copy className="size-4" />汇总进展</button>
      {!plan.archived && available && canSend && <button type="button" className={primary} disabled={stale} onClick={() => go('dispatch')}>
        <Send className="size-4" />选择派发
      </button>}
    </div>
    {notice && <p role="status" className="text-[13px] text-indigo-200">{notice}</p>}
    {plan.items.map(({ current: entry, ticket_id: id }, i) => {
      const ticket = id ? overview.state.tickets[id] : undefined;
      const row = id ? rows.get(id) : undefined;
      const instruction = lastDecision(ticket);
      const label = '第 ' + (i + 1) + ' 件';
      const status = ticketStatus(ticket, row);
      return <article key={i} aria-label={label} className={panel + (entry.done ? ' !border-emerald-400/30' : '')} data-dialog-focus-scope>
        <div className="flex items-start gap-2.5">
          <span className={'mt-0.5 inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-lg font-mono text-xs ' +
            (entry.done ? 'bg-emerald-300/10 text-emerald-300' : 'bg-indigo-300/10 text-indigo-200')}>
            {entry.done ? <Check className="size-4" /> : '0' + (i + 1)}
          </span>
          <div className="min-w-0 flex-1">
            <h4 className="whitespace-pre-wrap text-[15px] font-medium leading-6 text-slate-50">{entry.brief}</h4>
            {entry.note && <p className="mt-1.5 whitespace-pre-wrap text-sm leading-6 text-slate-300">{entry.note}</p>}
          </div>
        </div>
        {id && <div className="mt-2 space-y-2 rounded-lg border border-slate-700/70 bg-panel p-2.5">
          <div className="flex flex-wrap items-center gap-2 text-xs">
            <span className="font-mono text-indigo-200">{ticket?.repo} · {id}</span>
            <span className={'mr-auto ' + (row?.kind === 'completed' || row?.kind === 'merged' ? 'text-emerald-200' : 'text-amber-200')}>{status}</span>
            <button type="button" className={action} disabled={!ticket} data-dialog-fallback
              onClick={() => onOpen(id)}>工单话题 <ArrowRight className="size-3.5" /></button>
          </div>
          {instruction && <p className="line-clamp-3 whitespace-pre-wrap text-xs leading-5 text-indigo-100">上次确认 · {instruction}</p>}
          {row?.summary && <p className="line-clamp-4 whitespace-pre-wrap text-sm leading-6 text-slate-200">{row.summary}</p>}
          {row?.question && <p className="whitespace-pre-wrap text-sm text-amber-100">{row.question}</p>}
          {row && (row.can_answer || row.can_follow_up) && <button type="button" className={action + ' bg-indigo-500/20 text-indigo-100'}
            disabled={stale} onClick={event => onAnswer(row, event.currentTarget)}>{row.can_answer ? '只回答这一件' : '只续办这一件'}</button>}
        </div>}
        {!plan.archived && <div className="mt-2 flex flex-wrap items-center gap-1">
          <span className={'mr-auto text-xs ' + (entry.done ? 'text-emerald-300' : entry.revisit_on && entry.revisit_on <= today ? 'text-amber-200' : 'text-slate-400')}>
            {entry.done ? '已完成' : entry.revisit_on ? when(entry.revisit_on, today) : '待跟进'}
          </span>
          <button type="button" className={action} disabled={stale} onClick={() => go(i)}>
            <PencilLine className="size-3.5" />改期与进展
          </button>
          <button type="button" className={action + ' bg-slate-800/80 text-indigo-100'} disabled={stale}
            onClick={() => save(() => editItem(plan, i, { ...entry, done: !entry.done }),
              label + (entry.done ? '已重新跟进。' : '已标完成。') + (id ? '工单状态保持不变。' : ''))}>
            {entry.done ? <Undo2 className="size-4" /> : <Check className="size-4" />}{entry.done ? '重新跟进' : '标完成'}
          </button>
        </div>}
      </article>;
    })}
    {plan.archived ? <p className={small}>恢复托付后可继续编辑和派发事项。归档不影响已有工单。</p> :
      <p className={small}>{available && !canSend ? '监听仓库并设置本地路径后，可将选中的事项派给执行者。' : ''}
        标完成只更新跟进记录，不会停止工单或确认验收。</p>}
  </div>;
}

function DispatchPlan({ plan, overview, stale, onSend }: {
  plan: Plan; overview: NexusOverview; stale: boolean; onSend: (request: Dispatch) => void;
}) {
  const repos = availableRepos(overview);
  const presets = teamPresets(overview.team_dispatch_presets ?? {});
  const [repo, setRepo] = useState(repos[0]);
  const [presetId, setPresetId] = useState(presets[0]?.id);
  const [selection, setSelection] = useState<number[]>([]);
  const [preview, setPreview] = useState<Dispatch>();
  const preset = presets.find(p => p.id === presetId);
  const changed = !repos.includes(repo) || !preset || (preview && (Object.keys(preview.target) as (keyof Dispatch['target'])[])
    .some(key => preview.target[key] !== preset.target[key]));
  return <div className="space-y-4">
    <h3 className="font-semibold">{plan.title} · {preview ? '确认这次派发' : '勾选要交给执行者的事项'}</h3>
    {preview ? <>
      <p className="text-sm text-indigo-100">{preview.repo} · {preview.target.harness} · {preview.target.provider}/{preview.target.model} · {preview.target.think_effort}</p>
      {preview.items.map(item => <div className={panel} key={item.index}>
        <p className={small}>第 {item.index + 1} 件 · 独立工单</p>
        <p className="mt-1 whitespace-pre-wrap text-sm">{item.brief}</p>
      </div>)}
    </> : <>
      <div className="grid gap-3 sm:grid-cols-2">
        <label className="min-w-0 text-sm">目标仓库
          <select className={input + ' mt-2'} value={repo} onChange={e => setRepo(e.target.value)}>
            {!repos.includes(repo) && <option value={repo} disabled>请重选仓库</option>}
            {repos.map(name => <option key={name}>{name}</option>)}
          </select>
        </label>
        <label className="min-w-0 text-sm">执行预设
          <select className={input + ' mt-2'} value={presetId} onChange={e => setPresetId(e.target.value)}>
            {!preset && <option value={presetId} disabled>请重选执行预设</option>}
            {presets.map(p => <option key={p.id} value={p.id}>{p.label}</option>)}
          </select>
        </label>
      </div>
      {plan.items.map((item, index) => item.ticket_id || item.current.done ? null : (
        <label key={index} className={panel + ' flex cursor-pointer items-start gap-3 has-checked:border-indigo-300/60'}>
          <input type="checkbox" checked={selection.includes(index)} className="mt-0.5 size-4 shrink-0 accent-indigo-200"
            onChange={e => setSelection(e.target.checked ? [...selection, index].sort() : selection.filter(i => i !== index))} />
          <span className="whitespace-pre-wrap text-sm">{item.current.brief}</span>
        </label>
      ))}
    </>}
    <p className="text-sm leading-6 text-amber-100">每张工单只收到对应要求。原话、日期和进展不随单发送。确认后执行者可能消耗额度、改文件、提交代码或创建 PR。</p>
    {changed && <p role="alert" className="text-sm text-rose-200">仓库或执行预设已变化，请重新选择。</p>}
    <div className="flex flex-wrap justify-end gap-2">
      {preview ? <>
        <button type="button" className={action} onClick={() => setPreview(undefined)}>返回选择</button>
        <button type="button" className={primary} disabled={changed || stale} onClick={() => onSend(preview)}>确认派发 {preview.items.length} 张工单</button>
      </> : <button type="button" className={primary} disabled={!selection.length || changed || stale}
        onClick={() => preset && setPreview(previewDispatch(plan, selection, repo, preset))}>预览派发</button>}
    </div>
  </div>;
}
