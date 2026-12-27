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
  active = true,
) {
  const [result, setResult] = useState<{ key: string; value: T } | null>(null);
  const [failure, setFailure] = useState<{ key: string; message: string } | null>(null);
  const request = useRef<AbortController | null>(null);
  const activeRead = useRef<(() => Promise<void>) | null>(null);

  const refresh = useCallback(async () => {
    if (!key || activeRead.current !== refresh) return;
    request.current?.abort();
    const controller = new AbortController();
    request.current = controller;
    try {
      const value = await read(key, controller.signal);
      if (controller.signal.aborted) return;
      setResult({ key, value });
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
    if (!active) {
      // Reopening a hidden panel requires a fresh read, even with polling off.
      setResult(null);
      setFailure(null);
      return;
    }
    activeRead.current = refresh;
    void refresh();
    return () => {
      activeRead.current = null;
      request.current?.abort();
      request.current = null;
    };
  }, [active, refresh]);

  useEffect(() => {
    if (!key || !enabled || !active) return;
    const poll = () => {
      if (!document.hidden && !request.current) void refresh();
    };
    const timer = window.setInterval(poll, 3000);
    document.addEventListener('visibilitychange', poll);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', poll);
    };
  }, [key, enabled, active, refresh]);

  const data = active && result?.key === key ? result.value : null;
  const error = active && failure?.key === key ? failure.message : null;
  return { data, error, loading: Boolean(active && key && !data && !error), refresh };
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
