export type ApprovalStatus = 'pending' | 'approved' | 'rejected' | 'expired' | 'consumed' | 'superseded';
export type ReleaseDecision = 'approve' | 'reject';

export interface ApprovalRequest {
  id: string;
  repo: string;
  pr: number;
  tag: string;
  commit_oid: string;
  risk_reasons: string[];
  status: ApprovalStatus;
  expires_at: string;
  decided_by: string | null;
  decided_at: string | null;
  consumed_at: string | null;
  web_enabled?: boolean;
  destination?: { source_kind: 'feishu' | 'dingtalk'; conversation_id: string } | null;
}

export function approvalStatus(request: ApprovalRequest, now = Date.now()): ApprovalStatus {
  if (request.status !== 'pending' && request.status !== 'approved') return request.status;
  return Date.parse(request.expires_at) > now ? request.status : 'expired';
}

export function riskExplanation(reason: string): string {
  if (reason === 'Protected command push-tag') return '仓库要求人工批准 push-tag 操作';
  if (reason === 'Incomplete PR file list') return 'PR 文件列表不完整，无法排除受保护路径';
  return reason.replace(/^Protected path prefix /, '变更涉及受保护的路径前缀 ');
}

export async function getApprovals(_key: string, signal: AbortSignal): Promise<ApprovalRequest[]> {
  const response = await fetch('/api/approvals', { signal, cache: 'no-store' });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const data = await response.json();
  if (!Array.isArray(data?.approvals) || !data.approvals.every((r: ApprovalRequest) =>
    r && typeof r.id === 'string' && typeof r.repo === 'string' && Number.isSafeInteger(r.pr)
    && typeof r.tag === 'string' && /^[0-9a-f]{40}$/i.test(r.commit_oid)
    && Array.isArray(r.risk_reasons) && r.risk_reasons.length
    && r.risk_reasons.every(reason => typeof reason === 'string' && reason.trim()))) {
    throw new Error('发布审批数据不完整');
  }
  return data.approvals;
}

async function submit(request: ApprovalRequest, decision: ReleaseDecision, token: string): Promise<ApprovalRequest> {
  if (approvalStatus(request) !== 'pending') throw new Error('请求已过期或已处理，请刷新');
  if (request.web_enabled !== true) throw new Error('此仓库未配置可用的 Web 审批凭据');
  if (!/^[!-~]{32,256}$/.test(token)) throw new Error('请输入有效的发布审批凭据');
  const response = await fetch(`/api/approvals/${encodeURIComponent(request.id)}/decide`, {
    method: 'POST', redirect: 'error', cache: 'no-store',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token}` },
    body: JSON.stringify({ decision }),
  });
  const body = await response.json().catch(() => null);
  if (!response.ok) throw new Error(body?.error || `HTTP ${response.status}`);
  const result = body?.approval;
  if (body?.ok !== true || result?.id !== request.id || result.repo !== request.repo
      || result.pr !== request.pr || result.tag !== request.tag || result.commit_oid !== request.commit_oid
      || result.status !== (decision === 'approve' ? 'approved' : 'rejected') || !result.decided_by) {
    throw new Error('服务未确认该提交的审批结果，请刷新');
  }
  return result;
}

// Guard the interval before React disables both buttons. Never store credentials.
const pending = new Map<string, { decision: ReleaseDecision; response: Promise<ApprovalRequest> }>();

export function decideApproval(request: ApprovalRequest, decision: ReleaseDecision, token: string) {
  const existing = pending.get(request.id);
  if (existing) return existing.decision === decision
    ? existing.response : Promise.reject(new Error('此请求正在处理'));
  const response = submit(request, decision, token).finally(() => pending.delete(request.id));
  pending.set(request.id, { decision, response });
  return response;
}
