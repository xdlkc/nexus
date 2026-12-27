import { useState } from 'react';
import { ArrowUpToLine, CalendarDays, Plus, RotateCcw, Trash2 } from 'lucide-react';
import { briefError, editItem, localDay, managePlan, mergePrevious, planId, preparePlan, sameEntry, sampleSource, savePlan, splitItems, type Draft, type Entry, type Plan } from '../api/plans';

export const primary = 'inline-flex min-h-10 items-center justify-center gap-2 rounded-lg bg-indigo-200 px-4 text-sm font-semibold text-slate-950 hover:bg-indigo-100';
export const action = 'inline-flex min-h-10 items-center justify-center gap-1.5 rounded-lg px-2.5 text-[13px] font-medium text-slate-200 hover:bg-slate-800 hover:text-white';
export const input = 'block w-full min-w-0 rounded-lg border border-slate-700 bg-field px-3 py-2 text-sm font-normal leading-6 text-white focus:border-indigo-300 focus:outline-none';
export const panel = 'min-w-0 rounded-xl border border-slate-700/80 bg-hover p-3 sm:p-4';
export const small = 'text-xs leading-5 text-slate-400';

interface FormProps {
  stale?: boolean;
  onDirty: (dirty: boolean) => void;
  onSave: (task: () => Promise<Plan>, message: string) => void;
}

function Calendar({ value, onChange, label }: { value: string | null; onChange: (day: string | null) => void; label: string }) {
  return <div className="flex flex-wrap items-center gap-1">
    <label className="inline-flex min-h-10 max-w-full items-center gap-1.5 rounded-lg border border-slate-700 bg-field px-2 text-xs text-slate-200">
      <CalendarDays className="size-3.5 text-slate-400" />
      <input type="date" aria-label={label + '跟进日'} value={value || ''} min="0001-01-01" max="9999-12-31"
        className="w-[120px] bg-transparent [color-scheme:dark]" onChange={e => onChange(e.target.value || null)} />
    </label>
    <button type="button" className={action + ' px-1.5 text-indigo-200'} onClick={() => onChange(localDay())}>今天</button>
    <button type="button" className={action + ' px-1.5 text-indigo-200'} onClick={() => onChange(localDay(new Date(), true))}>下周一</button>
    {value && <button type="button" className={action + ' px-1.5'} onClick={() => onChange(null)}>清除</button>}
  </div>;
}

export function CreatePlan({ initial, onDirty, onSave }: FormProps & { initial: string }) {
  const [id] = useState(planId);
  const [source, setSource] = useState(initial || sampleSource);
  const [title, setTitle] = useState<string | null>(null);
  const [custom, setCustom] = useState<Draft[] | null>(null);
  const items = custom ?? splitItems(source);
  const name = title ?? (source === sampleSource ? '周五产品演示' : [...(items[0]?.brief || '')].slice(0, 28).join(''));
  function change(next: Draft[]) {
    onDirty(true);
    setCustom(next);
  }
  function update(index: number, patch: Partial<Draft>) {
    change(items.map((item, i) => i === index ? { ...item, ...patch } : item));
  }
  function reset(text: string) {
    if (custom && !window.confirm('重新拆分会清除下面改过的事项和日期，继续吗？')) return;
    if (!custom && (title !== null || (source.trim() && source !== sampleSource))
      && !window.confirm('替换原话并重置名称吗？')) return;
    setCustom(null);
    if (!custom) setTitle(null);
    setSource(text);
    onDirty(!!custom);
  }
  return <form onSubmit={e => {
    e.preventDefault();
    const invalid = e.currentTarget.querySelector<HTMLTextAreaElement>('textarea[aria-invalid="true"]');
    if (invalid) {
      invalid.focus({ preventScroll: true });
      invalid.scrollIntoView({ block: 'center' });
      return;
    }
    onSave(() => savePlan(preparePlan(id, name, source, items)), '已保存 ' + items.length + ' 件托付，没有派发工单。');
  }} className="space-y-4">
    <div className="grid items-start gap-4 md:grid-cols-[0.85fr_1.25fr] md:gap-6">
      <div className="space-y-3 md:sticky md:top-0">
        <div className="flex items-center justify-between">
          <label htmlFor="plan-source" className="text-base font-semibold text-white">把几件事一起说</label>
          {custom ? <button type="button" className={action + ' text-indigo-200'} onClick={() => reset(source)}>重写原话</button>
            : <button type="button" className={action + ' text-indigo-200'} onClick={() => reset(source === sampleSource ? '' : sampleSource)}>
              {source === sampleSource ? '清空示例' : '填入示例'}
            </button>}
        </div>
        <textarea id="plan-source" className={input + ' resize-y'} value={source} rows={3} readOnly={!!custom}
          placeholder="修好导出，写一份讲稿，整理上周反馈" onChange={e => { setSource(e.target.value); onDirty(true); }} />
        <p className={small}>按标点、换行或「顺便」等词试拆。原话会保留，请逐件核对。</p>
        <label className="block text-sm font-medium">托付名称
          <input className={input + ' mt-2'} value={name} placeholder="方便下次找回来" onChange={e => { setTitle(e.target.value); onDirty(true); }} />
        </label>
        <p className={small}>跟进日可选，只在简报提示，不会定时执行。</p>
      </div>
      <div className="min-w-0 space-y-2.5">
        <div className="flex items-center justify-between">
          <h3 className="font-semibold text-indigo-100">分开跟进 · {items.length} 件</h3>
          <button type="button" className={action} disabled={items.length >= 8 || !source.trim()} onClick={() => change([...items, { brief: '', revisit_on: null }])}>
            <Plus className="size-4" />添一件
          </button>
        </div>
        {items.length < 2 && <p className={small}>用标点分开 2 到 8 件事，或点「添一件」手动拆分。</p>}
        {items.length === 8 && <p className={small}>已到 8 件上限，余下原话都留在最后一件，请核对。</p>}
        {items.map((item, i) => {
          const label = '第 ' + (i + 1) + ' 件';
          const error = briefError(item.brief, i);
          return <div key={i} className={panel + ' !py-2'}>
            <div className="flex items-center gap-1">
              <span className="font-mono text-xs font-semibold text-indigo-300">0{i + 1}</span>
              <span className="mr-auto" />
              {i > 0 && <button type="button" className={action + ' text-xs'} title="日期优先保留上一件的设置" aria-label={label + '并入上一件'}
                onClick={() => change(mergePrevious(items, i))}><ArrowUpToLine className="size-3.5" />并入上一件</button>}
              <button type="button" className={action + ' text-slate-400 hover:text-rose-300'} aria-label={'移除' + label}
                disabled={items.length === 1} onClick={() => change(items.filter((_, n) => n !== i))}><Trash2 className="size-4" /></button>
            </div>
            <textarea className={input + ' mb-1.5 resize-y'} rows={item.brief.length > 20 ? 2 : 1} aria-label={label}
              aria-invalid={!!error} aria-describedby={error ? 'brief-error-' + i : undefined}
              value={item.brief} onChange={e => update(i, { brief: e.target.value })} />
            {error && <p id={'brief-error-' + i} className="mb-1 text-sm text-rose-200">{error}</p>}
            <Calendar label={label} value={item.revisit_on} onChange={revisit_on => update(i, { revisit_on })} />
          </div>;
        })}
      </div>
    </div>
    <div className="flex flex-wrap items-center justify-between gap-2 border-t border-slate-800 pt-3">
      <p className={small}>保存到当前 Nexus 实例，所有控制台使用者可见。不会派工。</p>
      <button type="submit" className={primary} disabled={items.length < 2}>保存这 {items.length} 件</button>
    </div>
  </form>;
}

