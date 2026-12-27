import { useEffect, useRef, useState } from 'react';
import { ArrowRight, ChevronDown, LockKeyhole, Quote, Send, X } from 'lucide-react';
import { askModel, example, isCurrent, lookup, lookups, passages, selectedPassage, type AsideTarget, type Passage, type Turn } from '../api/aside';
import type { BriefRow } from '../api/briefing';
import type { RouterLlmConfig } from '../types/nexus';
import { useDialog } from './useDialog';

type Ask = (target: AsideTarget, opener: HTMLElement) => void;

export function AskButton({ row, onAsk }: { row?: BriefRow; onAsk: Ask }) {
  if (!row || row.kind === 'delivery_error' || (!row.summary && !row.question)) return null;
  return (
    <button type="button" title="选中问题或汇报里的一句话，或打开后点选"
      className="inline-flex min-h-9 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs font-medium text-teal-200 hover:bg-teal-500/10"
      onMouseDown={event => event.preventDefault()}
      onClick={event => {
        const root = event.currentTarget.closest('article, aside')!;
        const passage = selectedPassage(row, root, window.getSelection()) ?? passages(row)[0];
        if (passage) onAsk({ row, passage }, event.currentTarget);
      }}>
      <LockKeyhole className="size-3.5" /> 只问一下
    </button>
  );
}

export interface AsideDraft {
  initialText: string;
  carried: string;
  onReturn: (text: string) => void;
}

interface Props {
  opener: HTMLElement;
  target: AsideTarget;
  current?: BriefRow;
  config: RouterLlmConfig;
  onClose: () => void;
  onDraft: (draft: AsideDraft, opener: HTMLElement) => void;
  onRefresh: () => Promise<void>;
}

const secondary = 'inline-flex min-h-9 items-center justify-center gap-1.5 rounded-lg px-2 text-xs font-medium text-slate-300 hover:bg-slate-800 hover:text-white';
const primary = 'inline-flex min-h-10 items-center justify-center gap-1.5 rounded-lg bg-teal-300 px-3 text-xs font-semibold text-slate-950 hover:bg-teal-200';

