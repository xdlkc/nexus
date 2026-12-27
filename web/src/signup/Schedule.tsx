import { useState } from 'react';
import { CalendarDays, Check, Copy, Download, MailOpen, Smartphone } from 'lucide-react';
import { dateLabel, interval, packageText, schedule, scheduleCsv, totals, type Sheet } from './model';

export function CopyButton({ text, label, primary = false }: { text: string; label: string; primary?: boolean }) {
  const [copied, setCopied] = useState('');
  const [manual, setManual] = useState(false);
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(text);
      setManual(false);
      setTimeout(() => setCopied(''), 2200);
    } catch {
      setManual(true);
    }
  }
  return <>
    <button className={primary ? 'primary' : 'action su-outline'} type="button" onClick={copy} aria-live="polite">
      {copied === text ? <><Check />已复制</> : <><Copy />{label}</>}
    </button>
    {manual && <textarea aria-label="手动复制" autoFocus readOnly value={text} onFocus={e => e.target.select()} />}
  </>;
}

function download(sheet: Sheet, by: 'slot' | 'device') {
  const file = new Blob([scheduleCsv(sheet, by)], { type: 'text/csv;charset=utf-8' });
  const url = URL.createObjectURL(file);
  const link = document.createElement('a');
  link.href = url;
  link.download = sheet.rules.title + (by === 'slot' ? '-按时段' : '-按设备') + '.csv';
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export function Schedule({ sheet, url, promote, busy }: {
  sheet: Sheet; url: string; promote: (id: number) => void; busy: boolean;
}) {
  const [by, setBy] = useState<'slot' | 'device'>('slot');
  const { waiting, booked } = totals(sheet);
  const text = packageText(sheet);
  return <div className="su-schedule">
    {!!sheet.invitations.length && <section className="su-offers">
      <h3><MailOpen size={17} />候补邀请草稿</h3>
      {sheet.invitations.map(({ id, message }, i) => <div key={id ?? message + i}>
        <p>{message}</p>
        <div className="su-row">
          <CopyButton text={message + '\n' + url} label="复制邀请" />
          {id !== null && <button className="primary" disabled={busy} onClick={() => promote(id)}>确认递补</button>}
        </div>
      </div>)}
      <small>邀请需要手动转发。{sheet.invitations.some(item => item.id !== null) && '确认递补后，同事页会更新。'}</small>
    </section>}
    <section className="su-table">
      <div className="su-row su-between">
        <h3>日程表</h3>
        <div className="su-switch" role="group" aria-label="日程分组">
          <button aria-pressed={by === 'slot'} onClick={() => setBy('slot')}>按时段</button>
          <button aria-pressed={by === 'device'} onClick={() => setBy('device')}>按设备</button>
        </div>
      </div>
      {booked.length === 0 && <p className="su-empty">还没有人报名。同事选好时间后，会出现在这里。</p>}
      {booked.length > 0 && schedule(sheet, by).map(({ key, members }) => <div className="su-group" key={key}>
        <h4>{by === 'slot' ? <><CalendarDays size={15} />{dateLabel(key)}　{interval(key)}</> :
          <><Smartphone size={15} />{key} · {members.length} 人</>}</h4>
        {members.map(p => <div key={p.id}><span>{p.name}</span>
          <span>{by === 'slot' ? p.choice.device : dateLabel(p.choice.slot) + '　' + interval(p.choice.slot)}</span>
        </div>)}
      </div>)}
      {!!waiting.length && <div className="su-group">
        <h4>候补名单 · {waiting.length} 人</h4>
        {waiting.map(p => <div key={p.id}><span>{p.name} · {p.choice.device}</span>
          <span>{dateLabel(p.choice.slot)} {p.choice.slot.slice(11)} · {p.status === 'reserved' ? '已留位' : '排队中'}</span>
        </div>)}
      </div>}
      {!!booked.length && <button className="action su-outline" onClick={() => download(sheet, by)}>
        <Download />导出{by === 'slot' ? '按时段' : '按设备'}排期表
      </button>}
    </section>
    <section className="su-package">
      <div className="su-row su-between">
        <h3>复测安排包</h3>
        <CopyButton label="复制安排包" text={text} primary={!sheet.invitations.length} />
      </div>
      <pre>{text}</pre>
      <small>只列已报名的人，复制后可以发到群里。</small>
    </section>
  </div>;
}
