import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Bot,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Clock,
  Cpu,
  ExternalLink,
  FileDiff,
  GitBranch,
  GitPullRequest,
  Inbox,
  ListChecks,
  Menu,
  MessageSquare,
  RefreshCw,
  Search,
  Send,
  SlidersHorizontal,
  Square,
  Terminal,
  User,
  Plus, PanelLeft, LayoutGrid, MessagesSquare, Settings2, ArrowUp,
  X,
} from 'lucide-react';
import { briefRows, loadRead, readKey, setRead, type BriefRow } from '../api/briefing';
import type { TeamTask } from '../api/dependencies';
import { Brand, WorkspaceRail, channelName, channelHash, interceptNavigation, readChannel, workspaceRepos, Breadcrumb, Modal, type Channel } from './WorkspaceShell';
import { ToolDialog, type Tool } from './WorkspaceTools';
import { Briefing, AnswerDialog } from './Briefing';
import { AsideDialog, AskButton, type AsideDraft } from './Aside';
import { example, type AsideTarget } from '../api/aside';
import { sendWorkspaceMessage } from '../api/client';
import { approvalStatus, getApprovals } from '../api/approvals';
import { matchesTraceKind, traceStepKey } from '../api/traceStream';
import { usePolling, useWorkerTrace } from '../api/usePolling';
import type {
  HarnessCatalog,
  HarnessKind,
  NexusOverview,
  OutboxMessage,
  ThinkEffort,
  Ticket,
  Trigger,
} from '../types/nexus';
import { ApprovalInbox } from './ApprovalInbox';
import { StepTimelineItem } from './StepBadge';
import { TicketDependencies } from './TicketDependencies';
import { WorktreeReview } from './WorktreeReview';
import type { PlanProgressDraft } from './WorkPlans';

const TeamDispatch = React.lazy(() => import('./TeamDispatch').then(module => ({ default: module.TeamDispatch })));
const WorkPlans = React.lazy(() => import('./WorkPlans'));

type StatusFilter = 'all' | 'running' | 'ready' | 'blocked';

type DerivedTicketStatus =
  | 'needs_decision'
  | 'blocked'
  | 'ready_review'
  | 'attention'
  | 'running'
  | 'queued'
  | 'idle'
  | 'completed'
  | 'stopped'
  | 'dropped';

interface ThreadTimelineEntry {
  id: string;
  at: string;
  role: 'user' | 'bot' | 'thinking' | 'report';
  author: string;
  sourceLabel: string;
  text: string;
  question?: string | null;
  prUrl?: string | null;
  statusNote?: string;
}

interface ConversationThread {
  key: string;
  threadKey: string;
  ticket?: Ticket;
  title: string;
  repo: string;
  sourceKind: 'feishu' | 'dingtalk' | 'github' | 'web' | 'slack' | 'gws';
  sourceLabel: string;
  rootActor: string;
  rootText: string;
  createdAt: string;
  latestAt: string;
  derivedStatus: DerivedTicketStatus;
  latestReply?: string;
  latestThinking?: string;
  question?: string | null;
  prUrl?: string | null;
  prLabel?: string | null;
  target?: {
    harness: string;
    provider: string;
    model: string;
    think_effort: string;
  };
  timeline: ThreadTimelineEntry[];
  replyCount: number;
  isOpen: boolean;
}

export interface ComposerState {
  repo: string;
  drafts: Map<string, string>;
  sending: boolean;
}

interface WorkspaceProps {
  overview: NexusOverview;
  composerState: ComposerState;
  setComposerState: React.Dispatch<React.SetStateAction<ComposerState>>;
  planDraft: PlanProgressDraft | null;
  setPlanDraft: (draft: PlanProgressDraft | null) => void;
  harnessCatalogs: Record<string, HarnessCatalog>;
  onRefresh: () => Promise<void>;
  onOpenSwitchModal: (ticket: Ticket) => void;
  onStopTicket: (ticketId: string) => Promise<void>;
  onOpenTrajectory: (ticketId: string) => void;
  onNotify: (msg: string) => void;
  autoRefresh: boolean;
  onToggleAutoRefresh: (next: boolean) => void;
}

