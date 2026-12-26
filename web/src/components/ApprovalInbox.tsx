import { useEffect, useState } from 'react';
import { ExternalLink, ShieldCheck } from 'lucide-react';
import {
  approvalStatus, decideApproval, riskExplanation,
  type ApprovalRequest, type ApprovalStatus, type ReleaseDecision,
} from '../api/approvals';

const labels: Record<ApprovalStatus, string> = {
  pending: '待审批', approved: '已批准 · 待使用', rejected: '已拒绝',
  expired: '已过期', consumed: '授权已使用', superseded: '已被新请求替代',
};
const time = (at: string) => new Date(at).toLocaleString('zh-CN', { hour12: false });

export function ApprovalInbox({ requests, onResolved }: {
  requests: ApprovalRequest[];
  onResolved: () => void;
}) {
  // A paused dashboard must also retire expired controls.
  const [clock, setClock] = useState(Date.now);
  const now = Math.max(clock, Date.now());
  const current = requests.filter(r => ['pending', 'approved'].includes(approvalStatus(r, now)));
  const history = requests.filter(r => !current.includes(r));
  const nextExpiry = current.reduce((at, r) => Math.min(at, Date.parse(r.expires_at)), Infinity);
  useEffect(() => {
    if (!Number.isFinite(nextExpiry)) return;
    const timer = window.setTimeout(() => setClock(Date.now()), Math.max(0, nextExpiry - Date.now()) + 1);
    return () => window.clearTimeout(timer);
  }, [nextExpiry]);

  if (!requests.length) return null;
  const card = (request: ApprovalRequest) => (
    <ApprovalCard key={request.id} request={request} onResolved={onResolved} />
  );
  return (
    <section aria-label="发布审批" className="rounded-2xl border border-amber-500/30 bg-[#12131c] text-xs text-slate-300">
      <div className="flex flex-wrap items-center gap-2 px-4 py-3">
        <ShieldCheck size={16} className="text-amber-300" />
        <h2 className="text-sm font-semibold text-white">发布审批</h2>
        <span className="text-slate-400">仅授权在指定提交上创建一次标签。发布版本仍需单独授权。</span>
      </div>
      {current.map(card)}
      {history.length > 0 && (
        <details className="border-t border-slate-800">
          <summary className="cursor-pointer px-4 py-3 text-slate-400">审批记录 · {history.length}</summary>
          {history.map(card)}
        </details>
      )}
    </section>
  );
}

function ApprovalCard({ request, onResolved }: {
  request: ApprovalRequest;
  onResolved: () => void;
}) {
  const [credential, setCredential] = useState('');
  const [busy, setBusy] = useState<ReleaseDecision | null>(null);
  const [saved, setSaved] = useState<ApprovalRequest | null>(null);
  const [error, setError] = useState('');
  const item = saved && request.status === 'pending' ? saved : request;
  const status = approvalStatus(item);

  async function decide(decision: ReleaseDecision) {
    if (busy || saved || !credential || status !== 'pending') return;
    setBusy(decision);
    setError('');
    setCredential('');
    try {
      const result = await decideApproval(request, decision, credential);
      setSaved(result);
      onResolved();
    } catch (err) {
      setError(err instanceof Error ? err.message : '无法提交审批');
    } finally {
      setBusy(null);
    }
  }

  return (
    <article className="space-y-2 border-t border-slate-800 px-4 py-3">
      <div className="flex flex-wrap items-center gap-2">
        <code className="rounded bg-slate-800 px-2 py-1 text-slate-100">push-tag {item.tag}</code>
        <a href={`https://github.com/${item.repo}/pull/${item.pr}`} target="_blank" rel="noreferrer"
          className="inline-flex items-center gap-1 break-all text-sky-300 hover:underline">
          {item.repo} #{item.pr} <ExternalLink size={12} />
        </a>
        <span role="status" className={status === 'pending' ? 'ml-auto text-amber-300' : 'ml-auto text-slate-300'}>
          {labels[status]}
        </span>
      </div>
      <a href={`https://github.com/${item.repo}/commit/${item.commit_oid}`} target="_blank" rel="noreferrer"
        className="block break-all font-mono text-slate-200 hover:underline">{item.commit_oid}</a>
      <ul aria-label="风险原因" className="list-disc space-y-1 break-all pl-4 text-amber-200">
        {item.risk_reasons.map((reason, i) => <li key={i}>{riskExplanation(reason)}</li>)}
      </ul>
      <div className="flex flex-wrap gap-x-3 gap-y-1 text-[11px] text-slate-400">
        <code className="break-all">{item.id}</code>
        <span>到期时间 <time dateTime={item.expires_at}>{time(item.expires_at)}</time></span>
        {item.decided_by && <span className="break-all">审批人 {item.decided_by} {item.decided_at && time(item.decided_at)}</span>}
        {item.consumed_at && <span>使用时间 {time(item.consumed_at)}</span>}
      </div>
      {status === 'approved' && <p className="text-emerald-300">请在到期前重新运行带 --allow-tag 的 push-tag 步骤。</p>}
      {status === 'pending' && !item.web_enabled && (
        <p className="break-all text-slate-400">
          此仓库未配置可用的 Web 审批凭据。
          {item.destination && <>请在{item.destination.source_kind === 'feishu' ? '飞书' : '钉钉'}群
            <code className="mx-1">{item.destination.conversation_id}</code>中按审批通知回复。</>}
        </p>
      )}
      {status === 'pending' && item.web_enabled && (
        <fieldset disabled={!!busy} className="flex flex-wrap items-center gap-2 pt-1">
          <input type="password" autoComplete="off" aria-label="发布审批凭据" placeholder="输入本次审批的操作员凭据"
            className="min-w-0 flex-1 basis-52 rounded-lg border border-slate-700 bg-[#070a10] px-3 py-2 focus:outline-amber-400"
            value={credential} onChange={e => { setCredential(e.target.value); setError(''); }} />
          <button type="button" disabled={!credential} onClick={() => void decide('reject')}
            className="rounded-lg border border-slate-700 px-3 py-2 text-rose-300 enabled:hover:bg-slate-800 disabled:opacity-50">
            {busy === 'reject' ? '正在拒绝…' : '拒绝'}
          </button>
          <button type="button" disabled={!credential} onClick={() => void decide('approve')}
            className="rounded-lg bg-amber-300 px-3 py-2 font-semibold text-slate-950 enabled:hover:bg-amber-200 disabled:opacity-50">
            {busy === 'approve' ? '正在批准…' : '批准创建标签'}
          </button>
          {error && <p role="alert" className="w-full break-words text-rose-300">{error}</p>}
        </fieldset>
      )}
    </article>
  );
}
