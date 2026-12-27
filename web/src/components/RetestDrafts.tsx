import { useEffect, useRef, useState } from 'react';
import { ArrowRight, Check, ClipboardCheck, Copy, FilePenLine, GitMerge, Pause, Repeat2, X } from 'lucide-react';
import { examples, fields, initialPattern, insertField, preview, readBook, repositories, saveDraft, saveFormat,
  type Draft, type RetestBook, type RetestIndex, type Target } from '../api/retest';
import { usePolling } from '../api/usePolling';

const primary = 'inline-flex min-h-10 items-center justify-center gap-1.5 rounded-lg bg-indigo-600 px-3 text-sm font-medium text-white hover:bg-indigo-500';
const action = 'inline-flex min-h-10 items-center justify-center gap-1.5 rounded-lg border border-slate-700 px-3 text-sm text-slate-200 hover:bg-slate-800';
const select = 'min-h-10 min-w-0 max-w-full truncate rounded-lg border border-slate-700 bg-[#0a0f1c] px-2 text-sm text-slate-100';
const input = 'block w-full resize-y rounded-xl border border-slate-700 bg-[#090e1a] p-3 text-sm leading-6 text-slate-100 focus:border-indigo-400 focus:outline-none';
const demo: RetestBook = { repo: '', format: null, drafts: [], sources: [] };

interface Props {
  index: RetestIndex;
  target?: Target;
  onClose: () => void;
  onRefresh: () => Promise<void>;
}

export default function RetestDialog({ index, target, onClose, onRefresh }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const repos = repositories(index);
  const [repo, setRepo] = useState(target?.repo ?? repos[0] ?? '');
  const [busy, setBusy] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [reload, setReload] = useState(0);
  const mayLeave = () => !busy && (!repo || !dirty || window.confirm('还有未保存的修改，放弃这些文字吗？'));

  useEffect(() => {
    const el = dialog.current!;
    el.showModal();
    return () => el.close();
  }, []);

  return (
    <dialog ref={dialog} aria-labelledby="retest-title" onCancel={e => { e.preventDefault(); if (mayLeave()) onClose(); }}
      className="fixed inset-0 m-auto max-h-[94dvh] w-[min(95vw,880px)] overflow-y-auto rounded-2xl border border-slate-700 bg-[#101625] text-slate-100 shadow-2xl backdrop:bg-black/75">
      <div className="sticky top-0 z-10 flex items-center gap-3 border-b border-slate-800 bg-[#101625] px-4 py-3 sm:px-6">
        <div className="rounded-xl bg-teal-400/10 p-2 text-teal-300"><ClipboardCheck className="size-5" /></div>
        <div className="min-w-0 flex-1">
          <h2 id="retest-title" className="font-semibold">复测草稿</h2>
          <p className="text-xs leading-5 text-slate-400">PR 合并后按样稿写，只在工作台可见。</p>
        </div>
        <button type="button" aria-label="关闭复测草稿" disabled={busy} onClick={() => { if (mayLeave()) onClose(); }}
          className="rounded-lg p-2.5 text-slate-300 hover:bg-slate-800"><X className="size-5" /></button>
      </div>
      <div className="space-y-4 p-4 sm:p-6">
        {repos.length > 0 && (
          <label className="flex items-center gap-3 text-sm text-slate-300">
            <span className="shrink-0">适用仓库</span>
            <select className={select + ' flex-1'} value={repo} disabled={busy} onChange={e => {
              if (mayLeave()) { setDirty(false); setRepo(e.target.value); }
            }}>
              {repos.map(key => <option key={key} value={key}>{key}{index.repos[key].pending ? ` · ${index.repos[key].pending} 份待核对` : ''}</option>)}
              <option value="">示例演练 · 不保存</option>
            </select>
          </label>
        )}
        <LoadBook key={repo + ':' + reload} repo={repo} status={index.repos[repo]}
          target={!reload && target?.repo === repo ? target : undefined} busy={busy} setBusy={setBusy}
          onDirty={setDirty} onRefresh={onRefresh} onReload={() => {
            if (mayLeave()) { setDirty(false); setReload(n => n + 1); }
          }} />
      </div>
    </dialog>
  );
}

