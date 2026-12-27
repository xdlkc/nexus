import type {
  AcceptMode,
  IdentityStatusResponse,
  NexusOverview,
  ToolProbe,
  WorkerModelsResponse,
  WorkerTraceResponse,
} from '../types/nexus';

// This validator belongs to one mounted workbench, never to the browser's
// HTTP cache. Keep it paired with the exact snapshot it validates.
export interface OverviewCache {
  snapshot?: { includeTools: boolean; etag: string; value: NexusOverview };
}

export async function getOverview(includeTools: boolean, signal: AbortSignal, cache: OverviewCache = {}): Promise<NexusOverview> {
  const previous = cache.snapshot?.includeTools === includeTools ? cache.snapshot : undefined;
  const res = await fetch(`/api/overview?toolchain=${includeTools}`, {
    signal, cache: 'no-store', headers: previous ? { 'If-None-Match': previous.etag } : undefined,
  });
  if (res.status === 304 && previous) return previous.value;
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  const value = await res.json();
  signal.throwIfAborted();
  const etag = res.headers.get('ETag');
  cache.snapshot = etag ? { includeTools, etag, value } : undefined;
  return value;
}

export async function getToolchain(refresh: boolean, signal: AbortSignal): Promise<ToolProbe[]> {
  const res = await fetch(`/api/toolchain?refresh=${refresh}`, { signal });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json();
}

export async function getWorkerTrace(ticketId: string, signal: AbortSignal): Promise<WorkerTraceResponse> {
  const res = await fetch(`/api/worker/trace?ticket_id=${encodeURIComponent(ticketId)}`, { signal });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  const data: WorkerTraceResponse = await res.json();
  if (!data.ok || data.ticket_id !== ticketId) throw new Error('未找到此工单的轨迹');
  return data;
}

export async function getIdentityStatus(): Promise<IdentityStatusResponse> {
  const res = await fetch('/api/identity/status');
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json();
}

export async function getWorkerModels(): Promise<WorkerModelsResponse> {
  const res = await fetch('/api/worker/models');
  const data = await res.json();
  if (!res.ok) throw new Error(data.error || 'Failed to load harness catalogs');
  return {
    models: data.models || [],
    harnesses: data.harnesses || {},
  };
}

type ActionResult = { ok: true; disposition?: string; [key: string]: unknown };

export async function postAction(url: string, payload: object): Promise<ActionResult> {
  const response = await fetch(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
  const data = await response.json().catch(() => null);
  if (!response.ok || data?.ok !== true) {
    throw new Error(data?.error || (response.ok ? '服务未确认操作结果' : `HTTP ${response.status}`));
  }
  if (data.disposition === 'FilteredOut' || data.disposition === 'Duplicate') {
    throw new Error(data.disposition === 'FilteredOut' ? '当前准入规则未接收消息' : '消息重复，未再次派发');
  }
  return data;
}

export async function setAcceptMode(accept_mode: AcceptMode): Promise<void> {
  await postAction('/api/settings/accept-mode', { accept_mode });
}

export async function dispatchSimulatedChat(
  text: string,
  options?: { thread_key?: string; repo?: string }
): Promise<void> {
  await postAction('/api/chat/simulate', { text, ...options });
}

export async function sendWorkspaceMessage(params: {
  text: string;
  threadKey?: string;
  repo?: string;
  actorId?: string;
  inlineTarget?: {
    harness?: string;
    provider?: string;
    model?: string;
    think_effort?: string;
  } | null;
}): Promise<{ ok: boolean; disposition?: string; thread_key: string }> {
  const ts = Date.now();
  const rand = Math.random().toString(36).slice(2, 6);
  const msgId = `web_${ts}_${rand}`;
  const threadKey =
    params.threadKey && params.threadKey.trim()
      ? params.threadKey.trim()
      : params.repo && params.repo.trim()
      ? `web:repo:${params.repo.trim()}:${msgId}`
      : `web:general:${msgId}`;

  const inlineTarget =
    params.inlineTarget &&
    (params.inlineTarget.harness ||
      params.inlineTarget.provider ||
      params.inlineTarget.model ||
      params.inlineTarget.think_effort)
      ? {
          harness: params.inlineTarget.harness || null,
          provider: params.inlineTarget.provider || null,
          model: params.inlineTarget.model || null,
          think_effort: params.inlineTarget.think_effort || null,
        }
      : null;

  const trigger = {
    id: `web-trig-${ts}-${rand}`,
    source_id: 'web-workspace',
    source_kind: 'slack',
    external_id: msgId,
    thread_key: threadKey,
    actor_id: params.actorId?.trim() || 'xdlkc',
    actor_is_bot: false,
    addressed_agent: true,
    text: params.text,
    reply_to_trigger_id: null,
    inline_target: inlineTarget,
    reply_channel: {
      kind: 'generic_im',
      source_id: 'web-workspace',
      source_kind: 'slack',
      conversation_id: params.repo?.trim() || 'general',
      thread_id: threadKey,
    },
    at: new Date(ts).toISOString(),
    meta: params.repo?.trim() ? { repo: params.repo.trim(), origin: 'web-workspace' } : { origin: 'web-workspace' },
  };

  const data = await postAction('/api/triggers', trigger);
  return { ...data, thread_key: threadKey };
}

export async function stopTicket(ticket_id: string, reason = '管理控制台手动终止工单'): Promise<void> {
  await postAction('/api/tickets/stop', { ticket_id, reason });
}

export async function switchWorkerTarget(payload: {
  ticket_id: string;
  harness: string;
  provider: string;
  model: string;
  think_effort: string;
  reason: string;
}): Promise<void> {
  await postAction('/api/worker/switch-target', payload);
}

export async function saveMemoryContent(content: string): Promise<void> {
  await postAction('/api/memory', { content });
}

export async function updateSystemConfig(payload: Record<string, unknown>): Promise<void> {
  await postAction('/api/config', payload);
}

export async function testJevTriage(text: string): Promise<Record<string, unknown>> {
  return postAction('/api/jev/test', { text });
}
