import { useState } from 'react';
import { ArrowUp, Crosshair, Plus, SlidersHorizontal, X } from 'lucide-react';
import { otherSide, parts, type Design, type Part, type Side, type Viewport } from '../../api/comparisons';

export interface Input {
  note: string;
  part?: Part;
  viewport?: Viewport;
  otherVersion?: number;
  patch: Partial<Design>;
}

export const blank: Input = { note: '', patch: {} };
export const changed = (input: Input) => !!input.note.trim() || !!Object.keys(input.patch).length;

interface Props {
  input: Input;
  side: Side;
  design: Design;
  sibling: Design;
  blocked: boolean;
  onEdit: (input: Input) => void;
  onSubmit: () => void;
}

const fields = [
  ['headline', '提示标题', 48], ['reason', '失败原因', 96], ['action', '按钮文字', 16],
] as const;

const switches = [
  ['right', '按钮位置', '下方靠左', '右侧'],
  ['filled', '按钮样式', '文字', '实心'],
  ['large', '提示字号', '标准', '放大'],
] as const;

export function Editor({ input, side, design, sibling, blocked, onEdit, onSubmit }: Props) {
  const [advanced, setAdvanced] = useState(false);
  const { note, part, patch } = input;
  const other = otherSide(side);
  const target = part === 'action' ? '「' + design.action + '」按钮' : part && parts[part];
  const dirty = changed(input);

  function set<K extends keyof Design>(key: K, value: Design[K]) {
    const next = { ...patch, [key]: value };
    if (value === design[key]) delete next[key];
    onEdit({ ...input, patch: next });
  }

  const sameCopy = design.reason === sibling.reason;
  const suggestions = [
    design.right ? '按钮靠左' : design.action === '重试' ? '重试放右边' : '按钮靠右',
    sameCopy ? design.filled ? '用文字按钮' : '改成实心按钮' : '保留 ' + other + ' 版失败原因',
    design.large ? '恢复字号' : '放大文字',
  ];
  return <form className="pair-editor" onSubmit={e => { e.preventDefault(); if (dirty && !blocked) onSubmit(); }}>
    <div className="pair-editor-bar">
      <label htmlFor="pair-note">改 {side} 版</label>
      {target && <button type="button" className="pair-anchor" onClick={() => onEdit({ ...input, part: undefined, viewport: undefined })}
        aria-label={'取消定位' + target}><Crosshair size={14} />{target}<X size={14} /></button>}
      {!target && <span className="pair-hint">点画面选位置，也可以直接写</span>}
      <button type="button" className="action" aria-expanded={advanced} onClick={() => setAdvanced(!advanced)}>
        <SlidersHorizontal />手动调整{Object.keys(patch).length > 0 && ' (' + Object.keys(patch).length + ')'}
      </button>
    </div>
    {advanced && <div className="pair-fields">
      <label>提醒位置
        <select value={patch.layout ?? design.layout} onChange={e => set('layout', e.target.value as Design['layout'])}>
          <option value="banner">页顶提醒</option><option value="inline">放在行内</option>
        </select>
      </label>
      {switches.map(([key, label, off, on]) => <label key={key}>{label}
        <select value={String(patch[key] ?? design[key])} onChange={e => set(key, e.target.value === 'true')}>
          <option value="false">{off}</option><option value="true">{on}</option>
        </select>
      </label>)}
      {fields.map(([key, label, limit]) => <label key={key}>{label}
        <input required maxLength={limit} value={patch[key] ?? design[key]} onChange={e => set(key, e.target.value)} />
      </label>)}
    </div>}
    <div className="pair-compose">
      <textarea id="pair-note" aria-label="修改意见" maxLength={400} rows={1}
        placeholder={'例如，' + suggestions[0] + '，' + (sameCopy ? suggestions[2] : '用 ' + other + ' 版文案')}
        value={note} onChange={e => onEdit({ ...input, note: e.target.value.replace(/[\r\n]/g, ' ') })} />
      <button className={dirty ? 'primary' : 'action'} disabled={!dirty || blocked}><ArrowUp />生成修订版</button>
    </div>
    <div className="pair-suggestions">
      {suggestions.map(text => <button type="button" key={text} disabled={note.includes(text) || note.length + text.length >= 400}
        onClick={() => onEdit({ ...input, note: [note.trim(), text].filter(Boolean).join('，') })}>
        <Plus size={14} />{text}
      </button>)}
      {dirty && <button type="button" onClick={() => onEdit(blank)}>清空修改</button>}
    </div>
  </form>;
}
