import type { ReviewRecord } from './review';

export type CheckOutcome = 'success' | 'failed' | 'pending' | 'missing';
export type RiskKind = 'migration' | 'authentication' | 'ci_workflow' | 'test_infrastructure';

export interface EvidenceCheck {
  name: string;
  outcome: CheckOutcome;
  detail: string;
}

export interface EvidenceBundle {
  ticket_id: string;
  assignment_id: string;
  issue_number: number;
  pr_url: string;
  head_oid: string;
  base_oid: string;
  is_draft: boolean;
  checks: { outcome: CheckOutcome; items: EvidenceCheck[] };
  changed_files: { total: number | null; paths: string[]; incomplete: boolean };
  risk_reasons: { kind: RiskKind; path: string }[];
  collected_at: string;
}

export interface EvidenceResponse {
  assignment_id: string;
  reviews: ReviewRecord[];
  bundle: EvidenceBundle | null;
  local_head_oid: string | null;
  stale: boolean;
}

async function request(ticketId: string, refresh: boolean, signal?: AbortSignal): Promise<EvidenceResponse> {
  const url = `/api/tickets/${encodeURIComponent(ticketId)}/evidence`;
  const response = await fetch(refresh ? `${url}/refresh` : url, {
    method: refresh ? 'POST' : 'GET', cache: 'no-store', signal,
  });
  const data = await response.json();
  if (!response.ok) throw new Error(data.error || `HTTP ${response.status}`);
  if ((refresh && !data.bundle) || (data.bundle && data.bundle.ticket_id !== ticketId)) {
    throw new Error('无法核对工单的交付证据');
  }
  return data;
}

export function getEvidence(ticketId: string, signal: AbortSignal) {
  return request(ticketId, false, signal);
}

export function refreshEvidence(ticketId: string, signal?: AbortSignal) {
  return request(ticketId, true, signal);
}

// The live diff can advance between the evidence response and the next render.
export function isEvidenceStale(data: EvidenceResponse, diffHead?: string) {
  const head = data.bundle?.head_oid;
  return !!head && (data.stale || head !== data.local_head_oid || (!!diffHead && head !== diffHead));
}
