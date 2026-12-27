import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { ArrowRight, Check, Copy, Crosshair, Download, ImagePlus, MapPin, Send, Trash2, X } from 'lucide-react';
import type { BriefRow } from '../api/briefing';
import { currentDelivery, markers, maxPins, pixel, reviewIssue, reviewMessage, submitReview, type Pin } from '../api/visualReview';
import { downloadPicture, localPicture, sampleLabel, samplePicture, type Picture } from './visualImage';
import { useDialogGuard } from './useDialogGuard';

const samplePage = '导出记录 · 手机端';
const button = 'inline-flex min-h-10 items-center justify-center gap-1.5 rounded-lg px-3 text-sm font-medium';
const action = button + ' border border-slate-700 text-slate-200 hover:bg-slate-800';
const primary = 'primary min-h-10';
const field = 'min-h-10 w-full min-w-0 rounded-lg border border-slate-700 bg-field px-3 py-2 text-sm text-white focus:border-indigo-400 focus:outline-none';

interface Props {
  initial?: BriefRow;
  rows: BriefRow[];
  onClose: () => void;
  onRefresh: () => Promise<void>;
  onThread: (key: string) => void;
}

export default function VisualReview({ initial, rows, onClose, onRefresh, onThread }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const feedback = useRef<HTMLDivElement>(null);
  const editor = useRef<HTMLDivElement>(null);
  const error = useRef<HTMLParagraphElement>(null);
  // Freeze eligible targets when the dialog opens. Polls can invalidate a
  // choice, never silently bind these pins to another delivery.
  const [choices] = useState(() => rows.filter(row => row.can_annotate));
  const [target, setTarget] = useState(initial);
  const [picture, setPicture] = useState<Picture | null>(() => initial ? null : samplePicture());
  const [page, setPage] = useState(initial ? '' : samplePage);
  const [pins, setPins] = useState<Pin[]>([]);
  const [selected, setSelected] = useState(0);
  const [moving, setMoving] = useState(false);
  const [preview, setPreview] = useState('');
  const [sent, setSent] = useState(false);
  const [exported, setExported] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState('');
  const [notice, setNotice] = useState('');
  const current = rows.find(row => row.key === target?.key);
  const stale = target && !sent && !currentDelivery(target, current);
  const sample = picture?.source === 'sample';
  const pin = pins[selected];
  const review = { page, pins, width: picture?.canvas.width ?? 0, height: picture?.canvas.height ?? 0 };
  const issue = reviewIssue(review);

  useEffect(() => {
    const el = dialog.current!;
    el.showModal();
    return () => el.close();
  }, []);
  useEffect(() => {
    if (sent || failure || notice) (failure ? error : feedback).current?.scrollIntoView({ block: 'nearest' });
  }, [failure, notice, sent]);

  function resetNotice() {
    setFailure('');
    setNotice('');
  }

  const dirty = !sent && !exported && (pins.length > 0 || page !== (sample ? samplePage : ''));
  const mayDiscard = useDialogGuard(busy, dirty, '这张图的批注还没有导出，放弃修改吗？', onClose);

  function close() {
    if (mayDiscard()) onClose();
  }

  async function run(task: () => Promise<void>) {
    if (busy) return;
    setBusy(true);
    resetNotice();
    try {
      await task();
    } catch (e) {
      setFailure(e instanceof Error ? e.message : '操作未完成，请重试');
    } finally {
      setBusy(false);
    }
  }

  function load(file: File) {
    if (preview || !mayDiscard()) return;
    void run(async () => {
      const next = await localPicture(file);
      setPicture(next);
      setPage('');
      setPins([]);
      setSelected(0);
      setMoving(false);
      setExported(false);
      setTarget(initial);
    });
  }

  function select(index: number) {
    setSelected(index);
    setMoving(false);
    resetNotice();
  }

  function point(x: number, y: number) {
    if (busy || preview) return;
    if (moving) {
      setPins(pins.map((p, i) => i === selected ? { ...p, x, y } : p));
      select(selected);
    } else if (pins.length < maxPins) {
      setPins([...pins, { x, y, target: sample ? sampleLabel(x, y) : '', comment: '' }]);
      select(pins.length);
    } else {
      setFailure('最多标记 8 处。可以点编号编辑，或删除后再试。');
      return;
    }
    setExported(false);
    requestAnimationFrame(() => editor.current?.scrollIntoView({ block: 'nearest' }));
  }

  function change(patch: Partial<Pin>) {
    resetNotice();
    setExported(false);
    setPins(pins.map((p, i) => i === selected ? { ...p, ...patch } : p));
  }

  function previewText(text: string) {
    resetNotice();
    setPreview(text);
    setMoving(false);
    dialog.current?.scrollTo(0, 0);
  }

  function handBack() {
    if (!picture || !preview || sent || stale) return;
    if (sample) {
      resetNotice();
      setSent(true);
    } else if (target) {
      void run(async () => {
        try {
          await submitReview(target, current, picture.source, review, preview);
          setSent(true);
        } finally {
          // A conflict may be the first sign of a newer version if polling is off.
          void onRefresh();
        }
      });
    }
  }

  return <dialog ref={dialog} aria-labelledby="visual-title" onCancel={e => { e.preventDefault(); close(); }}
    onPaste={e => {
      const file = e.clipboardData.files[0];
      if (file && !preview) { e.preventDefault(); load(file); }
    }}
    className="fixed inset-0 m-auto max-h-[95dvh] w-[min(96vw,980px)] overflow-y-auto rounded-2xl border border-slate-700 bg-overlay text-slate-100 backdrop:bg-black/65">
    <header className="sticky top-0 z-20 flex items-center gap-2 border-b border-slate-800 bg-overlay px-3 py-2 sm:px-5 sm:py-3">
      <Crosshair className="size-5 shrink-0 text-rose-300" />
      <h2 id="visual-title" className="shrink-0 font-semibold">{preview ? '批注清单' : '看图提改'}</h2>
      {preview && target && <span className="min-w-0 flex-1 truncate text-xs text-indigo-200">
        {target.key} · {target.sourceLabel} · {target.title}
      </span>}
      {sample && <span className="rounded-full bg-indigo-500/15 px-2 py-1 text-xs text-indigo-200">示例</span>}
      <input ref={picker} type="file" hidden accept="image/png,image/jpeg,image/webp" aria-label="选择本机截图"
        onChange={e => { const file = e.target.files?.[0]; e.target.value = ''; if (file) load(file); }} />
      {!preview && picture && <button type="button" disabled={busy} className={action + ' ml-auto max-sm:px-2 max-sm:text-xs'}
        onClick={() => picker.current?.click()}><ImagePlus className="size-4" />{sample ? '用我的截图' : '换一张图'}</button>}
      <button type="button" aria-label="关闭看图提改" disabled={busy} onClick={close}
        className={button + (!picture || preview ? ' ml-auto' : '')}><X className="size-5" /></button>
    </header>

    <div className="space-y-2 p-3 sm:space-y-4 sm:p-5">
      {target && !preview && <div className="space-y-1 break-words rounded-lg bg-slate-800/60 px-3 py-2 text-xs leading-5 text-slate-300">
        <p className="text-indigo-200">{target.key} · {target.sourceLabel} · {target.title}</p>
        <p className="line-clamp-1 sm:line-clamp-2">{target.summary}</p>
      </div>}
      {!picture ? <div className="rounded-xl border border-dashed border-slate-600 px-4 py-10 text-center">
        <button type="button" className={primary} disabled={busy} onClick={() => picker.current?.click()}>
          <ImagePlus className="size-4" />选择截图</button>
        <p className="mt-3 text-sm">也可以直接粘贴截图。点图写下多处改法，一起交回这张工单。</p>
        <p className="mt-2 text-xs leading-5 text-slate-400">PNG、JPEG 或 WebP，最大 12 MB。原图留在浏览器，确认后只提交文字和坐标。</p>
      </div> : <>
        <div className="grid items-start gap-3 md:grid-cols-[minmax(0,1.45fr)_minmax(310px,1fr)] md:gap-5">
          <div className="min-w-0 space-y-2 md:sticky md:top-20">
            <Board picture={picture} pins={pins} active={selected} moving={moving}
              readOnly={!!preview || busy} onPoint={point} onSelect={select} />
            <p className="text-xs leading-5 text-slate-400">
              {preview ? 'PNG 含完整截图和批注，分享前请检查敏感信息。' :
                moving ? '点图中的新位置，保留原有文字。' :
                '点图加标记，点编号编辑。原图留在本机，关闭即清空。'}
            </p>
          </div>

          {preview ? <div className="min-w-0 space-y-3">
            <h3 className="text-sm font-medium text-rose-200">{target ? '仅交回以下文字' : sample ? '示例工单将收到以下文字' : '可复制的修改意见'}</h3>
            <div aria-label="批注文字预览" className="whitespace-pre-wrap break-words rounded-xl border border-slate-700 bg-field p-3 text-sm leading-6 text-slate-100">{preview}</div>
            <div className="flex flex-wrap gap-2">
              <button type="button" className={action} disabled={busy} onClick={() => void run(async () => {
                try { await navigator.clipboard.writeText(preview); } catch { throw new Error('无法访问剪贴板，请在预览里手动复制'); }
                setNotice('已复制清单文字。');
              })}><Copy className="size-4" />复制文字</button>
              <button type="button" className={action} disabled={busy} onClick={() => void run(async () => {
                await downloadPicture(picture, review);
                setExported(true);
                setNotice('已生成批注图，请查看浏览器下载。');
              })}><Download className="size-4" />下载批注图</button>
            </div>
          </div> : <div className="min-w-0 space-y-3">
            <label className="flex items-center gap-2 text-sm text-slate-300">
              <span className="shrink-0">页面</span>
              <input autoComplete="off" value={page} placeholder="如 导出记录 · 手机端" aria-label="页面名称" className={field} disabled={busy}
                onChange={e => { setPage(e.target.value); setExported(false); resetNotice(); }} />
            </label>
            {!pin ? <div className="rounded-xl border border-dashed border-slate-700 p-4">
              <h3 className="font-semibold">{sample ? '想改重试按钮？' : '点一下要改的位置'}</h3>
              <p className="mt-2 text-sm leading-6 text-slate-300">{sample ? '点图里的「重试」，试着改一下按钮文案。还可以再标一处，让执行者一次改完。'
                : '给每处标记写上控件名称和改法。执行者只会看到文字。'}</p>
              {sample && <button type="button" disabled={busy} className={action + ' mt-3'} onClick={() => point(646, 174)}>
                <MapPin className="size-4 text-rose-300" />标记「重试」</button>}
            </div> : <div ref={editor} className="space-y-2 rounded-xl border border-slate-700 bg-panel p-3">
              <div className="flex flex-wrap items-center gap-1" aria-label="选择批注">
                {pins.map((p, i) => <button key={i} type="button" disabled={busy} aria-pressed={selected === i} aria-label={`编辑第 ${i + 1} 处`}
                  onClick={() => select(i)} className="size-9 rounded-lg bg-slate-800 text-sm aria-pressed:bg-rose-600 aria-pressed:text-white">
                  {i + 1}{(!p.target.trim() || !p.comment.trim()) && <span aria-hidden>*</span>}
                </button>)}
                <span className="ml-auto font-mono text-xs text-slate-400">{pin.x}, {pin.y}</span>
              </div>
              <input autoComplete="off" aria-label="位置名称" className={field} value={pin.target} disabled={busy}
                placeholder="哪一处？如 重试按钮" onChange={e => change({ target: e.target.value })} />
              <textarea autoComplete="off" aria-label="希望怎么改" className={field + ' block resize-y'} rows={3} value={pin.comment} disabled={busy}
                placeholder="希望怎么改？请写清期望效果" onChange={e => change({ comment: e.target.value })} />
              {sample && !pin.comment && <button type="button" className="min-h-9 text-left text-xs text-indigo-200 hover:underline" disabled={busy}
                onClick={() => change({ comment: pin.target === '重试按钮' ? '把文案改成「重新导出」，增加点击区域。' : '加深文字颜色，让小屏也能看清。' })}>填入示例改法</button>}
              <div className="flex items-center justify-between gap-1">
                <button type="button" className={action} disabled={busy} aria-pressed={moving} onClick={() => setMoving(!moving)}>
                  <Crosshair className="size-4" />{moving ? '取消移动' : '重选位置'}</button>
                <button type="button" className={button + ' text-rose-200 hover:bg-rose-400/10'} disabled={busy} onClick={() => {
                  setPins(pins.filter((_, i) => i !== selected));
                  select(Math.max(0, selected - 1));
                  setExported(false);
                }}><Trash2 className="size-4" />删除</button>
              </div>
            </div>}
            {!sample && !initial && choices.length > 0 && <label className="block text-xs leading-6 text-slate-300">交回哪份交付
              <select className={field + ' truncate'} value={target?.key || ''} disabled={busy}
                onChange={e => setTarget(choices.find(r => r.key === e.target.value))}>
                <option value="">仅在本机导出</option>
                {choices.map(row => <option value={row.key} key={row.key}>{row.key} · {row.title}</option>)}
              </select>
            </label>}
          </div>}
        </div>

        {stale && <p role="alert" className="text-sm text-amber-200">这份交付已变化，不能再提交。仍可复制文字或下载批注图，关闭后请对照最新汇报。</p>}
        <div ref={feedback} className="flex flex-wrap items-center gap-2 border-t border-slate-800 pt-3">
          {sent ? <>
            <p role="status" className="flex-1 basis-56 text-sm leading-6 text-teal-200">
              {sample ? `演练完成。已模拟交回 ${pins.length} 处批注，没有派发任务。` :
                `${target?.key} 已收到 ${pins.length} 处批注，已排队续办。新汇报回来后可对照上次批注。`}
            </p>
            <button type="button" className={primary} disabled={busy} onClick={() => {
              onClose();
              if (target) onThread(target.key);
            }}><Check className="size-4" />{sample ? '结束演练' : '查看话题'}</button>
          </> : preview ? <>
            <p className="mr-auto basis-full text-xs leading-5 text-slate-300 sm:flex-1">{sample ? '演练不会创建工单或执行任务。' :
              target ? `${target.ticket?.ended ? '将重新打开已结束的工单。' : ''}确认会续办此工单，执行者可能修改文件，结果可能回到原渠道。` :
              '仅在本机导出，不会派工。'}</p>
            <button type="button" className={action} disabled={busy} onClick={() => previewText('')}>返回修改</button>
            {(target || sample) && <button type="button" className={primary + ' ml-auto'} disabled={busy || stale} onClick={handBack}>
              <Send className="size-4" />{sample ? '模拟交回' : '确认交回并续办'}</button>}
          </> : <>
            <span className="flex-1 basis-36 text-xs leading-5 text-slate-300">{issue || `已标记 ${pins.length} 处，先核对清单再决定。`}</span>
            <button type="button" className={primary} disabled={busy || !!issue || moving} onClick={() => previewText(reviewMessage(review))}>
              预览清单 <ArrowRight className="size-4" /></button>
          </>}
          {notice && <p role="status" className="basis-full text-sm text-teal-200">{notice}</p>}
        </div>
      </>}
      {failure && <p ref={error} role="alert" className="text-sm text-amber-200">{failure}</p>}
    </div>
  </dialog>;
}

