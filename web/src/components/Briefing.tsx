import { useEffect, useRef, useState } from 'react';
import { ArrowRight, CalendarDays, CheckCheck, ChevronRight, CircleAlert, CircleCheck, ClipboardCheck, FileDiff, GitMerge, GitPullRequest, GitPullRequestClosed, ImagePlus, Inbox, ListChecks, Mail, MessageCircleQuestion, MessageSquare, MessagesSquare, PackageCheck, Send, X } from 'lucide-react';
import { answerQuestion, asideOption, briefQueue, followUp, fillOption, questionOptions, unreadDeliveries, type BriefRow } from '../api/briefing';
import { example, isCurrent } from '../api/aside';
import { AskButton } from './Aside';
import type { TeamTask } from '../api/dependencies';
import { TeamRehearsal } from './TeamRehearsal';
import { usePages } from './Pagination';
import { PageHeading, useModal } from './WorkspaceShell';
import { PlanReminder, Tools, type ToolsProps } from './WorkspaceTools';

const labels = {
  question: { name: '等你回答', icon: MessageCircleQuestion, tone: 'waiting' },
  blocked: { name: '任务受阻', icon: CircleAlert, tone: 'blocked' },
  delivery_error: { name: '投递异常', icon: CircleAlert, tone: 'blocked' },
  review: { name: '待验收', icon: GitPullRequest, tone: 'review' },
  merged: { name: 'PR 已合并', icon: GitMerge, tone: 'ready' },
  completed: { name: '已交付', icon: PackageCheck, tone: 'ready' },
  closed: { name: '有 PR 关闭未合并', icon: GitPullRequestClosed, tone: 'blocked' },
};

const action = 'action';
const primary = 'primary';

interface Props extends ToolsProps {
  rows: BriefRow[];
  search: string;
  approvals: number;
  active: number;
  emptyWorkspace: boolean;
  onNavigate: (kind: 'inbox' | 'active' | 'general') => void;
  onOpen: (id: string, tab: 'thread' | 'changes') => void;
  onRead: (rows: BriefRow[], read: boolean) => void;
  onAnswer: (row: BriefRow) => void;
  onUse: (repo: string, tasks: TeamTask[]) => void;
}

