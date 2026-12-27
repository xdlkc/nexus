import { useState } from 'react';
import { CalendarDays, Check, CircleCheck, Clock3, Hourglass, MonitorSmartphone, Smartphone } from 'lucide-react';
import { dateLabel, interval, type Device, type Join, type Person, type Preview, type ResponseAction } from './model';
import './form.css';

interface Props {
  view: Preview;
  busy: boolean;
  error?: string;
  onRespond?: (action: ResponseAction) => Promise<Preview | undefined>;
}

export function SignupForm({ view, busy, error, onRespond }: Props) {
  const [device, setDevice] = useState<Device>();
  const [picked, setPicked] = useState<{ slot: string; wait: boolean; device: Device }>();
  const [name, setName] = useState('');
  const [trial, setTrial] = useState<Person & { revision: number }>();
  const [notice, setNotice] = useState('');
  const [cancel, setCancel] = useState<number>();

  const group = view.groups.find(g => g.device === device) ?? view.groups.find(g => g.remaining > 0) ?? view.groups[0];
  const slot = view.slots.find(s => s.start === picked?.slot);
  const wait = group.remaining === 0 || slot?.remaining === 0;
  const valid = slot && picked && picked.wait === wait && picked.device === group.device;
  const me = onRespond ? view.mine : trial?.revision === view.revision ? trial : undefined;
  const days = [...new Set(view.slots.map(s => s.start.slice(0, 10)))];

  async function submit() {
    if (!valid || !name.trim() || busy) return;
    const entry: Join = { action: 'join', choice: { device: group.device, slot: slot.start }, name: name.trim(), wait };
    if (onRespond) {
      if (await onRespond(entry)) setNotice('');
    } else {
      setTrial({ id: 0, revision: view.revision, choice: entry.choice, name: entry.name, status: wait ? 'waiting' : 'confirmed' });
    }
  }

  async function withdraw(id: number) {
    if (!onRespond || !(await onRespond({ action: 'cancel', id }))) return;
    setCancel(undefined);
    setPicked(undefined);
    setNotice('已经取消。需要改时间，可以重新选一场。');
  }

  if (me) {
    const booked = me.status === 'confirmed';
    const expired = me.status === 'expired';
    const status = expired ? '候补时段已结束' : booked ? '已报名' : me.status === 'reserved' ? '已留位，等组织者确认' : '已加入候补';
    const Icon = booked ? CircleCheck : Hourglass;
    return <section className="su-receipt" aria-live="polite">
      <h3 className={booked ? 'su-ready' : 'su-wait'}><Icon size={25} />{onRespond ? status : '试填成功'}</h3>
      <p>{me.name} · {me.choice.device}</p>
      <p><CalendarDays size={17} />{dateLabel(me.choice.slot)}　{interval(me.choice.slot)}</p>
      {!onRespond ? <>
        <p className="su-muted">按当前规则会显示“{status}”。试填不会占用名额。</p>
        <button type="button" className="action su-outline" onClick={() => setTrial(undefined)}>再试一次</button>
      </> : <>
        <p className="su-muted">{expired ? '这次没有补上。取消这条候补后，可以再选其他时段。' : booked ? '需要换时间，请先取消，再重新选一场。'
          : '递补成功后，这里会显示“已报名”。如果没空了，请及时取消。'}</p>
        {cancel === me.id ? <div className="su-row">
          <button className="action su-outline" disabled={busy} onClick={() => setCancel(undefined)}>保留{booked ? '报名' : '候补'}</button>
          <button className="action su-cancel" disabled={busy} onClick={() => withdraw(me.id)}>确认取消</button>
        </div> : <button className="action su-outline" disabled={busy} onClick={() => setCancel(me.id)}>
          {booked ? '取消报名' : '取消候补'}
        </button>}
      </>}
      {error && <p role="alert" className="su-error">{error}</p>}
    </section>;
  }

  return <form className="su-form" onSubmit={e => { e.preventDefault(); void submit(); }}>
    {notice && <p role="status" className="su-ready">{notice}</p>}
    <fieldset disabled={busy}>
      <legend>参加设备</legend>
      <div className="su-devices">
        {view.groups.map(g => {
          const Icon = g.device === '不限设备' ? MonitorSmartphone : Smartphone;
          return <button type="button" key={g.device} aria-pressed={g.device === group.device}
            onClick={() => { if (g.device !== group.device) { setDevice(g.device); setPicked(undefined); } }}>
            <Icon size={17} /><b>{g.device}</b>
            <span className={g.remaining ? 'su-ready' : 'su-muted'}>{g.remaining ? '剩 ' + g.remaining + ' 人' : '已满'}</span>
          </button>;
        })}
      </div>
    </fieldset>
    <fieldset disabled={busy}>
      <legend>选一个时段</legend>
      <div className="su-times">
        {days.length === 0 && <p className="su-muted">时段都已结束，请联系组织者。</p>}
        {days.map(day => <div key={day}>
          <p><CalendarDays size={15} />{dateLabel(day)}</p>
          <div className="su-slots">
            {view.slots.filter(s => s.start.startsWith(day)).map(s => {
              const selected = !!valid && s.start === picked?.slot;
              const full = !s.remaining || !group.remaining;
              const status = !s.remaining ? '满员 · 可候补' : full ? '设备已满 · 候补' : '剩 ' + s.remaining + ' 人';
              return <button type="button" key={s.start} aria-pressed={selected}
                aria-label={dateLabel(day) + ' ' + interval(s.start) + ' ' + status}
                onClick={() => { setDevice(group.device); setPicked({ slot: s.start, wait: full, device: group.device }); }}>
                <b>{interval(s.start)}</b>
                <span className={full ? 'su-muted' : 'su-ready'}>
                  {selected && <Check size={14} />}{status}
                </span>
              </button>;
            })}
          </div>
        </div>)}
      </div>
    </fieldset>
    <div>
      <label>你的称呼
        <input name="name" autoComplete="nickname" placeholder="姓名或昵称" required maxLength={30}
          disabled={busy} value={name} onChange={e => setName(e.target.value)} />
      </label>
      {picked && !valid && <p className="su-wait" role="status">时段或名额有变化，请重新选一次。</p>}
      {valid && wait && <p className="su-wait" role="status"><Clock3 size={15} />同意候补后，空出名额时组织者可以直接帮你补上。</p>}
      {error && <p className="su-error" role="alert">{error}</p>}
      <button className={onRespond ? 'primary' : 'action su-outline'} disabled={busy || !valid || !name.trim()}>
        {busy ? '正在保存…' : !onRespond ? '提交试填' : valid && wait ? '加入候补' : '确认报名'}
      </button>
    </div>
  </form>;
}
