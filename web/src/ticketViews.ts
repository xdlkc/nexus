import type { HarnessKind, Ticket } from './types/nexus';

export interface TicketFilters {
  search: string;
  repo: string;
  status: 'all' | 'open' | 'closed';
  harness: 'all' | HarnessKind;
}

export const DEFAULT_TICKET_FILTERS: TicketFilters = {
  search: '',
  repo: 'all',
  status: 'all',
  harness: 'all',
};

export const TICKET_HARNESSES: readonly HarnessKind[] = [
  'codex', 'claude-code', 'pi-native', 'pi-rpc', 'opencode', 'agy',
];

export function isTicketOpen(t: Ticket): boolean {
  if (t.status === 'closed') return false;
  return t.ended == null;
}

export function latestAssignment(ticket: Ticket) {
  return ticket.assignments?.at(-1);
}

export type DerivedTicketStatus =
  | 'needs_decision'
  | 'blocked'
  | 'ready_review'
  | 'attention'
  | 'running'
  | 'queued'
  | 'idle'
  | 'completed'
  | 'stopped'
  | 'dropped';

export function deriveTicketStatus(t: Ticket): DerivedTicketStatus {
  if (!isTicketOpen(t)) {
    const outcome = t.ended?.outcome || t.resolution || '';
    if (t.ended?.by_person_stop || outcome === 'stopped') return 'stopped';
    if (outcome === 'dropped') return 'dropped';
    return 'completed';
  }

  if (t.delivery_error) return 'attention';

  const lastAsg = t.assignments?.[t.assignments.length - 1];
  const report = lastAsg?.latest_report;

  if (report) {
    if (report.question && report.question.trim()) return 'needs_decision';
    if (report.status === 'ready') return 'ready_review';
    if (report.status === 'blocked' || report.status === 'failed') {
      const humanArrivedSince = (t.inputs || []).some(
        (inp) => inp.from_person && inp.at > report.at
      );
      if (!humanArrivedSince) return 'blocked';
    }
  }

  if (!lastAsg || lastAsg.status === 'pending') return 'queued';
  if (lastAsg.status === 'ended' || report?.status === 'waiting') return 'idle';
  return 'running';
}

export function isTicketActive(ticket: Ticket) {
  const status = deriveTicketStatus(ticket);
  return status === 'running' || status === 'queued';
}

export function filterTickets(tickets: Ticket[], { search, repo, status, harness }: TicketFilters): Ticket[] {
  const query = search.trim().toLowerCase();
  return tickets.filter((ticket) => {
    if (repo !== 'all' && (ticket.repo || 'xdlkc/nexus') !== repo) return false;
    if (status !== 'all' && isTicketOpen(ticket) !== (status === 'open')) return false;
    if (harness !== 'all' && latestAssignment(ticket)?.target?.harness !== harness) return false;
    return !query ||
      ticket.id.toLowerCase().includes(query) ||
      ticket.title.toLowerCase().includes(query) ||
      (ticket.repo || '').toLowerCase().includes(query) ||
      ticket.subscriptions.some((s) => s.toLowerCase().includes(query));
  });
}

const STORAGE_KEY = 'nexus.ticketViews.v1';
type TicketViews = Map<string, TicketFilters>;

function readStoredViews(): TicketViews {
  const raw = window.localStorage.getItem(STORAGE_KEY);
  const views: TicketViews = new Map();
  if (!raw) return views;
  let data: unknown;
  try {
    data = JSON.parse(raw);
  } catch {
    return views;
  }
  if (!data || typeof data !== 'object' || Array.isArray(data)) return views;
  for (const [name, filters] of Object.entries(data)) {
    const { search, repo, status, harness } = filters ?? {};
    if (
      name.trim() &&
      typeof search === 'string' &&
      typeof repo === 'string' && repo.trim() &&
      ['all', 'open', 'closed'].includes(status) &&
      (harness === 'all' || TICKET_HARNESSES.includes(harness))
    ) {
      views.set(name.trim(), { search, repo, status, harness });
    }
  }
  return views;
}

export function loadTicketViews(): TicketViews {
  try {
    return readStoredViews();
  } catch {
    // Keep the ticket list usable when the browser disables storage.
    return new Map();
  }
}

export function updateTicketView(name: string, filters: TicketFilters | null): TicketViews {
  // Another tab may have added or deleted views since this dashboard loaded.
  const views = readStoredViews();
  const key = name.trim();
  if (!key) return views;
  if (filters === null) views.delete(key);
  else views.set(key, filters);
  window.localStorage.setItem(STORAGE_KEY, JSON.stringify(Object.fromEntries(views)));
  return views;
}
