import { useState, type FormEvent } from 'react';
import { ArrowUpRight, GitFork, GitMerge, RefreshCw, X } from 'lucide-react';
import {
  canDispatchTeam, getTicketDependencies, prerequisiteLabel, previewTeamDispatch, progressLabel,
  submitTeamDispatch, targetsChanged, teamPresets, teamRoles, teamTicketLinks, type TeamPreview, type TeamTask,
} from '../api/dependencies';
import { usePolling } from '../api/usePolling';
import { Modal } from './WorkspaceShell';
import type { NexusOverview, TeamTickets } from '../types/nexus';

interface Props {
  repo: string;
  initialTasks?: TeamTask[];
  overview: NexusOverview;
  autoRefresh: boolean;
  onRefresh: () => Promise<void>;
  onOpen: (id: string) => void;
}

const hints = ['例如，扩展数据库字段并补充迁移测试', '例如，更新客户端并兼容旧响应', '例如，验证新旧客户端都能读取迁移后的数据'];

export function TeamDispatch({ repo, initialTasks, overview, autoRefresh, onRefresh, onOpen }: Props) {
  const presets = teamPresets(overview.team_dispatch_presets ?? {});
  const available = canDispatchTeam(overview.config, repo) && presets.length > 0;
  const newDraft = () => teamRoles.map(() => ({ brief: '', preset_id: presets[0]?.id ?? '' }));
  const [draft, setDraft] = useState<TeamTask[]>(() => initialTasks ?? newDraft());
  const [expanded, setExpanded] = useState(Boolean(initialTasks));
  const [preview, setPreview] = useState<TeamPreview | null>(null);
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState('');
  const stale = preview && targetsChanged(preview, presets);
  // Restore the last receipt in this channel when returning from another view.
  const [receipt, setReceipt] = useState<TeamTickets | null>(() => {
    const created = (team: TeamTickets) => overview.state.tickets[team.integration_id]?.created_at ?? '';
    return Object.values(overview.state.team_dispatches ?? {})
      .filter(team => team.request.repo === repo)
      .sort((a, b) => created(b).localeCompare(created(a)))[0] ?? null;
  });
  const { data, error, refresh } = usePolling(
    !expanded && receipt ? receipt.integration_id : null, getTicketDependencies, autoRefresh,
  );

  function update(index: number, change: Partial<TeamTask>) {
    setFailure('');
    setDraft(draft.map((task, i) => i === index ? { ...task, ...change } : task));
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (pending) return;
    setFailure('');
    try {
      if (!preview || stale) {
        setPreview(previewTeamDispatch(repo, draft, presets, preview?.request.request_id));
        return;
      }
      setPending(true);
      const result = await submitTeamDispatch(preview);
      setReceipt(result);
      setDraft(newDraft());
      setPreview(null);
      setExpanded(false);
      void onRefresh();
    } catch (err) {
      setFailure(err instanceof Error ? err.message : '团队派发失败，请重试');
    } finally {
      setPending(false);
    }
  }

  return (
    <section aria-label="团队派发" className="max-h-[28dvh] shrink-0 overflow-y-auto border-b border-slate-800 bg-rail px-4 py-2 text-xs sm:px-6">
      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button" aria-haspopup="dialog" disabled={pending || !available}
          onClick={() => setExpanded(true)}
          className="inline-flex items-center gap-1.5 rounded-lg border border-indigo-500/30 bg-indigo-500/15 px-2.5 py-1.5 font-medium text-indigo-200 hover:bg-indigo-500/25 disabled:opacity-50"
        >
          <GitFork className="size-3.5" />团队派发
        </button>
        {expanded || !receipt ? (
          <span className="text-slate-400">
            {available ? '两项开发任务独立执行，双方 PR 均合并后启动集成验收' : '需监听此仓库并配置本地路径'}
          </span>
        ) : (
          <>
            {teamTicketLinks(receipt, onOpen).map(link => {
              const parent = data?.prerequisites.find(p => p.ticket_id === link.id);
              return (
                <button
                  type="button" key={link.id} onClick={link.open}
                  className="inline-flex items-center gap-1 rounded-md bg-slate-800/80 px-2 py-1.5 text-slate-200 hover:bg-slate-700"
                >
                  {link.role} <span className="font-mono text-indigo-300">{link.id}</span>
                  {parent && <span className="text-xs text-slate-400">{prerequisiteLabel(parent)}</span>}
                  <ArrowUpRight className="size-3 text-slate-400" />
                </button>
              );
            })}
            {data && <span className={data.progress.state === 'failed' ? 'text-rose-300' : 'text-slate-300'}>{progressLabel(data.progress)}</span>}
            {error && <span role="alert" className="text-rose-300">{error}</span>}
            {(error || !autoRefresh) && <button type="button" aria-label="刷新派发进度" onClick={() => void refresh()}><RefreshCw className="size-3.5" /></button>}
          </>
        )}
      </div>

      {expanded && (
        <Modal label="团队派发" className="@container team-sheet" onClose={() => { if (!pending) setExpanded(false); }}>
          <div className="modal-head">
            <h2>{preview ? '确认派发计划' : '新建团队任务'} · {repo}</h2>
            <button type="button" className="icon-btn" aria-label="收起派发" disabled={pending} onClick={() => setExpanded(false)}><X /></button>
          </div>
          <form onSubmit={submit} className="space-y-4 p-3 text-sm sm:p-5">
            <div className="grid gap-2 @2xl:grid-cols-3">
              {teamRoles.map((role, i) => {
                const item = preview?.tasks[i];
                return (
                  <div key={role} className="min-w-0 space-y-2 rounded-lg border border-slate-700 bg-slate-900/60 p-2.5">
                    <div className="flex items-center gap-1.5 font-medium text-indigo-200">
                      {i === 2 ? <GitMerge className="size-3.5" /> : <GitFork className="size-3.5" />}
                      {role}
                      <span className="ml-auto text-xs text-slate-400">{i === 2 ? '等待 A + B 合并' : '确认后入队'}</span>
                    </div>
                    {item ? (
                      <>
                        <p className="whitespace-pre-wrap break-words text-slate-100">{item.task.brief}</p>
                        <p className="font-mono text-xs text-indigo-300">
                          {item.target.harness} · {item.target.provider}/{item.target.model} · {item.target.think_effort}
                        </p>
                      </>
                    ) : (
                      <>
                        <textarea
                          required autoFocus={i === 0 && matchMedia('(pointer: fine)').matches} rows={2} aria-label={role + '任务'}
                          placeholder={hints[i]} value={draft[i].brief} onChange={e => update(i, { brief: e.target.value })}
                          className="block w-full resize-y rounded-md border border-slate-700 bg-field p-2 text-slate-100 focus:border-indigo-500 focus:outline-none"
                        />
                        <select
                          aria-label={role + '执行预设'} value={draft[i].preset_id}
                          onChange={e => update(i, { preset_id: e.target.value })}
                          className="w-full rounded-md border border-slate-700 bg-field p-1.5 text-slate-200"
                        >
                          {!presets.some(p => p.id === draft[i].preset_id) && (
                            <option disabled value={draft[i].preset_id}>预设不可用，请重新选择</option>
                          )}
                          {presets.map(({ id, label, target }) => <option key={id} value={id}>{label} · {target.model}</option>)}
                        </select>
                      </>
                    )}
                  </div>
                );
              })}
            </div>
            {failure && <p role="alert" className="text-rose-300">{failure}</p>}
            {stale && !failure && !pending && <p role="alert" className="text-amber-300">执行预设已更新，请重新预览后确认。</p>}
            <div className="flex items-center justify-end gap-3">
              {preview && (
                <button type="button" disabled={pending} className="text-slate-300 hover:text-white"
                  onClick={() => { setPreview(null); setFailure(''); }}>返回编辑</button>
              )}
              <button type="submit" disabled={pending || !available || draft.some(task => !task.brief.trim())}
                className="primary">
                {pending ? '派发中…' : !preview ? '预览派发计划' : stale ? '重新预览' : failure ? '重试派发' : '确认派发三张工单'}
              </button>
            </div>
          </form>
        </Modal>
      )}
    </section>
  );
}
