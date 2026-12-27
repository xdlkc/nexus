import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import {
  ArrowLeftRight, Check, CircleCheck, Copy, Database, Download, GitPullRequest, Monitor,
  MousePointer2, Play, RotateCcw, Smartphone, Undo2, X,
} from 'lucide-react';
import {
  CompareError, getComparison, otherSide, parts, previewUrl, updateComparison, versions,
  type Change, type Comparison, type Outcome, type Part, type Side, type Viewport,
} from '../../api/comparisons';
import { blank, changed, Editor } from './Editor';
import { Preview, type Pane } from './Preview';
import { Modal } from '../WorkspaceShell';

interface Props {
  pair: Comparison;
  busy: boolean;
  setBusy: (value: boolean) => void;
  onDirty: (value: boolean) => void;
  onChange: (next: Comparison) => void;
  onPrepare: (draft: string) => void;
  onSample: () => void;
}
const initial = { A: blank, B: blank };

export function Board({ pair, busy, setBusy, onDirty, onChange, onPrepare, onSample }: Props) {
  const { outcome } = pair;
  const open = outcome.status === 'open';
  const [side, setSide] = useState<Side>(outcome.status === 'chosen' ? outcome.side : pair.last_edited ?? 'A');
  const [inputs, setInputs] = useState(initial);
  const [inspect, setInspect] = useState(open);
  const [timeline, setTimeline] = useState<number | null>(null);
  const [before, setBefore] = useState(false);
  const [viewport, setViewport] = useState<Viewport>(() => matchMedia('(max-width: 799px)').matches ? 'mobile' : 'desktop');
  const [confirm, setConfirm] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const errorRef = useRef<HTMLDivElement>(null);
  const board = useRef<HTMLDivElement>(null);
  const current = versions(pair, side);
  const number = current.length;
  const after = timeline ?? number;
  const feedback = current[after - 1].feedback;
  const design = current[number - 1].design;
  const panes: Pane[] = timeline
    ? [{ side, number: timeline - 1, previous: true }, { side, number: timeline }]
    : [{ side: 'A', number: pair.a.length }, { side: 'B', number: pair.b.length }];
  const active = timeline ? (before ? 0 : 1) : side === 'A' ? 0 : 1;
  const historical = before || after !== number;
  const input = inputs[side];
  const other = otherSide(side);
  const sibling = versions(pair, other);
  const recheck = changed(input) && input.otherVersion !== sibling.length;
  const dirty = changed(inputs.A) || changed(inputs.B);
  const stale = error instanceof CompareError && error.status === 409;
  useLayoutEffect(() => { onDirty(dirty); }, [dirty, onDirty]);
  useEffect(() => { errorRef.current?.scrollIntoView({ block: 'nearest' }); }, [error]);

  function compare(step: number | null) {
    setBefore(false);
    setTimeline(step);
  }

  function edit(next: typeof input) {
    if (!stale) setError(null);
    // A draft on the other side can survive this side's revision. Require a
    // fresh look before borrowing copy from the now different source.
    const otherVersion = changed(next) ? next.otherVersion ?? sibling.length : undefined;
    setInputs({ ...inputs, [side]: { ...next, otherVersion } });
  }

  function pick(index: number, part?: Part) {
    if (busy) return;
    const target = panes[index];
    setSide(target.side);
    setBefore(!!target.previous);
    if (part && !target.previous && target.number === versions(pair, target.side).length) {
      setInputs(prev => ({ ...prev, [target.side]: { ...prev[target.side], part, viewport } }));
      if (!stale) setError(null);
    }
  }

  async function submit(change?: Change) {
    if (busy) return;
    setBusy(true);
    setConfirm(false);
    setError(null);
    try {
      const updated = change ? await updateComparison(pair, change) : await getComparison(pair.id);
      const revised = change?.kind === 'revise' && updated.outcome.status === 'open' && updated.revision === pair.revision + 1;
      onChange(updated);
      setInputs(revised ? { ...inputs, [side]: blank } : initial);
      setSide(updated.outcome.status === 'chosen' ? updated.outcome.side : updated.last_edited ?? side);
      compare(revised ? number + 1 : null);
      setInspect(updated.outcome.status === 'open');
      requestAnimationFrame(() => {
        if (updated.outcome.status === 'chosen') {
          board.current?.querySelector('.pair-delivery')?.scrollIntoView({ block: 'nearest' });
        } else board.current?.closest('dialog')?.scrollTo(0, 0);
      });
    } catch (e) {
      setError(e instanceof Error ? e : new Error('操作未完成，请重试'));
    } finally {
      setBusy(false);
    }
  }

  function refresh() {
    if (!dirty || window.confirm('重新载入会清空未生成的修改意见，请先复制需要保留的文字。确定继续吗？')) void submit();
  }

  return <div className="pair-board" ref={board}>
    <div className="pair-intro">
      <h3>{pair.prompt}</h3>
      <span title={'页面模板 ' + pair.template}><Database size={14} />相同基线 · 同一组 {pair.sample.records.length} 条样例</span>
    </div>
    <fieldset disabled={busy}>
      <div className="pair-controls">
        {number > 1 ? <div className="pair-switch" role="group" aria-label="对照方式">
          <button aria-pressed={!timeline} onClick={() => compare(null)}>A / B 对照</button>
          <button aria-pressed={!!timeline} onClick={() => compare(number)}><ArrowLeftRight />{side} 修改前后</button>
        </div> : <span className="pair-context">{open ? '选一版继续改，或直接准备 PR 草稿。' : outcome.status === 'chosen'
          ? '选了 ' + outcome.side + ' 版，另一版已保留。' : '已放弃两版，没有生成交付草稿。'}</span>}
        <div className="pair-switch" role="group" aria-label="预览视口">
          <button aria-pressed={viewport === 'desktop'} onClick={() => setViewport('desktop')}><Monitor />桌面</button>
          <button aria-pressed={viewport === 'mobile'} onClick={() => setViewport('mobile')}><Smartphone />手机</button>
        </div>
        {open && <div className="pair-switch" role="group" aria-label="预览操作">
          <button aria-pressed={inspect} onClick={() => setInspect(true)}><MousePointer2 />点选修改</button>
          <button aria-pressed={!inspect} onClick={() => setInspect(false)}><Play />试用</button>
        </div>}
      </div>
      {timeline && feedback && <div className="pair-receipt">
        {number > 2 && <select aria-label="修订记录" value={timeline} onChange={e => compare(Number(e.target.value))}>
          {current.map((_, i) => i > 0 && <option key={i} value={i + 1}>第 {i} → {i + 1} 稿</option>)}
        </select>}
        <span><Check size={15} />{feedback.viewport === 'mobile' ? '手机' : '桌面'} · {feedback.part ? parts[feedback.part] : '整版'}</span>
        <p>{feedback.note || '手动调整了画面'}</p>
        <span className="pair-source">当时对照的是 {otherSide(side)} 版第 {feedback.other_version} 稿</span>
      </div>}
      <Preview {...{ pair, panes, active, inspect, viewport }}
        part={!historical && input.viewport === viewport ? input.part : undefined} onPick={pick} />
      {error && <div ref={errorRef} role="alert" className="pair-info">{error.message}
        {stale && <button className="action" onClick={refresh}><RotateCcw />重新载入</button>}
      </div>}
      {open && recheck && !stale && !historical && <div className="pair-info" role="status">
        写这条意见时看的是 {other} 版第 {input.otherVersion} 稿。请核对更新后的画面。
        <button className="action" onClick={() => { compare(null); edit({ ...input, otherVersion: sibling.length }); }}>
          用 {other} 版第 {sibling.length} 稿作参考
        </button>
      </div>}
      {open && (historical
        ? <div className="pair-info">正在看旧稿。<button className="action" onClick={() => compare(number)}><Undo2 />回到最新稿</button></div>
        : inspect ? <Editor key={side} input={input} side={side} design={design}
          sibling={sibling[sibling.length - 1].design} blocked={stale || recheck} onEdit={edit}
          onSubmit={() => void submit({ kind: 'revise', side, version: number, note: input.note, part: input.part,
            patch: input.patch, viewport: input.viewport ?? viewport })} />
          : <p className="pair-info">点击「{design.action}」试一次，完成后可以重试。切回「点选修改」恢复原样。</p>)}
      {open && <footer className="pair-decision">
        <button className="action pair-abandon" disabled={stale} onClick={() => setConfirm(true)}>两版都不满意，直接放弃</button>
        <span className={dirty ? 'pending-changes' : undefined}>{dirty ? changed(inputs[otherSide(side)]) ? otherSide(side) + ' 版还有未生成的修改' : '先生成修订版或清空修改'
          : '只为 ' + side + ' 版准备本地草稿'}</span>
        <button className={dirty ? 'action' : 'primary'} disabled={historical || stale || dirty}
          onClick={() => void submit({ kind: 'choose', side, version: number, viewport })}><GitPullRequest />就用这一版，准备 PR</button>
      </footer>}
    </fieldset>
    {outcome.status === 'chosen' && <Delivery pair={pair} outcome={outcome} onPrepare={onPrepare} onSample={onSample} />}
    {outcome.status === 'discarded' && <div className="pair-abandoned" role="status">
      <span>已放弃。只保留对照记录，不会派发任务。</span>
      <button className="primary" onClick={onSample}><RotateCcw />重新载入双版示例</button>
    </div>}
    {confirm && <Modal label="放弃两版" onClose={() => setConfirm(false)}>
      <div className="modal-head"><h2>放弃两版？</h2>
        <button className="icon-btn" aria-label="关闭放弃确认" onClick={() => setConfirm(false)}><X /></button></div>
      <div className="pair-confirm">
        <p>可以从记录里回看，之后不能再改或择优。未生成的修改会丢失，不会准备 PR。</p>
        <footer><button className="action" onClick={() => setConfirm(false)}>继续比较</button>
          <button className="primary" onClick={() => void submit({ kind: 'discard' })}>确认放弃两版</button></footer>
      </div>
    </Modal>}
  </div>;
}

