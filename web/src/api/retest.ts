import { postAction } from './client.ts';
import { fullName } from './preflight.ts';

export interface Target {
  repo: string;
  number: string;
}

export interface RetestIndex {
  repos: Record<string, { version: number; enabled: boolean; pending: number }>;
  targets: Record<string, Target>;
}

export interface Sample extends Target {
  ticket_id: string;
  title: string;
  summary: string;
  origin: string;
}

export interface Format {
  pattern: string;
  version: number;
  enabled: boolean;
}

export interface Draft {
  number: string;
  title: string;
  ticket_id: string;
  merged_at: string;
  format_version: number;
  body: string;
  reviewed: boolean;
  revision: number;
}

export interface RetestBook {
  repo: string;
  format: Format | null;
  sources: Sample[];
  drafts: Draft[];
}

export const initialPattern = `请协助复测「{{任务}}」

1. 确认测试版本包含这次改动。
2. 重试原操作，核对以下变化。
{{汇报}}
3. 回复版本和实际结果，截图请脱敏。

改动 {{PR}}
反馈 {{来源}}`;

export const examples: Sample[] = [
  { repo: 'sample/export', number: '41', ticket_id: '示例 A', title: '导出超时后重复下载',
    summary: '断线后重试两次，下载列表里只保留一份文件。', origin: 'https://github.com/sample/export/issues/18' },
  { repo: 'sample/export', number: '42', ticket_id: '示例 B', title: '手机上看不到重试按钮',
    summary: '在 390 像素宽的下载页，重试按钮和失败原因可以同时看到。', origin: 'https://github.com/sample/export/issues/23' },
];

export const fields = ['任务', '汇报', 'PR', '来源'] as const;
type Field = typeof fields[number];
export type Part = { field?: Field; text: string };

// Mirror Rust's single-pass substitution. A value like "{{来源}}" in a worker
// report is displayed literally. Never send an unsaved format just to preview it.
export function preview(pattern: string, sample: Sample): Part[] | null {
  if (pattern.includes('\0') || [...pattern].length > 1200) return null;
  const values = {
    任务: sample.title, 汇报: sample.summary, 来源: sample.origin,
    PR: `https://github.com/${sample.repo}/pull/${sample.number}`,
  };
  const parts: Part[] = [];
  const segments = pattern.split('{{');
  const start = segments.shift()!;
  if (!segments.length || segments.length > 12 || start.includes('}}')) return null;
  if (start) parts.push({ text: start });
  for (const segment of segments) {
    const [name, text, extra] = segment.split('}}');
    const field = fields.find(key => key === name);
    if (!field || text === undefined || extra !== undefined) return null;
    parts.push({ field, text: values[field] });
    if (text) parts.push({ text });
  }
  return parts;
}

export function insertField(pattern: string, field: Field, start: number, end: number) {
  const token = `{{${field}}}`;
  return { pattern: pattern.slice(0, start) + token + pattern.slice(end), cursor: start + token.length };
}

export function repositories(index: RetestIndex) {
  return Object.keys(index.repos).sort((a, b) => index.repos[b].pending - index.repos[a].pending ||
    Number(index.repos[b].enabled) - Number(index.repos[a].enabled) || a.localeCompare(b));
}

// Both tabs can hold edits at the same time. Compare with the last confirmed
// versions, even when the corresponding tab is hidden.
export function retestEdits(repo: string, format: Format | null, pattern: string, draft: Draft | undefined, body: string) {
  const changed = pattern !== (format?.pattern ?? initialPattern);
  const edited = !!draft && draft.body !== body;
  return { changed, edited, dirty: !!repo && (changed || edited) };
}

function requireRepo(repo: string) {
  if (!fullName(repo) || repo.length > 256 || repo !== repo.toLowerCase()) throw new Error('请选择真实仓库');
}

const prNumber = (value: string) => typeof value === 'string' && /^[1-9]\d*$/.test(value);

export async function readBook(repo: string, signal: AbortSignal): Promise<RetestBook> {
  requireRepo(repo);
  const res = await fetch(`/api/retest?repo=${encodeURIComponent(repo)}`, { signal, cache: 'no-store' });
  const data = await res.json();
  if (!res.ok || data?.ok !== true) throw new Error(data?.error || '无法读取复测稿');
  if (data.repo !== repo || !Array.isArray(data.sources) || !Array.isArray(data.drafts) ||
      data.sources.some((s: Sample) => s.repo !== repo || !prNumber(s.number)) ||
      data.drafts.some((d: Draft) => !prNumber(d.number) || !d.revision || typeof d.body !== 'string')) {
    throw new Error('无法核对草稿来源，请重试');
  }
  return data;
}

export async function saveFormat(repo: string, format: Format) {
  requireRepo(repo);
  if (!preview(format.pattern, examples[0])) throw new Error('请检查格式和替换字段');
  const res = await postAction('/api/retest/format', { repo, format });
  const saved = res.format as Format | undefined;
  if (res.repo !== repo || saved?.pattern !== format.pattern || saved.enabled !== format.enabled ||
      !Number.isInteger(saved.version) || saved.version < 1 || saved.version < format.version) {
    throw new Error('服务未确认此仓库的格式，请重新核对');
  }
  return saved;
}

export async function saveDraft(repo: string, draft: Draft, body: string, reviewed: boolean): Promise<Draft> {
  requireRepo(repo);
  if (!prNumber(draft.number) || !draft.revision || !body.trim() || body.includes('\0') || [...body].length > 6000) {
    throw new Error('请选择真实草稿，填写 1 到 6000 字');
  }
  const edit = { number: draft.number, revision: draft.revision, body, reviewed };
  const res = await postAction('/api/retest/draft', { repo, edit });
  const saved = res.edit as typeof edit | undefined;
  if (res.repo !== repo || saved?.number !== draft.number || saved.body !== body || saved.reviewed !== reviewed ||
      !Number.isInteger(saved.revision) || saved.revision < draft.revision) {
    throw new Error('服务未确认此 PR 的修改，请重新核对');
  }
  return { ...draft, body, reviewed, revision: saved.revision };
}