export const Workspace: React.FC<WorkspaceProps> = ({
  overview,
  composerState,
  setComposerState,
  planDraft,
  setPlanDraft,
  harnessCatalogs,
  onRefresh,
  onOpenSwitchModal,
  onStopTicket,
  onOpenTrajectory,
  onNotify,
  autoRefresh,
  onToggleAutoRefresh,
}) => {
  const [channel, selectChannel] = useState<Channel>(() => readChannel(overview));
  const [tool, setTool] = useState<Tool | null>(null);
  const [draftVersion, setDraftVersion] = useState(0);
  const [newTask, setNewTask] = useState(false);
  const [collapsed, setCollapsed] = useState(false);
  const [searching, setSearching] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const searchInput = useRef<HTMLInputElement>(null);
  const composerInput = useRef<HTMLTextAreaElement>(null);
  const [narrow, setNarrow] = useState(() => matchMedia('(width < 1200px)').matches);
  const [read, setReadState] = useState(loadRead);
  const [answering, setAnswering] = useState<{ row: BriefRow; draft?: AsideDraft } | null>(null);
  const [asking, setAsking] = useState<AsideTarget | null>(null);
  useEffect(() => {
    const sync = (e: StorageEvent) => {
      if (e.key === readKey || e.key === null) setReadState(loadRead());
    };
    window.addEventListener('storage', sync);
    return () => window.removeEventListener('storage', sync);
  }, []);
  const [statusFilter, setStatusFilter] = useState<StatusFilter>('all');
  const [searchQuery, setSearchQuery] = useState('');
  const [mobileSidebarOpen, setMobileSidebarOpen] = useState(false);

  // Right drawer state
  const [activeThreadKey, setActiveThreadKey] = useState<string | null>(null);
  const [drawerTab, setDrawerTab] = useState<'thread' | 'steps' | 'changes'>('thread');
  const [traceKindFilter, setTraceKindFilter] = useState<string>('all');

  // Expanded thinking/text toggles
  const [expandedThinkingKeys, setExpandedThinkingKeys] = useState<Record<string, boolean>>({});
  const [expandedLongRoots, setExpandedLongRoots] = useState<Record<string, boolean>>({});

  // Main Composer state
  const [plans, setPlans] = useState<{ source?: string; id?: string; composerRepo?: string } | null>(
    () => planDraft ? {} : null,
  );
  const [composerError, setComposerError] = useState('');
  const [showEnginePicker, setShowEnginePicker] = useState(false);
  const [overrideHarness, setOverrideHarness] = useState<string>('');
  const [overrideModel, setOverrideModel] = useState<string>('');
  const [overrideThink, setOverrideThink] = useState<string>('');

  // Thread Reply Composer state
  const [replyDrafts, setReplyDrafts] = useState<Record<string, string>>({});
  const replyText = activeThreadKey ? replyDrafts[activeThreadKey] || '' : '';
  const [replyError, setReplyError] = useState<{ key: string; message: string } | null>(null);
  const [replySending, setReplySending] = useState(false);

  const workspaceRef = useRef<HTMLDivElement>(null);
  const feedEndRef = useRef<HTMLDivElement>(null);
  const feedScrollRef = useRef<HTMLDivElement>(null);
  const threadEndRef = useRef<HTMLDivElement>(null);
  const threadInputRef = useRef<HTMLTextAreaElement>(null);
  const prevChannelSignatureRef = useRef<string>('');

  const configuredRepos = useMemo(() => workspaceRepos(overview), [overview]);
  const composerRepo = channel.kind === 'repo' ? channel.repo :
    configuredRepos.includes(composerState.repo) ? composerState.repo : overview.config.default_repo || configuredRepos[0];
  const composerText = composerState.drafts.get(composerRepo) ?? '';
  const composerSending = composerState.sending;

  function updateComposer(repo: string, update: (text: string) => string) {
    setComposerState(current => {
      const previous = current.drafts.get(repo) ?? '';
      const text = update(previous);
      if (text === previous) return current;
      const drafts = new Map(current.drafts);
      if (text) drafts.set(repo, text);
      else drafts.delete(repo);
      return { ...current, drafts };
    });
  }

  function navigate(next: Channel) {
    selectChannel(next);
    setMobileSidebarOpen(false);
    setSearchQuery('');
    setSearching(false);
    setStatusFilter('all');
    setActiveThreadKey(null);
    setTool(null);
    setNewTask(false);
    feedScrollRef.current?.scrollTo(0, 0);
    const hash = channelHash(next);
    if (window.location.hash !== hash) history.pushState(null, '', hash);
  }

  function find() {
    setSearching(true);
    requestAnimationFrame(() => searchInput.current?.focus());
  }

  useEffect(() => {
    const viewport = matchMedia('(width < 1200px)');
    const resize = () => setNarrow(viewport.matches);
    const key = (event: KeyboardEvent) => {
      if (document.querySelector('dialog[open]')) return;
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        find();
      }
      if (event.key === 'Escape') setActiveThreadKey(null);
    };
    viewport.addEventListener('change', resize);
    window.addEventListener('keydown', key);
    return () => {
      viewport.removeEventListener('change', resize);
      window.removeEventListener('keydown', key);
    };
  }, []);

  useEffect(() => {
    const restore = () => {
      if (location.hash.startsWith('#admin')) return;
      const next = readChannel(overview);
      if (channelHash(channel) !== channelHash(next)) {
        selectChannel(next);
        setSearchQuery('');
        setSearching(false);
        setStatusFilter('all');
        setActiveThreadKey(null);
        setMobileSidebarOpen(false);
        setTool(null);
        setNewTask(false);
      }
    };
    window.addEventListener('hashchange', restore);
    return () => window.removeEventListener('hashchange', restore);
  }, [overview, channel]);

  const defaultActorId = useMemo(() => {
    const actors = overview?.config?.allowed_actors || [];
    if (actors.includes('xdlkc')) return 'xdlkc';
    return actors[0] || 'xdlkc';
  }, [overview]);

  useEffect(() => {
    if (channel.kind !== 'repo') return;
    setComposerState(current => current.repo === channel.repo ? current : { ...current, repo: channel.repo });
  }, [channel, setComposerState]);

  // Build conversation threads from EngineState
  const allThreads = useMemo<ConversationThread[]>(() => {
    const state = overview?.state;
    if (!state) return [];

    const triggersList = Object.values(state.triggers || {});
    const outboxList = Object.values(state.outbox || {});
    const ticketsList = Object.values(state.tickets || {});
    const defaultRepo = overview?.config?.default_repo || 'xdlkc/nexus';

    const triggersByThread = new Map<string, Trigger[]>();
    const triggerById = new Map<string, Trigger>();
    for (const tr of triggersList) {
      triggerById.set(tr.id, tr);
      const arr = triggersByThread.get(tr.thread_key) || [];
      arr.push(tr);
      triggersByThread.set(tr.thread_key, arr);
    }

    const outboxByTicket = new Map<string, OutboxMessage[]>();
    for (const ob of outboxList) {
      if (!ob.ticket_id) continue;
      const arr = outboxByTicket.get(ob.ticket_id) || [];
      arr.push(ob);
      outboxByTicket.set(ob.ticket_id, arr);
    }

    const usedTriggerIds = new Set<string>();
    const conversations: ConversationThread[] = [];

    for (const ticket of ticketsList) {
      const originKey =
        ticket.origin_thread_key ||
        ticket.subscriptions?.[0] ||
        `ticket:${ticket.id}`;

      const matchedTriggersMap = new Map<string, Trigger>();
      if (ticket.origin_trigger_id && triggerById.has(ticket.origin_trigger_id)) {
        const orig = triggerById.get(ticket.origin_trigger_id)!;
        matchedTriggersMap.set(orig.id, orig);
      }
      const relatedThreadKeys = new Set<string>([
        originKey,
        ...(ticket.subscriptions || []),
      ]);
      for (const tk of relatedThreadKeys) {
        for (const tr of triggersByThread.get(tk) || []) {
          matchedTriggersMap.set(tr.id, tr);
        }
      }
      for (const inp of ticket.inputs || []) {
        const tid = inp.kind?.trigger_id;
        if (tid && triggerById.has(tid)) {
          matchedTriggersMap.set(tid, triggerById.get(tid)!);
        }
      }

      const matchedTriggers = Array.from(matchedTriggersMap.values()).sort((a, b) =>
        (a.at || '').localeCompare(b.at || '')
      );
      for (const tr of matchedTriggers) usedTriggerIds.add(tr.id);

      const ticketOutbox = (outboxByTicket.get(ticket.id) || []).sort((a, b) =>
        (a.created_at || '').localeCompare(b.created_at || '')
      );

      const rootTrig =
        (ticket.origin_trigger_id ? triggerById.get(ticket.origin_trigger_id) : undefined) ||
        matchedTriggers[0];

      const sourceMeta = classifySource(
        originKey,
        rootTrig?.source_id,
        rootTrig?.source_kind
      );

      const lastAsg = ticket.assignments?.[ticket.assignments.length - 1];
      const latestReport = lastAsg?.latest_report;
      const derivedStatus = deriveTicketStatus(ticket);
      const { prUrl, prLabel } = extractPrLink(ticket, latestReport?.summary);

      const timeline: ThreadTimelineEntry[] = [];
      for (const tr of matchedTriggers) {
        const src = classifySource(tr.thread_key, tr.source_id, tr.source_kind);
        timeline.push({
          id: `trig-${tr.id}`,
          at: tr.at,
          role: 'user',
          author: formatActorName(tr.actor_id, src.kind),
          sourceLabel: src.label,
          text: tr.text,
        });
      }

      for (const input of ticket.inputs || []) {
        if (input.kind.type === 'router_note' && input.id.startsWith('follow-up:') && input.kind.text) {
          timeline.push({
            id: input.id, role: 'user', at: input.at, author: '工作台用户', sourceLabel: '定向补充',
            text: input.kind.text,
          });
        }
        if (input.kind.type !== 'question_answer') continue;
        timeline.push({
          id: input.id, role: 'user', at: input.at, author: '工作台用户', sourceLabel: '定向答复',
          text: `问题：${input.kind.question}\n答复：${input.kind.answer}`,
        });
      }

      for (const ob of ticketOutbox) {
        const isThinking = ob.body.startsWith('💭');
        timeline.push({
          id: `ob-${ob.id}`,
          at: ob.created_at,
          role: isThinking ? 'thinking' : 'bot',
          author: '奈克斯',
          sourceLabel: isThinking ? '实时进展' : `回复 · ${ob.purpose || ob.status}`,
          text: ob.body,
        });
      }

      // If Worker produced a latestReport whose summary/question isn't already represented in outbox
      const nonThinkingOutbox = ticketOutbox.filter((o) => !o.body.startsWith('💭'));
      if (latestReport && (latestReport.summary || latestReport.question)) {
        const latestNonThinkingText =
          nonThinkingOutbox[nonThinkingOutbox.length - 1]?.body || '';
        const summaryTrimmed = (latestReport.summary || '').trim();
        const isThinkingSummary = summaryTrimmed.startsWith('💭');
        const sameAsOutbox = Boolean(
          latestNonThinkingText &&
            summaryTrimmed &&
            (latestNonThinkingText.includes(summaryTrimmed.slice(0, 40)) ||
              summaryTrimmed.includes(latestNonThinkingText.slice(0, 40)))
        );
        if (!sameAsOutbox || latestReport.question) {
          timeline.push({
            id: `rep-${lastAsg?.id || ticket.id}-${latestReport.at}`,
            at: latestReport.at,
            role: isThinkingSummary ? 'thinking' : 'report',
            author: '奈克斯',
            sourceLabel: latestReport.question
              ? '等待拍板'
              : isThinkingSummary
              ? '实时进展'
              : latestReport.status === 'ready'
              ? '交付汇报'
              : '状态更新',
            text: latestReport.summary,
            question: latestReport.question,
            prUrl,
          });
        }
      }

      timeline.sort((a, b) => (a.at || '').localeCompare(b.at || ''));

      const latestThinking = ticketOutbox
        .filter((o) => o.body.startsWith('💭'))
        .slice(-1)[0]?.body;

      const lastInput = ticket.inputs?.at(-1);
      const queuedAnswer = !lastInput || lastInput.read_by_worker ? undefined
        : lastInput.kind.type === 'question_answer' ? `已答复，等待处理：${lastInput.kind.answer}`
        : lastInput.kind.type === 'router_note' && lastInput.id.startsWith('follow-up:')
          ? `已补充，等待处理：${lastInput.kind.text}` : undefined;
      const latestReply =
        latestReport?.summary?.trim() ||
        queuedAnswer ||
        nonThinkingOutbox[nonThinkingOutbox.length - 1]?.body ||
        undefined;

      const latestAt =
        timeline[timeline.length - 1]?.at ||
        ticket.ended?.at ||
        ticket.updated_at ||
        ticket.created_at;

      const rootActor = rootTrig
        ? formatActorName(rootTrig.actor_id, sourceMeta.kind)
        : '系统任务';

      const rootText = rootTrig?.text || ticket.title;
      const inferredRepo =
        ticket.repo || inferRepoFromThreadKey(originKey) || defaultRepo;

      conversations.push({
        key: ticket.id,
        threadKey: originKey,
        ticket,
        title: ticket.title,
        repo: inferredRepo,
        sourceKind: sourceMeta.kind,
        sourceLabel: sourceMeta.label,
        rootActor,
        rootText,
        createdAt: rootTrig?.at || ticket.created_at,
        latestAt,
        derivedStatus,
        latestReply,
        latestThinking,
        question: isTicketOpen(ticket) ? latestReport?.question?.trim() : null,
        prUrl,
        prLabel,
        target: lastAsg?.target,
        timeline,
        replyCount: Math.max(0, timeline.length - 1),
        isOpen: isTicketOpen(ticket),
      });
    }

    // Group remaining unattached triggers by thread_key (e.g. freshly sent messages in eval)
    const orphanGroups = new Map<string, Trigger[]>();
    for (const tr of triggersList) {
      if (usedTriggerIds.has(tr.id)) continue;
      const arr = orphanGroups.get(tr.thread_key) || [];
      arr.push(tr);
      orphanGroups.set(tr.thread_key, arr);
    }

    for (const [tk, trigs] of orphanGroups.entries()) {
      const threadObj = state.threads?.[tk];
      const isStillQueued = threadObj
        ? (threadObj.queued_trigger_ids?.length || 0) > 0
        : Object.values(state.decisions || {}).every(
            (d) => !trigs.some((tr) => d.trigger_ids?.includes(tr.id))
          );
      if (!isStillQueued) continue;

      trigs.sort((a, b) => (a.at || '').localeCompare(b.at || ''));
      const first = trigs[0];
      const last = trigs[trigs.length - 1];
      const src = classifySource(tk, first.source_id, first.source_kind);
      const repo =
        (typeof first.meta?.repo === 'string' && first.meta.repo) ||
        inferRepoFromThreadKey(tk) ||
        defaultRepo;

      conversations.push({
        key: `thread:${tk}`,
        threadKey: tk,
        title: first.text.split('\n')[0].slice(0, 80),
        repo,
        sourceKind: src.kind,
        sourceLabel: src.label,
        rootActor: formatActorName(first.actor_id, src.kind),
        rootText: first.text,
        createdAt: first.at,
        latestAt: last.at,
        derivedStatus: 'queued',
        latestReply: '正在由双引擎路由 (Jev + Router) 分诊并准备执行…',
        timeline: trigs.map((tr) => ({
          id: `trig-${tr.id}`,
          at: tr.at,
          role: 'user',
          author: formatActorName(tr.actor_id, src.kind),
          sourceLabel: src.label,
          text: tr.text,
        })),
        replyCount: Math.max(0, trigs.length - 1),
        isOpen: true,
      });
    }

    return conversations;
  }, [overview]);

  const rows = useMemo(() => briefRows(allThreads, overview?.briefing ?? {}, read), [allThreads, overview, read]);
  const rowsById = useMemo(() => new Map(rows.map(row => [row.key, row])), [rows]);
  const unread = rows.filter(row => !row.read).length;
  function markRead(items: BriefRow[], read: boolean) {
    try {
      setReadState(setRead(items, read));
    } catch {
      onNotify('浏览器无法保存已读状态，请检查本地存储设置');
    }
  }

  // Sidebar counters
  const approvals = usePolling(channel.kind === 'inbox' ? 'approvals' : null, getApprovals, autoRefresh);
  const approvalRows = approvals.data ?? Object.values(overview?.state.approvals ?? {});
  const pendingApprovals = approvalRows.filter(r => approvalStatus(r) === 'pending').length;
  const stats = useMemo(() => {
    let inboxCount = pendingApprovals;
    let activeCount = 0;
    const repoActiveCounts: Record<string, number> = {};
    const repoInboxCounts: Record<string, number> = {};

    for (const c of allThreads) {
      if (
        c.derivedStatus === 'needs_decision' ||
        c.derivedStatus === 'blocked' ||
        c.derivedStatus === 'ready_review' ||
        c.derivedStatus === 'attention'
      ) {
        inboxCount += 1;
        repoInboxCounts[c.repo] = (repoInboxCounts[c.repo] || 0) + 1;
      }
      if (c.derivedStatus === 'running' || c.derivedStatus === 'queued') {
        activeCount += 1;
        repoActiveCounts[c.repo] = (repoActiveCounts[c.repo] || 0) + 1;
      }
    }

    return { inboxCount, activeCount, repoActiveCounts, repoInboxCounts };
  }, [allThreads, pendingApprovals]);

  // Visible threads for current channel & filters
  const visibleThreads = useMemo(() => {
    if (channel.kind === 'briefing') return [];
    const q = searchQuery.trim().toLowerCase();
    const filtered = allThreads.filter((c) => {
      if (channel.kind === 'inbox') {
        const needsAction =
          c.derivedStatus === 'needs_decision' ||
          c.derivedStatus === 'blocked' ||
          c.derivedStatus === 'ready_review' ||
          c.derivedStatus === 'attention';
        if (!needsAction) return false;
      } else if (channel.kind === 'active') {
        if (c.derivedStatus !== 'running' && c.derivedStatus !== 'queued') return false;
      } else if (channel.kind === 'repo') {
        if (c.repo !== channel.repo) return false;
      } else if (channel.kind === 'source') {
        if (c.sourceKind !== channel.source) return false;
      }

      if (statusFilter === 'running') {
        if (c.derivedStatus !== 'running' && c.derivedStatus !== 'queued') return false;
      } else if (statusFilter === 'ready') {
        if (c.derivedStatus !== 'ready_review' && c.derivedStatus !== 'completed') return false;
      } else if (statusFilter === 'blocked') {
        if (
          c.derivedStatus !== 'needs_decision' &&
          c.derivedStatus !== 'blocked' &&
          c.derivedStatus !== 'attention'
        ) {
          return false;
        }
      }

      if (q) {
        const hay = [
          c.ticket?.id || '',
          c.title,
          c.rootText,
          c.latestReply || '',
          c.question || '',
          c.repo,
          c.rootActor,
          c.prUrl || '',
        ]
          .join(' ')
          .toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });

    if (channel.kind === 'inbox' || channel.kind === 'active') {
      const priority: Record<DerivedTicketStatus, number> = {
        needs_decision: 0,
        attention: 1,
        blocked: 2,
        ready_review: 3,
        running: 4,
        queued: 5,
        idle: 6,
        completed: 7,
        stopped: 8,
        dropped: 9,
      };
      return filtered.sort((a, b) => {
        const pa = priority[a.derivedStatus] ?? 99;
        const pb = priority[b.derivedStatus] ?? 99;
        if (pa !== pb) return pa - pb;
        return (b.latestAt || '').localeCompare(a.latestAt || '');
      });
    }

    // Channel feed: chronological (oldest at top, newest at bottom near composer)
    return filtered.sort((a, b) => (a.latestAt || '').localeCompare(b.latestAt || ''));
  }, [allThreads, channel, statusFilter, searchQuery]);

  // Auto-scroll to newest message when switching channels
  useEffect(() => {
    const sig =
      channel.kind === 'repo'
        ? `repo:${channel.repo}`
        : channel.kind === 'source'
        ? `source:${channel.source}`
        : channel.kind;
    if (channel.kind === 'briefing' && prevChannelSignatureRef.current !== sig) {
      prevChannelSignatureRef.current = sig;
      feedScrollRef.current?.scrollTo({ top: 0 });
    } else if (prevChannelSignatureRef.current !== sig && (visibleThreads.length > 0 || channel.kind === 'inbox')) {
      prevChannelSignatureRef.current = sig;
      if (channel.kind !== 'inbox' && channel.kind !== 'active') {
        requestAnimationFrame(() => {
          feedEndRef.current?.scrollIntoView({ behavior: 'auto' });
        });
      } else {
        feedScrollRef.current?.scrollTo({ top: 0 });
      }
    }
  }, [channel, visibleThreads.length]);

  const activeThread = useMemo(
    () => allThreads.find((c) => c.key === activeThreadKey || c.threadKey === activeThreadKey) || null,
    [allThreads, activeThreadKey]
  );
  const activeBrief = activeThread && rowsById.get(activeThread.key);

  const { data: threadTrace, loading: traceLoading, error: traceError, refresh: refreshTrace } = useWorkerTrace(
    activeThread?.ticket?.id ?? null,
    autoRefresh,
    activeThread?.ticket?.assignments?.at(-1)?.id,
  );

  const activeThreadMessages = useMemo<ThreadTimelineEntry[]>(() => {
    if (!activeThread) return [];
    const base = [...activeThread.timeline];
    const traceSteps =
      threadTrace && threadTrace.ticket_id === activeThread.ticket?.id
        ? threadTrace.steps || []
        : [];

    const normalizePrefix = (s: string) => s.replace(/^💭\s*/, '').trim().slice(0, 48);
    const seen = new Set<string>(
      base.map((entry) => normalizePrefix(entry.text || '')).filter(Boolean)
    );

    for (const step of traceSteps) {
      if (
        step.kind !== 'thinking' &&
        step.kind !== 'message' &&
        step.kind !== 'finish' &&
        step.kind !== 'error'
      ) {
        continue;
      }
      const rawText = (step.detail || '').trim();
      if (!rawText) continue;
      const norm = normalizePrefix(rawText);
      if (norm && seen.has(norm)) continue;
      if (norm) seen.add(norm);

      base.push({
        id: `trace-${traceStepKey(step)}`,
        at: step.at,
        role:
          step.kind === 'thinking'
            ? 'thinking'
            : step.kind === 'finish' || step.kind === 'error'
            ? 'report'
            : 'bot',
        author: '奈克斯',
        sourceLabel:
          step.kind === 'thinking'
            ? '思考进展'
            : step.kind === 'finish'
            ? '执行汇报'
            : step.kind === 'error'
            ? '执行异常'
            : '回复',
        text: step.kind === 'thinking' && !rawText.startsWith('💭') ? `💭 ${rawText}` : rawText,
      });
    }

    return base.sort((a, b) => (a.at || '').localeCompare(b.at || ''));
  }, [activeThread, threadTrace]);

  useEffect(() => {
    if (activeThreadKey && drawerTab === 'thread' && activeThreadMessages.length > 0) {
      requestAnimationFrame(() => {
        threadEndRef.current?.scrollIntoView({ behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth' });
      });
    }
  }, [activeThreadKey, drawerTab, activeThreadMessages.length]);

  const openThread = (c: ConversationThread, tab: 'thread' | 'steps' = 'thread', focusInput = false) => {
    setActiveThreadKey(c.key);
    setDrawerTab(tab);
    if (focusInput && tab === 'thread') {
      setTimeout(() => threadInputRef.current?.focus(), 80);
    }
  };

  const handleSendMainMessage = async () => {
    const trimmed = composerText.trim();
    if (!trimmed || composerSending) return;
    const origin = location.hash;
    setComposerError('');
    setComposerState(current => ({ ...current, sending: true }));
    try {
      const inlineTarget = overrideHarness
        ? {
            harness: overrideHarness,
            model: overrideModel || undefined,
            think_effort: overrideThink || undefined,
          }
        : null;

      await sendWorkspaceMessage({
        text: trimmed,
        repo: composerRepo,
        actorId: defaultActorId,
        inlineTarget,
      });
      updateComposer(composerRepo, current => current === composerText ? '' : current);
      if (workspaceRef.current && location.hash === origin) {
        if (channel.kind === 'briefing') {
          navigate({ kind: 'general' });
        } else if (channel.kind === 'inbox' || (channel.kind === 'source' && channel.source !== 'web')) {
          navigate({ kind: 'repo', repo: composerRepo });
        }
      }
      onNotify(`已发送到 #${shortRepoName(composerRepo)}，奈克斯正在后台接单处理`);
      await onRefresh();
      requestAnimationFrame(() => {
        feedEndRef.current?.scrollIntoView({ behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth' });
      });
    } catch (err) {
      setComposerError(`发送失败，${err instanceof Error ? err.message : '未知错误'}`);
    } finally {
      setComposerState(current => ({ ...current, sending: false }));
    }
  };

  const handleSendThreadReply = async () => {
    const trimmed = replyText.trim();
    if (!trimmed || !activeThread || replySending) return;
    setReplyError(null);
    setReplySending(true);
    try {
      await sendWorkspaceMessage({
        text: trimmed,
        threadKey: activeThread.threadKey,
        repo: activeThread.repo,
        actorId: defaultActorId,
      });
      setReplyDrafts((drafts) => {
        if (drafts[activeThread.key] !== replyText) return drafts;
        const remaining = { ...drafts };
        delete remaining[activeThread.key];
        return remaining;
      });
      onNotify('回复已投递至当前话题，奈克斯会接着上下文继续处理');
      await onRefresh();
    } catch (err) {
      setReplyError({ key: activeThread.key, message: err instanceof Error ? err.message : '请稍后重试' });
    } finally {
      setReplySending(false);
    }
  };

  const draftAcceptance = (c: ConversationThread) => {
    if (!replyDrafts[c.key]?.trim()) {
      setReplyDrafts(drafts => ({
        ...drafts,
        [c.key]: '收到，已确认验收！请总结收尾（如有未合入改动可保持当前 PR 状态）。',
      }));
    } else {
      onNotify('此话题已有未发送的草稿，已保留原文');
    }
    openThread(c, 'thread', true);
  };

  const availableModelsForOverride = useMemo(() => {
    if (!overrideHarness) return [];
    const cat = harnessCatalogs[overrideHarness];
    if (!cat) return [];
    const models: string[] = [];
    for (const [prov, list] of Object.entries(cat.providers || {})) {
      for (const m of list) {
        models.push(prov === cat.default_provider ? m : `${prov}/${m}`);
      }
    }
    return models;
  }, [overrideHarness, harnessCatalogs]);

  useEffect(() => {
    if (newTask && matchMedia('(pointer: fine)').matches) composerInput.current?.focus();
  }, [newTask]);

  const botName = overview.config.feishu.bot_name || '奈克斯';
  const brief = channel.kind === 'briefing';
  const name = channelName(channel);
  const openTeamDraft = (repo: string, initialTasks: TeamTask[]) => {
    setDraftVersion(version => version + 1);
    navigate({ kind: 'repo', repo, initialTasks });
  };
  const rail = <WorkspaceRail overview={overview} repos={configuredRepos} channel={channel} unread={unread}
    stats={stats} threads={allThreads.length} onNavigate={navigate} onClose={() => setMobileSidebarOpen(false)}
    onPlans={() => { setMobileSidebarOpen(false); setPlans(overview.plans?.revision ? {} : { source: '' }); }} />;
  const composer = <div className="composer">
    <div className="task-presets">
      {[
        { label: '排查 Bug 并提 PR', text: '帮我排查并修复这个问题，补齐测试并提交 PR：' },
        { label: '实现新功能', text: '请帮我设计并实现以下新功能：' },
        { label: '审查代码', text: '请对这个模块做一次全面代码审查并给出重构方案：' },
        { label: '整理今日进展', text: '帮我总结一下当前仓库最近的工单进展和待办事项。' },
      ].map(chip => (
        <button key={chip.label} type="button" onClick={() => {
          updateComposer(composerRepo, prev => prev.trim() ? prev + '\n' + chip.text : chip.text);
          composerInput.current?.focus();
        }}>{chip.label}</button>
      ))}
    </div>
    <div className="compose-field">
      {/* Optional Engine Picker Bar */}
      {showEnginePicker && (
        <div className="px-3.5 py-2 border-b border-slate-800/90 flex flex-wrap items-center gap-2 text-xs bg-field rounded-t-2xl">
          <span className="text-slate-400">执行引擎</span>
          <select
            aria-label="执行引擎" value={overrideHarness}
            onChange={(e) => {
              const nextH = e.target.value;
              setOverrideHarness(nextH);
              const cat = harnessCatalogs[nextH];
              setOverrideModel(cat?.default_model || '');
              setOverrideThink(cat?.default_think_effort || '');
            }}
            className="bg-field border border-slate-700 rounded-lg px-2 py-1 text-slate-200 focus:outline-none"
          >
            <option value="">自动路由 (Jev 默认)</option>
            {(['codex', 'claude-code', 'pi-native', 'pi-rpc', 'opencode', 'agy'] as HarnessKind[]).map(
              (h) => (
                <option key={h} value={h}>
                  {h}
                </option>
              )
            )}
          </select>
          {overrideHarness && (
            <>
              <select
                aria-label="执行模型" value={overrideModel}
                onChange={(e) => setOverrideModel(e.target.value)}
                className="bg-field border border-slate-700 rounded-lg px-2 py-1 text-slate-200 max-w-[200px] focus:outline-none"
              >
                <option value="">默认模型</option>
                {availableModelsForOverride.map((m) => (
                  <option key={m} value={m}>
                    {m}
                  </option>
                ))}
              </select>
              <select
                aria-label="推理深度" value={overrideThink}
                onChange={(e) => setOverrideThink(e.target.value)}
                className="bg-field border border-slate-700 rounded-lg px-2 py-1 text-slate-200 focus:outline-none"
              >
                <option value="">默认推理深度</option>
                {(['minimal', 'low', 'medium', 'high', 'xhigh'] as ThinkEffort[]).map((t) => (
                  <option key={t} value={t}>
                    think: {t}
                  </option>
                ))}
              </select>
            </>
          )}
        </div>
      )}

      <textarea
        ref={composerInput} rows={brief ? 5 : 2}
        aria-label="发送新任务"
        value={composerText}
        onChange={e => {
          const text = e.target.value;
          updateComposer(composerRepo, () => text);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            handleSendMainMessage();
          }
        }}
        placeholder={`给 @${botName} 描述任务或提出问题…`}
        className="block w-full resize-none bg-transparent px-4 pt-3 pb-2 text-sm leading-relaxed"
      />
      {composerError && <p role="alert" className="px-4 text-sm text-blocked">{composerError}</p>}
      <div className="compose-bar">
        <label>
          <GitBranch size={15} />
          <select aria-label="任务仓库" disabled={channel.kind === 'repo'}
            value={composerRepo}
            onChange={e => {
              const repo = e.target.value;
              setComposerState(current => ({ ...current, repo }));
            }}>
            {configuredRepos.map(repo => <option key={repo}>{repo}</option>)}
          </select>
        </label>
        <button type="button" aria-expanded={showEnginePicker} title={overrideModel || '选择执行引擎'}
          className="action engine" onClick={() => setShowEnginePicker(v => !v)}>
          <Cpu /><span className="truncate">{overrideHarness
            ? <>{overrideHarness}{overrideModel && <span className="hidden sm:inline"> / {overrideModel}</span>}</> : '自动路由'}</span><ChevronDown />
        </button>
        {overview.plans && composerText.trim() && (
          <button type="button" className="action split-task" disabled={composerSending}
            onClick={() => setPlans({ source: composerText, composerRepo })}><ListChecks />拆成多件</button>
        )}
        <button type="button" className="primary" aria-label="发送给奈克斯" title="Enter 发送，Shift + Enter 换行"
          disabled={!composerText.trim() || composerSending} onClick={handleSendMainMessage}>
          <ArrowUp />{composerSending ? '派发中…' : <span>发送</span>}
        </button>
      </div>
    </div>
  </div>;

  const thread = activeThread && (
    <aside aria-label="话题详情">
      {/* Drawer Header */}
      <div className="px-4 py-3 border-b border-slate-800/90 flex items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <span className="font-bold text-sm text-white">话题详情</span>
            {activeThread.ticket && (
              <span className="text-xs font-mono px-1.5 py-0.5 rounded bg-indigo-500/20 text-indigo-300 border border-indigo-500/30">
                {activeThread.ticket.id}
              </span>
            )}
            <span
              className={`text-xs px-2 py-0.5 rounded-full border ${
                getStatusBadgeMeta(activeThread.derivedStatus).badgeClass
              }`}
            >
              {getStatusBadgeMeta(activeThread.derivedStatus).label}
            </span>
          </div>
          <p className="text-xs text-slate-400 truncate mt-0.5">{activeThread.title}</p>
        </div>
        <button
          type="button"
          aria-label="关闭话题"
          onClick={() => setActiveThreadKey(null)}
          className="p-1.5 rounded-lg hover:bg-slate-800 text-slate-400 hover:text-white cursor-pointer"
        >
          <X className="w-4 h-4" />
        </button>
      </div>

      {/* Drawer Sub-tabs */}
      <div className="thread-tabs">
        <div className="inline-flex rounded-lg bg-field p-0.5 border border-slate-800 text-xs">
          <button
            type="button"
            aria-pressed={drawerTab === 'thread'} onClick={() => setDrawerTab('thread')}
            className={`inline-flex items-center gap-1.5 px-3 py-1 rounded-md font-medium transition cursor-pointer ${
              drawerTab === 'thread'
                ? 'bg-indigo-500/20 text-indigo-300 border border-indigo-500/30'
                : 'text-slate-400 hover:text-slate-200 border border-transparent'
            }`}
          >
            <MessageSquare className="w-3.5 h-3.5" />
            讨论 ({activeThreadMessages.length})
          </button>
          <button
            type="button"
            disabled={!activeThread.ticket}
            aria-pressed={drawerTab === 'steps'} onClick={() => setDrawerTab('steps')}
            className={`inline-flex items-center gap-1.5 px-3 py-1 rounded-md font-medium transition cursor-pointer disabled:opacity-40 ${
              drawerTab === 'steps'
                ? 'bg-emerald-500/20 text-emerald-300 border border-emerald-500/30'
                : 'text-slate-400 hover:text-slate-200 border border-transparent'
            }`}
          >
            <Terminal className="w-3.5 h-3.5" />
            执行步骤
          </button>
          <button
            type="button"
            title="查看变更"
            disabled={!activeThread.ticket}
            aria-pressed={drawerTab === 'changes'} onClick={() => setDrawerTab('changes')}
            className={`inline-flex items-center gap-1.5 px-3 py-1 rounded-md font-medium transition cursor-pointer disabled:opacity-40 ${
              drawerTab === 'changes'
                ? 'bg-sky-500/20 text-sky-300 border border-sky-500/30'
                : 'text-slate-400 hover:text-slate-200 border border-transparent'
            }`}
          >
            <FileDiff className="w-3.5 h-3.5" />
            变更
          </button>
        </div>

        {activeThread.ticket && activeThread.isOpen && (
          <button
            type="button"
            onClick={() => onOpenSwitchModal(activeThread.ticket!)}
            className="text-xs px-2 py-1 rounded-lg bg-slate-800 hover:bg-slate-700 text-slate-200 cursor-pointer"
          >
            切换模型
          </button>
        )}
      </div>

      {/* Drawer Body */}
      {drawerTab === 'changes' && activeThread.ticket ? (
        <WorktreeReview key={activeThread.ticket.id} ticket={activeThread.ticket}
          autoRefresh={autoRefresh} onRefresh={onRefresh} onNotify={onNotify} />
      ) : drawerTab === 'thread' ? (
        <>
          {activeThread.ticket && overview && (
            <TicketDependencies
              key={activeThread.ticket.id}
              ticketId={activeThread.ticket.id}
              tickets={overview.state.tickets}
              autoRefresh={autoRefresh}
              onRefresh={onRefresh}
              onOpen={setActiveThreadKey}
              onNotify={onNotify}
            />
          )}
          <div className="flex-1 overflow-y-auto p-4 space-y-3">
            {activeThreadMessages.map((item) => (
              <div
                key={item.id}
                className={`rounded-xl border p-3 ${
                  item.role === 'user'
                    ? 'border-slate-800 bg-panel'
                    : item.role === 'thinking'
                    ? 'border-amber-500/25 bg-amber-500/5'
                    : 'border-indigo-500/30 bg-indigo-500/5'
                }`}
              >
                <div className="flex items-center justify-between gap-2 mb-1.5">
                  <div className="flex items-center gap-2">
                    {item.role === 'user' ? (
                      <User className="w-3.5 h-3.5 text-sky-400" />
                    ) : (
                      <Bot className="w-3.5 h-3.5 text-indigo-400" />
                    )}
                    <span className="text-xs font-semibold text-slate-100">{item.author}</span>
                    <span className="text-xs px-1.5 py-0.2 rounded bg-slate-800/90 text-slate-400">
                      {item.sourceLabel}
                    </span>
                  </div>
                  <span className="text-xs font-mono text-slate-500 flex items-center gap-1">
                    <Clock className="w-2.5 h-2.5" />
                    {formatExactShortTime(item.at)}
                  </span>
                </div>

                {item.text && (
                  <p data-aside-source={activeBrief && item.text.trim() === activeBrief.summary ? 'summary'
                    : activeBrief && item.text.trim() === activeBrief.question ? 'question' : undefined}
                    className="text-xs text-slate-200 leading-relaxed whitespace-pre-wrap break-words">
                    {item.text}
                  </p>
                )}

                {item.question && (
                  <div className="mt-2 p-2.5 rounded-lg bg-amber-500/10 border border-amber-500/35 text-xs text-amber-200 whitespace-pre-wrap">
                    <span className="font-semibold text-amber-300">等你回答　</span>
                    <span data-aside-source="question">{item.question}</span>
                  </div>
                )}

                {item.prUrl && (
                  <a
                    href={item.prUrl}
                    target="_blank"
                    rel="noreferrer"
                    className="mt-2 inline-flex items-center gap-1 text-xs font-medium px-2.5 py-1 rounded-lg bg-emerald-500/15 text-emerald-300 border border-emerald-500/30"
                  >
                    <GitPullRequest className="w-3 h-3" />
                    打开 Pull Request
                    <ExternalLink className="w-2.5 h-2.5" />
                  </a>
                )}
              </div>
            ))}
            <div ref={threadEndRef} />
          </div>

          {/* Thread Reply Input */}
          <div className="p-3.5 border-t border-slate-800/90 bg-rail space-y-2">
            <div className="text-xs text-slate-400 flex flex-wrap items-center justify-between">
              {activeBrief && <AskButton row={activeBrief} onAsk={setAsking} />}
              <span>
                {activeThread.ticket
                  ? overview?.state.dependencies?.[activeThread.ticket.id]
                    ? `回复将加入 ${activeThread.ticket.id} 的上下文，满足依赖后处理`
                    : `回复将续办 ${activeThread.ticket.id}`
                  : '追加消息到当前话题上下文'}
              </span>
              <span className="font-mono text-slate-500">
                #{shortRepoName(activeThread.repo)}
              </span>
            </div>
            {replyError?.key === activeThread.key && <p className="mb-2 text-sm text-blocked" role="alert">回复失败，{replyError.message}</p>}
            <div className="rounded-xl border border-slate-700/80 bg-field focus-within:border-indigo-500/70 transition">
              <textarea
                ref={threadInputRef}
                rows={3}
                aria-label="回复当前话题"
                value={replyText}
                onChange={(e) => {
                  const value = e.target.value;
                  setReplyDrafts((drafts) => ({ ...drafts, [activeThread.key]: value }));
                }}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                    e.preventDefault();
                    handleSendThreadReply();
                  }
                }}
                placeholder={
                  activeThread.question
                    ? '输入你的拍板决定，奈克斯会立刻继续执行…'
                    : '在话题中追问进展、补充上下文或提出修改意见…'
                }
                className="w-full px-3 pt-2.5 pb-1 bg-transparent text-xs text-slate-100 placeholder:text-slate-500 resize-none focus:outline-none"
              />
              <div className="px-2.5 pb-2 flex items-center justify-between">
                <span className="text-xs text-slate-500">Enter 发送 · Shift+Enter 换行</span>
                <button
                  type="button"
                  disabled={!replyText.trim() || replySending}
                  onClick={handleSendThreadReply}
                  className="inline-flex items-center gap-1 px-3 py-1 rounded-lg bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 text-xs font-semibold text-white transition cursor-pointer"
                >
                  <Send className="w-3 h-3" />
                  {replySending ? '发送中…' : '回复话题'}
                </button>
              </div>
            </div>
          </div>
        </>
      ) : (
        <div className="flex-1 flex flex-col min-h-0">
          <div className="px-4 py-2.5 border-b border-slate-800/80 flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap gap-1">
              {[
                { id: 'all', label: '全部' },
                { id: 'thinking', label: '思考' },
                { id: 'tool_call', label: '工具' },
                { id: 'file_change', label: '文件变更' },
                { id: 'verification', label: '测试与验证' },
                { id: 'tool_result', label: '输出' },
                { id: 'finish', label: '汇报' },
              ].map((f) => (
                <button
                  key={f.id}
                  type="button"
                  onClick={() => setTraceKindFilter(f.id)}
                  className={`px-2 py-0.5 rounded text-xs cursor-pointer ${
                    traceKindFilter === f.id
                      ? 'bg-indigo-500/20 text-indigo-300 border border-indigo-500/35'
                      : 'bg-slate-900 text-slate-400 border border-slate-800'
                  }`}
                >
                  {f.label}
                </button>
              ))}
            </div>
            <button
              type="button"
              onClick={() => onOpenTrajectory(activeThread.key)}
              className="text-xs text-indigo-400 hover:text-indigo-300 cursor-pointer"
            >
              查看完整轨迹
            </button>
          </div>

          <div className="flex-1 overflow-y-auto p-4">
            {traceError && <div role="alert" className="text-xs text-amber-300">无法更新轨迹。{traceError}</div>}
            {traceLoading && !threadTrace ? (
              <div className="text-xs text-slate-400 text-center py-8">正在加载执行步骤…</div>
            ) : (threadTrace?.steps || []).length === 0 ? (
              <div className="text-xs text-slate-400 text-center py-8">暂无记录步骤</div>
            ) : (
              (threadTrace?.steps || [])
                .filter((s) => matchesTraceKind(s, traceKindFilter))
                .map((step) => (
                  <StepTimelineItem key={traceStepKey(step)} step={step} />
                ))
            )}
          </div>
        </div>
      )}
    </aside>
  );

  return (
    <div className="workspace" ref={workspaceRef}>
      {!collapsed && <aside className="rail">{rail}</aside>}
      {mobileSidebarOpen && <Modal label="工作台导航" className="nav-sheet" onClose={() => setMobileSidebarOpen(false)}>
        <div className="rail">{rail}
          <label className="nav-item">
            <input type="checkbox" checked={autoRefresh} onChange={e => onToggleAutoRefresh(e.target.checked)} />自动同步
          </label>
        </div>
      </Modal>}
      <main className="workspace-main" id="main" tabIndex={-1}>
        <header className={searching ? 'toolbar searching' : 'toolbar'}>
          <button type="button" className="icon-btn mobile-menu" aria-label="打开频道" onClick={() => setMobileSidebarOpen(true)}><Menu /></button>
          <button type="button" className="icon-btn hidden lg:inline-flex" aria-label={collapsed ? '展开导航' : '收起导航'}
            aria-expanded={!collapsed} onClick={() => setCollapsed(!collapsed)}><PanelLeft /></button>
          <Brand />
          <Breadcrumb group={brief || channel.kind === 'active' || channel.kind === 'inbox' ? '工作台' : '协作频道'} name={name} />
          <button type="button" className="find icon-btn" aria-label={searching ? '关闭搜索' : '搜索'}
            onClick={() => { if (searching) { setSearching(false); setSearchQuery(''); } else find(); }}>
            {searching ? <X /> : <Search />}
          </button>
          <label className="search-box"><Search size={16} />
            <input type="search" name="filter" autoComplete="off" aria-label="搜索当前视图" placeholder={brief ? '搜索简报…' : '搜索话题、工单或 PR…'}
              value={searchQuery} ref={searchInput} onChange={e => setSearchQuery(e.target.value)}
              onKeyDown={e => { if (e.key === 'Escape') { setSearching(false); setSearchQuery(''); e.currentTarget.blur(); } }} />
            {!searchQuery && <kbd>{navigator.platform.startsWith('Mac') ? '⌘ K' : 'Ctrl K'}</kbd>}
          </label>
          <button type="button" className="toggle-sync" aria-pressed={autoRefresh}
            onClick={() => onToggleAutoRefresh(!autoRefresh)}>{autoRefresh ? '自动同步' : '暂停同步'}</button>
          <button type="button" aria-label="立即同步" className="icon-btn" title="立即同步" disabled={syncing}
            onClick={async () => {
              setSyncing(true);
              try { await Promise.all([onRefresh(), refreshTrace(), approvals.refresh()]); } finally { setSyncing(false); }
            }}><RefreshCw className={syncing ? 'animate-spin' : ''} /></button>
          <button type="button" className="primary new-task" onClick={() => {
            if (brief) setNewTask(true);
            else composerInput.current?.focus();
          }}><Plus />新建任务</button>
        </header>
        {!brief && <div className="channel-header">
          <h1>{name}</h1>
          {channel.kind === 'repo' && <a className="action" target="_blank" rel="noreferrer" href={'https://github.com/' + channel.repo}>GitHub <ExternalLink /></a>}
          <div className="channel-filters" role="group" aria-label="话题筛选">
            {([{ id: 'all', label: '全部' }, { id: 'running', label: '进行中' }, { id: 'ready', label: '待验收' },
              { id: 'blocked', label: '待拍板' }] as const).map(filter =>
              <button type="button" key={filter.id} aria-pressed={statusFilter === filter.id} onClick={() => setStatusFilter(filter.id)}>{filter.label}</button>)}
          </div>
        </div>}
        {channel.kind === 'repo' && overview && (
          <React.Suspense fallback={null}>
            <TeamDispatch
              key={channel.repo + '/' + draftVersion} repo={channel.repo} initialTasks={channel.initialTasks} overview={overview}
              autoRefresh={autoRefresh} onRefresh={onRefresh}
              onOpen={id => {
                setDrawerTab('thread');
                setActiveThreadKey(id);
                if (!overview.state.tickets[id]) void onRefresh();
              }}
            />
          </React.Suspense>
        )}

        <div ref={feedScrollRef} tabIndex={0} aria-label={name} role="region" className={brief ? 'feed' : 'feed stream'}>
          {channel.kind === 'inbox' && <>
            {approvals.loading && <p role="status" className="text-xs text-slate-400">正在同步发布审批…</p>}
            {approvals.error && <p role="alert" className="text-xs text-amber-300">发布审批同步失败。{approvals.error}</p>}
            <ApprovalInbox requests={approvals.data ?? []} onResolved={() => { void approvals.refresh(); void onRefresh(); }} />
          </>}
          {channel.kind === 'briefing' && overview ? (
            <Briefing overview={overview} rows={rows} search={searchQuery} approvals={pendingApprovals}
              onPlans={setPlans} onTool={setTool} active={stats.activeCount} emptyWorkspace={!allThreads.length}
              onNavigate={kind => navigate({ kind })}
              onOpen={(id, tab) => { setActiveThreadKey(id); setDrawerTab(tab); }}
              onRead={markRead} onAnswer={row => setAnswering({ row })} onAsk={setAsking} onUse={openTeamDraft}
            />
          ) : visibleThreads.length === 0 && !(channel.kind === 'inbox' && (approvalRows.length || approvals.loading || approvals.error)) ? (
            <div className="channel-empty">
              {channel.kind === 'inbox' ? <CheckCircle2 /> : <MessagesSquare />}
              <h2>{searchQuery || statusFilter !== 'all' ? '没有匹配的话题' : channel.kind === 'inbox' ? '待办已清空' : channel.kind === 'active' ? '暂无执行中的任务' : '还没有话题'}</h2>
              <p>{searchQuery || statusFilter !== 'all' ? '换个关键词或切换筛选条件。' : channel.kind === 'inbox'
                ? '需要审批、决定和验收的任务会出现在这里。' : '在下方发送任务，开启新的讨论。'}</p>
            </div>
          ) : (
            visibleThreads.map((c) => {
              const row = rowsById.get(c.key);
              const isSelected = activeThread?.key === c.key;
              const isRootLong = c.rootText.length > 380 || c.rootText.split('\n').length > 7;
              const rootExpanded = Boolean(expandedLongRoots[c.key]);
              const thinkingExpanded = Boolean(expandedThinkingKeys[c.key]);
              const statusMeta = getStatusBadgeMeta(c.derivedStatus);

              return (
                <article
                  key={c.key}
                  className={isSelected ? 'conversation selected' : 'conversation'}
                >
                  <header className="topic-meta">
                    <span className={'rounded-md border px-2 py-0.5 font-medium ' + statusMeta.badgeClass}>{statusMeta.label}</span>
                    <strong>{c.rootActor}</strong>
                    <span>{c.sourceLabel}</span>
                    <code>{c.repo}</code>
                    {c.ticket && <code>{c.ticket.id}</code>}
                    <time dateTime={c.createdAt}>{formatRelativeTime(c.createdAt)}</time>
                  </header>
                  <h2 className="mt-3 whitespace-pre-wrap text-base font-semibold">
                    {isRootLong && !rootExpanded ? c.rootText.slice(0, 380) + '…' : c.rootText}
                  </h2>
                  {isRootLong && <button type="button" aria-expanded={rootExpanded}
                    onClick={() => setExpandedLongRoots(prev => ({ ...prev, [c.key]: !prev[c.key] }))}
                    className="mt-1 text-xs text-accent hover:underline">{rootExpanded ? '收起原文' : '展开完整需求'}</button>}
                  {c.latestThinking && <button type="button" aria-expanded={thinkingExpanded}
                    onClick={() => setExpandedThinkingKeys(prev => ({ ...prev, [c.key]: !prev[c.key] }))}
                    className="mt-3 flex w-full items-start gap-2 text-left text-sm text-muted hover:text-body">
                    {thinkingExpanded ? <ChevronDown size={16} /> : <ChevronRight size={16} />}
                    <span className={thinkingExpanded ? 'whitespace-pre-wrap' : 'truncate'}>{c.latestThinking}</span>
                  </button>}
                  <div className="topic-report">
                    <div className="mb-1 flex items-center gap-2 text-xs text-muted">
                      <Bot size={16} /><strong>{botName}</strong>
                      <time dateTime={c.latestAt}>{formatRelativeTime(c.latestAt)}</time>
                    </div>
                    {c.latestReply
                      ? <p data-aside-source="summary" className="whitespace-pre-wrap">{c.latestReply}</p>
                      : <p className="text-muted">{overview.state.dependencies?.[c.key]
                        ? '在话题中查看依赖和合并进度。' : '等待执行进展…'}</p>}
                    {c.question && <p data-aside-source="question" data-tone="waiting" className="brief-question">{c.question}</p>}
                  </div>
                  <footer className="topic-actions">
                    {c.question && <button type="button" className="primary"
                      onClick={() => row?.can_answer ? setAnswering({ row }) : openThread(c, 'thread', true)}>
                      <MessageSquare />{row?.can_answer ? '直接回答' : '在话题中回复'}
                    </button>}
                    {c.derivedStatus === 'ready_review' && c.isOpen && <button type="button" className="action accept"
                      onClick={() => draftAcceptance(c)}><CheckCircle2 />起草验收回复</button>}
                    <button type="button" className="action" onClick={() => openThread(c, 'thread', true)}>
                      <MessagesSquare />{c.replyCount ? c.replyCount + ' 条回复' : '回复话题'}
                    </button>
                    {c.ticket && <>
                      <AskButton row={row} onAsk={setAsking} />
                      {c.prUrl && <a href={c.prUrl} target="_blank" rel="noreferrer" className="action">
                        <GitPullRequest />{c.prLabel || '打开 PR'}<ExternalLink />
                      </a>}
                      <button type="button" className="action" onClick={() => openThread(c, 'steps')}><Terminal />执行步骤</button>
                      {row && <button type="button" className="action" onClick={() => markRead([row], !row.read)}>
                        {row.read ? '标为未读' : '只标已读'}
                      </button>}
                    </>}
                  </footer>
                  {c.ticket && (c.target || c.isOpen) && <details className="topic-engine">
                    <summary><Cpu size={14} />执行信息<ChevronDown size={14} /></summary>
                    <div className="flex flex-wrap items-center gap-2">
                      {c.target && <code className="mr-auto">{c.target.harness} · {c.target.model} ({c.target.think_effort})</code>}
                      {c.isOpen && <>
                        <button type="button" className="action" onClick={() => onOpenSwitchModal(c.ticket!)}>
                          <SlidersHorizontal />切换模型
                        </button>
                        <button type="button" className="action stop" onClick={() => onStopTicket(c.ticket!.id)}><Square />终止</button>
                      </>}
                    </div>
                  </details>}
                </article>
              );
            })
          )}
          <div ref={feedEndRef} />
        </div>

        {!brief && composer}
        <nav className="mobile-nav" aria-label="快捷导航">
          {overview.briefing && <a href="#workspace" aria-current={brief ? 'page' : undefined}
            onClick={interceptNavigation(() => navigate({ kind: 'briefing' }))}><Inbox />简报</a>}
          <a href="#workspace/general" aria-current={!brief ? 'page' : undefined}
            onClick={interceptNavigation(() => navigate({ kind: 'general' }))}><MessagesSquare />频道</a>
          <button type="button" onClick={() => setTool({ kind: 'tools' })}><LayoutGrid />工具</button>
          <a href="#admin/settings"><Settings2 />设置</a>
        </nav>
      </main>
      {thread && (narrow
        ? <Modal label="话题" className="thread" onClose={() => setActiveThreadKey(null)}>{thread}</Modal>
        : <div className={drawerTab === 'changes' ? 'thread changes' : 'thread'}>{thread}</div>)}
      {newTask && <Modal label="新建任务" onClose={() => setNewTask(false)}>
        <div className="modal-head"><h2>新建任务</h2>
          <button type="button" className="icon-btn" aria-label="关闭新建任务" onClick={() => setNewTask(false)}><X /></button>
        </div>
        {composer}
        <p className="px-5 pb-4 text-xs text-muted">Enter 发送，Shift + Enter 换行。当前标签页按仓库保留草稿。</p>
      </Modal>}
      {tool && <ToolDialog tool={tool} rows={rows} overview={overview} onPlans={setPlans} onAsk={setAsking}
        onTool={setTool} onUse={openTeamDraft} onRefresh={onRefresh}
        onOpen={id => { setDrawerTab('thread'); setActiveThreadKey(id); }} />}
      {plans && (
        <React.Suspense fallback={<p role="status">正在打开多件托付…</p>}>
          <WorkPlans initial={plans} draft={planDraft} onDraft={setPlanDraft}
            overview={overview} rows={rowsById} onRefresh={onRefresh}
            onClose={() => setPlans(null)}
            onSaved={source => {
              if (plans?.composerRepo && source === plans.source) {
                updateComposer(plans.composerRepo, current => current === source ? '' : current);
                setNewTask(false);
              }
            }}
            onOpen={id => { setPlans(null); setActiveThreadKey(id); setDrawerTab('thread'); }}
            onAnswer={row => setAnswering({ row })} />
        </React.Suspense>
      )}
      {asking && overview && (
        <AsideDialog target={asking} current={rowsById.get(asking.row.key)}
          config={overview.config.router_llm} onRefresh={onRefresh}
          onClose={() => setAsking(null)}
          onDraft={draft => setAnswering({ row: asking.row, draft })} />
      )}
      {answering && (
        <AnswerDialog row={answering.row} current={rowsById.get(answering.row.key)}
          initialText={answering.draft?.initialText}
          onClose={text => { answering.draft?.onReturn(text); setAnswering(null); }} onRefresh={onRefresh}
          onSuccess={() => {
            if (answering.row !== example) onNotify(`回复已交给 ${answering.row.key}，已排队续办`);
            setAnswering(null);
            setAsking(null);
          }}
        />
      )}

    </div>
  );
};

