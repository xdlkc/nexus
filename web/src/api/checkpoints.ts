import { postAction } from './client.ts';
import type { DiffSnapshot } from './changes';
import type { Ticket } from '../types/nexus';

export interface WorktreeCheckpoint {
  id: string;
  ticket_id: string;
  assignment_id: string;
  commit_oid: string;
  created_at: string;
  description: string;
}

export interface CheckpointHistory {
  ticket_id: string;
  assignment_id: string;
  head_oid: string;
  clean: boolean;
  can_save: boolean;
  can_restore: boolean;
  checkpoints: WorktreeCheckpoint[];
  compare?: string;
  comparison: Pick<DiffSnapshot, 'files' | 'truncated'> | null;
}

// Pin the selection to the HEAD and assignment seen by the reviewer. Polls
// must never silently retarget a restore to a newer worker's commit.
export interface CheckpointSelection {
  checkpoint: WorktreeCheckpoint;
  assignment_id: string;
  expected_head: string;
}

export type CheckpointView = CheckpointSelection | 'staged' | null;

function path(ticketId: string) {
  return `/api/tickets/${encodeURIComponent(ticketId)}/checkpoints`;
}

export async function getCheckpoints(
  ticketId: string, signal: AbortSignal, compare?: string,
): Promise<CheckpointHistory> {
  const query = compare ? `?compare=${encodeURIComponent(compare)}` : '';
  const response = await fetch(path(ticketId) + query, { signal, cache: 'no-store' });
  const data = await response.json();
  if (!response.ok || !data.ok || data.ticket_id !== ticketId ||
      !Array.isArray(data.checkpoints) || data.checkpoints.some((item: WorktreeCheckpoint) => item.ticket_id !== ticketId)) {
    throw new Error(data.error || '无法读取此工单的检查点');
  }
  return { ...data, compare };
}

export function selectCheckpoint(history: CheckpointHistory, id: string): CheckpointView {
  if (id === 'staged') return id;
  const checkpoint = history.checkpoints.find(c => c.id === id && c.ticket_id === history.ticket_id);
  if (!checkpoint) return null;
  return { checkpoint, assignment_id: history.assignment_id, expected_head: history.head_oid };
}

export function restoreBlockReason(ticket: Ticket, history: CheckpointHistory, selection: CheckpointSelection) {
  const latest = ticket.assignments.at(-1);
  const { checkpoint, expected_head, assignment_id } = selection;
  if (!ticket.origin_thread_key?.startsWith('github:issue:') || ticket.ended?.by_person_stop ||
      latest?.interrupted_by_restart) return '执行已停止或中断，当前仅供审阅。';
  if (latest?.status !== 'ended') return '执行或排队期间无法恢复。';
  if (ticket.id !== history.ticket_id || checkpoint.ticket_id !== ticket.id ||
      latest.id !== assignment_id || history.assignment_id !== assignment_id ||
      history.head_oid !== expected_head || !history.checkpoints.some(c =>
        c.id === checkpoint.id && c.commit_oid === checkpoint.commit_oid)) {
    return 'HEAD、执行任务或检查点已变更，请重新选择检查点。';
  }
  if (!history.clean) return '工作区有未提交的变更，无法恢复。';
  if (history.compare !== checkpoint.id || !history.comparison) return '正在读取提交差异…';
  if (!history.comparison.files.length && !history.comparison.truncated) return '检查点与 HEAD 的内容相同。';
  return history.can_restore ? '' : '当前无法恢复，请刷新后重试。';
}

export async function saveCheckpoint(history: CheckpointHistory, description: string) {
  if (!history.can_save || !history.clean || !description.trim()) throw new Error('请检查工作区并填写说明');
  const result = await postAction(path(history.ticket_id), {
    description: description.trim(), assignment_id: history.assignment_id, expected_head: history.head_oid,
  });
  const saved = result.checkpoint as WorktreeCheckpoint | undefined;
  if (!saved?.id || saved.ticket_id !== history.ticket_id || saved.commit_oid !== history.head_oid) {
    throw new Error('未确认检查点，请刷新后检查');
  }
}

export async function restoreCheckpoint(
  ticket: Ticket, history: CheckpointHistory, selection: CheckpointSelection,
) {
  const blocked = restoreBlockReason(ticket, history, selection);
  if (blocked) throw new Error(blocked);
  const { checkpoint, expected_head, assignment_id } = selection;
  const response = await fetch(`${path(ticket.id)}/${encodeURIComponent(checkpoint.id)}/restore`, {
    method: 'POST', headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ assignment_id, expected_head }),
  });
  const data = await response.json().catch(() => null);
  if (response.status === 409) throw new Error(`请刷新工作区并重新选择检查点。${data?.error || ''}`);
  if (!response.ok || !data?.ok || !data.staged || data.head_oid !== expected_head ||
      data.checkpoint_id !== checkpoint.id) {
    throw new Error(data?.error || '恢复未确认，请检查暂存区');
  }
}
