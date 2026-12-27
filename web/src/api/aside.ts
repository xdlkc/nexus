import type { BriefRow } from './briefing';
import type { RouterLlmConfig } from '../types/nexus';

export interface Passage {
  source: 'summary' | 'question';
  quote: string;
}

export interface AsideTarget {
  row: BriefRow;
  passage: Passage;
}

export interface Turn {
  question: string;
  answer: string;
  evidence: string;
  label: string;
  unknown: string;
  draft: string;
  model: boolean;
}

export const example: BriefRow = {
  key: '示例', kind: 'question', title: '让断线的用户接着下载导出文件',
  sourceLabel: '本地演练', repo: 'sample/export', at: '', revision: 'example',
  read: false, can_answer: false,
  question: '导出文件保留多久？\nA. 保留 24 小时\nB. 退出后立即清理',
  summary: '重试已能复用原文件。退出后立即清理会让次日重试失效。',
};

export function isCurrent(row: BriefRow, latest?: BriefRow) {
  return row === example || (latest?.revision === row.revision
    && row.can_answer === latest.can_answer && row.can_follow_up === latest.can_follow_up);
}

export function passages(row: BriefRow): Passage[] {
  if (row.kind === 'delivery_error') return [];
  const result: Passage[] = [];
  for (const source of ['question', 'summary'] as const) {
    // A choice such as "A. 一天" must stay selectable as one passage.
    for (const line of row[source].split(/\r?\n|(?<=[。！？!?])|(?<=\p{L}{2}\.)[ \t]+/u)) {
      const chars = [...line.trim()];
      for (let i = 0; i < chars.length; i += 500) {
        const quote = chars.slice(i, i + 500).join('').trim();
        if (quote) result.push({ source, quote });
      }
    }
  }
  return result;
}

// Both ends must be in one marked paragraph in this card. A selection in
// another ticket, a trace, or a private reply draft is never an anchor.
export function selectedPassage(row: BriefRow, root: Element, selection: Selection | null): Passage | undefined {
  if (!selection || selection.isCollapsed || selection.rangeCount !== 1) return;
  const paragraph = selection.anchorNode?.parentElement?.closest('[data-aside-source]');
  if (!paragraph || !root.contains(paragraph) || !paragraph.contains(selection.focusNode)) return;
  const source = paragraph.getAttribute('data-aside-source');
  if (source !== 'summary' && source !== 'question') return;
  const quote = selection.toString().trim();
  if (!quote || !row[source].includes(quote)) return;
  return { source, quote };
}

const nextStep = {
  question: '执行者在等你做决定。可以选一项，也可以要求先说明代价。',
  blocked: '执行遇到阻碍。核对下方汇报，补充缺少的条件后可再试。',
  review: '汇报已提交，等你核对结果。可打开话题查看变更。',
  completed: '工单已结束。交付记录本身无法证明改动已经上线。',
  merged: '跟踪的自有 PR 已合并。是否上线、复测通过还需另行确认。',
  closed: '至少一份跟踪的 PR 已关闭且未合并，请先核对关闭原因。',
  delivery_error: '消息投递异常，请先检查原渠道。',
};

export const lookups = ['原需求怎么说？', '上次怎么定的？', '下一步是什么？'] as const;

// Read only the input saved on this ticket, never neighboring triggers from
// the shared conversation or worker history. This path does not call a model.
export function lookup({ row, passage }: AsideTarget, question: typeof lookups[number]): Turn {
  const result = { question, model: false, unknown: '' };
  const inputs = row.ticket?.inputs?.filter(i => !i.handed_back_reason) ?? [];
  const quote = passage.quote;
  if (question === lookups[0]) {
    const origin = row === example ? '下载中途断线时，第二天重新登录也能拿到同一份导出文件。'
      : inputs.find(i => i.kind.type === 'trigger_fan_out' && i.kind.trigger_id === row.ticket?.origin_trigger_id
        && i.kind.thread_key === row.ticket?.origin_thread_key)?.kind.text_preview;
    const match = origin?.includes(quote);
    return { ...result, label: '原始要求节选', evidence: origin || '',
      answer: !origin ? '这张工单没有可核对的原始要求节选。' : match ? '原始要求中有这段原话。' : '原始要求节选里没有这段原话。',
      unknown: match ? '' : '仅凭字面无法判断需求是否变化，可向执行者核实。',
      draft: '请对照原始要求，说明「' + quote + '」是否符合预期。' };
  }
  if (question === lookups[1]) {
    const prior = inputs.slice().reverse().find(i => i.from_person && (i.kind.type === 'question_answer'
      || (i.kind.type === 'router_note' && i.id.startsWith('follow-up:'))));
    const decision = row === example ? '保留 24 小时，只允许原账号下载。'
      : prior?.kind.answer || prior?.kind.text;
    return { ...result, label: prior?.kind.question ? '当时的答复' : '上次定向答复或补充', evidence: decision || '',
      answer: prior?.kind.question ? '上一次回答的问题是「' + prior.kind.question + '」'
        : decision ? '这是本工单最近一次在工作台确认的原话。' : '本工单还没有定向答复或补充记录。',
      unknown: '这里只核对工作台的定向记录，其他渠道可能有新决定。',
      draft: decision || '关于「' + quote + '」，请先列出可选方案和影响，等我确认。' };
  }
  return { ...result, label: row.question ? '待答问题' : '本轮汇报',
    answer: nextStep[row.kind], evidence: row.question || row.summary,
    draft: row.question ? '关于「' + quote + '」，请先说明各方案的影响和推荐理由，等我确认。'
      : '请补充「' + quote + '」的验证方法和实际结果。' };
}

export async function askModel(
  {row, passage}: AsideTarget, config: RouterLlmConfig, text: string, previous: Turn | undefined, signal: AbortSignal,
): Promise<Turn> {
  const question = text.trim();
  if (row === example || !row.ticket || row.kind === 'delivery_error' || !question || [...question].length > 500
      || !passage.quote.trim() || [...passage.quote].length > 500 || !row[passage.source].includes(passage.quote)) {
    throw new Error('请选择当前工单的原文，选段和问题各限 1 到 500 字');
  }
  const res = await fetch(`/api/tickets/${encodeURIComponent(row.key)}/aside`, {
    method: 'POST', signal, headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      revision: row.revision, source: passage.source, quote: passage.quote, question, provider: config.provider, model: config.model,
      previous: previous?.model ? { question: previous.question, answer: previous.answer } : undefined,
    }),
  });
  const data = await res.json().catch(() => null);
  if (!res.ok || data?.ok !== true) throw new Error(data?.error || '旁问失败，请重试');
  const reply = data.reply;
  const source: Passage['source'] = data.evidence_source;
  if (data.ticket_id !== row.key || data.revision !== row.revision || data.quote !== passage.quote
    || (source !== 'question' && source !== 'summary') || typeof reply?.evidence !== 'string'
    || !reply.evidence.trim() || !row[source].includes(reply.evidence)
    || typeof reply.answer !== 'string' || !reply.answer.trim() || typeof reply.unknown !== 'string'
    || typeof reply.draft !== 'string' || !reply.draft.trim()) {
    throw new Error('回答与当前原文不符，请刷新后重试');
  }
  return { ...reply, label: source === 'question' ? '待答问题' : '本轮汇报', question, model: true };
}