export function AsideDialog({ target, current, config, onClose, onDraft, onRefresh, opener }: Props) {
  const { row } = target;
  const demo = row === example;
  const dialog = useDialog(opener);
  const end = useRef<HTMLDivElement>(null);
  const request = useRef<AbortController | null>(null);
  const [passage, setPassage] = useState(target.passage);
  const [choosing, setChoosing] = useState(false);
  const [turns, setTurns] = useState<(Turn & { edit?: string })[]>([]);
  const [text, setText] = useState('');
  const [pending, setPending] = useState('');
  const [failure, setFailure] = useState('');
  const [originalModel] = useState(config);
  const modelChanged = config.provider !== originalModel.provider || config.model !== originalModel.model;
  const stale = !isCurrent(row, current);
  const tooLong = [...passage.quote].length > 500;
  const canBring = demo || row.can_answer || row.can_follow_up;
  const previous = turns.slice().reverse().find(turn => turn.model);

  useEffect(() => () => request.current?.abort(), []);

  useEffect(() => {
    if (turns.length || pending) end.current?.scrollIntoView({ block: 'end' });
  }, [turns, pending]);

  function choose(next: Passage) {
    if (request.current) return;
    if (passage.source !== next.source || passage.quote !== next.quote) {
      setPassage(next);
      setTurns([]);
      setFailure('');
    }
    setChoosing(false);
  }

  async function submit() {
    const question = text.trim();
    if (stale || modelChanged || !question || request.current || demo) return;
    const controller = new AbortController();
    request.current = controller;
    setChoosing(false);
    setPending(question);
    setFailure('');
    try {
      const reply = await askModel({ row, passage }, config, question, previous, controller.signal);
      if (!controller.signal.aborted) {
        setTurns(t => [...t, reply]);
        setText('');
      }
    } catch (error) {
      if (!controller.signal.aborted) {
        setFailure(error instanceof Error ? error.message : '旁问失败，请重试');
        void onRefresh();
      }
    } finally {
      request.current = null;
      setPending('');
    }
  }

  return (
    <dialog ref={dialog} aria-labelledby="aside-title" onCancel={e => { e.preventDefault(); onClose(); }}
      className="fixed inset-y-0 mr-0 ml-auto h-dvh max-h-dvh w-full max-w-full overflow-hidden border-l border-slate-700 bg-overlay text-slate-100 shadow-2xl backdrop:bg-black/55 sm:w-[480px]">
      <div className="flex h-full flex-col">
        <header className="border-b border-slate-800 px-4 py-3 sm:px-5">
          <div className="flex items-center gap-2">
            <LockKeyhole className="size-4 text-teal-300" />
            <h2 id="aside-title" className="font-semibold">只问一下</h2>
            <span className="text-xs text-slate-400">{demo ? '本地演练' : row.key}</span>
            <button type="button" aria-label="关闭旁问" onClick={onClose} className={secondary + ' ml-auto'}><X className="size-5" /></button>
          </div>
          <p className="mb-1 truncate text-sm text-slate-200" title={row.title}>{row.title}</p>
          <p className="text-xs leading-5 text-slate-400">旁问不会唤醒任务。关闭后清空对话。</p>
          {stale && <p role="alert" className="mt-2 text-sm text-amber-200">简报已变化，请关闭后重选。下方内容仍可复制。</p>}
        </header>

        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-4 py-4 text-sm leading-6 [overflow-wrap:anywhere] sm:px-5">
          <section className="rounded-xl border border-slate-700/80 bg-hover px-3.5 pb-3 pt-1.5">
            <div className="flex items-center gap-2 text-xs text-teal-200">
              <Quote className="size-3.5" /> {passage.source === 'question' ? '待答问题' : '本轮汇报'}
              <button type="button" aria-expanded={choosing} disabled={!!pending} className={secondary + ' ml-auto'}
                onClick={() => setChoosing(!choosing)}>{choosing ? '收起' : '换一句'} <ChevronDown className="size-3.5" /></button>
            </div>
            <blockquote className="max-h-32 overflow-auto whitespace-pre-wrap font-medium text-slate-100">{passage.quote}</blockquote>
            {choosing && <div className="mt-2 space-y-1 border-t border-slate-700 pt-2">
              <p className="text-xs text-slate-400">选一句原文，切换后重新开始旁问。</p>
              {passages(row).map((p, i) => (
                <button key={i} type="button" aria-pressed={p.source === passage.source && p.quote === passage.quote}
                  className="block min-h-10 w-full rounded-lg px-2 py-1.5 text-left text-sm hover:bg-slate-700 aria-pressed:bg-teal-400/10 aria-pressed:text-teal-200"
                  onClick={() => choose(p)}>{p.quote}</button>
              ))}
            </div>}
            {tooLong && <p role="alert" className="text-xs text-amber-200">选段超过 500 字，请点「换一句」缩短选段。</p>}
          </section>
          <div>
            <h3 className="mb-2 text-xs text-slate-400">本机查证 · 不调用模型</h3>
            <div className="flex flex-wrap gap-1.5">
              {lookups.map(q => (
                <button key={q} type="button" className={secondary + ' border border-slate-700'} disabled={!!pending || tooLong || stale}
                  onClick={() => {
                    setFailure('');
                    setChoosing(false);
                    setTurns(t => [...t, lookup({ row, passage }, q)]);
                  }}>{q}</button>
              ))}
            </div>
          </div>
          {!turns.length && !pending && (
            <p className="text-sm text-slate-400">{demo
              ? '试着查「上次怎么定的？」，把决定带回示例工单。演练只在本页进行。'
              : '可先查记录，也可以在下方问模型。选好要带回的一句话后，还能修改再确认。'}</p>
          )}
          <div aria-live="polite" className="space-y-5">
            {turns.map((turn, i) => (
              <section key={i} className="space-y-3">
                <p className="ml-auto w-fit max-w-[90%] whitespace-pre-wrap rounded-xl rounded-br-sm bg-indigo-500/20 px-3 py-2 text-indigo-100">{turn.question}</p>
                <div>
                  <h3 className="mb-1 text-xs font-medium text-teal-200">{turn.model ? '模型解读' : '本机查证'}</h3>
                  <p className="whitespace-pre-wrap">{turn.answer}</p>
                  {turn.evidence && <blockquote className="mt-2 max-h-40 overflow-auto whitespace-pre-wrap border-l-2 border-slate-600 pl-3 text-sm text-slate-300">
                    <span className="mr-2 text-xs text-slate-400">{turn.label}</span>{turn.evidence}
                  </blockquote>}
                  {turn.unknown && <p className="mt-2 whitespace-pre-wrap text-xs leading-5 text-amber-200">{turn.unknown}</p>}
                </div>
                {canBring && <div className="rounded-xl border border-teal-400/20 bg-teal-400/5 p-3">
                  <h3 className="text-xs text-teal-200">{turn.edit === undefined ? '建议带回的文字' : '你的草稿 · 未提交'}</h3>
                  <p className="my-2 whitespace-pre-wrap">{turn.edit ?? turn.draft}</p>
                  <button type="button" disabled={stale || !!pending} className={primary}
                    onClick={event => onDraft({
                      initialText: turn.edit ?? turn.draft,
                      carried: turn.draft,
                      onReturn: text => setTurns(list => list.map(t => t === turn ? { ...t, edit: text } : t)),
                    }, event.currentTarget)}>{turn.edit === undefined ? '带回这一句' : '继续编辑'} <ArrowRight className="size-3.5" /></button>
                  <span className="ml-2 text-xs text-slate-400">先编辑，再确认</span>
                </div>}
              </section>
            ))}
            {pending && <div role="status"><p className="whitespace-pre-wrap text-right text-indigo-200">{pending}</p>正在对照原文…</div>}
          </div>
          <div ref={end} />
        </div>
        {!demo && <form className="space-y-2 border-t border-slate-800 p-4 sm:px-5" onSubmit={e => { e.preventDefault(); void submit(); }}>
          {!canBring && <p className="text-xs text-amber-200">当前工单仅可旁问，暂时无法续办。</p>}
          {modelChanged && <p role="alert" className="text-sm text-amber-200">路由模型已变更。请重新打开旁问再问模型。</p>}
          {failure && <p role="alert" className="text-sm text-amber-200">{failure}</p>}
          <textarea aria-label="旁问内容" aria-describedby="aside-scope" value={text} readOnly={!!pending || stale}
            onChange={e => setText(e.target.value)} rows={2} placeholder={previous ? '继续追问这句话…' : '例如，这个方案有什么代价？'}
            className="block w-full resize-none rounded-xl border border-slate-700 bg-field p-3 text-base outline-none focus:border-teal-400 sm:text-sm" />
          <div className="flex items-end gap-3">
            <p id="aside-scope" className="flex-1 text-xs leading-5 text-slate-400 [overflow-wrap:anywhere]">
              点击后把选段、本轮汇报和待答问题的节选、{previous && '上一轮模型问答、'}你的问题交给 {config.provider}/{config.model}。
            </p>
            <button type="submit" className={primary} disabled={stale || modelChanged || !!pending || !text.trim() || tooLong}><Send className="size-3.5" /> 问模型</button>
          </div>
        </form>}
      </div>
    </dialog>
  );
}
