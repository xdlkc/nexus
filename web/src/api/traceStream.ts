import type { TraceDelta, WorkerTraceResponse, WorkerTraceStep } from '../types/nexus';

const deltaKinds = new Set<TraceDelta['kind']>([
  'tool_execution', 'file_change', 'verification', 'usage', 'terminal',
]);

export function traceStepKey(step: WorkerTraceStep) {
  return `${step.assignment_id}:${step.delta?.cursor ?? `${step.at}:${step.seq}`}`;
}

export function matchesTraceKind(step: WorkerTraceStep, kind: string) {
  if (kind === 'all' || kind === step.kind || kind === step.delta?.kind) return true;
  if (step.kind === 'terminal') return kind === 'finish';
  if (step.seq != null || !step.delta?.tool) return false;
  return kind === (step.delta.exit_code == null ? 'tool_call' : 'tool_result');
}

function parseDelta(event: MessageEvent<string>): TraceDelta | null {
  try {
    const delta = JSON.parse(event.data);
    if (
      delta && deltaKinds.has(delta.kind) &&
      Number.isSafeInteger(delta.cursor) && String(delta.cursor) === event.lastEventId &&
      typeof delta.assignment_id === 'string' && typeof delta.at === 'string' &&
      typeof delta.title === 'string' &&
      (delta.path == null || typeof delta.path === 'string') &&
      (delta.tool == null || typeof delta.tool === 'string') &&
      (delta.exit_code == null || Number.isInteger(delta.exit_code))
    ) return delta;
  } catch {
    // Recover malformed frames from the authoritative snapshot.
  }
  return null;
}

// One subscription owns its snapshot request, stream, and recovery timer.
// Closing it invalidates even callbacks already queued for the previous ticket.
export function watchWorkerTrace(
  ticketId: string,
  autoRefresh: boolean,
  read: (id: string, signal: AbortSignal) => Promise<WorkerTraceResponse>,
  publish: (trace: WorkerTraceResponse) => void,
  fail: (message: string) => void,
) {
  let stopped = false;
  let request: AbortController | undefined;
  let source: EventSource | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;

  function disconnect() {
    request?.abort();
    request = undefined;
    source?.close();
    source = undefined;
    clearTimeout(timer);
    timer = undefined;
    document.removeEventListener('visibilitychange', poll);
  }

  function poll() {
    if (!document.hidden) void refresh();
  }

  function fallback() {
    disconnect();
    if (stopped || !autoRefresh) return;
    timer = setTimeout(poll, 3000);
    document.addEventListener('visibilitychange', poll);
  }

  function subscribe(snapshot: WorkerTraceResponse) {
    const live = snapshot.live;
    // A completed trajectory stays still until the overview sees a new assignment.
    if (!autoRefresh || live === null) return;
    if (!live || typeof EventSource === 'undefined') return fallback();

    const query = new URLSearchParams({
      ticket_id: ticketId, assignment_id: live.assignment_id, cursor: String(live.cursor),
    });
    let stream: EventSource;
    try {
      stream = new EventSource(`/api/worker/trace/stream?${query}`);
    } catch {
      return fallback();
    }
    source = stream;
    let current = snapshot;
    let cursor = live.cursor;

    stream.onmessage = (event) => {
      if (source !== stream) return;
      const delta = parseDelta(event);
      if (!delta) return fallback();
      if (delta.assignment_id !== live.assignment_id || delta.cursor <= cursor) return;
      cursor = delta.cursor;
      const step: WorkerTraceStep = {
        ticket_id: ticketId, assignment_id: live.assignment_id, at: delta.at,
        kind: delta.kind, title: delta.title, detail: '', delta,
      };
      current = { ...current, live: { ...live, cursor }, steps: [...current.steps, step] };
      publish(current);
      // Reconcile full output and reports. A failed harness may already have
      // restarted, in which case the new snapshot supplies its resume point.
      if (delta.kind === 'terminal') void refresh();
    };
    stream.addEventListener('end', () => {
      if (source === stream) void refresh();
    });
    stream.onopen = () => {
      if (source !== stream) return;
      clearTimeout(timer);
      timer = undefined;
    };
    stream.onerror = () => {
      if (source !== stream) return;
      if (stream.readyState === EventSource.CLOSED) return fallback();
      // Give native reconnect (with Last-Event-ID) a chance before polling.
      timer ??= setTimeout(fallback, 6000);
    };
  }

  async function refresh() {
    if (stopped) return;
    disconnect();
    const controller = new AbortController();
    request = controller;
    try {
      const snapshot = await read(ticketId, controller.signal);
      if (controller.signal.aborted) return;
      request = undefined;
      publish(snapshot);
      subscribe(snapshot);
    } catch (error) {
      if (controller.signal.aborted) return;
      fail(error instanceof Error ? error.message : '无法连接服务');
      fallback();
    }
  }

  void refresh();
  return {
    refresh,
    close() {
      stopped = true;
      disconnect();
    },
  };
}
