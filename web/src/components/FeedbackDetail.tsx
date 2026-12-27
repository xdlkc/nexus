import { useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft, ArrowRight, Check, ChevronDown, CircleCheck, ClipboardCheck, Copy, GitMerge,
  History, MessageCircle, Pencil, RotateCcw, Send, Undo2,
} from 'lucide-react';
import { checkChanged, recentReplies, returnText, stages, type Action, type Check as Verification, type Detail, type Report, type Round } from '../api/feedback';
import type { NexusOverview } from '../types/nexus';

interface Props {
  detail: Detail;
  overview: NexusOverview;
  onAction: (action: Action) => void;
  onThread: (ticket: string) => void;
  onDirty: (dirty: boolean) => void;
  mayLeave: () => boolean;
  stale: boolean;
}

const time = (at: string) => new Date(at).toLocaleString('zh-CN', {
  month: 'long', day: 'numeric', hour: '2-digit', minute: '2-digit',
});
const valid = (text: string, max: number) => !!text.trim() && [...text.trim()].length <= max;

export function ReportForm({ initial, overview, onDirty, onSave, onCancel, editing, stale }: {
  initial: Report; overview: NexusOverview; onDirty: Props['onDirty']; editing?: boolean; stale?: boolean;
  onSave: (report: Report) => void; onCancel: () => void;
}) {
  const [origin, setOrigin] = useState(initial.origin);
  const [quote, setQuote] = useState(initial.quote);
  const [id, setId] = useState(initial.ticket_id);
  const tickets = Object.values(overview.state.tickets);
  const ticket = id && overview.state.tickets[id];
  const dirty = origin !== initial.origin || quote !== initial.quote || id !== initial.ticket_id;
  useLayoutEffect(() => onDirty(dirty), [dirty, onDirty]);
  return <div className="fb-form">
    <h3>{editing ? '核对原话和来源' : '记录一条反馈'}</h3>
    <p>一个来源记一条。同一张工单可以关联多个来源，分别跟进。</p>
    <label>回访对象
      <input value={origin} onChange={e => setOrigin(e.target.value)} placeholder="例如飞书运营群的小周" maxLength={80} />
      {[...origin].length > 80 && <small role="alert">请缩短到 80 字以内</small>}
    </label>
    <label>反馈原话
      <textarea value={quote} onChange={e => setQuote(e.target.value)} rows={4} maxLength={2000} placeholder="遇到问题时，对方是怎么说的？" />
      {[...quote].length > 2000 && <small role="alert">请缩短到 2000 字以内</small>}
    </label>
    {!!tickets.length && <label>关联工单（可选）
      <select value={id ?? ''} onChange={e => setId(e.target.value || null)}>
        <option value="">暂不关联，手动跟进</option>
        {tickets.map(t => <option value={t.id} key={t.id}>{t.id} · {t.title}</option>)}
      </select>
      {ticket && <small>{ticket.title}</small>}
    </label>}
    <p>{initial.origin_id && !dirty
      ? '保留原话和来源，联系后可从原话题选取对方的新回复。'
      : '只保存在当前工作台。核对版本后再准备回访稿。'}</p>
    <div className="fb-actions">
      <button type="button" className="action" onClick={onCancel}>取消</button>
      <button type="button" className="primary" disabled={stale || !valid(origin, 80) || !valid(quote, 2000) || (!!id && !ticket)}
        onClick={() => onSave({ origin: origin.trim(), quote: quote.trim(), ticket_id: id, origin_id: dirty ? null : initial.origin_id })}>
        <Check />{editing ? '保存修改' : '记录反馈'}
      </button>
    </div>
  </div>;
}

function Progress({ stage }: Pick<Detail, 'stage'>) {
  const issue = stage === 'reopened' || stage === 'returned';
  const done = stage === 'reported' ? 1 : stage === 'verified' ? 2 : stage === 'resolved' ? 4 : 3;
  return <ol className="fb-progress" aria-label="回访进度">
    {['收到反馈', '核对版本', '联系对方', issue ? stages[stage][0] : '确认结果'].map((label, index) =>
      <li key={label} data-tone={index < done ? 'ready' : issue ? stages[stage][1] : index === done ? 'accent' : undefined}
        aria-current={index === done ? 'step' : undefined}>
        <span>{index < done ? <Check /> : issue ? <RotateCcw /> : index + 1}</span>{label}
      </li>)}
  </ol>;
}