function isTicketOpen(t: Ticket): boolean {
  if (t.status === 'closed') return false;
  return t.ended == null;
}

function deriveTicketStatus(t: Ticket): DerivedTicketStatus {
  if (!isTicketOpen(t)) {
    const outcome = t.ended?.outcome || t.resolution || '';
    if (t.ended?.by_person_stop || outcome === 'stopped') return 'stopped';
    if (outcome === 'dropped') return 'dropped';
    return 'completed';
  }

  if (t.delivery_error) return 'attention';

  const lastAsg = t.assignments?.[t.assignments.length - 1];
  const report = lastAsg?.latest_report;

  if (report) {
    if (report.question && report.question.trim()) return 'needs_decision';
    if (report.status === 'ready') return 'ready_review';
    if (report.status === 'blocked' || report.status === 'failed') {
      const humanArrivedSince = (t.inputs || []).some(
        (inp) => inp.from_person && inp.at > report.at
      );
      if (!humanArrivedSince) return 'blocked';
    }
  }

  if (!lastAsg || lastAsg.status === 'pending') return 'queued';
  if (lastAsg.status === 'ended' || report?.status === 'waiting') return 'idle';
  return 'running';
}

function getStatusBadgeMeta(status: DerivedTicketStatus) {
  switch (status) {
    case 'needs_decision':
      return {
        label: '等待你拍板',
        badgeClass: 'bg-amber-500/15 text-amber-300 border-amber-500/35',
      };
    case 'blocked':
      return {
        label: '任务受阻 / 失败',
        badgeClass: 'bg-rose-500/15 text-rose-300 border-rose-500/35',
      };
    case 'attention':
      return {
        label: '投递异常',
        badgeClass: 'bg-rose-500/15 text-rose-300 border-rose-500/35',
      };
    case 'ready_review':
      return {
        label: '待验收',
        badgeClass: 'bg-sky-500/10 text-review border-sky-500/30',
      };
    case 'running':
      return {
        label: '后台执行中',
        badgeClass: 'bg-amber-500/15 text-amber-300 border-amber-500/35',
      };
    case 'queued':
      return {
        label: '排队调度中',
        badgeClass: 'bg-indigo-500/15 text-indigo-300 border-indigo-500/35',
      };
    case 'idle':
      return {
        label: '等待续跑',
        badgeClass: 'bg-slate-800 text-slate-300 border-slate-700',
      };
    case 'stopped':
      return {
        label: '已手动终止',
        badgeClass: 'bg-slate-800 text-slate-400 border-slate-700',
      };
    case 'dropped':
      return {
        label: '已忽略',
        badgeClass: 'bg-slate-800 text-slate-400 border-slate-700',
      };
    default:
      return {
        label: '已完成交付',
        badgeClass: 'bg-emerald-500/10 text-emerald-300 border-emerald-500/25',
      };
  }
}

