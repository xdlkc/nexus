import { useState } from 'react';
import { ArrowRight, Check, ChevronUp, FlaskConical, GitBranch, GitMerge, GitPullRequestClosed, RotateCcw, X } from 'lucide-react';
import { canDispatchTeam, rehearseTeam, rehearsalDraft, teamPresets, teamRoles, type SamplePr, type TeamTask } from '../api/dependencies';
import { usePolling } from '../api/usePolling';
import type { NexusOverview } from '../types/nexus';

const sample = [
  '给导出接口加进度查询，返回已完成的行数和总行数。',
  '在下载按钮旁显示导出进度，完成后提供下载链接。',
  '用一万行数据试一次，核对进度从 0 到 100%，文件行数正确。',
];

interface Props {
  inline?: boolean;
  onClose: () => void;
  overview: NexusOverview;
  onUse: (repo: string, tasks: TeamTask[]) => void;
}

export function TeamRehearsal({ overview, onUse, inline, onClose }: Props) {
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
    <section aria-label="团队派发演练" className="rehearsal">
      <div className="demo-header">
        <h2>团队派发演练</h2>
        <span><FlaskConical size={13} />沙盒</span>
        <button type="button" className="action ml-auto" aria-label="重置合并状态" onClick={() => setPrs(['open', 'open'])}>
          <RotateCcw />重置
        </button>
        <button type="button" className="icon-btn" aria-label={inline ? '收起演练' : '关闭演练'} onClick={onClose}>
          {inline ? <ChevronUp /> : <X />}
        </button>
      </div>
      <p>模拟合并两份 PR，解锁集成验收。<span>不建单，不改仓库。</span></p>
      <div className="demo-stages">
        <div role="status" className="stage-result" data-tone={ready ? 'ready' : failed ? 'blocked' : 'sandbox'}>
          <span>{data ? `${data.satisfied}/2` : '…'}</span>
          {ready && <Check className="size-4 shrink-0" />}
          {error ? <button type="button" className="underline" onClick={() => void refresh()}>演练加载失败，重试</button>
            : !data ? '正在检查合并条件…' : ready ? '两份都已合并，可以开始验收'
            : failed ? '有 PR 关闭未合并，验收受阻'
            : data.satisfied ? `等待开发 ${prs[0] === 'open' ? 'A' : 'B'} 合并 PR` : '等待 A 和 B 合并各自的 PR'}
        </div>
        {teamRoles.map((role, i) => {
          const merged = prs[i] === 'merged';
          const closed = prs[i] === 'closed';
          const changePr = (status: SamplePr) => setPrs(prev => prev.map((value, j) => i === j ? status : value));
          const letter = i === 0 ? 'A' : 'B';
          return (
            <div key={role} className="stage" data-tone={(i === 2 ? ready : merged) ? 'ready' : (i === 2 ? failed : closed) ? 'blocked' : 'sandbox'}>
              <div className="stage-title">
                {i === 2 ? <GitMerge size={17} /> : <GitBranch size={17} />}
                {role}
                <span>{i === 2 ? (data ? `${data.satisfied} / 2` : '…') : merged ? 'PR 已合并' : closed ? '关闭未合并' : 'PR 待合并'}</span>
              </div>
              <textarea aria-label={`演练 · ${role}任务`} rows={3} value={briefs[i]}
                onChange={e => setBriefs(briefs.map((s, j) => i === j ? e.target.value : s))} />
              {i < 2 ? (
                <div className="flex flex-wrap items-center gap-1">
                  {prs[i] === 'open' ? <>
                    <button type="button" className="action simulate"
                      onClick={() => changePr('merged')}><GitMerge /> 模拟合并 {letter}</button>
                    <button type="button" className="action"
                      aria-label={`仅关闭 ${letter} 的 PR`} onClick={() => changePr('closed')}>
                      <GitPullRequestClosed />仅关闭
                    </button>
                  </> : (
                    <button type="button" onClick={() => changePr('open')} className="action simulate">
                      <RotateCcw />撤销 {letter} 的模拟操作
                    </button>
                  )}
                </div>
              ) : (
                <div className="stage-meter" aria-hidden="true">
                  <span className={prs[0]} /><span className={prs[1]} />
                </div>
              )}
            </div>
          );
        })}
      </div>
      {repos.length && preset ? (
        <div className="demo-transfer mt-4 flex flex-wrap items-center gap-2 text-xs">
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
