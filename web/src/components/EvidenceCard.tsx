import { memo, useCallback, useEffect, useRef, useState } from 'react';
import { ExternalLink, GitPullRequest, RefreshCw } from 'lucide-react';
import {
  getEvidence, isEvidenceStale, refreshEvidence,
  type CheckOutcome, type EvidenceCheck, type EvidenceResponse, type RiskKind,
} from '../api/evidence';
import type { ReviewFinding } from '../api/review';
import { ReviewVerdict } from './ReviewVerdict';

type DisplayOutcome = CheckOutcome | 'skipped' | 'neutral';
const checkLabels: Record<DisplayOutcome, string> = {
  success: '通过', failed: '失败', pending: '等待结果', missing: '未报告检查',
  skipped: '已跳过', neutral: '中性',
};
const checkColors: Record<DisplayOutcome, string> = {
  success: 'text-emerald-300', failed: 'text-rose-300', pending: 'text-sky-300', missing: 'text-amber-300',
  skipped: 'text-slate-400', neutral: 'text-slate-400',
};
const riskLabels: Record<RiskKind, string> = {
  migration: '数据库迁移，检查已有数据的兼容性和回滚方案',
  authentication: '身份认证，检查登录和访问权限',
  ci_workflow: 'CI 工作流，检查触发条件和运行权限',
  test_infrastructure: '测试基础设施，检查覆盖范围和测试隔离',
};

function displayOutcome(check: EvidenceCheck): DisplayOutcome {
  if (check.outcome === 'success' && check.detail === 'SKIPPED') return 'skipped';
  if (check.outcome === 'success' && check.detail === 'NEUTRAL') return 'neutral';
  return check.outcome;
}

interface EvidenceProps {
  ticketId: string;
  assignmentId: string;
  diffHead?: string;
  refreshDiff: () => Promise<void>;
  onUseFinding?: (finding: ReviewFinding) => void;
}

export const EvidenceCard = memo(function EvidenceCard({
  ticketId, assignmentId, diffHead, refreshDiff, onUseFinding,
}: EvidenceProps) {
  const [data, setData] = useState<EvidenceResponse | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(true);
  const request = useRef<AbortController | null>(null);

  const load = useCallback(async (refresh: boolean) => {
    if (request.current) return;
    const controller = new AbortController();
    request.current = controller;
    setBusy(true);
    setError('');
    try {
      const result = await (refresh ? refreshEvidence : getEvidence)(ticketId, controller.signal);
      if (controller.signal.aborted) return;
      if ((result.assignment_id && result.assignment_id !== assignmentId) ||
          (result.bundle && result.bundle.assignment_id !== assignmentId)) {
        setData(null);
        throw new Error('执行任务已切换，请更新工单。');
      }
      setData(result);
      if (refresh) void refreshDiff();
    } catch (err) {
      if (!controller.signal.aborted) setError(err instanceof Error ? err.message : '无法连接服务');
    } finally {
      if (!controller.signal.aborted) {
        setBusy(false);
        request.current = null;
      }
    }
  }, [ticketId, assignmentId, refreshDiff]);

  useEffect(() => {
    void load(false);
    return () => {
      request.current?.abort();
      request.current = null;
    };
  }, [load]);

  return (
    <section aria-label="交付证据" aria-busy={busy}
      className="rounded-lg border border-slate-700 bg-slate-900/60 p-3 space-y-2 text-slate-300">
      <div className="flex items-center justify-between gap-2">
        <h3 className="flex items-center gap-1.5 font-semibold text-slate-100">
          <GitPullRequest size={14} className="text-sky-400" /> 交付证据
        </h3>
        <button type="button" onClick={() => void load(true)} disabled={busy}
          className="inline-flex items-center gap-1 text-sky-300 hover:text-sky-100 disabled:opacity-60 cursor-pointer">
          <RefreshCw size={12} className={busy ? 'animate-spin' : ''} />
          {busy ? '读取中…' : data?.bundle ? '刷新证据' : '从 GitHub 获取'}
        </button>
      </div>
      {error && <p role="alert" className="break-words text-amber-300">
        无法更新交付证据。{error}{data?.bundle && ' 下方保留上次采集的结果。'}
      </p>}
      {data?.bundle ? <EvidenceDetails data={data} diffHead={diffHead} /> :
        !error && !busy && <p className="text-slate-400">尚未采集此任务的 PR 检查和变更范围。</p>}
      {data && <ReviewVerdict data={data} assignmentId={assignmentId} diffHead={diffHead}
        onUseFinding={error || busy ? undefined : onUseFinding} />}
    </section>
  );
});

