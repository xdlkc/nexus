import { lazy, Suspense, useEffect, useRef, useState } from 'react';
import { ArrowRight, CheckCheck, CircleAlert, ClipboardCheck, Crosshair, FileDiff, GitBranch, GitMerge, GitPullRequest, GitPullRequestClosed, Inbox, ListChecks, Mail, MessageCircleQuestion, MessageSquare, PackageCheck, Send, X } from 'lucide-react';
import { when, answerQuestion, followUp, fillOption, filterBrief, needsAction, questionOptions, unreadDeliveries, type BriefRow } from '../api/briefing';
import { example, isCurrent, passages, type AsideTarget } from '../api/aside';
import { AskButton } from './Aside';
import type { TeamTask } from '../api/dependencies';
import type { NexusOverview } from '../types/nexus';
import type { Target } from '../api/retest';
import { TeamRehearsal } from './TeamRehearsal';

const VisualReview = lazy(() => import('./VisualReview'));
const RetestDialog = lazy(() => import('./RetestDrafts'));

const labels = {
  question: { name: '等你回答', icon: MessageCircleQuestion, color: 'text-amber-300' },
  blocked: { name: '任务受阻', icon: CircleAlert, color: 'text-rose-300' },
  delivery_error: { name: '投递异常', icon: CircleAlert, color: 'text-rose-300' },
  review: { name: '待验收', icon: GitPullRequest, color: 'text-sky-300' },
  merged: { name: 'PR 已合并', icon: GitMerge, color: 'text-emerald-300' },
  completed: { name: '已交付', icon: PackageCheck, color: 'text-emerald-300' },
  closed: { name: '有 PR 关闭未合并', icon: GitPullRequestClosed, color: 'text-rose-300' },
};

const action = 'inline-flex min-h-9 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs font-medium text-slate-300 hover:bg-slate-800 hover:text-white';
const primary = 'inline-flex min-h-9 items-center justify-center gap-1.5 rounded-lg bg-indigo-600 px-3 text-xs font-medium text-white hover:bg-indigo-500 disabled:opacity-50';

interface Props {
  overview: NexusOverview;
  rows: BriefRow[];
  search: string;
  approvals: number;
  active: number;
  emptyWorkspace: boolean;
  onNavigate: (kind: 'inbox' | 'active' | 'general') => void;
  onOpen: (id: string, tab: 'thread' | 'changes') => void;
  onPlans: (target: { source?: string; id?: string }) => void;
  onRead: (rows: BriefRow[], read: boolean) => void;
  onAnswer: (row: BriefRow) => void;
  onAsk: (target: AsideTarget) => void;
  onRefresh: () => Promise<void>;
  onUse: (repo: string, tasks: TeamTask[]) => void;
}

