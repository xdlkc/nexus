import { memo, useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { ChevronLeft, ChevronRight, GitBranch, RefreshCw, Send, X } from 'lucide-react';
import {
  containsAddition, diffPages, getDiff, isCurrentAddition, selectAddition, sendForRework,
  type DiffFile, type DiffLine, type ReviewDraft,
} from '../api/changes';
import { getCheckpoints, type CheckpointView } from '../api/checkpoints';
import type { ReviewFinding } from '../api/review';
import { usePolling } from '../api/usePolling';
import type { Ticket } from '../types/nexus';
import { CheckpointBar } from './CheckpointBar';
import { EvidenceCard } from './EvidenceCard';

export const emptyReview = { draft: null as ReviewDraft | null, sending: false, sendError: '' };

interface ReviewProps {
  editor: typeof emptyReview;
  update: (patch: Partial<typeof emptyReview> | null) => void;
  ticket: Ticket;
  autoRefresh: boolean;
  onRefresh: () => Promise<void>;
  onNotify: (message: string) => void;
}

export function WorktreeReview({ editor: state, update, ticket, autoRefresh, onRefresh, onNotify }: ReviewProps) {
  const [view, setView] = useState<CheckpointView>(null);
  const isIssue = ticket.origin_thread_key?.startsWith('github:issue:');
  const compare = view === 'staged' ? view : view?.checkpoint.id;
  const readHistory = useCallback((id: string, signal: AbortSignal) =>
    getCheckpoints(id, signal, compare), [compare]);
  const history = usePolling(isIssue ? ticket.id : null, readHistory, autoRefresh);
  const { data: diff, loading: diffLoading, error, refresh } = usePolling(view ? null : ticket.id, getDiff, autoRefresh);
  // Keep the history selector usable during a switch, but never show the
  // previous comparison under the newly selected commit.
  const comparison = history.data?.compare === compare ? history.data?.comparison : null;
  const preview = view ? comparison : diff;
  const loading = view ? !preview && !history.error : diffLoading;
  const { draft, sending, sendError } = state;
  const [page, setPage] = useState<number | null>(null);
  const pages = useMemo(() => diffPages(preview?.files ?? []), [preview]);
  const editor = useRef<HTMLTextAreaElement>(null);
  const assignment = ticket.assignments.at(-1);
  const ownedPrs = ticket.follows?.filter(f => f.own && f.thread_key.startsWith('github:pr:'));
  const wrongAssignment = diff && diff.assignment_id !== assignment?.id;
  const readOnly = wrongAssignment
    ? '派工已变化，请刷新变更后重新选行。'
    : diff?.truncated
    ? '变更超出 128 KiB 预览上限，已截断。当前仅供审阅。'
    : !isIssue
    ? '仅 GitHub Issue 工单支持发回修改。'
    : ticket.ended?.by_person_stop || assignment?.interrupted_by_restart
    ? '执行已停止或中断，当前仅供审阅。'
    : '';
  const current = !!draft && !wrongAssignment && isCurrentAddition(diff, draft.anchor);
  const canSend = current && !!draft?.comment.trim() && !readOnly && !error && !sending;
  const selected = !view && current ? draft.anchor : null;
  // Restore a valid anchor when the diff arrives, until the reader explicitly pages away.
  const index = useMemo(() => {
    if (page !== null) return Math.min(page, pages.length - 1);
    return selected ? Math.max(0, pages.findIndex(files => containsAddition(files, selected))) : 0;
  }, [page, pages, selected]);

  // Keep the memoized patch independent of each keystroke.
  const latestDraft = useRef(draft);
  useLayoutEffect(() => { latestDraft.current = draft; }, [draft]);
  const select = useCallback((path: string, line: number) => {
    if (!diff) return;
    update({ draft: selectAddition(diff, path, line, latestDraft.current), sendError: '' });
    editor.current?.focus();
  }, [diff, update]);

  // A finding can only seed a draft. The human still chooses an addition
  // for general concerns and explicitly submits through the normal rework API.
  const prefillFinding = useCallback((finding: ReviewFinding) => {
    if (!diff) return;
    const next = typeof finding === 'string'
      ? { anchor: null, comment: finding, request_id: '' }
      : { ...selectAddition(diff, finding.path, finding.new_line, null), comment: finding.comment };
    update({ draft: next, sendError: '' });
  }, [diff, update]);

  async function submit() {
    if (!diff || !draft || !canSend) return;
    update({ sending: true, sendError: '' });
    try {
      const remaining = await sendForRework(ticket.id, diff, draft);
      update(remaining ? { draft: remaining, sending: false } : null);
      if (!remaining) {
        onNotify('修改意见已送回原工单，Agent 将在下一轮处理。');
        void onRefresh();
      }
      await refresh();
    } catch (err) {
      update({ sending: false, sendError: err instanceof Error ? err.message : '无法提交修改意见' });
    }
  }

  return (
    <section aria-label="代码变更" className="review-panel flex min-h-0 flex-1 flex-col text-xs">
      <div className="review-side">
        <div className="border-b border-slate-800 px-4 py-3 space-y-2">
          <div className="flex items-center justify-between gap-2">
            <div className="min-w-0 flex items-center gap-1.5 text-slate-200">
              <GitBranch className="w-3.5 h-3.5 text-sky-400" />
              <code className="truncate">agent/{ticket.short_name}</code>
              {preview && <span className="text-slate-400 shrink-0">· {preview.files.length} 个文件</span>}
            </div>
            <button type="button" onClick={() => { void refresh(); void history.refresh(); }} disabled={sending}
              className="inline-flex items-center gap-1 text-sky-300 hover:text-sky-100 cursor-pointer">
              <RefreshCw className="w-3 h-3" /> 刷新
            </button>
          </div>
          {isIssue && <CheckpointBar ticket={ticket} history={history.data} error={history.error}
            view={view} onView={next => { setView(next); setPage(null); }} disabled={sending}
            refresh={history.refresh} onNotify={onNotify} />}
          {diff && !view && (
            <p className="text-[11px] text-slate-400">
              <code title={diff.base_oid}>{diff.base_oid.slice(0, 8)}</code> →{' '}
              <code title={diff.head_oid}>{diff.head_oid.slice(0, 8)}</code> · 含未提交修改
            </p>
          )}
          {!view && error && <p role="alert" className="text-amber-300">无法更新变更。{error}</p>}
          {view && comparison?.truncated && (
            <p className="text-amber-300">
              差异超出 128 KiB 预览上限，已截断。{view !== 'staged' && '恢复时将暂存全部差异。'}
            </p>
          )}
          {diff && !view && !error && (readOnly || diff.files.some(file => file.additions > 0)) && (
            <p className={readOnly ? 'text-amber-300' : 'text-slate-400'}>
              {readOnly || '点击绿色新增行，向 Agent 提交修改意见。'}
            </p>
          )}
          {pages.length > 1 && (
            <nav aria-label="变更分页" className="flex items-center justify-between text-sky-300">
              <button type="button" onClick={() => setPage(index - 1)} disabled={!index}
                className="inline-flex items-center cursor-pointer"><ChevronLeft size={14} /> 上一页</button>
              <span className="text-slate-400">{index + 1} / {pages.length}</span>
              <button type="button" onClick={() => setPage(index + 1)} disabled={index === pages.length - 1}
                className="inline-flex items-center cursor-pointer">下一页 <ChevronRight size={14} /></button>
            </nav>
          )}
        </div>

        {!view && draft && (
          <div className="review-editor border-t border-slate-800 bg-rail p-3 space-y-2">
            <div className="flex items-center justify-between gap-2">
              {loading ? (
                <p className="text-slate-400">正在核对原位置…</p>
              ) : current && draft.anchor ? (
                <code className="truncate text-sky-300">{draft.anchor.path}:{draft.anchor.new_line}</code>
              ) : !draft.request_id ? (
                <p className="text-sky-300">请选择绿色新增行，再发回修改。</p>
              ) : (
                <p role="alert" className="text-amber-300">原位置已失效，草稿已保留。请重新选择新增行。</p>
              )}
              <button type="button" aria-label="取消修改意见" disabled={sending}
                onClick={() => update(null)} className="text-slate-400 hover:text-white cursor-pointer">
                <X className="w-4 h-4" />
              </button>
            </div>
            <textarea ref={editor} autoFocus rows={3} maxLength={4000} disabled={sending}
              aria-label="逐行修改意见" placeholder="说明这一行需要如何修改…"
              value={draft.comment} onChange={e => update({ draft: { ...draft, comment: e.target.value } })}
              className="w-full resize-none rounded-lg border border-slate-700 bg-field p-2.5 text-slate-100 focus:outline-none focus:border-sky-500" />
            {sendError && <p role="alert" className="text-rose-300">{sendError}</p>}
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11px] text-slate-400">发送至 {ticket.id} · 下一轮处理</span>
              <button type="button" title="Send for Rework" onClick={submit} disabled={!canSend}
                className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-600 px-3 py-1.5 font-semibold hover:bg-indigo-500 disabled:opacity-40 cursor-pointer">
                <Send className="w-3.5 h-3.5" /> {sending ? '提交中…' : '发回修改'}
              </button>
            </div>
          </div>
        )}
      </div>
      <div key={index} className="review-patch min-h-0 flex-1 overflow-y-auto p-3 space-y-3">
        {ticket.origin_thread_key?.startsWith('github:issue:') && assignment && ownedPrs?.length === 1 &&
          (!diff || diff.assignment_id === assignment.id) && (
            <EvidenceCard key={`${assignment.id}:${assignment.status}:${ownedPrs[0].thread_key}`}
              ticketId={ticket.id} assignmentId={assignment.id} diffHead={diff?.head_oid} refreshDiff={refresh}
              onUseFinding={view || !diff || draft || readOnly || error || sending ? undefined : prefillFinding} />
          )}
        {loading && <p className="py-8 text-center text-slate-400">正在读取工作区变更…</p>}
        {preview && !preview.files.length && !preview.truncated && (
          <p className="py-8 text-center text-slate-400">{view === 'staged' ? '暂无暂存变更' : view ? '提交内容相同' : '工作区暂无变更'}</p>
        )}
        {preview && <DiffFiles files={pages[index]} truncated={preview.truncated} selected={selected}
          onSelect={view || readOnly || error || sending ? null : select} />}
      </div>
    </section>
  );
}