function classifySource(
  threadKey: string,
  sourceId?: string,
  sourceKind?: string
): { kind: ConversationThread['sourceKind']; label: string } {
  if (
    sourceId === 'web-workspace' ||
    threadKey.startsWith('web:') ||
    threadKey.startsWith('admin:')
  ) {
    return { kind: 'web', label: 'Web 工作台' };
  }
  if (sourceKind === 'feishu' || threadKey.startsWith('feishu:')) {
    return { kind: 'feishu', label: '飞书群聊' };
  }
  if (sourceKind === 'dingtalk' || threadKey.startsWith('dingtalk:')) {
    return { kind: 'dingtalk', label: '钉钉群聊' };
  }
  if (sourceKind === 'github' || threadKey.startsWith('github:')) {
    return { kind: 'github', label: 'GitHub' };
  }
  if (sourceKind === 'gws' || threadKey.startsWith('gws:')) {
    return { kind: 'gws', label: 'Google Workspace' };
  }
  return { kind: 'slack', label: 'Slack' };
}

function formatActorName(actorId: string, sourceKind: ConversationThread['sourceKind']): string {
  if (actorId === 'xdlkc' || actorId === 'admin' || sourceKind === 'web') {
    return actorId === 'xdlkc' ? '你 (@xdlkc)' : `你 (${actorId})`;
  }
  if (actorId.startsWith('ou_')) {
    return `飞书成员 (${actorId.slice(0, 7)})`;
  }
  return actorId;
}

