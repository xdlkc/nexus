import { useEffect, useState } from 'react';
import {
  ArrowLeft, ArrowUpRight, CalendarClock, ChevronRight, CircleCheck, FlaskConical,
  Link2, Play, Users, X,
} from 'lucide-react';
import { Modal } from '../components/WorkspaceShell';
import { useDialogGuard } from '../components/useDialogGuard';
import { request, useLive } from './live';
import { totals, type Index, type Management, type Sheet } from './model';
import { SignupForm } from './SignupForm';
import { RulesEditor, type Draft } from './RulesEditor';
import { CopyButton, Schedule } from './Schedule';
import './organizer.css';

const example = '下周找六个人测导出，安卓、iOS 各三个，每个时段限两人，帮我约齐';

export default function Organizer({ onClose }: { onClose: () => void }) {
  const [current, setCurrent] = useState<{ sheet: Sheet; origin: string | null }>();
  if (current) return <Studio initial={current.sheet} origin={current.origin} back={() => setCurrent(undefined)} onClose={onClose} />;
  return <Launcher open={(sheet, origin) => setCurrent({ sheet, origin })} onClose={onClose} />;
}

function Launcher({ open, onClose }: { open: (sheet: Sheet, origin: string | null) => void; onClose: () => void }) {
  const [index, setIndex] = useState<Index>();
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const leave = useDialogGuard(busy, !!text.trim(), '放弃这次还没生成的报名需求？', onClose);
  const close = () => { if (leave()) onClose(); };

  useEffect(() => {
    const controller = new AbortController();
    request<Index>('/api/signups', undefined, undefined, controller.signal).then(setIndex).catch(() => {
      if (!controller.signal.aborted) setError('报名列表读取失败，请重新打开工具。');
    });
    return () => controller.abort();
  }, []);

  async function start(kind: 'demo' | 'new' | number) {
    if (!index || busy || (kind !== 'new' && !leave())) return;
    setBusy(true);
    setError('');
    try {
      const sheet = typeof kind === 'number' ? await request<Sheet>('/api/signups/' + kind)
        : await request<Sheet>('/api/signups', kind === 'demo' ? { demo: true } : { prompt: text.trim() });
      open(sheet, index.origin);
    } catch (err) {
      setError(err instanceof TypeError ? '暂时连不上工作台，请重试' : (err as Error).message);
      setBusy(false);
    }
  }

  return <Modal className="su-studio su-launch" label="报名约齐" onClose={close}>
    <div className="modal-head">
      <h2><CalendarClock size={18} />报名约齐</h2>
      <button className="icon-btn" aria-label="关闭报名约齐" onClick={close}><X /></button>
    </div>
    <div className="su-pad">
      <form onSubmit={e => { e.preventDefault(); void start('new'); }}>
        <label>想约谁，什么时候做什么？
          <textarea placeholder={example} rows={3} maxLength={500} value={text} disabled={busy}
            onChange={e => setText(e.target.value)} />
        </label>
        <div className="su-row su-between">
          <small>可写安卓、iOS 名额和每场人数。生成后先试填，再开放报名。</small>
          <button className="primary" disabled={!index || busy || !text.trim()}>生成报名页</button>
        </div>
      </form>
      {error && <p role="alert" className="su-error">{error}</p>}
      <section className="su-example">
        <h3><FlaskConical size={17} />试试给导出复测约人</h3>
        <p>已有 5 位模拟同事。去掉午休，试试报名、取消和确认递补。</p>
        <button className="action" disabled={!index || busy} onClick={() => start('demo')}><Play />一键演练</button>
      </section>
      {!!index?.sheets.length && <section className="su-history">
        <h3>之前的报名页</h3>
        {index.sheets.map(item => <button key={item.id} onClick={() => start(item.id)} disabled={busy}>
          <span>{item.title}</span>{item.demo && <small>演练</small>}<small>第 {item.id} 张</small><ChevronRight size={15} />
        </button>)}
      </section>}
    </div>
  </Modal>;
}

