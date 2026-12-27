import { lazy, Suspense } from 'react';
import { ChevronRight, ClipboardCheck, GitFork, ImagePlus, ListChecks, LockKeyhole, X } from 'lucide-react';
import { type BriefRow, when } from '../api/briefing';
import { example, passages, type AsideTarget } from '../api/aside';
import type { TeamTask } from '../api/dependencies';
import type { NexusOverview } from '../types/nexus';
import type { Target } from '../api/retest';
import { Modal } from './WorkspaceShell';
import { TeamRehearsal } from './TeamRehearsal';

const VisualReview = lazy(() => import('./VisualReview'));
const RetestDialog = lazy(() => import('./RetestDrafts'));

export type Tool = ({ kind: 'visual'; initial?: BriefRow } | { kind: 'retest'; target?: Target } | { kind: 'rehearsal' }) & {
  opener: HTMLElement;
};

export interface PlanRequest {
  source?: string;
  id?: string;
  opener: HTMLElement;
}

export interface ToolsProps {
  overview: NexusOverview;
  onPlans: (target: PlanRequest) => void;
  onAsk: (target: AsideTarget, opener: HTMLElement) => void;
  onTool: (tool: Tool | null) => void;
}

export function Tools({ overview, onPlans, onAsk, onTool, compact }: ToolsProps & { compact?: boolean }) {
  const { plans, retest } = overview;
  const formats = Object.values(retest?.repos ?? {});
  const pending = formats.reduce((sum, f) => sum + f.pending, 0);
  const items = [
    ...(plans ? [{
      title: plans.revision ? '打开托付' : '拆开跟进', icon: ListChecks, tone: 'accent',
      hint: plans.revision ? (plans.remaining ? plans.remaining + ' 件待跟进' : '回顾已完成事项') : '把一句话拆成多件事',
      open: (opener: HTMLElement) => onPlans({ source: plans.revision ? undefined : '', opener }),
    }] : []),
    { title: '看图提改', icon: ImagePlus, tone: 'review', hint: '在截图上标出修改点',
      open: (opener: HTMLElement) => onTool({ kind: 'visual', opener }) },
    ...(retest ? [{
      title: formats.some(f => f.version) ? '复测草稿' : '试写复测稿', icon: ClipboardCheck, tone: 'ready',
      hint: pending > 0 ? pending + ' 待核对' : '为合并的 PR 准备复测稿',
      open: (opener: HTMLElement) => onTool({ kind: 'retest', opener }),
    }] : []),
    { title: '只问一下', icon: LockKeyhole, tone: 'private', hint: '试试旁问，保留原话题',
      open: (opener: HTMLElement) => onAsk({ row: example, passage: passages(example)[0] }, opener) },
    ...(compact ? [{
      title: '团队派发演练', icon: GitFork, tone: 'sandbox', hint: '模拟合并，不改仓库',
      open: (opener: HTMLElement) => onTool({ kind: 'rehearsal', opener }),
    }] : []),
  ];
  return <div className={compact ? 'tools compact' : 'tools'}>
    {items.map(({ title, hint, icon: Icon, tone, open }) =>
      <button key={tone} type="button" aria-description={hint} data-dialog-launcher={tone}
        onClick={event => open(event.currentTarget)}>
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
    <button type="button" className="flex flex-1 items-center gap-2 text-left" onClick={event => onPlans({ opener: event.currentTarget })}>
      <ListChecks size={17} />多件托付
      <span>{plans.remaining} 件待跟进{plans.next_on && ' · ' + when(plans.next_on)}</span>
      <ChevronRight size={14} />
    </button>
    <button type="button" className="action" onClick={event => onPlans({ source: '', opener: event.currentTarget })}>新建</button>
  </div>;
}

export function ToolDialog({ tool, rows, onOpen, onRefresh, onUse, overview, onTool }: Pick<ToolsProps, 'overview' | 'onTool'> & {
  tool: Tool; rows: BriefRow[]; onOpen: (key: string) => void;
  onRefresh: () => Promise<void>; onUse: (repo: string, tasks: TeamTask[]) => void;
}) {
  const close = () => onTool(null);
  if (tool.kind === 'rehearsal') return <Modal label="团队派发演练" opener={tool.opener} onClose={close} className="demo-sheet">
    <TeamRehearsal overview={overview} onUse={onUse} onClose={close} />
  </Modal>;
  return <Suspense fallback={<p role="status">正在打开工具…</p>}>
    {tool.kind === 'visual' && <VisualReview initial={tool.initial} opener={tool.opener} rows={rows} onClose={close}
      onRefresh={onRefresh} onThread={key => { close(); onOpen(key); }} />}
    {tool.kind === 'retest' && overview.retest && <RetestDialog index={overview.retest}
      target={tool.target} opener={tool.opener} onRefresh={onRefresh} onClose={close} />}
  </Suspense>;
}