function shortRepoName(repo: string): string {
  return repo.includes('/') ? repo.split('/').slice(-1)[0] : repo;
}

function inferRepoFromThreadKey(threadKey: string): string | null {
  if (threadKey.startsWith('web:repo:')) {
    const rest = threadKey.slice('web:repo:'.length);
    const parts = rest.split(':');
    if (parts[0] && parts[0].includes('/')) return parts[0];
  }
  const ghMatch = threadKey.match(/^github:(?:issue|pr):([^#]+)#\d+/);
  if (ghMatch) return ghMatch[1];
  return null;
}

function extractPrLink(
  ticket: Ticket,
  summary?: string
): { prUrl: string | null; prLabel: string | null } {
  const lastAsg = ticket.assignments?.[ticket.assignments.length - 1];
  const prFollow = ticket.follows?.find((f) => f.thread_key.startsWith('github:pr:'));
  const followUrl = prFollow
    ? `https://github.com/${prFollow.thread_key
        .replace('github:pr:', '')
        .replace('#', '/pull/')}`
    : null;
  const summaryMatch = summary?.match(/https:\/\/github\.com\/[^\s)]+\/pull\/\d+/);
  const prUrl = lastAsg?.latest_report?.pull_request_url || followUrl || summaryMatch?.[0] || null;
  const prLabel = prFollow ? prFollow.thread_key.replace('github:pr:', '') : null;
  return { prUrl, prLabel };
}

function formatRelativeTime(iso?: string): string {
  if (!iso) return '';
  const ts = new Date(iso).getTime();
  if (Number.isNaN(ts)) return iso;
  const diffSec = Math.floor((Date.now() - ts) / 1000);
  if (diffSec < 60 && diffSec >= 0) return '刚刚';
  if (diffSec < 3600 && diffSec >= 0) return `${Math.floor(diffSec / 60)} 分钟前`;
  if (diffSec < 86400 && diffSec >= 0) return `${Math.floor(diffSec / 3600)} 小时前`;
  return formatExactShortTime(iso);
}

function formatExactShortTime(iso?: string): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString('zh-CN', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  });
}