function HistoryList({ rounds, origin }: { rounds: Round[]; origin: string }) {
  return <section className="fb-history" aria-label="回访记录">
    <h3>{origin} · {rounds.length} 轮回访</h3>
    {rounds.slice().reverse().map((r, i) => <section key={i}>
      <h4><ClipboardCheck />{r.version}<span>第 {rounds.length - i} 轮</span></h4>
      {r.delivery?.prs.map(pr => <code key={pr}>{pr}</code>)}
      <div data-tone="review">
        <h5>已核对版本<time>{time(r.verified_at)}</time></h5>
        <p>{r.evidence}</p>
        <details><summary>复测步骤</summary><p>{r.steps}</p></details>
      </div>
      {r.contacted_at && <div data-tone="accent">
        <h5>已联系<time>{time(r.contacted_at)}</time></h5>
        <details><summary>查看当时的回访稿</summary><p>{r.draft}</p></details>
      </div>}
      {r.resolved && <div data-tone="ready">
        <h5>已解决<time>{time(r.resolved.at)}</time></h5>
        <p>{r.resolved.text}</p>
      </div>}
      {r.recurrence && <div data-tone="blocked">
        <h5>仍有问题<time>{time(r.recurrence.at)}</time></h5>
        <p>{r.recurrence.text}</p>
      </div>}
      {r.returned && <div data-tone="accent">
        <h5>已交回原工单<time>{time(r.returned.at)}</time></h5>
        <p>{r.returned.text}</p>
      </div>}
    </section>)}
  </section>;
}

type Mode = 'current' | 'edit' | 'check' | 'return' | 'reopen';

export function FeedbackDetail(props: Props) {
  const { detail, overview, onAction, onDirty, mayLeave, onThread, stale } = props;
  const { item, stage, sample, delivery } = detail;
  const { report, rounds } = item;
  const [history, setHistory] = useState(false);
  const historyButton = useRef<HTMLButtonElement>(null);
  const [mode, setMode] = useState<Mode>('current');
  const [label, tone] = stages[stage];
  const round = rounds.at(-1);
  const id = report.ticket_id;
  const canVerify = !delivery || delivery.can_verify;
  const changed = checkChanged(detail);
  const canReturn = stage === 'reopened' && delivery?.can_return;
  const go = (next: Mode) => {
    if (!mayLeave()) return;
    onDirty(false);
    setMode(next);
  };
  const back = () => go('current');

  if (mode === 'edit') return <ReportForm initial={report} editing stale={stale} overview={overview} onDirty={onDirty}
    onSave={report => onAction({ kind: 'edit', report })} onCancel={back} />;

  return <>
    <div hidden={history}>
      <div className="fb-origin">
        <strong>{report.origin}</strong>
        <time dateTime={item.created_at}>{time(item.created_at)}</time>
        <span data-tone={tone} role="status">{label}</span>
      </div>
      <blockquote>{report.quote}</blockquote>
      <div className="fb-links">
        {delivery && id && <>
          {sample ? <span>{id}</span> : <button type="button" className="action" onClick={() => onThread(id)}>{id}<ArrowRight /></button>}
          <span data-tone={canVerify ? 'ready' : 'waiting'}>{delivery.prs.length > 0 && <GitMerge />}{delivery.label}</span>
          {delivery.prs.map(path => {
            const name = '#' + path.split('/').at(-1);
            return sample ? <span key={path}>{name}</span> :
              <a href={'https://github.com/' + path} key={path} target="_blank" rel="noreferrer">{name}</a>;
          })}
        </>}
        {!sample && stage === 'reported' && <button type="button" className="action ml-auto" onClick={() => go('edit')}>
          <Pencil />修改反馈
        </button>}
      </div>
      <Progress stage={stage} />
      {(mode === 'check' || mode === 'reopen') && <button type="button" className="action fb-back" onClick={back}><ArrowLeft />返回</button>}
      {(mode === 'check' || stage === 'reported') && (canVerify
        ? <CheckForm {...props} />
        : <p className="fb-wait">等工单交付或关联的 PR 合并后，再来核对可用版本。</p>)}
      {mode === 'return' && round && delivery?.revision && <ReturnForm {...props} round={round} brief={delivery.revision} onBack={back} />}
      {mode === 'reopen' && <ReplyForm {...props} reopen />}
      {mode === 'current' && round && <>
        {stage === 'verified' && <DraftForm {...props} round={round} changed={changed} onCheck={canVerify ? () => go('check') : undefined} />}
        {stage === 'contacted' && <ReplyForm {...props} />}
        {stage === 'resolved' && round.resolved && <div className="fb-result" data-tone="ready">
          <h3><CircleCheck />对方确认已解决</h3>
          <p>{round.resolved.text}</p>
          <small>{round.version} · {time(round.resolved.at)}</small>
          <button type="button" className="action" onClick={() => go('reopen')}><RotateCcw />问题又出现了</button>
        </div>}
        {round.recurrence && <div className="fb-result" data-tone={tone}>
          <h3><RotateCcw />{round.returned ? (sample ? '已模拟续办' : '已交回原工单') : '对方仍遇到问题'}</h3>
          <p>{round.recurrence.text}</p>
          <small>{round.version} · {time(round.recurrence.at)}</small>
          {round.returned && <p>{sample ? '本次没有派发任务。' : '等待新交付，再核对可用版本。'}</p>}
          <div className="fb-actions">
            {canVerify && <button type="button" className={canReturn ? 'action' : 'primary'} onClick={() => go('check')}>
              <ClipboardCheck />核对新版本
            </button>}
            {canReturn && <button type="button" className="primary" onClick={() => go('return')}><Undo2 />准备交回原工单</button>}
          </div>
        </div>}
      </>}
    </div>
    {round && <button type="button" ref={historyButton} className="action fb-history-toggle" aria-expanded={history}
      onClick={() => {
        if (!history) historyButton.current?.closest('.fb-body')?.scrollTo({ top: 0 });
        setHistory(!history);
      }}>
      {history ? <><ArrowLeft />返回回访</> : <><History />查看回访记录（{rounds.length} 轮）<ChevronDown /></>}
    </button>}
    {history && <HistoryList rounds={rounds} origin={report.origin} />}
  </>;
}

