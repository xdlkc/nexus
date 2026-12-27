import { ArrowUp, Coffee, SlidersHorizontal } from 'lucide-react';
import type { Management, Rules, Sheet } from './model';

export type Draft = { version: number; text: string; rules?: Rules };

export function RulesEditor({ sheet, draft, setDraft, busy, change, message }: {
  sheet: Sheet; draft?: Draft; setDraft: (draft?: Draft) => void; busy: boolean;
  change: (action: Management) => void; message: string;
}) {
  const { rules, preview, prompt } = sheet;
  const form = draft?.rules ?? rules;
  const edit = (overrides: Partial<Rules>) => setDraft({
    version: draft?.version ?? preview.revision, text: '', rules: { ...form, ...overrides },
  });
  const stale = draft && draft.version !== preview.revision;

  return <section className="su-editor">
    <h3><SlidersHorizontal size={17} />报名规则</h3>
    <p className="su-source">你说“{prompt}”</p>
    <form className="su-command" onSubmit={e => { e.preventDefault(); if (draft?.text.trim()) change({ action: 'edit', text: draft.text }); }}>
      <input aria-label="一句话改规则" maxLength={200} placeholder={rules.groups.some(g => g.device === '安卓') ? '比如，把安卓名额改成 4 个' : '比如，每个时段限 3 人'}
        disabled={busy || !!draft?.rules} value={draft?.text ?? ''}
        onChange={e => setDraft(e.target.value ? { version: draft?.version ?? preview.revision, text: e.target.value } : undefined)} />
      <button className="primary" aria-label="应用修改" disabled={busy || stale || !draft?.text.trim()}><ArrowUp /></button>
    </form>
    <button className="action su-lunch" type="button" disabled={busy || !!draft}
      onClick={() => change({ action: 'edit', text: rules.lunch ? '午休别安排' : '恢复午休' })}>
      <Coffee />{rules.lunch ? '午休别安排' : '恢复午休时段'}
    </button>
    {message && !draft && <p role="status" className="su-ready su-update">{message}</p>}
    <form className="su-fields" onSubmit={e => { e.preventDefault(); change({ action: 'set', rules: form }); }}>
      <fieldset disabled={busy || !!draft?.text}>
        <div className="su-pair">
          {form.groups.map((g, i) => <label key={g.device}>{g.device}名额
            <input type="number" min="1" max="100" required value={g.quota || ''}
              onChange={e => edit({ groups: form.groups.map((item, j) => j === i ? { ...item, quota: Number(e.target.value) } : item) })} />
          </label>)}
          <label>每场上限
            <input type="number" min="1" max="20" required value={form.per_slot || ''}
              onChange={e => edit({ per_slot: Number(e.target.value) })} />
          </label>
        </div>
        <div className="su-pair">
          <label>开始日期<input type="date" required value={form.start} onChange={e => edit({ start: e.target.value })} /></label>
          <label>公开标题<input required maxLength={60} value={form.title} onChange={e => edit({ title: e.target.value })} /></label>
        </div>
        <p className="su-muted">每场 30 分钟，按北京时间排期。{rules.lunch ? '含午休场。' : '已避开午休。'}</p>
        {draft?.rules && <div className="su-row">
          <button className="primary" disabled={stale}>保存规则</button>
          <button className="action" type="button" onClick={() => setDraft()}>放弃修改</button>
        </div>}
      </fieldset>
    </form>
    {stale && <div role="alert" className="su-wait">报名有变化，请先核对最新规则。
      <button className="action su-outline" onClick={() => setDraft()}>重新读取</button>
    </div>}
  </section>;
}
