import { useRef, useState, type FormEvent } from 'react';
import { ArrowUpRight, GitFork, Plus, RefreshCw, X } from 'lucide-react';
import {
  createChildTicket,
  getTicketDependencies,
  prerequisiteChoices,
  prerequisiteLabel,
  progressLabel,
} from '../api/dependencies';
import { usePolling } from '../api/usePolling';
import type { Ticket } from '../types/nexus';

interface Props {
  ticketId: string;
  tickets: Record<string, Ticket>;
  active: boolean;
  autoRefresh: boolean;
  onRefresh: () => Promise<void>;
  onOpen: (id: string) => void;
  onNotify: (message: string) => void;
}

const statusColor = {
  waiting: 'text-amber-300',
  satisfied: 'text-emerald-300',
  failed: 'text-rose-300',
};

export function TicketDependencies({ ticketId, tickets, active, autoRefresh, onRefresh, onOpen, onNotify }: Props) {
  const { data, error, refresh } = usePolling(ticketId, getTicketDependencies, autoRefresh, active);
  const [editing, setEditing] = useState(false);
  const [brief, setBrief] = useState('');
  const [selected, setSelected] = useState<string[]>([]);
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState('');
  const requestKey = useRef<string | null>(null);
  const choices = editing && data ? prerequisiteChoices(data, tickets) : [];

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!data || pending) return;
    setPending(true);
    setFailure('');
    try {
      // A lost response must be safe to retry with the same draft.
      requestKey.current ??= crypto.randomUUID();
      const id = await createChildTicket(data, tickets, brief, selected, requestKey.current);
      requestKey.current = null;
      setEditing(false);
      setBrief('');
      setSelected([]);
      onNotify(`已创建子工单 ${id}`);
      void refresh();
      void onRefresh();
    } catch (err) {
      setFailure(err instanceof Error ? err.message : '创建子工单失败');
    } finally {
      setPending(false);
    }
  }

  function link(id: string, title: string, state: keyof typeof statusColor, label: string) {
    return (
      <button
        key={id}
        type="button"
        onClick={() => onOpen(id)}
        disabled={!Object.hasOwn(tickets, id)}
        title={title}
        className="flex w-full items-center gap-1.5 rounded-md px-1.5 py-1 text-left hover:bg-slate-800 disabled:opacity-60"
      >
        <span className="shrink-0 font-mono text-indigo-300">{id}</span>
        <span className="min-w-0 flex-1 truncate text-slate-200">{title}</span>
        <span className={statusColor[state]}>{label}</span>
        <ArrowUpRight className="size-3 shrink-0 text-slate-500" />
      </button>
    );
  }

  if (!active) return null;

  return (
    <section aria-label="工单依赖" className="max-h-[40dvh] shrink-0 overflow-y-auto border-b border-slate-800 bg-rail px-4 py-2 text-[11px]">
      <div className="flex items-center gap-2">
        <GitFork className="size-3.5 text-indigo-300" />
        <h3 className="font-semibold text-slate-200">工单依赖</h3>
        {data && data.progress.total > 0 && (
          <span className={statusColor[data.progress.state]}>{progressLabel(data.progress)}</span>
        )}
        <div className="ml-auto flex items-center gap-2">
          {(error || !autoRefresh) && (
            <button type="button" aria-label="刷新依赖" className="text-slate-400 hover:text-white" onClick={() => void refresh()}>
              <RefreshCw className="size-3" />
            </button>
          )}
          {data?.repo && (
            <button
              type="button"
              aria-expanded={editing}
              disabled={pending}
              onClick={() => setEditing(!editing)}
              className="inline-flex items-center gap-1 rounded-md bg-indigo-500/15 px-2 py-1 text-indigo-300 hover:bg-indigo-500/25"
            >
              {editing ? <X className="size-3" /> : <Plus className="size-3" />}
              {editing ? '收起' : '新建子工单'}
            </button>
          )}
        </div>
      </div>
      {error && <p role="alert" className="mt-1 text-rose-300">{error}</p>}
      {data && !data.repo && <p className="mt-1 text-slate-400">确定工单仓库后可创建子工单</p>}
      {editing && data?.repo && (
        <form onSubmit={submit} onChange={() => { requestKey.current = null; setFailure(''); }}>
          <fieldset disabled={pending} className="mt-2 min-w-0 space-y-2 rounded-lg border border-slate-700 p-2">
            <p className="break-words text-slate-400">
              默认依赖 {ticketId}，沿用其执行模型。全部前置工单完成且 PR 合并后自动启动。
            </p>
            <textarea
              aria-label="子工单任务"
              required
              autoFocus
              rows={2}
              value={brief}
              onChange={event => setBrief(event.target.value)}
              placeholder="描述子工单的目标和验收条件"
              className="block w-full resize-y rounded-md border border-slate-700 bg-field p-2 text-xs text-slate-100 focus:border-indigo-500 focus:outline-none"
            />
            {choices.length > 0 && (
              <div>
                <p className="mb-1 truncate text-slate-400">其他前置工单（可选） · {data.repo}</p>
                <div className="max-h-24 overflow-y-auto">
                  {choices.map(ticket => (
                    <label key={ticket.id} className="flex items-center gap-2 py-1 text-slate-300" title={ticket.title}>
                      <input
                        type="checkbox"
                        checked={selected.includes(ticket.id)}
                        onChange={event => setSelected(event.target.checked
                          ? [...selected, ticket.id]
                          : selected.filter(id => id !== ticket.id))}
                      />
                      <span className="truncate">{ticket.id} · {ticket.title}</span>
                    </label>
                  ))}
                </div>
              </div>
            )}
            {failure && <p role="alert" className="text-rose-300">{failure}</p>}
            <button type="submit" disabled={!brief.trim() || pending} className="rounded-md bg-indigo-600 px-3 py-1.5 text-white hover:bg-indigo-500 disabled:opacity-50">
              {pending ? '创建中…' : '创建子工单'}
            </button>
          </fieldset>
        </form>
      )}
      {data && data.prerequisites.length > 0 && (
        <div className="mt-2">
          <p className="mb-0.5 text-slate-400">前置工单</p>
          {data.prerequisites.map(p => link(p.ticket_id, p.title, p.state, prerequisiteLabel(p)))}
        </div>
      )}
      {data && data.children.length > 0 && (
        <div className="mt-2">
          <p className="mb-0.5 text-slate-400">子工单 · {data.children.length}</p>
          {data.children.map(c => link(c.ticket_id, c.title, c.progress.state, progressLabel(c.progress)))}
        </div>
      )}
    </section>
  );
}
