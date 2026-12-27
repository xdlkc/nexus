import { useCallback, useEffect, useRef, useState } from 'react';
import { getWorkerTrace } from './client';
import { watchWorkerTrace } from './traceStream';
import type { WorkerTraceResponse } from '../types/nexus';

// Keep a successful value on transient failure, but never show one ticket's
// data under a different ticket ID. Explicit refresh takes priority over a poll.
export function usePolling<T>(
  key: string | null,
  read: (key: string, signal: AbortSignal) => Promise<T>,
  enabled: boolean,
) {
  const [result, setResult] = useState<{ key: string; value: T } | null>(null);
  const [failure, setFailure] = useState<{ key: string; message: string } | null>(null);
  const request = useRef<AbortController | null>(null);

  const refresh = useCallback(async () => {
    if (!key) return;
    request.current?.abort();
    const controller = new AbortController();
    request.current = controller;
    try {
      const value = await read(key, controller.signal);
      if (controller.signal.aborted) return;
      // A conditional read can return the existing snapshot. Recover from
      // transient errors without invalidating every consumer of that snapshot.
      setResult(current => current?.key === key && Object.is(current.value, value) ? current : { key, value });
      setFailure(null);
    } catch (error) {
      if (!controller.signal.aborted) {
        setFailure({ key, message: error instanceof Error ? error.message : '无法连接服务' });
      }
    } finally {
      if (request.current === controller) request.current = null;
    }
  }, [key, read]);

  useEffect(() => {
    void refresh();
    return () => request.current?.abort();
  }, [refresh]);

  useEffect(() => {
    if (!key || !enabled) return;
    const poll = () => {
      if (!document.hidden && !request.current) void refresh();
    };
    const timer = window.setInterval(poll, 3000);
    document.addEventListener('visibilitychange', poll);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', poll);
    };
  }, [key, enabled, refresh]);

  const data = result?.key === key ? result.value : null;
  const error = failure?.key === key ? failure.message : null;
  return { data, error, loading: Boolean(key && !data && !error), refresh };
}

export function useWorkerTrace(ticketId: string | null, autoRefresh: boolean, latestAssignmentId?: string) {
  const [data, setData] = useState<WorkerTraceResponse | null>(null);
  const [failure, setFailure] = useState<{ key: string; message: string } | null>(null);
  const session = useRef<ReturnType<typeof watchWorkerTrace> | null>(null);
  const refresh = useCallback(() => session.current?.refresh(), []);
  const assignmentId = autoRefresh ? latestAssignmentId : undefined;

  useEffect(() => {
    if (!ticketId) return;
    session.current = watchWorkerTrace(ticketId, autoRefresh, getWorkerTrace, (trace) => {
      setData(trace);
      setFailure(null);
    }, (message) => setFailure({ key: ticketId, message }));
    return () => {
      session.current?.close();
      session.current = null;
    };
  }, [ticketId, autoRefresh, assignmentId]);

  const trace = data?.ticket_id === ticketId ? data : null;
  const error = failure?.key === ticketId ? failure.message : null;
  return { data: trace, error, loading: Boolean(ticketId && !trace && !error), refresh };
}
