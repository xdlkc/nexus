import type { EvidenceResponse } from './evidence';
import type { ThinkEffort } from '../types/nexus';

export type ReviewFinding = string | { path: string; new_line: number; comment: string };

export interface ReviewRecord {
  assignment_id: string;
  pr_url: string;
  head_oid: string;
  base_oid: string;
  provider: string;
  model: string;
  think_effort: ThinkEffort;
  verdict: 'approve' | 'flag' | 'block';
  rationale: string;
  findings: ReviewFinding[];
  incomplete: boolean;
  at: string;
}

// Rework can replace the assignment before the first new commit exists.
// Never present an earlier decision as approval of that new assignment.
export function isReviewStale(
  review: ReviewRecord, data: EvidenceResponse, assignmentId: string, diffHead?: string,
): boolean {
  const bundle = data.bundle;
  return !bundle || data.stale || data.assignment_id !== assignmentId ||
    review.assignment_id !== assignmentId ||
    bundle.assignment_id !== assignmentId || review.pr_url !== bundle.pr_url ||
    review.base_oid !== bundle.base_oid || review.head_oid !== bundle.head_oid ||
    review.head_oid !== data.local_head_oid || (!!diffHead && review.head_oid !== diffHead);
}