export function EvidenceDetails({ data, diffHead }: { data: EvidenceResponse; diffHead?: string }) {
  const bundle = data.bundle;
  if (!bundle) return null;
  const { checks, changed_files: files } = bundle;
  const stale = isEvidenceStale(data, diffHead);
  const shortHead = bundle.head_oid.slice(0, 8);
  const otherHead = [diffHead, data.local_head_oid].find(oid => oid && oid !== bundle.head_oid);
  const time = new Date(bundle.collected_at).toLocaleString('zh-CN', { hour12: false });
  const counts = new Map<DisplayOutcome, number>();
  const items = checks.items.map(check => {
    const outcome = displayOutcome(check);
    counts.set(outcome, (counts.get(outcome) ?? 0) + 1);
    return { ...check, outcome };
  });
  // A rollup made entirely of skipped or neutral jobs satisfies the SOP,
  // but there is no successful run to report to the reviewer.
  const noPass = checks.outcome === 'success' && !counts.has('success');
  return <>
    <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
      <a href={bundle.pr_url} target="_blank" rel="noopener noreferrer"
        className="inline-flex items-center gap-1 text-sky-300 hover:underline">
        PR #{bundle.pr_url.split('/').at(-1)} <ExternalLink size={11} />
      </a>
      {bundle.is_draft && <span className="text-amber-300">草稿</span>}
      <code title={bundle.base_oid}>{bundle.base_oid.slice(0, 8)}</code> →
      <code title={bundle.head_oid}>{shortHead}</code>
      <time dateTime={bundle.collected_at} className="text-slate-400">{time} 采集</time>
    </div>
    {stale && <p role="alert" className="rounded bg-amber-500/10 px-2 py-1.5 text-amber-200">
      证据已过期。检查对应 <code>{shortHead}</code>，与本地提交{' '}
      {otherHead && <code title={otherHead}>{otherHead.slice(0, 8)}</code>} 不一致。请同步分支后刷新证据。
    </p>}

    {checks.outcome === 'missing' ? (
      <p className="text-amber-300">GitHub 未报告 CI 检查，无法确认结果。</p>
    ) : (
      <details>
        <summary className="cursor-pointer">
          <span className={stale || noPass ? 'text-slate-300' : checkColors[checks.outcome]}>
            {stale && '历史 '}CI {noPass ? '结果' : checkLabels[checks.outcome]}
          </span>
          <span className="text-slate-400"> · {checks.items.length} 项检查</span>
          {(counts.size > 1 || noPass) && <span className="text-slate-400">
            {Array.from(counts, ([outcome, count]) => ` · ${count} ${checkLabels[outcome]}`)}
          </span>}
        </summary>
        <ul className="mt-1 max-h-40 overflow-y-auto">
          {items.map((check, index) => (
            <li key={index} className="flex items-start justify-between gap-2 py-0.5">
              <span className="break-all">{check.name || '未命名检查'}</span>
              <span className={`shrink-0 ${checkColors[check.outcome]}`}>
                {checkLabels[check.outcome]}
                {check.detail && <code className="ml-1 text-[10px]">{check.detail}</code>}
              </span>
            </li>
          ))}
        </ul>
      </details>
    )}

    <details>
      <summary className="cursor-pointer">
        PR 变更 · {files.total === null ? `已列出 ${files.paths.length} 个文件，总数未知` : `${files.total} 个文件`}
      </summary>
      <ul className="mt-1 max-h-36 overflow-y-auto font-mono text-[11px]">
        {files.paths.map(path => <li key={path} className="break-all whitespace-pre-wrap">{path}</li>)}
      </ul>
    </details>
    {files.incomplete && <p className="text-amber-300">
      文件列表不完整。风险提示仅覆盖已列出的 {files.paths.length} 个文件。
    </p>}
    {!!bundle.risk_reasons.length && (
      <div className="space-y-1 border-t border-slate-800 pt-2">
        <h4 className="font-semibold text-amber-300">重点审阅</h4>
        {bundle.risk_reasons.map(risk => (
          <p key={risk.kind}>{riskLabels[risk.kind]}
            <code className="block break-all text-[11px] text-slate-400">{risk.path}</code>
          </p>
        ))}
      </div>
    )}
  </>;
}
