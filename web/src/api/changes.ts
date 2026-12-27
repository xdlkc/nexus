export interface DiffLine {
  old_line: number | null;
  new_line: number | null;
  text: string;
}

export interface DiffFile {
  path: string;
  binary: boolean;
  untracked: boolean;
  additions: number;
  deletions: number;
  hunks: { header: string; lines: DiffLine[] }[];
}

export interface DiffSnapshot {
  assignment_id: string;
  base_oid: string;
  head_oid: string;
  revision: string;
  files: DiffFile[];
  truncated: boolean;
}

export interface ReviewDraft {
  anchor: {
    assignment_id: string;
    revision: string;
    path: string;
    new_line: number;
  } | null;
  comment: string;
  request_id: string;
}

export async function getDiff(ticketId: string, signal: AbortSignal): Promise<DiffSnapshot> {
  const response = await fetch(`/api/tickets/${encodeURIComponent(ticketId)}/diff`, {
    signal, cache: 'no-store',
  });
  const data = await response.json();
  if (!response.ok) throw new Error(data.error || `HTTP ${response.status}`);
  return data;
}

// Even a 128 KiB patch can contain tens of thousands of short lines. Split
// large hunks across pages without renumbering or changing the source anchor.
export function diffPages(files: DiffFile[]): DiffFile[][] {
  const pageSize = 500;
  const pages: DiffFile[][] = [[]];
  let remaining = pageSize;
  function startFile(file: DiffFile) {
    if (remaining < 2) {
      pages.push([]);
      remaining = pageSize;
    }
    const part: DiffFile = { ...file, hunks: [] };
    pages[pages.length - 1].push(part);
    remaining--;
    return part;
  }
  for (const file of files) {
    let part = startFile(file);
    for (const hunk of file.hunks) {
      let offset = 0;
      while (offset < hunk.lines.length) {
        if (!remaining) part = startFile(file);
        const lines = hunk.lines.slice(offset, offset + remaining);
        part.hunks.push({ header: hunk.header, lines });
        remaining -= lines.length;
        offset += lines.length;
      }
    }
  }
  return pages;
}

export function selectAddition(
  diff: DiffSnapshot, path: string, new_line: number, previous: ReviewDraft | null,
): ReviewDraft {
  return {
    anchor: { assignment_id: diff.assignment_id, revision: diff.revision, path, new_line },
    comment: previous?.comment ?? '',
    request_id: crypto.getRandomValues(new Uint32Array(4)).join('-'),
  };
}

export function containsAddition(files: DiffFile[], anchor: NonNullable<ReviewDraft['anchor']>) {
  const file = files.find(file => file.path === anchor.path);
  return !!file && !file.untracked && !file.binary && file.hunks.some(hunk =>
    hunk.lines.some(line => line.old_line === null && line.new_line === anchor.new_line)
  );
}

export function isCurrentAddition(diff: DiffSnapshot | null, anchor: ReviewDraft['anchor']): boolean {
  return !!diff && !!anchor && !diff.truncated && diff.revision === anchor.revision &&
    diff.assignment_id === anchor.assignment_id && containsAddition(diff.files, anchor);
}

// Keep the request ID on ambiguous network failures. A conflict needs an
// explicit new selection, even if the same line number still exists.
export async function sendForRework(
  ticketId: string, diff: DiffSnapshot, draft: ReviewDraft,
): Promise<ReviewDraft | null> {
  const comment = draft.comment.trim();
  if (!comment || !isCurrentAddition(diff, draft.anchor)) throw new Error('请重新选择新增行并填写意见');
  const response = await fetch(`/api/tickets/${encodeURIComponent(ticketId)}/rework`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ ...draft.anchor, comment, request_id: draft.request_id }),
  });
  if (response.status === 409) return { ...draft, anchor: null };
  const data = await response.json().catch(() => null);
  if (!response.ok || data?.ok !== true) {
    throw new Error(data?.error || `提交未确认 (HTTP ${response.status})`);
  }
  return null;
}
