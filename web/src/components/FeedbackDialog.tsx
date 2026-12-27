import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { ArrowLeft, ChevronDown, FlaskConical, MessageCircle, MessagesSquare, Plus, RotateCcw, Search, X } from 'lucide-react';
import {
  createFeedback, examples, feedbackId, listFeedback, readFeedback, rehearse, stages, summary, updateFeedback,
  type Action, type Detail, type Report, type Summary,
} from '../api/feedback';
import { usePolling } from '../api/usePolling';
import type { BriefRow } from '../api/briefing';
import type { NexusOverview } from '../types/nexus';
import { FeedbackDetail, ReportForm } from './FeedbackDetail';
import { Modal } from './WorkspaceShell';
import { useDialogGuard } from './useDialogGuard';
import './feedback.css';

interface Props {
  overview: NexusOverview;
  initial?: BriefRow;
  onClose: () => void;
  onThread: (id: string) => void;
  onRefresh: () => Promise<void>;
}

function fromTicket(overview: NexusOverview, row?: BriefRow): Report {
  const trigger = row?.ticket?.origin_trigger_id && overview.state.triggers[row.ticket.origin_trigger_id];
  return {
    ticket_id: row?.key ?? null,
    origin_id: trigger && !trigger.actor_is_bot && ['feishu', 'dingtalk', 'github'].includes(trigger.source_kind)
      ? trigger.id : null,
    origin: row ? [row.sourceLabel, trigger && trigger.actor_id].filter(Boolean).join(' · ') : '',
    quote: (trigger && trigger.text) || row?.title || '',
  };
}

