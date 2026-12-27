import { lazy, Suspense } from 'react';
import { CalendarClock, ChevronRight, ClipboardCheck, Columns2, GitFork, ImagePlus, ListChecks, LockKeyhole, MessagesSquare, X } from 'lucide-react';
import { type BriefRow, when } from '../api/briefing';
import { example, passages, type AsideTarget } from '../api/aside';
import type { TeamTask } from '../api/dependencies';
import type { NexusOverview } from '../types/nexus';
import type { Target } from '../api/retest';
import { Modal } from './WorkspaceShell';
import { TeamRehearsal } from './TeamRehearsal';

const FeedbackDialog = lazy(() => import('./FeedbackDialog'));
const Signup = lazy(() => import('../signup/Organizer'));
const Comparisons = lazy(() => import('./comparisons'));
const VisualReview = lazy(() => import('./VisualReview'));
const RetestDialog = lazy(() => import('./RetestDrafts'));

export type Tool =
  | { kind: 'feedback'; initial?: BriefRow }
  | { kind: 'signup' }
  | { kind: 'compare'; prompt?: string }
  | { kind: 'visual'; initial?: BriefRow }
  | { kind: 'retest'; target?: Target }
  | { kind: 'rehearsal' }
  | { kind: 'tools' };

export interface ToolsProps {
  overview: NexusOverview;
  onPlans: (target: { source?: string; id?: string }) => void;
  onAsk: (target: AsideTarget) => void;
  onTool: (tool: Tool | null) => void;
}

export function Tools({ overview, onPlans, onAsk, onTool, compact }: ToolsProps & { compact?: boolean }) {
  const { plans, retest, feedback } = overview;
  const formats = Object.values(retest?.repos ?? {});
  const pending = formats.reduce((sum, f) => sum + f.pending, 0);
  const items = [
    ...(plans ? [{
      id: 'plans', title: plans.revision ? '打开托付' : '拆开跟进', icon: ListChecks, tone: 'accent',
      hint: plans.revision ? (plans.remaining ? plans.remaining + ' 件待跟进' : '回顾已完成事项') : '把一句话拆成多件事',
      open: () => onPlans(plans.revision ? {} : { source: '' }),
    }] : []),
    { id: 'visual', title: '看图提改', icon: ImagePlus, tone: 'review', hint: '在截图上标出修改点', open: () => onTool({ kind: 'visual' }) },
    ...(retest ? [{
      id: 'retest', title: formats.some(f => f.version) ? '复测草稿' : '试写复测稿', icon: ClipboardCheck, tone: 'ready',
      hint: pending > 0 ? pending + ' 待核对' : '为合并的 PR 备稿',
      open: () => onTool({ kind: 'retest' }),
    }] : []),
    { id: 'ask', title: '只问一下', icon: LockKeyhole, tone: 'private', hint: '试试旁问，保留原话题',
      open: () => onAsk({ row: example, passage: passages(example)[0] }) },
    { id: 'compare', title: '双版对照', icon: Columns2, tone: 'sandbox', hint: '并排试用，点着改', open: () => onTool({ kind: 'compare' }) },
    ...(feedback ? [{
      id: 'feedback', title: '反馈回访', icon: MessagesSquare, tone: 'waiting',
      hint: feedback.pending ? feedback.pending + ' 条反馈待跟进' : '跟到对方确认解决',
      open: () => onTool({ kind: 'feedback' }),
    }] : []),
    { id: 'signup', title: '报名约齐', icon: CalendarClock, tone: 'waiting', hint: '一句话约人排期', open: () => onTool({ kind: 'signup' }) },
    ...(compact ? [{
      id: 'rehearsal', title: '团队派发演练', icon: GitFork, tone: 'sandbox', hint: '模拟合并，不改仓库',
      open: () => onTool({ kind: 'rehearsal' }),
    }] : []),
  ];
  return <div className={compact ? 'tools compact' : 'tools'}>
    {items.map(({ id, title, hint, icon: Icon, tone, open }) =>
      <button key={id} data-tool={id} type="button" aria-description={hint} onClick={open}>
        <span className="tool-icon" data-tone={tone}><Icon /></span>
        <span><strong>{title}</strong><small aria-hidden="true">{hint}</small></span>
        <ChevronRight className="tool-chevron" size={15} />
      </button>)}
  </div>;
}

export function PlanReminder({ overview, onPlans }: Pick<ToolsProps, 'overview' | 'onPlans'>) {
  const { plans } = overview;
  if (!plans?.revision || !plans.remaining) return null;
  return <div className="plan-reminder">
    <button type="button" className="flex flex-1 items-center gap-2 text-left" onClick={() => onPlans({})}>
      <ListChecks size={17} />多件托付
      <span>{plans.remaining} 件待跟进{plans.next_on && ' · ' + when(plans.next_on)}</span>
      <ChevronRight size={14} />
    </button>
    <button type="button" className="action" onClick={() => onPlans({ source: '' })}>新建</button>
  </div>;
}

export function ToolDialog({ tool, rows, onOpen, onRefresh, onUse, onPrepare, ...props }: ToolsProps & {
  tool: Tool; rows: BriefRow[]; onOpen: (key: string) => void;
  onPrepare: (draft: string) => void;
  onRefresh: () => Promise<void>; onUse: (repo: string, tasks: TeamTask[]) => void;
}) {
  const close = () => props.onTool(null);
  if (tool.kind === 'tools') return <Modal label="快捷工具" onClose={close}>
    <div className="modal-head"><h2>快捷工具</h2><button className="icon-btn" aria-label="关闭工具" onClick={close}><X /></button></div>
    <Tools {...props} compact onPlans={target => { close(); props.onPlans(target); }} onAsk={target => { close(); props.onAsk(target); }} />
  </Modal>;
  if (tool.kind === 'rehearsal') return <Modal label="团队派发演练" onClose={close} className="demo-sheet">
    <TeamRehearsal overview={props.overview} onUse={onUse} onClose={close} />
  </Modal>;
  return <Suspense fallback={<p role="status">正在打开工具…</p>}>
    {tool.kind === 'feedback' && <FeedbackDialog overview={props.overview} initial={tool.initial}
      onClose={close} onRefresh={onRefresh} onThread={key => { close(); onOpen(key); }} />}
    {tool.kind === 'signup' && <Signup onClose={close} />}
    {tool.kind === 'visual' && <VisualReview initial={tool.initial} rows={rows} onClose={close}
      onRefresh={onRefresh} onThread={key => { close(); onOpen(key); }} />}
    {tool.kind === 'compare' && <Comparisons prompt={tool.prompt} onClose={close} onPrepare={onPrepare} />}
    {tool.kind === 'retest' && props.overview.retest && <RetestDialog index={props.overview.retest}
      target={tool.target} onRefresh={onRefresh} onClose={close} />}
  </Suspense>;
}