export function Briefing({ rows, search, approvals, active, emptyWorkspace, onNavigate, onOpen, onRead, onAnswer, onUse, ...tools }: Props) {
  const { overview, onPlans, onAsk, onTool } = tools;
  const [tab, setTab] = useState<string | null>(null);
  const { tabs, current, pendingRead } = briefQueue(rows, search, tab);
  const items = current.items;
  const deliveries = unreadDeliveries(items);
  const pages = usePages(items, JSON.stringify([current.label, search]), '简报');
  const pendingFeedback = overview.feedback?.pending ?? 0;
  const fresh = emptyWorkspace && !pendingFeedback && !approvals && !search && !overview.plans?.revision;
  const [demoOpen, setDemoOpen] = useState<boolean | null>(null);
  const showDemo = demoOpen ?? fresh;
  const date = new Intl.DateTimeFormat('zh-CN', { month: 'long', day: 'numeric', weekday: 'long' }).format(new Date());
  return <div className="content briefing">
    <PageHeading title="交接简报"><span className="brief-date"><CalendarDays size={16} />{date}</span></PageHeading>
    {fresh ? <>
      <section className="quiet">
        <h2><CircleCheck />暂无待处理事项</h2>
        <p>等你答复、受阻或待验收的任务会优先出现在这里。</p>
        <button type="button" onClick={() => onNavigate('general')}>查看全部话题 <ChevronRight size={15} /></button>
      </section>
      <section className="launchers"><h2>快捷工具</h2><Tools {...tools} /></section>
    </> : <div className="brief-layout">
      <section className="min-w-0" aria-label="交接队列">
        {approvals > 0 && <button type="button" onClick={() => onNavigate('inbox')}
          className="mb-3 flex w-full items-center gap-2 rounded-xl border border-amber-400/30 bg-amber-500/10 p-3 text-left text-sm text-amber-200">
          <Inbox className="size-4" /> 有 {approvals} 项发布审批待处理，前往待办与审批 <ArrowRight className="ml-auto size-4" />
        </button>}
        <PlanReminder {...tools} />
        {pendingFeedback > 0 && <button type="button" className="feedback-reminder" onClick={() => onTool({ kind: 'feedback' })}>
          <MessagesSquare size={17} />{pendingFeedback} 条反馈待跟进<ChevronRight size={15} />
        </button>}
        <div className="queue-tabs" role="group" aria-label="简报筛选">
          {tabs.map(t => <button key={t.label} type="button" aria-pressed={current === t} onClick={() => setTab(t.label)}>
            {t.label} {t.label !== '全部' && <span>{t.items.length}</span>}
          </button>)}
        </div>
        {current.label === '未读' && pendingRead > 0 && (
          <button type="button" onClick={() => setTab('待处理')} className="mt-3 inline-flex min-h-9 items-center gap-1.5 text-sm text-amber-200 hover:underline">
            {pendingRead} 项已读，仍需处理 <ArrowRight size={15} />
          </button>
        )}
        {deliveries.length > 1 && <div className="mt-3 text-right">
          <button type="button" className={action} onClick={() => onRead(deliveries, true)}>
            <CheckCheck /> 将 {deliveries.length} 项已交付或合并的结果标为已读
          </button>
        </div>}
        {pages.controls}
        {pages.items.map(row => {
          const planId = row.ticket?.plan_id;
          const prior = row.ticket?.inputs?.slice().reverse().find(i => i.from_person && !i.handed_back_reason
            && i.kind.type === 'router_note' && i.id.startsWith('follow-up:visual:'));
          const target = overview.retest?.targets[row.key];
          const { name, tone, icon: Icon } = labels[row.kind];
          return (
            <article key={row.key} aria-label={row.title} data-tone={tone} className="brief-row">
              <div className="brief-meta">
                <span className="brief-state"><Icon size={15} />{name}</span>
                <span className="brief-origin">{row.sourceLabel}</span>
                <code translate="no">{row.repo}</code><code translate="no">{row.key}</code>
                {row.read && <span className="brief-origin">已读</span>}
                <time dateTime={row.at}>{new Date(row.at).toLocaleString('zh-CN', { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' })}</time>
                <button type="button" onClick={() => onRead([row], !row.read)} className="action mark-read"
                  title={row.read ? '标为未读' : '只标已读，仅在此浏览器保存'}>
                  {row.read ? <Mail /> : <CheckCheck />}<span>{row.read ? '标为未读' : '只标已读'}</span>
                </button>
              </div>
              <h2>{row.title}</h2>
              {row.question && <p data-aside-source="question" className="brief-question">{row.question}</p>}
              {row.summary && <Summary key={row.revision} text={row.summary} />}
              {prior?.kind.text && <details key={prior.id} className="mt-2 text-sm" onToggle={e => {
                if (e.currentTarget.open) e.currentTarget.scrollIntoView({ block: 'nearest' });
              }}>
                <summary className="w-fit cursor-pointer text-rose-200">对照上次批注</summary>
                <p className="mt-2 whitespace-pre-wrap break-words rounded-lg bg-slate-800/60 p-3 leading-6 text-slate-200">{prior.kind.text}</p>
              </details>}
              <div className="brief-actions">
                {row.can_answer && <button type="button" onClick={() => onAnswer(row)} className={primary}>
                  <MessageSquare />直接回答
                </button>}
                {row.kind === 'review' && <button type="button" onClick={() => onOpen(row.key, 'changes')} className={primary}>
                  <FileDiff />查看变更
                </button>}
                {target && row.kind === 'merged' && <button type="button" className={action}
                  onClick={() => onTool({ kind: 'retest', target })}><ClipboardCheck /><span className="pr-number">复测稿 · #{target.number}</span></button>}
                {row.can_follow_up && !row.can_answer && row.kind !== 'review' && <button type="button" className={row.kind === 'blocked' ? primary : action}
                  onClick={() => onAnswer(row)}><MessageSquare />补充续办</button>}
                {overview.feedback && ['review', 'merged', 'completed'].includes(row.kind) &&
                  <button type="button" className={action} onClick={() => onTool({ kind: 'feedback', initial: row })}>
                    <MessagesSquare />反馈回访
                  </button>}
                <AskButton row={row} onAsk={onAsk} />
                {row.can_annotate && <button type="button" className={action}
                  onClick={() => onTool({ kind: 'visual', initial: row })}><ImagePlus />看图提改</button>}
                <button type="button" onClick={() => onOpen(row.key, 'thread')} className={action}>查看话题<ChevronRight /></button>
                {row.prUrl && /^https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/pull\/\d+\/?$/.test(row.prUrl) && (
                  <a href={row.prUrl} target="_blank" rel="noreferrer" className={action}><GitPullRequest />打开 PR</a>
                )}
                {planId && <button type="button" className={action} onClick={() => onPlans({ id: planId })}><ListChecks />查看托付</button>}
                {row.can_follow_up && row.kind === 'review' && <button type="button" className={action}
                  onClick={() => onAnswer(row)}><MessageSquare />补充续办</button>}
              </div>
            </article>
          );
        })}
        {!items.length && <div className="quiet">
          <h2><CircleCheck />{search ? '没有匹配的更新' : current.label === '全部' ? '暂无交接事项' : '暂无' + current.label + '事项'}</h2>
          <p>{search ? '换个关键词或切换筛选条件。' : '有新问题或交付时，简报会在这里更新。'}</p>
          <button type="button" onClick={() => onNavigate(active ? 'active' : 'general')}>
            {active ? '查看 ' + active + ' 项执行中的任务' : '查看全部话题'} <ChevronRight size={15} />
          </button>
        </div>}
      </section>
      <section className="tool-rail"><h2>快捷工具</h2><Tools {...tools} compact />
        <p>选中问题或汇报中的一句话，就能单独旁问。已读状态仅保存在此浏览器。</p>
      </section>
    </div>}
    {/* Preserve an edited rehearsal through polling and collapse. */}
    <div hidden={!showDemo} onFocus={() => setDemoOpen(true)} onChange={() => setDemoOpen(true)}>
      {(showDemo || demoOpen !== null) && <TeamRehearsal overview={overview} onUse={onUse} onClose={() => setDemoOpen(false)} inline />}
    </div>
    {fresh && !showDemo && <button type="button" className="action mt-5" onClick={() => setDemoOpen(true)}>展开团队派发演练 <ChevronRight /></button>}
  </div>;
}

function Summary({ text }: { text: string }) {
  const [expanded, setExpanded] = useState(false);
  const preview = text.split('\n', 4).join('\n').slice(0, 180);
  return (
    <div className="mt-1.5 text-sm leading-relaxed text-slate-300">
      <p data-aside-source="summary" className="whitespace-pre-wrap break-words">{expanded || text === preview ? text : preview + '…'}</p>
      {text !== preview && <button type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}
        className="py-1 text-xs text-indigo-200 hover:underline">{expanded ? '收起' : '展开完整汇报'}</button>}
    </div>
  );
}

interface AnswerProps {
  row: BriefRow;
  current?: BriefRow;
  initialText?: string;
  carried?: string;
  onClose: (text: string) => void;
  onSuccess: () => void;
  onRefresh: () => Promise<void>;
}

export function AnswerDialog({ row, current, initialText, carried, onClose, onSuccess, onRefresh }: AnswerProps) {
  const dialog = useModal();
  const input = useRef<HTMLTextAreaElement>(null);
  const [text, setText] = useState(initialText ?? '');
  const [alternatives, setAlternatives] = useState<ReturnType<typeof asideOption> | null>(null);
  const [simulated, setSimulated] = useState(false);
  const [failure, setFailure] = useState('');
  const [sending, setSending] = useState(false);
  const demo = row === example;
  const fromAside = initialText !== undefined;
  const follow = row.kind !== 'question';
  const stale = !isCurrent(row, current);
  const options = questionOptions(row.question);
  const prompt = options.length ? row.question.split('\n').slice(0, -options.length).join('\n') : row.question;
  useEffect(() => {
    if (matchMedia('(pointer: fine)').matches) input.current?.focus();
  }, []);

  function choose(option: string) {
    const next = carried ? asideOption(text, options, option, carried) : null;
    setAlternatives(next && next.replace !== next.keep ? next : null);
    if (!next?.unresolved) {
      setText(next?.replace ?? fillOption(text, options, option));
      input.current?.focus();
    }
  }

  async function send() {
    if (stale || sending || alternatives?.unresolved || !text.trim()) return;
    if ([...text.trim()].length > 4000) {
      setFailure('请将回复缩短到 4000 字以内');
      return;
    }
    setFailure('');
    if (demo) {
      setSimulated(true);
      return;
    }
    setSending(true);
    try {
      if (follow) await followUp(row, text);
      else await answerQuestion(row, text);
      onSuccess();
    } catch (e) {
      setFailure(e instanceof Error ? e.message : '答复失败，请重试');
      setSending(false);
    }
    void onRefresh();
  }

  const close = () => simulated ? onSuccess() : onClose(text);
  return (
    <dialog ref={dialog} aria-labelledby="answer-title" onCancel={e => { e.preventDefault(); if (!sending) close(); }}
      className="fixed inset-0 m-auto max-h-[90dvh] w-[min(92vw,500px)] rounded-2xl border border-slate-700 bg-overlay p-5 text-slate-100 backdrop:bg-black/65">
      <div className="flex items-center justify-between gap-3">
        <h2 id="answer-title" className="font-semibold">{follow ? '补充给' : '答复'} {row.key} · {row.sourceLabel}</h2>
        <button type="button" aria-label="关闭答复" className={action} disabled={sending} onClick={close}><X className="size-4" /></button>
      </div>
      {simulated ? <div className="mt-4 space-y-4 text-sm">
        <p role="status" className="text-teal-200">演练完成。示例工单只收到下方文字，旁问留在本页。没有派发任务。</p>
        <blockquote className="whitespace-pre-wrap break-words border-l-2 border-slate-600 pl-3">{text.trim()}</blockquote>
        <button type="button" className={primary} onClick={onSuccess}>结束演练</button>
      </div> : <>
        <p className="mt-2 break-words text-sm text-slate-300">{row.title}</p>
        <p id="answer-question" className="my-4 max-h-[22dvh] overflow-auto whitespace-pre-wrap break-words text-sm leading-6 text-amber-100">{follow ? row.summary : prompt}</p>
        {options.length > 0 && (
          <div className="mb-3 flex flex-wrap gap-2">
            {options.map(option => (
              <button key={option} type="button" disabled={sending || stale} aria-pressed={text.startsWith(option)}
                className={action + ' max-w-full border border-indigo-400/30 text-left aria-pressed:bg-indigo-500/20 aria-pressed:text-indigo-100'}
                onClick={() => choose(option)}>
                <span className="break-words">{option}</span>
              </button>
            ))}
          </div>
        )}
        {alternatives && <div className="mb-2 text-xs text-slate-300" role="group" aria-label="处理带回内容">
          <p>{alternatives.unresolved ? `准备改选「${alternatives.replace}」。带回的文字已改写，请选择如何处理。` : '请核对旧决定与新选项是否冲突。'}</p>
          {(['replace', 'keep'] as const).map(key => <button key={key} type="button"
            className={action + ' aria-pressed:bg-selected aria-pressed:text-accent'} disabled={stale || sending}
            aria-pressed={!alternatives.unresolved && text === alternatives[key]}
            onClick={() => { setText(alternatives[key]); setAlternatives({ ...alternatives, unresolved: false }); }}>
            {key === 'replace' ? '替换带回内容' : '保留为补充'}
          </button>)}
        </div>}
        <textarea ref={input} rows={3} aria-label="给当前工单的答复" aria-describedby="answer-question" readOnly={stale || sending} value={text}
          onChange={e => { setText(e.target.value); setAlternatives(null); }}
          placeholder={options.length ? '选一项后补充，或直接写下你的决定' : '写下你的决定'}
          className="w-full rounded-xl border border-slate-700 bg-field p-3 text-sm focus:border-indigo-400 focus:outline-none" />
        {fromAside && <p className="mt-1 text-xs leading-5 text-teal-200">只带回输入框里的文字，旁问对话不会提交。</p>}
        {fromAside && text.trim() && !alternatives?.unresolved && <div className="mt-2 text-sm">
          <h3 className="text-xs text-slate-400">最终预览</h3>
          <p className="max-h-32 overflow-auto whitespace-pre-wrap break-words">{text.trim()}</p>
        </div>}
        {follow && row.ticket?.ended && <p className="mt-1 text-xs leading-5 text-amber-200">确认后将重新打开已结束的工单，执行者可能修改文件。</p>}
        <p className="mt-1 text-xs leading-5 text-slate-400">{demo ? '模拟确认不会触发真实任务。' :
          '仅续办此工单。后续结果仍按原渠道投递。发布审批需要单独确认。'}</p>
        {(stale || failure) && <p role="alert" className="mt-2 text-sm text-amber-200">
          {stale ? '简报已变化，无法再提交。可复制草稿，关闭后查看最新进展。' : failure}
        </p>}
        <div className="mt-4 flex justify-end gap-2">
          <button type="button" disabled={sending} className={action} onClick={close}>{fromAside ? '返回旁问' : '取消'}</button>
          <button type="button" disabled={stale || sending || alternatives?.unresolved || !text.trim()} onClick={() => void send()} className={primary}>
            <Send className="size-3.5" /> {sending ? '提交中…' : demo ? '模拟确认答复' : follow ? '确认补充并续办' : '确认答复并继续'}
          </button>
        </div>
      </>}
    </dialog>
  );
}