export default function FeedbackDialog({ overview, initial, onClose, onThread, onRefresh }: Props) {
  const { data, error: listError, refresh } = usePolling(String(overview.feedback?.revision ?? 0), listFeedback, false);
  const [selected, setSelected] = useState<Detail>();
  const [practice, setPractice] = useState(examples);
  const [samples, setSamples] = useState<Detail[]>([]);
  const [creating, setCreating] = useState<{ id: string; report: Report }>();
  // Reloading the same ID after a ticket change must reset its editor, too.
  const [editor, setEditor] = useState(0);
  const [choosing, setChoosing] = useState(false);
  const [query, setQuery] = useState('');
  const [busy, setBusy] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const opened = useRef(false);
  const body = useRef<HTMLDivElement>(null);
  const demo = !!selected?.sample && !creating;
  const current = selected?.item;
  const ticket = current?.report.ticket_id;
  const stale = !demo && !creating && current && (
    data?.some(row => row.id === current.id && row.revision > current.revision) ||
    (ticket && (overview.briefing?.[ticket]?.revision ?? null) !== selected?.delivery?.revision)
  );
  const canLeave = useDialogGuard(busy, dirty, '还有未保存的回访内容，确定放弃吗？', onClose);
  const close = () => { if (canLeave()) onClose(); };

  function show(detail: Detail, message = '') {
    setSelected(detail);
    setEditor(key => key + 1);
    setCreating(undefined);
    setDirty(false);
    setChoosing(false);
    setNotice(message);
    setError('');
    setQuery('');
  }

  async function run(work: () => Promise<void>) {
    if (busy) return;
    setBusy(true);
    setError('');
    setNotice('');
    try {
      await work();
    } catch (e) {
      setChoosing(false);
      setError(e instanceof Error ? e.message : '操作失败，请重试');
      void refresh();
      void onRefresh();
    } finally {
      setBusy(false);
    }
  }

  function startDemo() {
    if (!canLeave()) return;
    void run(async () => {
      const details = await rehearse(examples);
      setPractice(examples);
      setSamples(details);
      show(details[0]);
    });
  }

  function load(id: string) {
    if (!canLeave()) return;
    const sample = samples.find(d => d.item.id === id);
    if (sample) show(sample);
    else void run(async () => show(await readFeedback(id)));
  }

  function startNew(row?: BriefRow) {
    if (!canLeave()) return;
    opened.current = true;
    setCreating({ id: feedbackId(), report: fromTicket(overview, row) });
    setDirty(false);
    setChoosing(false);
    setNotice('');
    setError('');
    setQuery('');
  }

  useEffect(() => {
    if (opened.current || !data || creating) return;
    opened.current = true;
    const existing = initial ? data.find(d => d.ticket_id === initial.key) : data[0];
    if (existing) load(existing.id);
    else if (initial) startNew(initial);
    else startDemo();
  }, [data]);

  useLayoutEffect(() => { body.current?.scrollTo({ top: 0 }); }, [creating, current?.id, current?.revision, choosing, error, stale]);

  function saveNew(report: Report) {
    if (!creating) return;
    void run(async () => {
      show(await createFeedback(creating.id, report), '已记录反馈。');
      void onRefresh();
    });
  }

  function act(action: Action) {
    if (!selected || stale) return;
    void run(async () => {
      if (selected.sample) {
        const next = practice.map(p => p.id === selected.item.id ? { ...p, actions: [...p.actions, action] } : p);
        const details = await rehearse(next);
        setPractice(next);
        setSamples(details);
        show(details.find(d => d.item.id === selected.item.id)!);
      } else {
        const detail = await updateFeedback(selected, action);
        show(detail, action.kind === 'save' ? '已保存回访稿。' : '');
        void onRefresh();
      }
    });
  }

  const live = data ?? [];
  const items = demo ? samples.map(summary) : live;
  const entries = items.filter(i => [i.origin, i.excerpt, i.ticket_id, stages[i.stage][0]].join(' ').toLowerCase().includes(query.trim().toLowerCase()));
  const back = () => {
    if (selected && canLeave()) show(selected);
    else if (!selected) close();
  };

  return <Modal className="feedback" label="反馈回访" onClose={close}>
    <header className="modal-head">
      <h2><MessagesSquare />反馈回访</h2>
      {demo && <span className="fb-demo"><FlaskConical />演练</span>}
      {creating
        ? <button type="button" className="action ml-auto" onClick={back}><ArrowLeft />返回</button>
        : <button type="button" className="action ml-auto" disabled={busy} onClick={() => startNew(!demo && initial?.key === ticket ? initial : undefined)}><Plus />记一条</button>}
      <button type="button" className="icon-btn" disabled={busy} aria-label="关闭反馈回访" onClick={close}><X /></button>
    </header>
    <div className="fb-layout" data-choosing={choosing}>
      <aside aria-label="回访名单">
        <div className="fb-list-title">
          <strong>{demo ? '示例反馈' : '我的反馈'}</strong>
          <span>{items.filter(i => i.stage !== 'resolved').length} 条待跟进</span>
          <button type="button" className="icon-btn fb-narrow" aria-label="收起名单" onClick={() => setChoosing(false)}><X /></button>
        </div>
        {(items.length > 4 || query) && <label className="fb-search"><Search />
          <input aria-label="查找反馈" placeholder="来源、工单或状态" value={query} onChange={e => setQuery(e.target.value)} />
        </label>}
        <div className="fb-list">
          {entries.map(row => <ListItem key={row.id} row={row} active={!creating && current?.id === row.id} disabled={busy} onClick={() => load(row.id)} />)}
          {!entries.length && <p>{query ? '没有找到这条反馈。' : '每个群各记一条，回复和进度分开保存。'}</p>}
        </div>
        {demo && live.length > 0 && <button type="button" className="action" onClick={() => load(live[0].id)}>
          <ArrowLeft />回到我的反馈
        </button>}
        {!creating && <button type="button" className="action fb-try" onClick={startDemo} disabled={busy}>
          {demo ? <><RotateCcw />重新演练</> : <><FlaskConical />试试示例</>}
        </button>}
      </aside>
      <div className="fb-body" ref={body} aria-busy={busy}>
        {!creating && <div className="fb-narrow fb-switch">
          <button type="button" className="action" onClick={() => setChoosing(true)}>
            切换反馈（{items.length}）<ChevronDown />
          </button>
          {demo ? <button type="button" className="action" onClick={startDemo}><RotateCcw />重新演练</button>
            : <button type="button" className="action" onClick={startDemo}><FlaskConical />试试示例</button>}
        </div>}
        {demo && <p className="fb-sandbox"><FlaskConical />示例只在这里演练，不保存、不发消息、不派工。</p>}
        {(error || listError || stale) && <div className="fb-error" role="alert">
          {stale ? '反馈或工单已变化。请先复制你的修改，再重新载入。' : error || listError}
          {!creating && <button type="button" className="action" onClick={() => {
            if (stale && current) load(current.id);
            else if (listError) void refresh();
            else if (!current) { opened.current = false; void refresh(); }
            else load(current.id);
          }}>重新载入</button>}
        </div>}
        {notice && <p role="status" className="fb-notice">{notice}</p>}
        <fieldset disabled={busy} className="min-w-0">
          {creating ? <ReportForm key={creating.id} initial={creating.report} overview={overview}
            onDirty={setDirty} onSave={saveNew} onCancel={back} />
          : selected ? <FeedbackDetail key={editor} detail={selected} overview={overview}
            onDirty={setDirty} mayLeave={canLeave} stale={!!stale} onAction={act}
            onThread={key => { if (canLeave()) onThread(key); }} />
          : !error && !listError && <p role="status">正在读取反馈…</p>}
        </fieldset>
      </div>
    </div>
  </Modal>;
}

function ListItem({ row, active, disabled, onClick }: { row: Summary; active: boolean; disabled: boolean; onClick: () => void }) {
  const [label, tone] = stages[row.stage];
  return <button type="button" aria-pressed={active} disabled={disabled} data-tone={tone} onClick={onClick}>
    <span><MessageCircle /><strong>{row.origin}</strong><small>{label}</small></span>
    <span>{row.excerpt}</span>
  </button>;
}
