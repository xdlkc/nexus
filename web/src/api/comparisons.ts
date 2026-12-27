export type Side = 'A' | 'B';
export type Viewport = 'desktop' | 'mobile';
export type Part = 'page' | 'item' | 'headline' | 'reason' | 'action';
export const parts: Record<Part, string> = {
  page: '页面', item: '第一条记录', headline: '提示标题', reason: '失败原因', action: '操作按钮',
};
export interface Design {
  layout: 'banner' | 'inline';
  reason: string;
  headline: string;
  action: string;
  right: boolean;
  large: boolean;
  filled: boolean;
}
export interface Version {
  design: Design;
  feedback: { note: string; part: Part | null; viewport: Viewport; other_version: number } | null;
}
export type Outcome = { status: 'open' | 'discarded' } |
  { status: 'chosen'; side: Side; version: number; viewport: Viewport; draft: string };
export interface Summary {
  id: string;
  prompt: string;
  demo: boolean;
  status: Outcome['status'];
  updated_at: string;
}
export interface Comparison extends Omit<Summary, 'status'> {
  revision: number;
  template: string;
  last_edited: Side | null;
  sample: { page: string; records: string[] };
  a: Version[];
  b: Version[];
  outcome: Outcome;
}
export interface Brief {
  prompt: string;
  page?: string;
  item?: string;
  headline?: string;
  reason_a?: string;
  reason_b?: string;
  action?: string;
}
export type Change = {kind: 'discard'} | {
  kind: 'choose'; side: Side; version: number; viewport: Viewport;
} | {
  kind: 'revise'; side: Side; version: number; viewport: Viewport;
  note: string; part?: Part; patch: Partial<Design>;
};

export const otherSide = (side: Side) => side === 'A' ? 'B' : 'A';
export const versions = (c: Comparison, side: Side) => side === 'A' ? c.a : c.b;
export const layoutName = (design: Design) => design.layout === 'banner' ? '页顶提醒'
  : design.action === '重试' ? '行内重试' : '行内操作';
export const previewUrl = (id: string, side: Side, version: number) =>
  '/api/comparisons/' + encodeURIComponent(id) + '/' + side + '/' + version;

export class CompareError extends Error {
  constructor(message: string, readonly status: number) { super(message); }
}

async function request<T>(path: string, body?: object, signal?: AbortSignal): Promise<T> {
  const response = await fetch('/api/comparisons' + path, {
    cache: 'no-store', signal, ...(body && {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
    }),
  });
  const result = await response.json().catch(() => null);
  if (!response.ok || !result?.ok) throw new CompareError(result?.error || '无法读取对照，请重试', response.status);
  return result;
}

export const listComparisons = async (signal?: AbortSignal) =>
  (await request<{items: Summary[]}>('', undefined, signal)).items;
export const getComparison = async (id: string, signal?: AbortSignal) =>
  (await request<{comparison: Comparison}>('/' + encodeURIComponent(id), undefined, signal)).comparison;
export const startComparison = async (id: string, brief?: Brief, signal?: AbortSignal) =>
  (await request<{comparison: Comparison}>('', { id, brief }, signal)).comparison;
export const updateComparison = async (c: Comparison, change: Change) =>
  (await request<{comparison: Comparison}>('/' + encodeURIComponent(c.id), { revision: c.revision, change })).comparison;