function revealCursor(viewport: HTMLDivElement | null, cursor: SVGSVGElement | null) {
  if (!viewport || !cursor) return;
  const frame = viewport.getBoundingClientRect();
  const bounds = cursor.getBoundingClientRect();
  const left = frame.left + viewport.clientLeft;
  const top = frame.top + viewport.clientTop;
  const nearest = (start: number, end: number, visibleStart: number, visibleEnd: number) =>
    start < visibleStart ? Math.floor(start - visibleStart) : Math.max(0, Math.ceil(end - visibleEnd));
  // Scroll only the canvas viewport so the editor retains its position.
  viewport.scrollBy(nearest(bounds.left, bounds.right, left, left + viewport.clientWidth),
    nearest(bounds.top, bounds.bottom, top, top + viewport.clientHeight));
}

function Board({ picture: { canvas }, pins, active, moving, readOnly, onPoint, onSelect }: {
  picture: Picture; pins: Pin[]; active: number; moving: boolean; readOnly: boolean;
  onPoint: (x: number, y: number) => void; onSelect: (index: number) => void;
}) {
  const [zoom, setZoom] = useState(1);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [cursor, setCursor] = useState<{ x: number; y: number } | null>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const canvasButton = useRef<HTMLButtonElement>(null);
  const zoomButton = useRef<HTMLButtonElement>(null);
  const crosshair = useRef<SVGSVGElement>(null);
  useLayoutEffect(() => {
    canvasButton.current?.replaceChildren(canvas);
    setZoom(1);
    setCursor(null);
    viewport.current?.scrollTo(0, 0);
    const observer = new ResizeObserver(([entry]) => setSize(entry.contentRect));
    observer.observe(canvas);
    return () => observer.disconnect();
  }, [canvas]);
  useLayoutEffect(() => {
    revealCursor(viewport.current, crosshair.current);
  }, [cursor, zoom, size, readOnly]);
  const positions = markers(canvas, pins, size, 14);
  const center = { x: Math.floor(canvas.width / 2), y: Math.floor(canvas.height / 2) };
  const style = ({ x, y }: { x: number; y: number }) => ({
    left: `${100 * (x + .5) / canvas.width}%`, top: `${100 * (y + .5) / canvas.height}%`,
  });
  return <div className="rounded-xl border border-slate-700 bg-field" onBlur={e => {
    if (e.relatedTarget !== canvasButton.current && e.relatedTarget !== zoomButton.current) setCursor(null);
  }}>
    <div className="flex items-center gap-2 px-3 pt-1 text-xs text-slate-300">
      <span className="font-mono">{canvas.width} × {canvas.height}</span>
      <span className="text-rose-200">{pins.length} / {maxPins} 处</span>
      <button ref={zoomButton} type="button" aria-pressed={zoom > 1} className="ml-auto min-h-9 px-2 text-indigo-200" onClick={() => setZoom(zoom === 1 ? 2 : 1)}>
        {zoom === 1 ? '放大 2×' : '适应宽度'}
      </button>
    </div>
    <div ref={viewport} className="max-h-[40dvh] overflow-auto overscroll-contain p-4 pt-3 md:max-h-[52dvh]">
      <div style={{ width: `${zoom * 100}%` }} className="relative">
        <button type="button" aria-label="截图画布，方向键定位，回车标记" aria-disabled={readOnly}
          className={`block w-full rounded-lg [&>canvas]:block [&>canvas]:w-full [&>canvas]:rounded-lg ${readOnly ? '' : 'cursor-crosshair'}`}
          ref={canvasButton}
          onFocus={e => {
            if (!readOnly && e.currentTarget.matches(':focus-visible')) setCursor(pos => pos ?? center);
          }}
          onKeyDown={e => {
            if (readOnly || !e.key.startsWith('Arrow')) return;
            e.preventDefault();
            const dx = e.key === 'ArrowLeft' ? -1 : e.key === 'ArrowRight' ? 1 : 0;
            const dy = e.key === 'ArrowUp' ? -1 : e.key === 'ArrowDown' ? 1 : 0;
            const step = e.shiftKey ? 1 : Math.max(1, Math.round(canvas.width / 40));
            setCursor(pos => {
              const { x, y } = pos ?? center;
              return { x: Math.min(canvas.width - 1, Math.max(0, x + dx * step)),
                y: Math.min(canvas.height - 1, Math.max(0, y + dy * step)) };
            });
          }}
          onClick={e => {
            if (readOnly) return;
            const pos = e.detail ? pixel(canvas, canvas.getBoundingClientRect(), e.clientX, e.clientY) : cursor ?? center;
            if (!e.detail) revealCursor(viewport.current, crosshair.current);
            if (pos) onPoint(pos.x, pos.y);
            setCursor(e.detail ? null : pos);
          }} />
        {!readOnly && cursor && <Crosshair ref={crosshair} aria-hidden style={style(cursor)}
          className="pointer-events-none absolute z-10 size-6 -translate-x-1/2 -translate-y-1/2 text-rose-600 drop-shadow-md" />}
        <svg aria-hidden className="pointer-events-none absolute inset-0 size-full overflow-visible">
          {positions.map(({ dot, badge }, i) => <g key={i}>
            <line x1={dot.x} y1={dot.y} x2={badge.x} y2={badge.y} stroke="white" strokeWidth="4" />
            <line x1={dot.x} y1={dot.y} x2={badge.x} y2={badge.y} stroke="#be123c" strokeWidth="2" />
            <circle cx={dot.x} cy={dot.y} r="3.5" fill="#be123c" stroke="white" strokeWidth="1.5" />
          </g>)}
        </svg>
        {positions.map(({ badge }, i) => <button key={i} type="button" style={{ left: badge.x, top: badge.y }}
          aria-label={`标记 ${i + 1} ${pins[i].target}`} aria-pressed={!readOnly && i === active} onClick={() => onSelect(i)}
          className={`absolute grid size-7 -translate-x-1/2 -translate-y-1/2 place-items-center rounded-full border-2 border-white bg-rose-700 text-sm font-bold text-white shadow-lg aria-pressed:z-10 aria-pressed:ring-4 aria-pressed:ring-rose-500/50 ${moving || readOnly ? 'pointer-events-none disabled:opacity-100' : ''}`}
          disabled={moving || readOnly}>{i + 1}</button>)}
      </div>
    </div>
  </div>;
}
