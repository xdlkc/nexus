import type { EvidenceResponse } from '../api/evidence';
import {
  isReviewStale, type CriterionAssessment, type ReviewRecord, type ReviewFinding,
} from '../api/review';

const decisions = {
  approve: { label: '审阅通过', color: 'text-emerald-300' },
  flag: { label: '待人工决定', color: 'text-amber-300' },
  block: { label: '阻止交付', color: 'text-rose-300' },
};

const statuses = {
  supported: { label: '有证据支持', color: 'text-emerald-300' },
  contradicted: { label: '与证据矛盾', color: 'text-rose-300' },
  unknown: { label: '待人工核实', color: 'text-amber-300' },
};

function CriterionCoverage({ rows, stale }: { rows: CriterionAssessment[]; stale: boolean }) {
  const supported = rows.filter(row => row.status === 'supported').length;
  return (
    <section aria-label="验收标准" className="space-y-1.5">
      <h5 className="flex flex-wrap justify-between gap-x-2 font-semibold">
        <span>{stale && '历史 · '}验收标准</span>
        <span className="text-slate-400">已验证 {supported}/{rows.length}</span>
      </h5>
      <ol className="space-y-1.5">
        {rows.map(row => {
          const status = statuses[row.status];
          return (
            <li key={row.criterion_id} className="space-y-1 rounded bg-slate-800/60 px-2 py-1.5">
              <p className="font-medium">
                <span className={stale ? 'text-slate-400' : status.color}>
                  #{row.criterion_id} · {status.label}
                </span>{' '}{row.text}
              </p>
              <p className="whitespace-pre-wrap">{row.reason}</p>
              {row.citations.length ? (
                <ul className="space-y-0.5 break-all font-mono text-[11px] text-slate-400">
                  {row.citations.map(citation => (
                    <li key={citation.id}>
                      {citation.id} · {citation.kind === 'file'
                        ? <>文件 {citation.path}</>
                        : <>检查 {citation.name || '未命名检查'} · {citation.detail || '未报告结果'}</>}
                    </li>
                  ))}
                </ul>
              ) : <p className="text-[11px] text-slate-400">未引用证据</p>}
            </li>
          );
        })}
      </ol>
    </section>
  );
}

interface ReviewProps {
  data: EvidenceResponse;
  assignmentId: string;
  diffHead?: string;
  onUseFinding?: (finding: ReviewFinding) => void;
}

export function ReviewVerdict({ data, assignmentId, diffHead, onUseFinding }: ReviewProps) {
  const reviews = data.reviews ?? [];
  const latest = reviews.at(-1);
  if (!latest) return null;

  function render(review: ReviewRecord) {
    const stale = isReviewStale(review, data, assignmentId, diffHead);
    const decision = decisions[review.verdict];
    return (
      <article key={review.assignment_id} className="space-y-1.5 break-words">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <strong className={stale ? 'text-slate-400' : decision.color}>
            {stale && '历史 · '}{review.incomplete && review.verdict !== 'block'
              ? '审阅未完成，待人工决定' : decision.label}
          </strong>
          <span title={review.pr_url}>PR #{review.pr_url.split('/').at(-1)}</span>
          <code title={review.head_oid}>{review.head_oid.slice(0, 8)}</code>
          <time dateTime={review.at} className="text-[11px] text-slate-400">
            {new Date(review.at).toLocaleString('zh-CN', { hour12: false })}
          </time>
        </div>
        <p className="break-all text-[11px] text-slate-400">
          {review.provider}/{review.model} · {review.think_effort} · {review.assignment_id}
        </p>
        {stale && <p role="alert" className="text-amber-300">
          审阅已过期。此结论仅适用于上方任务和提交，不能用于当前交付。
        </p>}
        <p className="whitespace-pre-wrap">{review.rationale}</p>
        {!!review.criteria?.length && <CriterionCoverage rows={review.criteria} stale={stale} />}
        {!!review.findings.length && (
          <ul className="space-y-1.5">
            {review.findings.map((finding, i) => (
              <li key={i} className="rounded bg-slate-800/60 px-2 py-1.5">
                {typeof finding === 'string' ? finding : <>
                  <code className="block break-all text-[11px] text-sky-300">
                    {finding.path}:{finding.new_line}
                  </code>
                  {finding.comment}
                </>}
                {!stale && onUseFinding && (
                  <button type="button" onClick={() => onUseFinding(finding)}
                    className="mt-1 block cursor-pointer text-sky-300 hover:underline">
                    填入修改意见
                  </button>
                )}
              </li>
            ))}
          </ul>
        )}
      </article>
    );
  }

  return (
    <section aria-label="独立审阅" className="space-y-2 border-t border-slate-800 pt-2">
      <h4 className="font-semibold text-slate-100">独立审阅</h4>
      {render(latest)}
      {reviews.length > 1 && (
        <details className="space-y-2">
          <summary className="cursor-pointer text-slate-400">历史审阅 · {reviews.length - 1} 条</summary>
          {reviews.slice(0, -1).reverse().map(render)}
        </details>
      )}
    </section>
  );
}
