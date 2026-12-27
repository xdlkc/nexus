import { useState } from 'react';
import { ArrowRight, Check, GitBranch, GitMerge, GitPullRequestClosed, RotateCcw } from 'lucide-react';
import { canDispatchTeam, rehearseTeam, rehearsalDraft, teamPresets, teamRoles, type SamplePr, type TeamTask } from '../api/dependencies';
import { usePolling } from '../api/usePolling';
import type { NexusOverview } from '../types/nexus';

const sample = [
  '给导出接口加进度查询，返回已完成的行数和总行数。',
  '在下载按钮旁显示导出进度，完成后提供下载链接。',
  '用一万行数据试一次，核对进度从 0 到 100%，文件行数正确。',
];

interface Props {
  overview: NexusOverview;
  onUse: (repo: string, tasks: TeamTask[]) => void;
}

export function TeamRehearsal({ overview, onUse }: Props) {
  const [briefs, setBriefs] = useState(sample);
  const [prs, setPrs] = useState<SamplePr[]>(['open', 'open']);
  const [selected, setSelected] = useState('');
  const { data, error, refresh } = usePolling(`first=${prs[0]}&second=${prs[1]}`, rehearseTeam, false);
  const repos = overview.config.github.repos.filter(repo => canDispatchTeam(overview.config, repo));
  const repo = selected || repos[0];
  const preset = teamPresets(overview.team_dispatch_presets ?? {})[0];
  const ready = data?.state === 'satisfied';
  const failed = data?.state === 'failed';

  return (
    <section aria-label="团队派发演练" className="@container rounded-2xl border border-indigo-400/25 bg-[#101526] p-4 sm:p-5">
      <div className="flex flex-wrap items-center justify-between gap-1">
        <div className="flex items-center gap-2 text-xs text-indigo-200">
          <GitBranch className="size-4" /> 团队派发演练
          <span className="border-l border-slate-700 pl-2 text-slate-400">不建单，不改仓库</span>
        </div>
        <button type="button" aria-label="重置合并状态" onClick={() => setPrs(['open', 'open'])}
          className="inline-flex items-center gap-1.5 rounded-md px-1 py-1.5 text-xs text-slate-300 hover:bg-slate-800">
          <RotateCcw className="size-3.5" /> 重置
        </button>
      </div>
      <h2 className="mt-3 text-lg font-semibold tracking-tight text-white">给导出加进度，怎么分给两位开发？</h2>
      <p className="mt-1 text-sm leading-relaxed text-slate-300">试着合并一份 PR，再合并另一份，看看集成验收何时可以开始。三项任务都可以改写。</p>
      <div className="mt-4 grid gap-3 @2xl:grid-cols-3">
        {teamRoles.map((role, i) => {
          const merged = prs[i] === 'merged';
          const closed = prs[i] === 'closed';
          const changePr = (status: SamplePr) => setPrs(prev => prev.map((value, j) => i === j ? status : value));
          const letter = i === 0 ? 'A' : 'B';
          return (
            <div key={role} className={`min-w-0 rounded-xl border bg-[#0b101e] p-3.5 ${i === 2 ? '@max-2xl:contents' : ''} ${
              (i === 2 ? ready : merged) ? 'border-emerald-400/40' : (i === 2 ? failed : closed) ? 'border-rose-400/40' : 'border-slate-700/80'
            }`}>
              <div className={i === 2 ? '@max-2xl:rounded-xl @max-2xl:border @max-2xl:border-slate-700 @max-2xl:bg-[#0b101e] @max-2xl:p-3.5' : ''}>
                <div className="flex items-center justify-between gap-1 text-sm font-semibold text-slate-100">
                  <span className="inline-flex items-center gap-2">
                    {i === 2 ? <GitMerge className="size-4 text-indigo-300" /> : <GitBranch className="size-4 text-sky-300" />}
                    {role}
                  </span>
                  {i === 2 ? <span className="font-mono text-xs text-indigo-200">{data ? `${data.satisfied} / 2` : '…'}</span> : (
                    <span className={`text-xs font-medium ${merged ? 'text-emerald-300' : closed ? 'text-rose-300' : 'text-slate-400'}`}>
                      {merged ? 'PR 已合并' : closed ? '关闭未合并' : 'PR 待合并'}
                    </span>
                  )}
                </div>
                <textarea aria-label={`演练 · ${role}任务`} rows={3} value={briefs[i]}
                  onChange={e => setBriefs(briefs.map((s, j) => i === j ? e.target.value : s))}
                  className="my-3 block w-full resize-y rounded-lg border border-slate-800 bg-slate-900/80 p-2 text-[13px] leading-5 text-slate-200 focus:border-indigo-400 focus:outline-none" />
              </div>
              {i < 2 ? (
                <div className="flex flex-wrap items-center gap-1 text-xs">
                  {prs[i] === 'open' ? <>
                    <button type="button" className="inline-flex min-h-9 items-center gap-1.5 rounded-lg bg-indigo-600 px-3 font-medium text-white hover:bg-indigo-500"
                      onClick={() => changePr('merged')}><GitMerge className="size-3.5" /> 模拟合并 {letter}</button>
                    <button type="button" aria-label={`仅关闭 ${letter} 的 PR`} onClick={() => changePr('closed')}
                      className="inline-flex min-h-9 items-center gap-1.5 rounded-lg px-2 text-slate-300 hover:bg-slate-800">
                      <GitPullRequestClosed className="size-3.5" /> 仅关闭
                    </button>
                  </> : (
                    <button type="button" onClick={() => changePr('open')} className="inline-flex min-h-9 items-center gap-1.5 rounded-lg bg-slate-800 px-3 text-slate-200 hover:bg-slate-700">
                      <RotateCcw className="size-3.5" /> 撤销 {letter} 的模拟操作
                    </button>
                  )}
                </div>
              ) : (
                <div role="status" className={`flex min-h-9 items-center gap-1.5 text-[13px] @max-2xl:sticky @max-2xl:top-0 @max-2xl:z-10 @max-2xl:order-first @max-2xl:rounded-lg @max-2xl:border @max-2xl:border-indigo-400/40 @max-2xl:bg-[#171e35] @max-2xl:p-2 ${ready ? 'text-emerald-300' : failed ? 'text-rose-300' : 'text-indigo-200'}`}>
                  <span className="shrink-0 font-mono @2xl:hidden">{data ? `${data.satisfied}/2` : '…'}</span>
                  {ready && <Check className="size-4 shrink-0" />}
                  {error ? <button type="button" className="underline" onClick={() => void refresh()}>演练加载失败，重试</button>
                    : !data ? '正在检查合并条件…' : ready ? '两份都已合并，可以开始验收'
                    : failed ? '有 PR 关闭未合并，验收受阻'
                    : data.satisfied ? `等待开发 ${prs[0] === 'open' ? 'A' : 'B'} 合并 PR` : '等待 A 和 B 合并各自的 PR'}
                </div>
              )}
            </div>
          );
        })}
      </div>
      {repos.length && preset ? (
        <div className="mt-4 flex flex-wrap items-center gap-2 text-xs">
          <span className="mr-auto text-slate-400">只带入任务文字，预览并确认后才会派发。</span>
          <select aria-label="带入的仓库" value={repo} onChange={e => setSelected(e.target.value)}
            className="min-h-9 max-w-full rounded-lg border border-slate-700 bg-slate-950 px-2 text-slate-200">
            {!repos.includes(repo) && <option value={repo} disabled>请重选仓库</option>}
            {repos.map(r => <option key={r} value={r}>{r}</option>)}
          </select>
          <button type="button" disabled={!repos.includes(repo) || briefs.some(b => !b.trim())}
            onClick={() => onUse(repo, rehearsalDraft(briefs, preset.id))}
            className="inline-flex min-h-9 items-center gap-1.5 rounded-lg bg-indigo-500/20 px-3 font-medium text-indigo-100 hover:bg-indigo-500/30">
            带到仓库编辑 <ArrowRight className="size-3.5" />
          </button>
        </div>
      ) : (
        <details className="mt-4 text-xs leading-relaxed text-slate-300">
          <summary className="w-fit cursor-pointer text-indigo-200 hover:text-white">如何在自己的仓库派发？</summary>
          <p className="mt-2">在 config.json 的 github.repos 添加 owner/repo，并在 repositories 填写对应的本地路径。重启服务后，选中仓库就能带入草稿，预览并确认后才会创建工单。</p>
        </details>
      )}
    </section>
  );
}