type FormProps = Pick<Props, 'detail' | 'onAction' | 'onDirty' | 'stale'>;

function CheckForm({ detail, onAction, onDirty, stale }: FormProps) {
  const last = detail.item.rounds.at(-1);
  const previous = detail.stage === 'verified' && !checkChanged(detail) ? last : undefined;
  const initial = previous ?? (!last ? detail.sample : undefined);
  const [version, setVersion] = useState(initial?.version ?? '');
  const [evidence, setEvidence] = useState(initial?.evidence ?? '');
  const [steps, setSteps] = useState(initial?.steps ?? last?.steps ?? '');
  const dirty = version !== (initial?.version ?? '') || evidence !== (initial?.evidence ?? '') || steps !== (initial?.steps ?? last?.steps ?? '');
  useLayoutEffect(() => onDirty(dirty), [dirty, onDirty]);
  const check: Verification = { version, evidence, steps };
  return <div className="fb-form">
    <h3>对方已经能试这个版本了吗？</h3>
    <p>{detail.stage === 'verified' ? '重新核对会替换当前未发送的回访稿。' : '请先确认版本可用，并亲手试一次。回访稿只带版本和步骤。'}</p>
    <label>可用版本
      <input value={version} onChange={e => setVersion(e.target.value)} placeholder="例如 v2.8.1 或测试包编号" maxLength={80} />
    </label>
    <label>复测记录 <small>仅工作台可见</small>
      <textarea rows={2} value={evidence} onChange={e => setEvidence(e.target.value)} maxLength={1000}
        placeholder="在哪个环境试了什么，实际结果怎样？" />
    </label>
    <label>请对方怎么试
      <textarea rows={2} value={steps} onChange={e => setSteps(e.target.value)} maxLength={600}
        placeholder="例如超时后点重试，查看下载列表里有几份文件" />
    </label>
    <div className="fb-actions">
      <button type="button" className="primary" disabled={stale || !valid(version, 80) || !valid(evidence, 1000) || !valid(steps, 600)}
        onClick={() => onAction({ kind: 'verify', ...check, brief: detail.delivery?.revision ?? null })}>
        <ClipboardCheck />确认可用，生成回访稿
      </button>
    </div>
  </div>;
}

function DraftForm({ detail, round, changed, onCheck, onAction, onDirty, stale }: FormProps & {
  round: Round; changed: boolean; onCheck?: () => void;
}) {
  const [body, setBody] = useState(round.draft);
  const [message, setMessage] = useState('');
  const empty = !valid(body, 2000);
  const dirty = body !== round.draft;
  useLayoutEffect(() => onDirty(dirty), [dirty, onDirty]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(body.trim());
      setMessage('已复制，请到原话题联系对方。');
    } catch {
      setMessage('浏览器未允许复制，请在上方选中文字手动复制。');
    }
  }
  return <div className="fb-form">
    <h3>给「{detail.item.report.origin}」的回访稿</h3>
    <p>核对后复制到原话题。联系过对方，再标记已联系。</p>
    {changed && <p role="alert">工单已变化，请重新核对版本后再联系。</p>}
    <textarea rows={6} value={body} onChange={e => { setBody(e.target.value); setMessage(''); }} aria-label="回访稿" maxLength={2000} />
    <div className="fb-actions">
      {onCheck && <button type="button" className="action mr-auto" onClick={onCheck}>重新核对</button>}
      {dirty && <button type="button" className="action" disabled={stale || empty} onClick={() => onAction({ kind: 'save', body })}>保存改稿</button>}
      <button type="button" className="primary" disabled={stale || empty || changed} onClick={() => void copy()}><Copy />复制回访稿</button>
    </div>
    {message && <p role="status" className="fb-notice">{message}</p>}
    <div className="fb-contact">
      <p>不会自动发送消息。</p>
      <button type="button" className="action" disabled={stale || empty || changed} onClick={() => onAction({ kind: 'contact', body })}>
        <Check />{detail.sample ? '模拟已联系' : '我已联系对方'}
      </button>
    </div>
  </div>;
}

