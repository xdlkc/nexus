import type { DerivedTicketStatus } from './ticketViews';
import type { Channel } from './components/WorkspaceShell';

export interface TaskDraft {
  text: string;
  harness: string;
  model: string;
  think: string;
}

interface TaskSlot {
  draft: TaskDraft;
  sending?: boolean;
  error?: string;
}

export type TaskDrafts = Map<string, TaskSlot>;
export const emptyTask: TaskSlot = { draft: { text: '', harness: '', model: '', think: '' } };
export type TaskAction =
  | { type: 'edit'; repo: string; patch: Partial<TaskDraft> }
  | { type: 'sending'; repo: string }
  | { type: 'finish'; repo: string; snapshot: TaskDraft; error?: string };

// A submitted or split draft is an immutable snapshot. Even editing back to
// identical text creates a new draft which an older receipt must not remove.
export function taskReducer(drafts: TaskDrafts, action: TaskAction): TaskDrafts {
  const { repo } = action;
  const slot = drafts.get(repo) ?? emptyTask;
  const next = new Map(drafts);
  switch (action.type) {
    case 'edit':
      next.set(repo, { draft: { ...slot.draft, ...action.patch }, sending: slot.sending });
      break;
    case 'sending':
      next.set(repo, { draft: slot.draft, sending: true });
      break;
    case 'finish':
      if (slot.draft === action.snapshot && !action.error) next.delete(repo);
      else next.set(repo, { draft: slot.draft, error: slot.draft === action.snapshot ? action.error : undefined });
      break;
  }
  return next;
}

const filters = [
  { id: 'all', label: '全部' },
  { id: 'running', label: '进行中' },
  { id: 'ready', label: '待验收' },
  { id: 'blocked', label: '待拍板' },
] as const;
export type StatusFilter = typeof filters[number]['id'];

export function channelFilters(kind: Channel['kind']) {
  return filters.filter(({ id }) => kind === 'active' ? id === 'all' || id === 'running'
    : kind !== 'inbox' || id !== 'running');
}

export function matchesStatus(status: DerivedTicketStatus, filter: StatusFilter) {
  switch (filter) {
    case 'all': return true;
    case 'running': return status === 'running' || status === 'queued';
    case 'ready': return status === 'ready_review';
    case 'blocked': return status === 'needs_decision' || status === 'blocked' || status === 'attention';
  }
}

export function inInbox(status: DerivedTicketStatus) {
  return matchesStatus(status, 'ready') || matchesStatus(status, 'blocked');
}

// The App owns this store across workspace/admin navigation, but only the
// composer subscribes. Typing never invalidates the feed or the admin tree.
export function createTaskStore() {
  let drafts: TaskDrafts = new Map();
  const listeners = new Set<() => void>();
  return {
    getSnapshot: () => drafts,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    dispatch(action: TaskAction) {
      drafts = taskReducer(drafts, action);
      listeners.forEach(listener => listener());
    },
  };
}
export type TaskStore = ReturnType<typeof createTaskStore>;

// Keep draft and request state together, keyed by ticket, across workspace mounts.
export function createTicketEditorStore<T extends object>(empty: T) {
  const editors = new Map<string, T>();
  const listeners = new Set<() => void>();
  return {
    getEditor: (ticketId: string | undefined) => ticketId ? editors.get(ticketId) ?? empty : empty,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    update(ticketId: string, patch: Partial<T> | null) {
      if (patch === null) editors.delete(ticketId);
      else editors.set(ticketId, { ...(editors.get(ticketId) ?? empty), ...patch });
      listeners.forEach(listener => listener());
    },
  };
}
export type TicketEditorStore<T extends object> = ReturnType<typeof createTicketEditorStore<T>>;

export function pageRange(total: number, page: number, newestLast = false) {
  const size = 25;
  const count = Math.max(1, Math.ceil(total / size));
  const index = Math.max(0, Math.min(page, count - 1));
  // Chronological feeds start at the newest end, including on a partial page.
  const end = newestLast ? total - index * size : Math.min(total, (index + 1) * size);
  return { count, index, start: newestLast ? Math.max(0, end - size) : index * size, end };
}