export function RenamePlan({ plan, onDirty, onSave, stale }: FormProps & { plan: Plan }) {
  const [title, setTitle] = useState(plan.title);
  return <form className="space-y-4" onSubmit={e => {
    e.preventDefault();
    onSave(() => managePlan(plan, { action: 'rename', title }), '已更新托付名称。');
  }}>
    <label className="block text-sm font-semibold">托付名称
      <input autoFocus className={input + ' mt-2'} value={title} onChange={e => {
        setTitle(e.target.value);
        onDirty(e.target.value !== plan.title);
      }} />
    </label>
    <button type="submit" className={primary} disabled={stale || title.trim() === plan.title}>保存名称</button>
  </form>;
}

export function EditPlanItem({ plan, index, onDirty, onSave, stale }: FormProps & { plan: Plan; index: number }) {
  const item = plan.items[index];
  const [entry, setEntry] = useState(item.current);
  function update(patch: Partial<Entry>) {
    const next = { ...entry, ...patch };
    setEntry(next);
    onDirty(!sameEntry(item.current, next));
  }
  return <form className="space-y-4" onSubmit={e => {
    e.preventDefault();
    onSave(() => editItem(plan, index, entry), '已更新第 ' + (index + 1) + ' 件，其他事项和工单保持原样。');
  }}>
    <label className="block text-sm font-semibold">第 {index + 1} 件 · {item.ticket_id ? '派发时的要求' : '当前要求'}
      <textarea className={input + ' mt-2'} rows={2} readOnly={!!item.ticket_id} value={entry.brief} onChange={e => update({ brief: e.target.value })} />
    </label>
    {item.ticket_id && <p className={small}>已派给 {item.ticket_id}。要改变执行要求，请返回后在该工单的汇报处答复或续办。</p>}
    <div className="space-y-1.5"><p className="text-sm">下次跟进</p>
      <Calendar label="下次" value={entry.revisit_on} onChange={revisit_on => update({ revisit_on })} />
    </div>
    <label className="block text-sm font-semibold">进展与成果
      <textarea className={input + ' mt-2'} rows={4} value={entry.note} placeholder="定下了什么？把下一步、定稿或链接留在这里。"
        onChange={e => update({ note: e.target.value })} />
    </label>
    <label className="inline-flex min-h-10 items-center gap-2 text-sm">
      <input type="checkbox" checked={entry.done} className="size-4 accent-indigo-200" onChange={e => update({ done: e.target.checked })} />已完成，移出待跟进
    </label>
    {item.history.length > 0 && <details className={panel}>
      <summary className="cursor-pointer text-sm text-indigo-200">之前的记录 · {item.history.length} 版</summary>
      {item.history.map((old, i) => <div key={i} className="mt-3 border-t border-slate-700 pt-3 text-sm">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className={small}>{i === 0 ? '上一版' : '再往前 ' + i + ' 版'} · {old.done ? '已完成' : '跟进中'} · {old.revisit_on || '未定日期'}</span>
          <button type="button" className={action} onClick={() => update({ ...old, brief: item.ticket_id ? entry.brief : old.brief })}>
            <RotateCcw className="size-3.5" />{item.ticket_id ? '取回日期、进展和状态' : '取回这版'}
          </button>
        </div>
        <p className="whitespace-pre-wrap">{old.brief}</p>
        <p className="whitespace-pre-wrap text-slate-300">{old.note}</p>
      </div>)}
    </details>}
    <div className="flex flex-wrap items-center justify-between gap-2 border-t border-slate-800 pt-3">
      <p className={small}>只更新跟进记录，不会唤醒或停止工单。</p>
      <button type="submit" className={primary} disabled={stale || sameEntry(item.current, entry)}>保存这一件</button>
    </div>
  </form>;
}