function ReplyForm({ detail, overview, onDirty, onAction, reopen, stale }: Props & { reopen?: boolean }) {
  const [reply, setReply] = useState('');
  const [fixed, setFixed] = useState<boolean | null>(reopen ? false : null);
  const round = detail.item.rounds.at(-1)!;
  const since = round.resolved?.at ?? round.contacted_at!;
  const replies = useMemo(() => recentReplies(overview.state, detail.item.report, since), [overview.state, detail, since]);
  const append = (text: string) => [reply, text.trim()].filter(Boolean).join('\n');
  const dirty = !!reply || (!reopen && fixed !== null);
  useLayoutEffect(() => onDirty(dirty), [dirty, onDirty]);
  return <div className="fb-form">
    <h3>{reopen ? '记录再次出现的问题' : '对方试过后怎么说？'}</h3>
    <p>{round.version} · {time(round.contacted_at!)} 已联系</p>
    {!reopen && <div className="fb-choice" role="group" aria-label="复测结果">
      <button type="button" className="action" data-tone="ready" aria-pressed={fixed === true} onClick={() => setFixed(true)}><CircleCheck />已解决</button>
      <button type="button" className="action" data-tone="blocked" aria-pressed={fixed === false} onClick={() => setFixed(false)}><RotateCcw />仍有问题</button>
    </div>}
    {replies.length > 0 && <details className="fb-replies">
      <summary>从原话题选取对方的回复（{replies.length}）</summary>
      {replies.map(t => <button type="button" key={t.id} disabled={!valid(append(t.text), 2000) || reply.includes(t.text.trim())}
        onClick={() => setReply(append(t.text))}>
        <small>{time(t.at)} · 点此带入</small>{t.text}
      </button>)}
    </details>}
    <label>对方的回复
      <textarea rows={3} value={reply} maxLength={2000} onChange={e => setReply(e.target.value)} placeholder="记下对方测试的版本和实际结果" />
    </label>
    <div className="fb-actions">
      {detail.sample && fixed !== null && <button type="button" className="action mr-auto" onClick={() => setReply(fixed ?
        '刚试了两次，现在只下载一份了。' : '手机切回前台再试，还是会多出一份报表。')}>填入示例回复</button>}
      <button type="button" className="primary" disabled={stale || fixed === null || !valid(reply, 2000)}
        onClick={() => onAction({ kind: fixed ? 'resolve' : 'reopen', reply })}><MessageCircle />记录回复</button>
    </div>
  </div>;
}

function ReturnForm({ detail, round, brief, onDirty, onAction, onBack, stale }: FormProps & { round: Round; brief: string; onBack: () => void }) {
  const initial = returnText(round);
  const [body, setBody] = useState(initial);
  useLayoutEffect(() => onDirty(body !== initial), [body, initial, onDirty]);
  const reply = round.recurrence?.text;
  return <div className="fb-form">
    <h3>交回 {detail.item.report.ticket_id} 续办</h3>
    <p>只提交下方文字，请先去掉个人信息和群内私信。</p>
    {reply && <div className="fb-quote">
      <p>{reply}</p>
      <button type="button" className="action" disabled={body.includes(reply) || !valid(body + '\n' + reply, 2000)}
        onClick={() => setBody(body + '\n' + reply)}>带入这句回复</button>
    </div>}
    <textarea aria-label="续办内容" rows={5} value={body} maxLength={2000} onChange={e => setBody(e.target.value)} />
    <p>{detail.sample ? '模拟确认不会派工。' : '确认会重新启动原工单，执行者可能修改文件，结果仍按原渠道投递。'}</p>
    <div className="fb-actions">
      <button type="button" className="action" onClick={onBack}>取消</button>
      <button type="button" className="primary" disabled={stale || !valid(body, 2000)}
        onClick={() => onAction({ kind: 'return', body, brief })}><Send />{detail.sample ? '模拟确认续办' : '确认交回并续办'}</button>
    </div>
  </div>;
}
