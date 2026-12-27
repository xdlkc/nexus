import { useEffect, useRef, useState } from 'react';
import type { Management, Preview, ResponseAction, Sheet } from './model';

export async function request<T>(url: string, body?: object, headers?: Record<string, string>, signal?: AbortSignal): Promise<T> {
  const response = await fetch(url, {
    cache: 'no-store', signal,
    method: body ? 'POST' : 'GET',
    headers: body ? { ...headers, 'Content-Type': 'application/json' } : headers,
    body: body ? JSON.stringify(body) : undefined,
  });
  const value = await response.json().catch(() => null);
  if (!response.ok || !value) throw new Error(value?.error || '暂时无法更新报名，请稍后再试');
  return value;
}

function revision(data: Sheet | Preview) {
  return 'preview' in data ? data.preview.revision : data.revision;
}

// Callers remount on sheet/identity changes. Stale GETs must not undo a POST,
// and failed writes keep the visible form and the last readable snapshot.
export function useLive<T extends Sheet | Preview>(url: string, initial?: T, headers?: Record<string, string>) {
  const [data, setData] = useState(initial);
  const [error, setError] = useState('');
  const [offline, setOffline] = useState('');
  const lock = useRef(false);
  const [busy, setBusy] = useState(false);
  const refresh = useRef<() => void>(() => {});
  const apply = (next: T) => setData(old => {
    if (old && revision(old) > revision(next)) return old;
    return next;
  });
  useEffect(() => {
    let controller: AbortController | undefined;
    const load = async () => {
      if (lock.current || document.hidden || controller) return;
      const current = new AbortController();
      controller = current;
      try {
        const next = await request<T>(url, undefined, headers, current.signal);
        if (!current.signal.aborted) { apply(next); setOffline(''); }
      } catch (err) {
        if (!current.signal.aborted) setOffline(err instanceof TypeError ? '连接中断，正在重试…' : (err as Error).message);
      } finally {
        controller = undefined;
      }
    };
    refresh.current = load;
    void load();
    const timer = window.setInterval(load, 2000);
    window.addEventListener('focus', load);
    document.addEventListener('visibilitychange', load);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener('focus', load);
      document.removeEventListener('visibilitychange', load);
      controller?.abort();
    };
  }, [url, headers]);

  async function post(change: T extends Sheet ? Management : ResponseAction, version?: number) {
    if (!data || lock.current) return;
    lock.current = true;
    setBusy(true);
    setError('');
    try {
      const next = await request<T>(url, { revision: version ?? revision(data), change }, headers);
      apply(next);
      setOffline('');
      return next;
    } catch (err) {
      setError(err instanceof TypeError ? '网络不稳定，正在核对最新报名' : (err as Error).message);
    } finally {
      lock.current = false;
      setBusy(false);
      refresh.current();
    }
  }

  return { data, post, busy, error: offline || error, clearError: () => setError('') };
}