interface BookProps {
  status?: RetestIndex['repos'][string];
  onReload: () => void;
  target?: Target;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  onDirty: (dirty: boolean) => void;
  onRefresh: () => Promise<void>;
}

// Reload only on explicit navigation. Background overview polls may announce
// a new draft but must never replace the operator's text or version.
function LoadBook({ repo, ...props }: BookProps & { repo: string }) {
  const { data, error, refresh } = usePolling(repo || null, readBook, false);
  if (error) return <p role="alert" className="text-sm text-amber-200">
    {error} <button type="button" className="underline" onClick={() => void refresh()}>重试</button>
  </p>;
  if (repo && !data) return <p role="status" className="text-sm text-slate-400">正在读取复测稿…</p>;
  return <Book {...props} data={data ?? demo} />;
}

function Book({ data, target, busy, setBusy, onDirty, onRefresh, status, onReload }: BookProps & { data: RetestBook }) {
  const { repo } = data;
  const samples = [...data.sources, ...examples];
  const [format, setFormat] = useState(data.format);
  const [pattern, setPattern] = useState(data.format?.pattern ?? initialPattern);
  const [drafts, setDrafts] = useState(data.drafts);
  const [selected, setSelected] = useState(target?.number ?? data.drafts[0]?.number);
  const [sampleIndex, setSampleIndex] = useState(() => Math.max(0, data.sources.findIndex(s => s.number === selected)));
  const sample = samples[sampleIndex];
  const draft = drafts.find(d => d.number === selected);
  const [review, setReview] = useState(!!draft);
  const [body, setBody] = useState(draft?.body ?? '');
  const [notice, setNotice] = useState('');
  const [failure, setFailure] = useState('');
  const feedback = useRef<HTMLParagraphElement>(null);
  const editor = useRef<HTMLTextAreaElement>(null);
  const parts = preview(pattern, sample);
  const enabled = !!format?.enabled;
  const changed = pattern !== (format?.pattern ?? initialPattern);
  const edited = !!draft && draft.body !== body;
  const pending = drafts.filter(d => !d.reviewed);
  const newerFormat = status && status.version > (format?.version ?? 0);
  const newerDraft = status && status.pending > pending.length;
  useEffect(() => { feedback.current?.scrollIntoView({ block: 'nearest' }); }, [notice, failure]);
  useEffect(() => onDirty(changed || edited), [changed, edited, onDirty]);

  function resetNotice() {
    setFailure('');
    setNotice('');
  }

  function openDraft(item: Draft) {
    resetNotice();
    const index = data.sources.findIndex(s => s.number === item.number);
    if (index >= 0) setSampleIndex(index);
    setSelected(item.number);
    setBody(item.body);
    setReview(true);
  }

  function simulate() {
    const next = examples[(sampleIndex + 1) % examples.length];
    const text = preview(pattern, next)?.map(p => p.text).join('');
    if (!text) return;
    const item: Draft = { ...next, body: text, reviewed: false, revision: 0, merged_at: '', format_version: 0 };
    setDrafts([item]);
    openDraft(item);
    setNotice(`模拟合并 #${next.number}，已换成这次的任务和汇报。试着单独改这份稿。`);
  }

  async function persist(task: () => Promise<void>) {
    if (busy) return;
    resetNotice();
    setBusy(true);
    try {
      await task();
      if (repo) void onRefresh();
    } catch (error) {
      setFailure(error instanceof Error ? error.message : '保存失败，请重试');
    } finally {
      setBusy(false);
    }
  }

  function updateFormat(auto: boolean) {
    void persist(async () => {
      const saved = await saveFormat(repo, { pattern, version: format?.version ?? 0, enabled: auto });
      setFormat(saved);
      setNotice(auto ? `已启用 v${saved.version}。下次检测到工单交付的 PR 合并，草稿会出现在交接简报。`
        : `已记住格式 v${saved.version}。自动备稿已关闭，已有草稿保留。`);
    });
  }

  function updateDraft(item: Draft, reviewed: boolean) {
    void persist(async () => {
      const saved = repo ? await saveDraft(repo, item, body, reviewed) : { ...item, body, reviewed };
      setDrafts(list => list.map(d => d.number === saved.number ? saved : d));
      setNotice(!repo ? '演练完成。只改了这份示例，没有保存或发送。' :
        `#${saved.number} ${reviewed ? '已核对' : '已保存，待核对'}。没有发送，也没有改动格式。`);
    });
  }

  return <>
    <div className="flex flex-wrap items-center gap-2 text-xs">
      {drafts.length > 0 && repo && <div className="mr-auto inline-flex gap-1 rounded-xl bg-slate-950/70 p-1">
        <button type="button" disabled={busy} aria-pressed={review}
          className="min-h-9 rounded-lg px-3 text-slate-300 aria-pressed:bg-indigo-500/25 aria-pressed:text-indigo-100"
          onClick={() => { resetNotice(); if (!draft) openDraft(drafts[0]); else setReview(true); }}>
          草稿箱 · {pending.length} 待核对{edited && ' *'}
        </button>
        <button type="button" disabled={busy} aria-pressed={!review}
          className="min-h-9 rounded-lg px-3 text-slate-300 aria-pressed:bg-indigo-500/25 aria-pressed:text-indigo-100"
          onClick={() => { resetNotice(); setReview(false); }}>样稿格式{changed && ' *'}</button>
      </div>}
      <span className={`inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 ${enabled ? 'bg-teal-400/10 text-teal-200' : 'bg-slate-800 text-slate-300'}`}>
        <Repeat2 className="size-3.5" />{!repo ? '本地演练 · 不保存' : format ? `${enabled ? '自动备稿中' : '仅记格式'} · v${format.version}` : '自动备稿未开启'}
      </span>
      {!repo && <span className="text-slate-400">{review ? '这份稿可以单独修改' : '改一遍，试试下次合并的效果'}</span>}
    </div>
    {(newerFormat || newerDraft) && <button type="button" className={action + ' text-teal-200'} disabled={busy} onClick={onReload}>
      {newerFormat ? '格式有更新' : '有新的待核对草稿'}，重新读取 <ArrowRight className="size-4" />
    </button>}
    {review && draft ? <>
      {repo && <select className={select + ' w-full'} aria-label="选择复测草稿" value={draft.number} disabled={busy}
        onChange={e => {
          const next = drafts.find(d => d.number === e.target.value);
          if (next && (!edited || window.confirm('放弃对这份草稿的修改吗？'))) openDraft(next);
        }}>
        {drafts.map(d => <option key={d.number} value={d.number}>{d.reviewed ? '已核对' : '待核对'} · #{d.number} {d.title}</option>)}
      </select>}
      <div className="space-y-2">
        <div className="flex flex-wrap items-center gap-2 text-xs text-slate-300">
          <GitMerge className="size-4 text-teal-300" />
          {repo ? <a className="text-teal-200 hover:underline" href={`https://github.com/${repo}/pull/${draft.number}`} target="_blank" rel="noreferrer">PR #{draft.number} ↗</a>
            : <span>模拟合并 #{draft.number}</span>}
          <span>{draft.ticket_id}</span>
          {repo && <><span>沿用格式 v{draft.format_version}</span><time dateTime={draft.merged_at} className="ml-auto">{new Date(draft.merged_at).toLocaleString('zh-CN')}</time></>}
        </div>
        <textarea className={input} aria-label="这份复测稿" rows={10} disabled={busy} value={body}
          onChange={e => { resetNotice(); setBody(e.target.value); }} />
        <p className="text-xs leading-5 text-slate-400">合并不代表已上线。复制前请核实版本并移除敏感信息。仅修改这一份。</p>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <CopyButton text={body} />
        {!repo && <button type="button" className={action} onClick={() => { resetNotice(); setReview(false); }}>返回改样稿</button>}
        {repo && edited && <button type="button" className={action} disabled={busy || !body.trim()}
          onClick={() => updateDraft(draft, false)}>保存待核对</button>}
        <button type="button" className={primary + ' ml-auto'} disabled={busy || !body.trim() || (!repo && draft.reviewed && !edited)}
          onClick={() => updateDraft(draft, !draft.reviewed || edited)}><Check className="size-4" />
          {!repo ? '模拟核对完成' : draft.reviewed && !edited ? '标回待核对' : '保存并核对完成'}
        </button>
      </div>
    </> : <>
      <div className="grid items-start gap-4 md:grid-cols-2">
        <div className="min-w-0 space-y-2">
          <h3 className="inline-flex min-h-10 items-center gap-2 text-sm font-medium"><FilePenLine className="size-4 text-indigo-300" />每次都这样写</h3>
          <textarea ref={editor} rows={10} className={input} aria-label="复测稿格式" disabled={busy} value={pattern}
            onChange={e => { resetNotice(); setPattern(e.target.value); }} />
          <div className="flex flex-wrap items-center gap-1.5 text-xs">
            <span className="text-slate-400">插入</span>
            {fields.map(field => <button type="button" key={field} disabled={busy} aria-label={'插入' + field}
              className="min-h-10 rounded-lg bg-teal-400/10 px-2.5 text-teal-200 hover:bg-teal-400/20" onClick={() => {
                const el = editor.current!;
                const next = insertField(pattern, field, el.selectionStart, el.selectionEnd);
                resetNotice();
                setPattern(next.pattern);
                el.focus();
                requestAnimationFrame(() => el.setSelectionRange(next.cursor, next.cursor));
              }}>{field}</button>)}
          </div>
          <p className="text-xs leading-5 text-slate-400">双花括号里的字段会替换，其余文字原样保留。请勿写入客户信息。</p>
        </div>
        <div className="min-w-0 space-y-2">
          <div className="flex items-center gap-2 text-sm">
            <span className="shrink-0 font-medium">试用预览</span>
            <select aria-label="预览用的 PR" value={sampleIndex} disabled={busy} className={select + ' flex-1'}
              onChange={e => { setSampleIndex(Number(e.target.value)); resetNotice(); }}>
              {samples.map((s, i) => <option key={i} value={i}>{i < data.sources.length ? '已合并' : '示例'} #{s.number} · {s.title}</option>)}
            </select>
          </div>
          <div aria-label="复测稿预览" className="max-h-[55dvh] min-h-48 md:max-h-80 overflow-y-auto whitespace-pre-wrap break-words rounded-xl border border-teal-400/20 bg-teal-400/5 p-3 text-sm leading-6 text-slate-200 md:min-h-[266px]">
            {parts ? parts.map((part, i) => part.field ? <span className="text-teal-200" key={i}>{part.text}</span> : part.text)
              : <span role="alert" className="text-amber-200">请插入 1 到 12 个完整字段，格式限 1200 字。</span>}
          </div>
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs leading-5 text-slate-400">合并不代表已上线</span>
            <CopyButton text={parts?.map(p => p.text).join('') || ''} />
          </div>
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2 border-t border-slate-800 pt-4">
        {repo ? <>
          <p className="mr-auto basis-full text-xs leading-5 text-slate-400 md:flex-1">本仓库的工单交付 PR 后，检测到合并才备稿。已有草稿不变，内容不会自动发送。</p>
          <button type="button" className={action} disabled={busy || !parts || (!!format && !enabled && !changed)}
            onClick={() => updateFormat(false)}>{enabled && <Pause className="size-4" />}{enabled ? changed ? '保存并暂停' : '暂停自动备稿' : '只记格式'}</button>
          <button type="button" className={primary} disabled={busy || !parts || (enabled && !changed)}
            onClick={() => updateFormat(true)}><Repeat2 className="size-4" />{enabled ? '保存并继续备稿' : '保存并自动备稿'}</button>
        </> : <>
          <p className="mr-auto text-xs leading-5 text-slate-400">监听仓库或关联工单后，即可在这里启用自动备稿。</p>
          <button type="button" className={primary} disabled={!parts} onClick={simulate}>模拟下次合并 <ArrowRight className="size-4" /></button>
        </>}
      </div>
    </>}
    {failure && <p ref={feedback} role="alert" className="scroll-mb-4 text-sm text-amber-200">{failure}</p>}
    {notice && <p ref={feedback} role="status" className="scroll-mb-4 text-sm leading-6 text-teal-200">{notice}</p>}
  </>;
}

function CopyButton({ text }: { text: string }) {
  const [state, setState] = useState('');
  useEffect(() => setState(''), [text]);
  return <button type="button" className={action + ' shrink-0'} disabled={!text.trim()} onClick={async () => {
    try {
      await navigator.clipboard.writeText(text);
      setState('已复制');
    } catch {
      setState('请手动复制');
    }
  }}><Copy className="size-4" />{state || '复制草稿'}</button>;
}
