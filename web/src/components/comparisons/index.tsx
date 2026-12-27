import { useEffect, useRef, useState } from 'react';
import { ArrowLeft, ChevronRight, Columns2, History, Play, Plus, X } from 'lucide-react';
import {
  type Brief, type Comparison, type Summary, getComparison, listComparisons, startComparison,
} from '../../api/comparisons';
import { Modal } from '../WorkspaceShell';
import { useDialogGuard } from '../useDialogGuard';
import { Board } from './Board';
import './comparisons.css';

const labels = { open: '还没选', discarded: '已放弃', chosen: '已有草稿' };

interface Props {
  prompt?: string;
  onClose: () => void;
  onPrepare: (draft: string) => void;
}

function newId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, '0')).join('');
}

export default function Comparisons({ prompt, onClose, onPrepare }: Props) {
  const [page, setPage] = useState<'board' | 'history' | 'new'>(prompt === undefined ? 'board' : 'new');
  const [current, setCurrent] = useState<Comparison>();
  const [history, setHistory] = useState<Summary[]>([]);
  const [busy, setBusy] = useState(prompt === undefined);
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState('');
  const [firstId] = useState(newId);
  const pending = useRef<{ key: string; id: string } | null>(null);
  const canLeave = useDialogGuard(busy, dirty, '还有没生成的修改，确定放弃这些输入吗？', onClose);
  const heading = useRef<HTMLHeadingElement>(null);
  const title = page === 'new' ? '新建对照' : page === 'history' ? '对照记录' : '双版对照';

  function show(pair: Comparison) {
    setCurrent(pair);
    setDirty(false);
    setPage('board');
    setError('');
    pending.current = null;
  }

  async function load(task: () => Promise<void>, signal?: AbortSignal) {
    setBusy(true);
    setError('');
    try {
      await task();
    } catch (e) {
      if (!signal?.aborted) setError(e instanceof Error ? e.message : '操作失败，请重试');
    } finally {
      if (!signal?.aborted) setBusy(false);
    }
  }

  function openLatest(signal?: AbortSignal) {
    void load(async () => {
      const latest = (await listComparisons(signal))[0];
      const pair = latest ? await getComparison(latest.id, signal) : await startComparison(firstId, undefined, signal);
      if (!signal?.aborted) show(pair);
    }, signal);
  }

  useEffect(() => {
    if (prompt !== undefined) return;
    const controller = new AbortController();
    openLatest(controller.signal);
    return () => controller.abort();
  }, [prompt]);

  useEffect(() => {
    heading.current?.closest('dialog')?.scrollTo(0, 0);
    heading.current?.focus({ preventScroll: true });
  }, [page, current?.id]);

  function create(brief?: Brief) {
    const key = JSON.stringify(brief ?? null);
    if (pending.current?.key !== key) pending.current = { id: newId(), key };
    const id = pending.current.id;
    void load(async () => show(await startComparison(id, brief)));
  }

  function navigate(next: typeof page) {
    if (!canLeave()) return;
    setError('');
    setDirty(false);
    setPage(next);
    if (next === 'history') void load(async () => setHistory(await listComparisons()));
  }

  function close() {
    if (canLeave()) onClose();
  }

  return <Modal label="双版对照" className={'comparisons' + (current && page === 'board' ? ' has-board' : '')} onClose={close}>
    <header className="modal-head">
      {page !== 'board' && current && <button className="icon-btn" aria-label="返回对照" onClick={() => navigate('board')}><ArrowLeft /></button>}
      <h2 ref={heading} tabIndex={-1}><Columns2 size={19} />{title}</h2>
      {page === 'board' && current?.demo && <span className="pair-demo">本地演练</span>}
      <div className="pair-nav">
        {page !== 'history' && <button className="action" disabled={busy} onClick={() => navigate('history')}><History />记录</button>}
        {page !== 'new' && <button className="action" disabled={busy} onClick={() => navigate('new')}><Plus />新对照</button>}
        <button className="icon-btn" aria-label="关闭双版对照" disabled={busy} onClick={close}><X /></button>
      </div>
    </header>
    {busy && (!current || page !== 'board') && <p className="pair-info" role="status">正在载入…</p>}
    {error && <div className="pair-info" role="alert">{error}
      {!current && page === 'board' && <button className="action" onClick={() => openLatest()}>重试</button>}
    </div>}
    {page === 'history' && <div className="pair-list">
      <button className="action" disabled={busy} onClick={() => create()}><Play />重新载入双版示例</button>
      {history.map(row => <button key={row.id} disabled={busy} onClick={() => void load(async () => show(await getComparison(row.id)))}>
        <span>{row.prompt}
          <small>{row.demo ? '本地演练' : '自建'} · {new Date(row.updated_at).toLocaleString('zh-CN')}</small>
        </span>
        <span>{labels[row.status]}</span><ChevronRight size={16} />
      </button>)}
      {!busy && !history.length && <p className="pair-info">还没有对照记录。</p>}
    </div>}
    {page === 'new' && <Create prompt={prompt ?? ''} busy={busy} onDirty={setDirty}
      onSample={() => { if (canLeave()) create(); }} onCreate={create} />}
    {page === 'board' && current && <Board key={current.id} pair={current} busy={busy} setBusy={setBusy}
      onDirty={setDirty} onChange={setCurrent} onPrepare={onPrepare} onSample={() => create()} />}
  </Modal>;
}

const optional = [
  ['page', '页面名称', '导出记录', 32], ['item', '第一条记录', '销售明细.xlsx', 72],
  ['headline', '提示标题', '导出失败', 48], ['action', '按钮文字', '重试', 16],
  ['reason_a', 'A 版原因', '网络连接超时，请稍后重试。', 96], ['reason_b', 'B 版原因', '连接超时', 96],
] as const;

function Create({ prompt, busy, onDirty, onSample, onCreate }: {
  prompt: string; busy: boolean; onDirty: (dirty: boolean) => void;
  onSample: () => void; onCreate: (brief: Brief) => void;
}) {
  const [brief, setBrief] = useState<Brief>({ prompt: prompt.replace(/\s+/g, ' ') });
  function edit(next: Brief) {
    setBrief(next);
    onDirty(true);
  }
  return <form className="pair-create" inert={busy} onSubmit={e => { e.preventDefault(); if (!busy) onCreate(brief); }}>
    <p>对比列表里的页顶提醒和行内操作。两版用同一组样例，只在本机生成，不会派工或开 PR。</p>
    <label>想对比什么？
      <textarea rows={3} required maxLength={240} placeholder="例如，上传失败时，怎么让人一眼看见重试入口？"
        value={brief.prompt} onChange={e => edit({ ...brief, prompt: e.target.value.replace(/[\r\n]/g, ' ') })} />
    </label>
    <p>可以试试导出、上传、同步或支付失败。其他场景可以自己填样例和提示。</p>
    <details>
      <summary>自定义样例和文案</summary>
      <div className="pair-fields">
        {optional.map(([key, label, hint, max]) => <label key={key}>{label}
          <input placeholder={'例如 ' + hint} value={brief[key] ?? ''} maxLength={max} onChange={e => edit({ ...brief, [key]: e.target.value })} />
        </label>)}
      </div>
    </details>
    {brief.prompt.length > 240 && <p role="alert">请把需求缩短到 240 字以内。</p>}
    <footer>
      <button type="button" disabled={busy} className="action" onClick={onSample}><Play />载入双版示例</button>
      <button className="primary" disabled={busy || !brief.prompt.trim() || brief.prompt.length > 240}>生成两版</button>
    </footer>
  </form>;
}