function Studio({ initial, origin, back, onClose }: { initial: Sheet; origin: string | null; back: () => void; onClose: () => void }) {
  const { data, busy, error, post, clearError } = useLive<Sheet>('/api/signups/' + initial.id, initial);
  const sheet = data ?? initial;
  const [schedule, setSchedule] = useState(false);
  const [draft, setDraft] = useState<Draft>();
  const [message, setMessage] = useState('');
  const leave = useDialogGuard(busy, !!draft, '还有没保存的规则，确定放弃吗？', onClose);
  const close = () => { if (leave()) onClose(); };
  const { target, booked, waiting } = totals(sheet);
  const { rules, preview, invitations } = sheet;
  const full = booked.length === target;
  const url = origin && sheet.share ? origin + '/join#' + sheet.share : '';
  const local = origin?.startsWith('http://127.') || origin?.startsWith('http://[::1]');
  const groups = rules.groups.map(g => ({ ...g, count: booked.filter(p => p.choice.device === g.device).length }));

  async function change(action: Management) {
    const result = await post(action, draft?.version);
    if (!result) return;
    setDraft(undefined);
    if (action.action === 'edit' || action.action === 'set') {
      const removed = preview.slots.length - result.preview.slots.length;
      setMessage(removed > 0 ? '已移除 ' + removed + ' 个时段，其他报名保留。' :
        '规则已更新，共 ' + totals(result).target + ' 个名额。');
    } else {
      setMessage('');
    }
  }

  return <Modal label="报名约齐" className="su-studio su-wide" onClose={close}>
    <div className="modal-head">
      <button className="action" onClick={() => { if (leave()) back(); }}><ArrowLeft />全部报名页</button>
      <button className="icon-btn" aria-label="关闭报名约齐" onClick={close}><X /></button>
    </div>
    <div className="su-pad">
      <div className="su-row su-between">
        <div className="su-row su-title">
          <h2>{rules.title}</h2>
          {preview.demo ? <span>演练</span> : !sheet.share && <span>未开放</span>}
        </div>
        <div className="su-row">
          {!sheet.share && <button className="primary" disabled={busy || !!draft} onClick={() => change({ action: 'publish' })}>
            <Link2 />开放报名
          </button>}
          {url && <>
            <CopyButton text={url} label="复制报名链接" />
            <a className="primary" href={url} target="_blank" rel="noopener noreferrer">同事视角<ArrowUpRight /></a>
          </>}
        </div>
      </div>
      <div className="su-progress" role="status">
        <strong className={full ? 'su-ready' : ''}>
          {full ? <CircleCheck size={19} /> : <Users size={19} />}
          {full ? '已约齐' : '已报名'} {booked.length} / {target} 人
        </strong>
        {groups.map(g => <div key={g.device}>
          {g.device}
          <span className="su-track" aria-hidden="true">
            {g.quota <= 12 ? Array.from({ length: g.quota }, (_, i) => <i key={i} data-filled={i < g.count} />)
              : <i><span style={{ width: (g.count / g.quota) * 100 + '%' }} /></i>}
          </span>
          {g.count} / {g.quota}
        </div>)}
        {waiting.length > 0 && <span className="su-wait">{waiting.length} 人候补</span>}
      </div>
      <div className="su-tabs" role="group" aria-label="报名页内容">
        <button aria-pressed={!schedule} onClick={() => { setSchedule(false); clearError(); }}>规则与试填</button>
        <button aria-pressed={schedule} onClick={() => { setSchedule(true); clearError(); }}>
          排期与候补{invitations.length > 0 && <span className="su-wait"> · {invitations.length} 份邀请</span>}
        </button>
      </div>
      {error && <p role="alert" className="su-error">{error}</p>}
      {schedule && draft && <p className="su-wait">还有没保存的规则。请先回到“规则与试填”处理，再确认递补。</p>}
      {schedule ? <Schedule sheet={sheet} url={url} busy={busy || !!draft} promote={id => change({ action: 'promote', id })} /> :
        <div className="su-columns">
          <div>
            <RulesEditor sheet={sheet} draft={draft} busy={busy} change={change} message={message}
              setDraft={next => { setDraft(next); setMessage(''); clearError(); }} />
            {preview.demo && <p className="su-guide"><FlaskConical size={16} />
              {invitations.length ? '已有空位，去“排期与候补”查看邀请草稿。'
                : full ? (waiting.length ? '在同事页取消报名，再回来确认递补。' : '人已约齐，去“排期与候补”复制复测安排包。')
                : '打开同事视角，报满最后一个名额。模拟同事加入候补后，取消报名，再回来确认递补。'}
            </p>}
            {local && <small className="su-local">报名链接仅限本机。跨设备使用时，需单独设置报名服务地址。</small>}
          </div>
          <section className="su-preview">
            <div className="su-row su-between"><h3>同事页预览</h3><small>试填不占名额</small></div>
            <SignupForm view={preview} busy={busy} />
          </section>
        </div>}
    </div>
  </Modal>;
}
