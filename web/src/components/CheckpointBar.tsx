import { useState } from 'react';
import { History, RotateCcw } from 'lucide-react';
import {
  restoreBlockReason, restoreCheckpoint, saveCheckpoint, selectCheckpoint,
  type CheckpointHistory, type CheckpointView,
} from '../api/checkpoints';
import type { Ticket } from '../types/nexus';

interface Props {
  ticket: Ticket;
  history: CheckpointHistory | null;
  view: CheckpointView;
  error: string | null;
  disabled: boolean;
  onView: (view: CheckpointView) => void;
  refresh: () => Promise<void>;
  onNotify: (message: string) => void;
}

const button = 'shrink-0 inline-flex items-center gap-1 rounded-md border px-2 py-1 cursor-pointer disabled:cursor-default disabled:opacity-40';

export function CheckpointBar({ ticket, history, view, error, disabled, onView, refresh, onNotify }: Props) {
  const [description, setDescription] = useState('');
  const [editing, setEditing] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState('');
  const selected = view === 'staged' ? null : view;
  const latest = ticket.assignments.at(-1);
  const blocked = selected && history ? restoreBlockReason(ticket, history, selected) : '';
  const stale = selected && history && (selected.expected_head !== history.head_oid ||
    selected.assignment_id !== history.assignment_id);
  const canSave = !disabled && !busy && !error && history?.can_save && history.clean &&
    latest?.id === history.assignment_id && latest.status !== 'running' &&
    !latest.interrupted_by_restart && !ticket.ended?.by_person_stop;
  const canRestore = !disabled && !busy && !error && !!history && !!selected && !blocked;

  function choose(id: string) {
    setFailure('');
    setConfirming(false);
    setEditing(false);
    onView(history ? selectCheckpoint(history, id) : null);
  }

  async function save() {
    if (!history || !canSave || !description.trim()) return;
    setBusy(true);
    setFailure('');
    try {
      await saveCheckpoint(history, description);
      setEditing(false);
      setDescription('');
      onNotify('已保存当前 HEAD，保留最近 10 个检查点。');
    } catch (err) {
      setFailure(err instanceof Error ? err.message : '保存失败');
    } finally {
      await refresh();
      setBusy(false);
    }
  }

  async function restore() {
    if (!history || !selected || !canRestore || !confirming) return;
    setBusy(true);
    setFailure('');
    try {
      await restoreCheckpoint(ticket, history, selected);
      onView('staged');
      onNotify('恢复的变更已暂存，HEAD 和远程 PR 保持不变。');
    } catch (err) {
      setFailure(err instanceof Error ? err.message : '恢复未确认，请检查暂存区');
      onView(null);
    } finally {
      setConfirming(false);
      setBusy(false);
    }
  }

  return (
    <section aria-label="检查点历史" className="space-y-2 rounded-lg border border-slate-800 bg-slate-900/50 p-2">
      <div className="flex items-center gap-2">
        <History size={14} className="shrink-0 text-sky-300" />
        <select aria-label="选择检查点" disabled={busy || disabled || !history}
          value={view === 'staged' ? view : selected?.checkpoint.id ?? ''}
          onChange={event => choose(event.target.value)}
          className="min-w-0 flex-1 truncate rounded-md border border-slate-700 bg-[#0c101a] p-1 text-slate-200">
          <option value="">工作区变更 · {history?.checkpoints.length ?? 0} 个检查点</option>
          <option value="staged">暂存区变更</option>
          {history?.checkpoints.map(item => (
            <option key={item.id} value={item.id}>
              {item.commit_oid.slice(0, 8)} · {item.description} · {new Date(item.created_at).toLocaleString()}
            </option>
          ))}
        </select>
        {selected ? (
          <button type="button" disabled={!canRestore || confirming} onClick={() => setConfirming(true)}
            className={`${button} border-amber-500/40 text-amber-200`}>
            <RotateCcw size={12} /> 恢复
          </button>
        ) : !view && !editing && (
          <button type="button" disabled={!canSave} onClick={() => setEditing(true)}
            className={`${button} border-sky-500/40 text-sky-200`}>保存检查点</button>
        )}
      </div>
      {history && view && (
        <p className="text-slate-300">
          <code title={history.head_oid}>HEAD {history.head_oid.slice(0, 8)}</code> →{' '}
          {selected ? <><code title={selected.checkpoint.commit_oid}>{selected.checkpoint.commit_oid.slice(0, 8)}</code> · 恢复预览</> : '暂存区'}
        </p>
      )}
      {editing && (
        <form className="flex items-center gap-2" onSubmit={event => { event.preventDefault(); void save(); }}>
          <input autoFocus aria-label="检查点说明" maxLength={200} value={description} disabled={busy}
            placeholder={`为 HEAD ${history?.head_oid.slice(0, 8)} 添加说明`}
            onChange={event => setDescription(event.target.value)}
            className="min-w-0 flex-1 rounded-md border border-slate-700 bg-[#070a10] p-1.5 text-slate-100" />
          <button type="button" disabled={busy} onClick={() => setEditing(false)} className="text-slate-400">取消</button>
          <button disabled={!canSave || !description.trim()} className={`${button} border-sky-500/40 text-sky-200`}>
            {busy ? '保存中…' : '保存'}
          </button>
        </form>
      )}
      {confirming && selected && !stale && (
        <div className="space-y-2 text-amber-200" role="group" aria-label="确认恢复检查点">
          <p>将检查点 {selected.checkpoint.commit_oid.slice(0, 8)} 的全部差异写入工作区并暂存。不会创建提交、移动 HEAD 或更新远程 PR。</p>
          <div className="flex justify-end gap-3">
            <button type="button" disabled={busy} onClick={() => setConfirming(false)} className="text-slate-300">取消</button>
            <button type="button" disabled={!canRestore} onClick={restore}
              className={`${button} border-amber-500/40 bg-amber-500/10`}>
              {busy ? '恢复中…' : '确认恢复并暂存'}
            </button>
          </div>
        </div>
      )}
      {!view && history && !history.clean && <p className="text-slate-400">请在工作区干净时保存检查点。</p>}
      {(failure || error || blocked) && (
        <p role="alert" className="text-amber-300">
          {failure || error || blocked}
          {selected && stale && !error && (
            <button type="button" disabled={busy || disabled} onClick={() => choose(selected.checkpoint.id)}
              className="ml-1 text-sky-300 underline">重新比较</button>
          )}
        </p>
      )}
    </section>
  );
}