function linePrefix(line: DiffLine) {
  if (line.old_line === null) return line.new_line === null ? '' : '+';
  return line.new_line === null ? '-' : ' ';
}

// Keep the patch out of the editor's per-keystroke render path.
const DiffFiles = memo(function DiffFiles({ files, truncated, selected, onSelect }: {
  files: DiffFile[];
  truncated: boolean;
  selected: ReviewDraft['anchor'];
  onSelect: ((path: string, line: number) => void) | null;
}) {
  const selectedRow = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    const row = selectedRow.current;
    const patch = row?.closest<HTMLElement>('.review-patch');
    if (!row || !patch) return;
    // Limit scrolling to the patch. scrollIntoView can move the whole drawer
    // when the editor takes focus or a short viewport changes layout.
    const center = () => {
      const line = row.getBoundingClientRect();
      const frame = patch.getBoundingClientRect();
      patch.scrollTop += line.top - frame.top + (line.height - frame.height) / 2;
    };
    center();
    const observer = new ResizeObserver(center);
    observer.observe(patch);
    observer.observe(row);
    return () => observer.disconnect();
  }, [selected, !!onSelect]);

  return files.map(file => (
    <details key={`${file.untracked}:${file.path}`} open className="group rounded-lg border border-slate-800 overflow-hidden">
      <summary className="flex items-center gap-1.5 bg-slate-900 px-2.5 py-2 cursor-pointer">
        <ChevronRight className="w-3.5 h-3.5 shrink-0 text-slate-400 group-open:rotate-90" />
        <code className="flex-1 break-all whitespace-pre-wrap text-slate-200">{file.path}</code>
        {file.untracked || file.binary ? (
          <span className="text-[11px] text-slate-400">{file.binary ? '二进制文件' : '未跟踪'}</span>
        ) : (
          <span className="font-mono text-[11px]">
            <span className="text-emerald-300">+{file.additions}</span>{' '}
            <span className="text-rose-300">−{file.deletions}</span>
          </span>
        )}
      </summary>
      {file.binary || file.untracked || !file.hunks.length ? (
        <p className="px-3 py-2 text-slate-400">
          {file.binary ? '二进制内容无法逐行显示' : file.untracked ? '仅显示文件名' :
            truncated ? '超出预览范围' : '没有文本行变更'}
        </p>
      ) : (
        <div className="overflow-x-auto">
          <div className="min-w-full w-max font-mono whitespace-pre leading-5">
            {file.hunks.map((hunk, i) => (
              <div key={i}>
                <div className="bg-sky-500/10 text-sky-300 px-2">{hunk.header}</div>
                {hunk.lines.map((line, j) => {
                  const prefix = linePrefix(line);
                  const active = selected?.path === file.path && selected.new_line === line.new_line;
                  const style = prefix === '+' ? 'bg-emerald-500/10 text-emerald-200'
                    : prefix === '-' ? 'bg-rose-500/10 text-rose-200' : 'text-slate-300';
                  const row = `w-full grid grid-cols-[5ch_5ch_3ch_1fr] text-left pr-2 ${style}`;
                  const content = <>
                    <span className="text-right text-slate-400 select-none">{line.old_line}</span>
                    <span className="text-right text-slate-400 select-none">{line.new_line}</span>
                    <span className="text-center select-none">{prefix}</span>
                    <span>{line.text}</span>
                  </>;
                  if (prefix === '+' && line.new_line !== null && onSelect) {
                    const number = line.new_line;
                    return (
                      <button key={j} type="button" aria-pressed={active} ref={active ? selectedRow : null}
                        title={`添加修改意见 · ${file.path}:${number}`}
                        onClick={() => onSelect(file.path, number)}
                        className={`${row} cursor-pointer hover:bg-emerald-500/25 aria-pressed:bg-sky-500/25`}>
                        {content}
                      </button>
                    );
                  }
                  return <div key={j} className={row}>{content}</div>;
                })}
              </div>
            ))}
          </div>
        </div>
      )}
    </details>
  ));
});