export function Briefing({ overview, rows, search, approvals, active, emptyWorkspace, onNavigate, onOpen, onRead, onAnswer, onAsk, onUse, onRefresh, onPlans }: Props) {
  const plans = overview.plans;
  const [visual, setVisual] = useState<{ initial?: BriefRow } | null>(null);
  const [retest, setRetest] = useState<{ target?: Target } | null>(null);
  const formats = Object.values(overview.retest?.repos ?? {});
  const pending = formats.reduce((sum, f) => sum + f.pending, 0);
  const [tab, setTab] = useState('未读');
  const [demoOpen, setDemoOpen] = useState<boolean | null>(null);
  const showDemo = demoOpen ?? (emptyWorkspace && !approvals);
  const matches = filterBrief(rows, search);
  const tabs = [
    { label: '未读', items: matches.filter(row => !row.read) },
    { label: '待处理', items: matches.filter(needsAction) },
    { label: '交付', items: matches.filter(row => !needsAction(row)) },
    { label: '已读', items: matches.filter(row => row.read) },
  ];
  const items = tabs.find(t => t.label === tab)!.items;
  const deliveries = unreadDeliveries(items);
  const pendingRead = tabs[1].items.filter(row => row.read).length;

  return (
    <div className="mx-auto max-w-5xl space-y-4">
      {approvals > 0 && (
        <button type="button" onClick={() => onNavigate('inbox')}
          className="flex w-full items-center gap-2 rounded-xl border border-amber-400/30 bg-amber-500/10 p-3 text-left text-sm text-amber-200">
          <Inbox className="size-4" /> 有 {approvals} 项发布审批待处理，前往收件箱 <ArrowRight className="ml-auto size-4" />
        </button>
      )}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap gap-1" aria-label="简报筛选">
          {tabs.map(t => (
            <button key={t.label} type="button" aria-pressed={tab === t.label} onClick={() => setTab(t.label)}
              className={`inline-flex min-h-9 items-center gap-1.5 rounded-lg px-2.5 text-xs font-medium ${
                tab === t.label ? 'bg-indigo-500/20 text-indigo-100' : 'text-slate-400 hover:bg-slate-800 hover:text-slate-200'
              }`}>
              {t.label} <span className="font-mono">{t.items.length}</span>
            </button>
          ))}
        </div>
        <div className="flex flex-wrap gap-2 max-sm:grid max-sm:w-full max-sm:grid-cols-2 max-sm:gap-1.5 max-sm:[&>button]:justify-center max-sm:[&>button]:px-2">
          <button type="button" onClick={() => setVisual({})} title="点图写意见，导出批注图或交回工单"
            className="inline-flex min-h-9 items-center gap-1.5 rounded-lg border border-rose-400/30 bg-rose-400/10 px-3 text-xs font-medium text-rose-200 hover:bg-rose-400/20">
            <Crosshair className="size-3.5" />看图提改
          </button>
          {overview.retest && <button type="button" onClick={() => setRetest({})}
            className="inline-flex min-h-9 items-center gap-1.5 rounded-lg border border-teal-400/30 bg-teal-400/10 px-3 text-xs font-medium text-teal-100 hover:bg-teal-400/20">
            <ClipboardCheck className="size-3.5" />{formats.some(f => f.version) ? '复测草稿' : '试写复测稿'}
            {pending > 0 && <span className="rounded-full bg-teal-300 px-2 py-0.5 font-medium text-slate-950">{pending} 待核对</span>}
          </button>}
          {!items.length && <button type="button" onClick={() => onAsk({ row: example, passage: passages(example)[0] })}
            className="inline-flex min-h-9 items-center gap-1.5 rounded-lg border border-teal-400/30 px-3 text-xs text-teal-200 hover:bg-teal-500/10">
            <MessageCircleQuestion className="size-3.5" /> 试试「只问一下」
          </button>}
          <button type="button" aria-expanded={showDemo} onClick={() => setDemoOpen(!showDemo)}
            className="inline-flex min-h-9 items-center gap-1.5 rounded-lg border border-indigo-500/30 px-3 text-xs text-indigo-200 hover:bg-indigo-500/15">
            <GitBranch className="size-3.5" /> {showDemo ? '收起演练' : '试试团队派发'}
          </button>
        </div>
      </div>
      {plans && <div className="flex items-center gap-2 rounded-xl border border-cyan-300/20 bg-cyan-400/5 px-3 py-2.5 sm:px-4">
        <ListChecks className="mr-1 hidden size-5 text-cyan-300 sm:block" />
        <div className="mr-auto min-w-0">
          <h2 className="text-sm font-semibold text-cyan-50">{plans.revision ? '多件托付' : '一句话托付多件事'}</h2>
          <p className="mt-0.5 text-pretty text-xs leading-5 text-slate-300">{plans.revision
            ? (plans.remaining ? plans.remaining + ' 件待跟进' + (plans.next_on ? ' · ' + when(plans.next_on) : '') : '全部完成，可回看或重新跟进')
            : '分开记进展，下周接着做'}</p>
        </div>
        {plans.revision > 0 && <button type="button" className={action + ' shrink-0 max-sm:hidden'} onClick={() => onPlans({ source: '' })}>新建</button>}
        <button type="button" className="inline-flex min-h-10 shrink-0 items-center gap-1.5 rounded-lg bg-cyan-200 px-3 text-xs font-semibold text-slate-950 hover:bg-cyan-100"
          onClick={() => onPlans(plans.revision ? {} : { source: '' })}>
          {plans.revision ? '打开托付' : '拆开跟进'} <ArrowRight className="size-4" />
        </button>
      </div>}
      {/* Keep an edited draft mounted when collapsed or when the first live ticket arrives. */}
      <div hidden={!showDemo} onFocus={() => setDemoOpen(true)} onChange={() => setDemoOpen(true)}>
        {(showDemo || demoOpen !== null) && <TeamRehearsal overview={overview} onUse={onUse} />}
      </div>
      {tab === '未读' && pendingRead > 0 && (
        <button type="button" onClick={() => setTab('待处理')} className="inline-flex items-center gap-1.5 text-xs text-amber-200 hover:underline">
          {pendingRead} 项已读，仍需处理 <ArrowRight className="size-3.5" />
        </button>
      )}
      {deliveries.length > 1 && (
        <div className="text-right">
          <button type="button" className={action} onClick={() => onRead(deliveries, true)}>
            <CheckCheck className="size-4" /> 将 {deliveries.length} 项已交付或合并的结果标为已读
          </button>
        </div>
      )}
      {items.map(row => {
        const planId = row.ticket?.plan_id;
        const prior = row.ticket?.inputs?.slice().reverse().find(i => i.from_person && !i.handed_back_reason
          && i.kind.type === 'router_note' && i.id.startsWith('follow-up:visual:'));
        const target = overview.retest?.targets[row.key];
        const { name, color, icon: Icon } = labels[row.kind];
        return (
          <article key={row.key} aria-label={row.title} className="rounded-xl border border-slate-800 bg-[#0e1421] p-4">
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-slate-400">
              <span className={`inline-flex items-center gap-1.5 font-medium ${color}`}><Icon className="size-4" /> {name}</span>
              <span>{row.sourceLabel}</span>
              <span className="break-all font-mono text-indigo-300">{row.repo}</span>
              <span className="font-mono">{row.key}</span>
              {row.read && <span>已读</span>}
              <time dateTime={row.at} className="ml-auto">{new Date(row.at).toLocaleString('zh-CN', { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' })}</time>
            </div>
            <h2 className="mt-2 break-words text-base font-semibold leading-6 text-white">{row.title}</h2>
            {row.question && <p data-aside-source="question" className="mt-2 whitespace-pre-wrap break-words text-sm leading-6 text-amber-100">{row.question}</p>}
            {row.summary && <Summary key={row.revision} text={row.summary} />}
            {prior?.kind.text && <details key={prior.id} className="mt-2 text-sm" onToggle={e => {
              if (e.currentTarget.open) e.currentTarget.scrollIntoView({ block: 'nearest' });
            }}>
              <summary className="w-fit cursor-pointer text-rose-200">对照上次批注</summary>
              <p className="mt-2 whitespace-pre-wrap break-words rounded-lg bg-slate-800/60 p-3 leading-6 text-slate-200">{prior.kind.text}</p>
            </details>}
            <div className="mt-3 flex flex-wrap items-center gap-1">
              {planId && <button type="button" className={action + ' text-cyan-200'}
                onClick={() => onPlans({ id: planId })}><ListChecks className="size-4" />查看托付</button>}
              <AskButton row={row} onAsk={onAsk} />
              {row.can_annotate && <button type="button" className={action + ' text-rose-200 hover:bg-rose-400/10'}
                onClick={() => setVisual({ initial: row })}><Crosshair className="size-4" />看图提改</button>}
              {target && row.kind === 'merged' && <button type="button" className={action + ' text-teal-200 hover:bg-teal-400/10'}
                onClick={() => setRetest({ target })}>
                <ClipboardCheck className="size-4" />复测稿 · #{target.number}
              </button>}
              {row.can_answer && (
                <button type="button" onClick={() => onAnswer(row)} className={primary}>
                  <MessageSquare className="size-3.5" /> 直接回答
                </button>
              )}
              {row.prUrl && /^https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/pull\/\d+\/?$/.test(row.prUrl) && (
                <a href={row.prUrl} target="_blank" rel="noreferrer" className={action}>
                  <GitPullRequest className="size-3.5" /> 打开 PR
                </a>
              )}
              {row.kind === 'review' && (
                <button type="button" onClick={() => onOpen(row.key, 'changes')} className={action}>
                  <FileDiff className="size-3.5" /> 查看变更
                </button>
              )}
              <button type="button" onClick={() => onOpen(row.key, 'thread')} className={action}>查看话题 <ArrowRight className="size-3.5" /></button>
              <button type="button" onClick={() => onRead([row], !row.read)} className={action + ' ml-auto'} title="仅更新此浏览器的已读状态">
                {row.read ? <Mail className="size-4" /> : <CheckCheck className="size-4" />}
                {row.read ? '标为未读' : '只标已读'}
              </button>
            </div>
          </article>
        );
      })}
      {!items.length && !(emptyWorkspace && showDemo && !search) && (
        <div className="py-6 text-center text-sm text-slate-300">
          <p>{search ? '当前筛选下没有匹配的更新' : tab === '未读' ? '没有未读的交接事项' : `暂无${tab}记录`}</p>
          <button type="button" className={action + ' mt-2'} onClick={() => onNavigate(active ? 'active' : 'general')}>
            {active ? `查看 ${active} 项执行中的任务` : '查看综合大厅'} <ArrowRight className="size-3.5" />
          </button>
        </div>
      )}
      {visual && <Suspense fallback={<p role="status">正在打开看图提改…</p>}>
        <VisualReview initial={visual.initial} rows={rows} onClose={() => setVisual(null)}
          onRefresh={onRefresh} onThread={key => onOpen(key, 'thread')} />
      </Suspense>}
      {retest && overview.retest && (
        <Suspense fallback={<p role="status">正在打开复测草稿…</p>}>
          <RetestDialog index={overview.retest} target={retest.target} onRefresh={onRefresh} onClose={() => setRetest(null)} />
        </Suspense>
      )}
      {emptyWorkspace && showDemo && <p className="text-center text-xs leading-relaxed text-slate-400">也可以直接在下方发送第一项任务。需要回答的问题、阻塞和交付会出现在这里。</p>}
    </div>
  );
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
  onClose: (text: string) => void;
  onSuccess: () => void;
  onRefresh: () => Promise<void>;
}

export function AnswerDialog({ row, current, initialText, onClose, onSuccess, onRefresh }: AnswerProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const [text, setText] = useState(initialText ?? '');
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
    const el = dialog.current!;
    el.showModal();
    input.current?.focus();
    return () => el.close();
  }, []);

  async function send() {
    if (stale || sending || !text.trim()) return;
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
      className="fixed inset-0 m-auto max-h-[90dvh] w-[min(92vw,500px)] rounded-2xl border border-slate-700 bg-[#101626] p-5 text-slate-100 shadow-xl backdrop:bg-black/70">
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
                onClick={() => { setText(fillOption(text, options, option)); input.current?.focus(); }}>
                <span className="break-words">{option}</span>
              </button>
            ))}
          </div>
        )}
        <textarea ref={input} rows={3} aria-label="给当前工单的答复" aria-describedby="answer-question" readOnly={stale || sending} value={text} onChange={e => setText(e.target.value)}
          placeholder={options.length ? '选一项后补充，或直接写下你的决定' : '写下你的决定'}
          className="w-full rounded-xl border border-slate-700 bg-[#090c14] p-3 text-sm focus:border-indigo-400 focus:outline-none" />
        {fromAside && <p className="mt-1 text-xs leading-5 text-teal-200">只带回输入框里的文字，旁问对话不会提交。</p>}
        {follow && row.ticket?.ended && <p className="mt-1 text-xs leading-5 text-amber-200">确认后将重新打开已结束的工单，执行者可能修改文件。</p>}
        <p className="mt-1 text-xs leading-5 text-slate-400">{demo ? '模拟确认不会触发真实任务。' :
          '仅续办此工单。后续结果仍按原渠道投递。发布审批需要单独确认。'}</p>
        {(stale || failure) && <p role="alert" className="mt-2 text-sm text-amber-200">
          {stale ? '简报已变化，无法再提交。可复制草稿，关闭后查看最新进展。' : failure}
        </p>}
        <div className="mt-4 flex justify-end gap-2">
          <button type="button" disabled={sending} className={action} onClick={close}>{fromAside ? '返回旁问' : '取消'}</button>
          <button type="button" disabled={stale || sending || !text.trim()} onClick={() => void send()} className={primary}>
            <Send className="size-3.5" /> {sending ? '提交中…' : demo ? '模拟确认答复' : follow ? '确认补充并续办' : '确认答复并继续'}
          </button>
        </div>
      </>}
    </dialog>
  );
}
