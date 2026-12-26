import { useState } from 'react';
import { GitBranch, RefreshCw } from 'lucide-react';
import {
  evidenceTargets, getRepoLessons, lessonRepositories, setLessonMuted, type RepoLesson,
} from '../api/lessons';
import { usePolling } from '../api/usePolling';
import type { NexusConfig, Ticket } from '../types/nexus';

const categoryLabels = {
  verification: '验证命令',
  workspace_prerequisite: '工作区准备',
  github_publication: 'GitHub 发布',
};

type Props = {
  config: NexusConfig;
  tickets: Ticket[];
  autoRefresh: boolean;
  onEvidence: (ticketId: string, assignmentId: string) => void;
};

export function RepoLessons({ config, tickets, autoRefresh, onEvidence }: Props) {
  const repos = lessonRepositories(config, tickets);
  const [selection, setSelection] = useState(config.default_repo ?? '');
  const repo = repos.includes(selection) ? selection : repos[0];
  return (
    <section className="border-t border-slate-800 pt-5 text-xs" aria-label="仓库经验">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h3 className="flex items-center gap-2 text-base font-semibold text-white">
          <GitBranch className="h-4 w-4 text-indigo-300" />仓库经验
        </h3>
        {repo && (
          <select aria-label="选择经验仓库" value={repo} onChange={event => setSelection(event.target.value)}
            className="max-w-full rounded-lg border border-slate-700 bg-[#080b11] px-3 py-2 text-slate-200">
            {repos.map(name => <option key={name} value={name}>{name}</option>)}
          </select>
        )}
      </div>
      {!repo ? (
        <p className="mt-3 text-slate-400">暂无仓库。请在系统设置中添加 owner/repo 格式的仓库。</p>
      ) : (
        <RepositoryResults key={repo} repo={repo} tickets={tickets} autoRefresh={autoRefresh} onEvidence={onEvidence} />
      )}
    </section>
  );
}

type ResultsProps = Omit<Props, 'config'> & { repo: string };

function RepositoryResults({ repo, tickets, autoRefresh, onEvidence }: ResultsProps) {
  const { data, error, loading, refresh } = usePolling(repo, getRepoLessons, autoRefresh);
  const [saving, setSaving] = useState('');
  const [failure, setFailure] = useState('');

  async function toggle(lesson: RepoLesson) {
    if (saving) return;
    setSaving(lesson.fingerprint);
    setFailure('');
    try {
      await setLessonMuted(lesson, !lesson.muted);
      await refresh();
    } catch (err) {
      setFailure(err instanceof Error ? err.message : '请检查服务状态');
    } finally {
      setSaving('');
    }
  }

  return (
    <>
      <div className="my-3 flex flex-wrap items-center justify-between gap-2 text-slate-400">
        <p>按恢复次数、失败次数和最近记录排序。下次启动时仅提示本仓库排名靠前的 3 条未静音经验。</p>
        <button type="button" onClick={refresh} className="flex items-center gap-1 hover:text-white">
          <RefreshCw className="h-3 w-3" />刷新经验
        </button>
      </div>
      {loading && <p className="text-slate-400">正在读取仓库经验…</p>}
      {error && <p role="alert" className="mb-3 text-amber-300">读取失败。{error}</p>}
      {failure && <p role="alert" className="mb-3 text-rose-300">设置失败。{failure}</p>}
      {data && <LessonList lessons={data} repo={repo} tickets={tickets}
        saving={saving} onToggle={toggle} onEvidence={onEvidence} />}
    </>
  );
}

type ListProps = Omit<ResultsProps, 'autoRefresh'> & {
  lessons: RepoLesson[];
  saving: string;
  onToggle: (lesson: RepoLesson) => void;
};

export function LessonList({ lessons, repo, tickets, saving, onToggle, onEvidence }: ListProps) {
  if (!lessons.length) {
    return <p className="rounded-xl border border-dashed border-slate-800 p-5 text-center text-slate-400">
      该仓库暂无经验。Worker 完成任务后会从执行轨迹中提取验证、环境和发布经验。
    </p>;
  }
  const targets = evidenceTargets(repo, tickets);
  const active = lessons.filter(lesson => !lesson.muted).slice(0, 3);
  return (
    <ol className="space-y-3">
      {lessons.map(lesson => (
        <li key={lesson.fingerprint} className="rounded-xl border border-slate-800 bg-[#070a10] p-4">
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-medium text-indigo-300">{categoryLabels[lesson.category]}</span>
            <span className="text-slate-400">恢复 {lesson.successes} 次 · 失败 {lesson.failures} 次</span>
            {lesson.muted ? <span className="text-slate-400">已静音</span>
              : active.includes(lesson) && <span className="text-emerald-400">下次提示</span>}
            <button type="button" disabled={Boolean(saving)} onClick={() => onToggle(lesson)}
              className="ml-auto rounded-lg border border-slate-700 px-3 py-1.5 text-slate-200 enabled:hover:bg-slate-800 disabled:opacity-50">
              {saving === lesson.fingerprint ? '保存中…' : lesson.muted ? '恢复提示' : '静音'}
            </button>
          </div>
          <p className="my-2 leading-relaxed text-slate-200">{lesson.guidance}</p>
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-slate-400">
            <span>执行轨迹</span>
            {lesson.evidence_assignment_ids.map(id => {
              const target = targets.get(id);
              if (!target) return <span key={id} className="font-mono">{id}（不可用）</span>;
              return (
                <a key={id} href={target.href} className="font-mono text-indigo-300 hover:underline"
                  onClick={event => {
                    if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
                    event.preventDefault();
                    onEvidence(target.ticketId, id);
                  }}>{id}</a>
              );
            })}
            <time className="ml-auto" dateTime={lesson.updated_at}>{new Date(lesson.updated_at).toLocaleString('zh-CN')}</time>
          </div>
        </li>
      ))}
    </ol>
  );
}