function Delivery({ pair, outcome, onPrepare, onSample }: Pick<Props, 'pair' | 'onPrepare' | 'onSample'> & {
  outcome: Extract<Outcome, {status:'chosen'}>;
}) {
  const [copy, setCopy] = useState('');
  const { side, version, draft } = outcome;
  return <div className="pair-delivery">
    <h3 role="status"><CircleCheck size={19} />已选 {side} 版第 {version} 稿，交付草稿已备好</h3>
    <p>没有开 PR。{otherSide(side)} 版和之前的修改都保留在「记录」里。</p>
    <details><summary>查看交付草稿</summary><p>{draft}</p></details>
    <footer>
      <button className="action" onClick={async () => {
        try { await navigator.clipboard.writeText(draft); setCopy('已复制'); }
        catch { setCopy('请展开草稿手动复制'); }
      }}><Copy />复制草稿</button>
      <a className="action" href={previewUrl(pair.id, side, version)} download={'nexus-' + side + '-' + version + '.html'}><Download />下载获选成品</a>
      <span role="status">{copy}</span>
      {pair.demo ? <button className="action" onClick={onSample}><RotateCcw />重新载入双版示例</button>
        : <button className="primary" onClick={() => onPrepare(draft)}>带入新任务</button>}
    </footer>
  </div>;
}
