import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { usePolling, useWorkerTrace } from './api/usePolling';
import { matchesTraceKind, traceStepKey } from './api/traceStream';
import {
  Activity,
  Bot,
  BookOpen,
  CheckCircle2,
  Cpu,
  ExternalLink,
  Filter,
  GitBranch,
  GitPullRequest,
  Layers,
  MessageSquare,
  Play,
  RefreshCw,
  Search,
  Send,
  Settings,
  Shield,
  Sparkles,
  Square,
  Terminal,
  Trash2,
  Wrench,
  X,
  Zap,
} from 'lucide-react';
import {
  dispatchSimulatedChat,
  getIdentityStatus,
  getOverview,
  getWorkerModels,
  saveMemoryContent,
  setAcceptMode,
  stopTicket,
  switchWorkerTarget,
  testJevTriage,
  updateSystemConfig,
} from './api/client';
import type {
  AcceptMode,
  HarnessCatalog,
  HarnessKind,
  IdentityStatusResponse,
  NexusOverview,
  ThinkEffort,
  Ticket,
} from './types/nexus';
import { BudgetGovernor } from './components/BudgetGovernor';
import { StepTimelineItem } from './components/StepBadge';
import { IdentityMatrix } from './components/IdentityMatrix';
import { RepoLessons } from './components/RepoLessons';
import { WorkspaceProfiles } from './components/WorkspaceProfiles';
import { SearchableSelect } from './components/SearchableSelect';
import { SignalInbox } from './components/SignalInbox';
import { SlackWorkspace } from './components/SlackWorkspace';
import {
  DEFAULT_TICKET_FILTERS,
  TICKET_HARNESSES,
  filterTickets,
  isTicketOpen,
  latestAssignment,
  loadTicketViews,
  updateTicketView,
  type TicketFilters,
} from './ticketViews';

type ViewMode = 'workspace' | 'admin';
type ActiveTab = 'tickets' | 'trajectory' | 'conversation' | 'decisions' | 'memory' | 'settings' | 'toolchain';

export default function App() {
  const [viewMode, setViewMode] = useState<ViewMode>(() =>
    typeof window !== 'undefined' && window.location.hash === '#admin' ? 'admin' : 'workspace'
  );
  const [activeTab, setActiveTab] = useState<ActiveTab>('tickets');
  const [identityStatus, setIdentityStatus] = useState<IdentityStatusResponse | null>(null);
  const [identityLoading, setIdentityLoading] = useState(false);
  const [identityError, setIdentityError] = useState<string | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(true);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimer = useRef<number | undefined>(undefined);
  const [pending, setPending] = useState<Set<string>>(new Set());
  const inspectTools = viewMode === 'admin' && activeTab === 'toolchain';
  const readOverview = useCallback(
    (_key: string, signal: AbortSignal) => getOverview(inspectTools, signal),
    [inspectTools],
  );
  const { data: overview, error: overviewError, refresh: loadOverview } = usePolling(
    'overview', readOverview, autoRefresh,
  );

  // Quick command dispatch bar
  const [quickPrompt, setQuickPrompt] = useState('');
  const [dispatching, setDispatching] = useState(false);

  // Ticket filters & Slide-over Trajectory Drawer
  const [ticketFilters, setTicketFilters] = useState(DEFAULT_TICKET_FILTERS);
  const [savedViews, setSavedViews] = useState(loadTicketViews);
  const [viewName, setViewName] = useState('');
  const [drawerTicketId, setDrawerTicketId] = useState<string | null>(null);
  const { data: drawerTrace, loading: drawerLoading, error: drawerError, refresh: refreshDrawer } = useWorkerTrace(
    viewMode === 'admin' ? drawerTicketId : null, autoRefresh,
    drawerTicketId ? overview?.state.tickets[drawerTicketId]?.assignments?.at(-1)?.id : undefined,
  );

  // Full-screen Trajectory Studio
  const [selectedTraceTicketId, setSelectedTraceTicketId] = useState<string>('');
  const { data: fullTrace, refresh: refreshTrace, error: traceError } = useWorkerTrace(
    viewMode === 'admin' && activeTab === 'trajectory' ? selectedTraceTicketId || null : null,
    autoRefresh,
    overview?.state.tickets[selectedTraceTicketId]?.assignments?.at(-1)?.id,
  );
  const [traceKindFilter, setTraceKindFilter] = useState<string>('all');
  const [traceAssignmentId, setTraceAssignmentId] = useState('');
  const traceSteps = traceAssignmentId
    ? (fullTrace?.steps || []).filter(step => step.assignment_id === traceAssignmentId)
    : fullTrace?.steps || [];

  // Mid-Flight Switch Modal
  const [switchModalTicket, setSwitchModalTicket] = useState<Ticket | null>(null);
  const [switchHarness, setSwitchHarness] = useState<HarnessKind>('codex');
  const [switchProvider, setSwitchProvider] = useState('openai');
  const [switchModel, setSwitchModel] = useState('gpt-6-astra');
  const [switchThink, setSwitchThink] = useState<ThinkEffort>('high');
  const [switchReason, setSwitchReason] = useState('管理控制台手动热切换执行引擎');
  const [harnessCatalogs, setHarnessCatalogs] = useState<Record<string, HarnessCatalog>>({});

  // Memory Editor
  const [memoryDraft, setMemoryDraft] = useState('');
  const [memoryDirty, setMemoryDirty] = useState(false);

  // System Config Form
  const [cfgDirty, setCfgDirty] = useState(false);
  const [targetDirty, setTargetDirty] = useState(false);
  const [feishuProfile, setFeishuProfile] = useState('cli_aa62798efef8dcec');
  const [wakeKeywords, setWakeKeywords] = useState('奈克斯, nexus');
  const [chatIds, setChatIds] = useState('');
  const [dingtalkChatIds, setDingtalkChatIds] = useState('cidrlrbHu3h3bSaJWi6oDzOKA==');
  const [dingtalkRobotCode, setDingtalkRobotCode] = useState('dingztmnesaskuiyqfup');
  const [githubRepos, setGithubRepos] = useState('xdlkc/nexus, xdlkc/clipboard-history');
  const [defaultRepo, setDefaultRepo] = useState('xdlkc/nexus');
  const [gitUserName, setGitUserName] = useState('Nexus Agent (奈克斯)');
  const [gitUserEmail, setGitUserEmail] = useState('246123951+lkc12138-cloud@users.noreply.github.com');
  const [githubBotLogin, setGithubBotLogin] = useState('lkc12138-cloud');
  const [defHarness, setDefHarness] = useState<HarnessKind>('codex');
  const [defProvider, setDefProvider] = useState('openai');
  const [defModel, setDefModel] = useState('gpt-6-astra');
  const [defThink, setDefThink] = useState<ThinkEffort>('medium');
  const [jevMode, setJevMode] = useState('typesafe-system-one');
  const [jevBaseUrl, setJevBaseUrl] = useState('https://api.typesafe.ai/v1');
  const [jevModel, setJevModel] = useState('jev-1');
  const [jevApiKey, setJevApiKey] = useState('');
  const [routerProvider, setRouterProvider] = useState('anthropic');
  const [routerModel, setRouterModel] = useState('claude-sonnet-4-6');
  const [routerThink, setRouterThink] = useState<ThinkEffort>('medium');

  // Jev Live Tester
  const [jevTestInput, setJevTestInput] = useState('奈克斯，帮我排查一下高并发死锁 race condition 问题');
  const [jevTestOutput, setJevTestOutput] = useState<string | null>(null);

  const notify = (msg: string) => {
    window.clearTimeout(toastTimer.current);
    setToast(msg);
    toastTimer.current = window.setTimeout(() => setToast(null), 4000);
  };
  useEffect(() => () => window.clearTimeout(toastTimer.current), []);

  async function runAction(name: string, action: () => Promise<void>) {
    if (pending.has(name)) return;
    setPending((current) => new Set(current).add(name));
    try {
      await action();
    } catch (error) {
      notify(`${name}失败。${error instanceof Error ? error.message : '请检查服务状态'}`);
    } finally {
      setPending((current) => {
        const next = new Set(current);
        next.delete(name);
        return next;
      });
    }
  }

  // Check dirty flags when the response is committed, not when it was requested.
  useEffect(() => {
    if (!overview) return;
    const data = overview;
    if (!memoryDirty && typeof data.memory === 'string') {
      setMemoryDraft(data.memory);
    }

    if (!cfgDirty && data.config) {
      const c = data.config;
      setFeishuProfile(c.feishu?.profile || '');
      setWakeKeywords((c.feishu?.wake_keywords || []).join(', '));
      setChatIds((c.feishu?.chat_ids || []).join(', '));
      setDingtalkChatIds((c.dingtalk?.chat_ids || []).join(', '));
      setDingtalkRobotCode(c.dingtalk?.robot_code || '');
      setGithubRepos((c.github?.repos || []).join(', '));
      setDefaultRepo(c.default_repo || '');

      const aid = c.agent_identity || ({} as NexusOverview['config']['agent_identity']);
      setGitUserName(aid.git_user_name || 'Nexus Agent (奈克斯)');
      setGitUserEmail(aid.git_user_email || '246123951+lkc12138-cloud@users.noreply.github.com');
      setGithubBotLogin(c.github?.bot_login || 'lkc12138-cloud');

      const dt = c.proactive_rules?.[0]?.default_target;
      if (dt) {
        setDefHarness(dt.harness || 'codex');
        setDefProvider(dt.provider || 'openai');
        setDefModel(dt.model || 'gpt-6-astra');
        setDefThink(dt.think_effort || 'medium');
      }

      if (c.jev && c.jev.protocol) {
        setJevMode(c.jev.protocol);
        setJevBaseUrl(c.jev.base_url || '');
        setJevModel(c.jev.model || 'jev-1');
        setJevApiKey(c.jev.api_key || '');
      } else {
        setJevMode('heuristic');
      }

      if (c.router_llm) {
        setRouterProvider(c.router_llm.provider || 'anthropic');
        setRouterModel(c.router_llm.model || 'claude-sonnet-4-6');
        setRouterThink(c.router_llm.think_effort || 'medium');
      }
    }
  }, [overview]);

  const loadIdentity = async () => {
    setIdentityLoading(true);
    try {
      const st = await getIdentityStatus();
      setIdentityStatus(st);
      setIdentityError(null);
    } catch (error) {
      setIdentityError(error instanceof Error ? error.message : '请检查服务状态');
    } finally {
      setIdentityLoading(false);
    }
  };

  useEffect(() => {
    const syncHash = () => {
      setViewMode(window.location.hash === '#admin' ? 'admin' : 'workspace');
    };
    window.addEventListener('hashchange', syncHash);
    return () => window.removeEventListener('hashchange', syncHash);
  }, []);

  const switchViewMode = (mode: ViewMode, adminTab?: ActiveTab) => {
    setViewMode(mode);
    if (mode === 'workspace') setDrawerTicketId(null);
    if (adminTab) setActiveTab(adminTab);
    if (typeof window !== 'undefined') {
      const targetHash = mode === 'admin' ? '#admin' : '#workspace';
      if (window.location.hash !== targetHash) {
        window.history.replaceState(null, '', targetHash);
      }
    }
  };

  useEffect(() => {
    getWorkerModels()
      .then((res) => setHarnessCatalogs(res.harnesses || {}))
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (viewMode === 'admin' && (activeTab === 'settings' || activeTab === 'toolchain')) {
      void loadIdentity();
    }
  }, [viewMode, activeTab]);

  // Sorted tickets (newest first)
  const tickets = useMemo(() => {
    if (!overview?.state?.tickets) return [];
    return Object.values(overview.state.tickets).sort((a, b) =>
      (b.created_at || '').localeCompare(a.created_at || '')
    );
  }, [overview]);

  useEffect(() => {
    if (!selectedTraceTicketId && tickets.length > 0) {
      setSelectedTraceTicketId(tickets[0].id);
    }
  }, [tickets, selectedTraceTicketId]);

  const filteredTickets = useMemo(() => filterTickets(tickets, ticketFilters), [tickets, ticketFilters]);

  const changeTicketFilters = (changes: Partial<TicketFilters>) => {
    setTicketFilters((current) => ({ ...current, ...changes }));
  };

  const handleTicketViewChange = (name: string, filters: TicketFilters | null) => {
    try {
      setSavedViews(updateTicketView(name, filters));
      if (filters) setViewName('');
    } catch {
      notify('无法保存视图更改，请检查浏览器的本地存储设置或剩余空间。');
    }
  };

  const openTrajectoryDrawer = (ticketId: string) => setDrawerTicketId(ticketId);

  const handleQuickDispatch = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!quickPrompt.trim() || dispatching) return;
    setDispatching(true);
    try {
      await dispatchSimulatedChat(quickPrompt.trim());
      setQuickPrompt((draft) => draft === quickPrompt ? '' : draft);
      notify('任务消息已提交');
      await loadOverview();
    } catch (error) {
      notify(`派发失败。${error instanceof Error ? error.message : '请检查服务状态'}`);
    } finally {
      setDispatching(false);
    }
  };

  const handleAcceptModeChange = async (mode: AcceptMode) => {
    await setAcceptMode(mode);
    notify(`已切换全局准入模式为 ${mode.toUpperCase()}`);
    await loadOverview();
  };

  const handleSaveConfig = async () => {
    if (!overview) return;
    const splitCsv = (s: string) =>
      s
        .split(',')
        .map((x) => x.trim())
        .filter(Boolean);
    const jevEnabled = jevMode !== 'heuristic';
    await updateSystemConfig({
      feishu_profile: feishuProfile.trim(),
      github_bot_login: githubBotLogin.trim(),
      wake_keywords: splitCsv(wakeKeywords),
      chat_ids: splitCsv(chatIds),
      dingtalk_chat_ids: splitCsv(dingtalkChatIds),
      dingtalk_robot_code: dingtalkRobotCode.trim(),
      github_repos: splitCsv(githubRepos),
      default_repo: defaultRepo.trim(),
      agent_identity: {
        ...overview.config.agent_identity,
        git_user_name: gitUserName.trim() || 'Nexus Agent (奈克斯)',
        git_user_email: gitUserEmail.trim() || '246123951+lkc12138-cloud@users.noreply.github.com',
      },
      default_target: targetDirty ? {
        harness: defHarness,
        provider: defProvider.trim() || 'openai',
        model: defModel.trim() || 'gpt-6-astra',
        think_effort: defThink,
      } : undefined,
      jev_enabled: jevEnabled,
      jev: jevEnabled
        ? {
            protocol: jevMode,
            base_url: jevBaseUrl.trim(),
            model: jevModel.trim() || 'jev-1',
            api_key: jevApiKey.trim(),
          }
        : null,
      router_llm: {
        provider: routerProvider.trim() || 'anthropic',
        model: routerModel.trim() || 'claude-sonnet-4-6',
        think_effort: routerThink,
        max_turns: overview.config.router_llm?.max_turns ?? 4,
      },
    });
    setCfgDirty(false);
    setTargetDirty(false);
    notify('配置已保存');
    await loadOverview();
    await loadIdentity();
  };

  const acceptMode: AcceptMode =
    overview?.state?.accept_mode || overview?.config?.accept_mode || 'auto';

  const openTicketCount = tickets.filter(isTicketOpen).length;

  const repoFilterOptions = useMemo(() => {
    const set = new Set<string>();
    for (const r of overview?.config?.github?.repos || []) {
      if (r.trim()) set.add(r.trim());
    }
    if (overview?.config?.default_repo) {
      set.add(overview.config.default_repo);
    }
    for (const t of tickets) {
      if (t.repo && t.repo.trim()) set.add(t.repo.trim());
    }
    // A saved repository can temporarily have no tickets or configuration.
    if (ticketFilters.repo !== 'all') set.add(ticketFilters.repo);
    return ['all', ...Array.from(set)];
  }, [overview, tickets, ticketFilters.repo]);

  const openSwitchModal = (t: Ticket) => {
    const lastAsg = latestAssignment(t);
    const target = lastAsg?.target || {
      harness: 'codex' as HarnessKind,
      provider: 'openai',
      model: 'gpt-6-astra',
      think_effort: 'medium' as ThinkEffort,
    };
    setSwitchModalTicket(t);
    setSwitchHarness(target.harness as HarnessKind);
    setSwitchProvider(target.provider);
    setSwitchModel(target.model);
    setSwitchThink(target.think_effort as ThinkEffort);
  };

  const handleStopTicket = (ticketId: string) => runAction(`终止工单 ${ticketId}`, async () => {
    await stopTicket(ticketId);
    notify(`已终止工单 ${ticketId}`);
    await loadOverview();
  });

  const decisionList = useMemo(() => {
    if (!overview?.state?.decisions) return [];
    return Object.values(overview.state.decisions).reverse();
  }, [overview]);

  const chatStream = useMemo(() => {
    if (!overview?.state) return [];
    const items: Array<{
      id: string;
      at: string;
      role: 'user' | 'bot' | 'thinking';
      title: string;
      text: string;
      badge?: string;
    }> = [];

    for (const tr of Object.values(overview.state.triggers || {})) {
      items.push({
        id: tr.id,
        at: tr.at,
        role: 'user',
        title: `${tr.source_kind.toUpperCase()} · ${tr.actor_id}`,
        text: tr.text,
        badge: tr.thread_key,
      });
    }
    for (const ob of Object.values(overview.state.outbox || {})) {
      const isThinking = ob.body.startsWith('💭');
      items.push({
        id: ob.id,
        at: ob.created_at,
        role: isThinking ? 'thinking' : 'bot',
        title: isThinking
          ? `奈克斯 · 实时思考流 (${ob.ticket_id || ''})`
          : `奈克斯 · 回复投递 (${ob.status.toUpperCase()})`,
        text: ob.body,
        badge: ob.ticket_id || undefined,
      });
    }
    return items.sort((a, b) => (b.at || '').localeCompare(a.at || ''));
  }, [overview]);

  const adminTabs: Array<{
    id: ActiveTab;
    label: string;
    icon: typeof Activity;
    badge?: string;
  }> = [
    { id: 'tickets', label: '活跃工单与热切换', icon: Layers, badge: String(tickets.length) },
    { id: 'trajectory', label: 'Worker 内部轨迹', icon: Terminal, badge: autoRefresh ? 'LIVE' : undefined },
    { id: 'conversation', label: '群聊上下文与回复流', icon: MessageSquare, badge: String(chatStream.length) },
    { id: 'decisions', label: '信号与 Jev 路由', icon: Activity, badge: String(decisionList.length) },
    { id: 'memory', label: '长期记忆 (MEMORY.md)', icon: BookOpen },
    { id: 'settings', label: '独立身份与系统配置', icon: Settings },
    { id: 'toolchain', label: '工具链与隔离探针', icon: Wrench },
  ];

  return (
    <div className="min-h-screen flex flex-col bg-[#07090e] text-slate-100">
      {/* GLOBAL TOP MODE SWITCHER BAR */}
      <div className="sticky top-0 z-50 h-11 shrink-0 border-b border-slate-800/90 bg-[#06080d]/95 backdrop-blur-md px-4 flex items-center justify-between gap-3">
        <div className="flex items-center gap-3 min-w-0">
          <div className="flex items-center gap-2">
            <div className="w-6 h-6 rounded-lg bg-gradient-to-br from-indigo-500 via-violet-500 to-cyan-400 flex items-center justify-center shadow-sm shadow-indigo-500/20">
              <Zap className="w-3.5 h-3.5 text-white" />
            </div>
            <span className="font-bold tracking-tight text-xs text-white hidden sm:inline">
              NEXUS
            </span>
          </div>

          <div className="inline-flex items-center rounded-lg bg-[#0d111b] p-0.5 border border-slate-800 text-xs">
            <button
              type="button"
              onClick={() => switchViewMode('workspace')}
              className={`inline-flex items-center gap-1.5 px-3 py-1 rounded-md font-medium transition cursor-pointer ${
                viewMode === 'workspace'
                  ? 'bg-indigo-600 text-white shadow-sm'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              <MessageSquare className="w-3.5 h-3.5" />
              <span>协同工作台</span>
            </button>
            <button
              type="button"
              onClick={() => switchViewMode('admin')}
              className={`inline-flex items-center gap-1.5 px-3 py-1 rounded-md font-medium transition cursor-pointer ${
                viewMode === 'admin'
                  ? 'bg-indigo-600 text-white shadow-sm'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              <Settings className="w-3.5 h-3.5" />
              <span>控制面后台</span>
            </button>
          </div>
        </div>

        <div className="flex items-center gap-3 text-[11px] text-slate-400">
          <span className="hidden md:inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full bg-slate-900 border border-slate-800">
            <span className="w-1.5 h-1.5 rounded-full bg-emerald-400 animate-pulse" />
            活跃工单 <strong className="text-slate-200 font-mono">{openTicketCount}</strong> / {tickets.length}
          </span>
          <span className="hidden sm:inline-flex items-center gap-1 font-mono text-[11px] text-indigo-300">
            @{overview?.config?.github?.bot_login || '未配置'}
          </span>
        </div>
      </div>

      {overviewError && (
        <div role="alert" className="bg-amber-950 text-amber-100 text-sm px-4 py-2 flex items-center justify-center gap-4">
          <span>同步失败。{overviewError}{overview ? '，仍显示上次数据。' : ''}</span>
          <button onClick={loadOverview} className="underline shrink-0">重新加载</button>
        </div>
      )}

      {!overview ? (
        !overviewError && <p role="status" className="m-auto text-slate-400 text-sm">正在同步工作台…</p>
      ) : viewMode === 'workspace' ? (
        <SlackWorkspace
          overview={overview}
          harnessCatalogs={harnessCatalogs}
          onRefresh={loadOverview}
          onOpenSwitchModal={openSwitchModal}
          onStopTicket={handleStopTicket}
          onSwitchToAdmin={(tab) => switchViewMode('admin', (tab as ActiveTab) || 'tickets')}
          onNotify={notify}
          autoRefresh={autoRefresh}
          onToggleAutoRefresh={setAutoRefresh}
        />
      ) : (
        <div className="flex-1 flex min-w-0">
          {/* LEFT SIDEBAR */}
          <aside className="w-64 shrink-0 border-r border-slate-800/80 bg-[#0a0d14]/95 backdrop-blur-xl hidden lg:flex flex-col justify-between p-4 sticky top-11 h-[calc(100vh-44px)] overflow-y-auto">
            <div>
              {/* Brand Header */}
              <div className="flex items-center gap-3 px-2 py-2.5 mb-5">
                <div className="w-9 h-9 rounded-xl bg-gradient-to-br from-indigo-500 via-violet-500 to-cyan-400 flex items-center justify-center shadow-lg shadow-indigo-500/20">
                  <Zap className="w-5 h-5 text-white" />
                </div>
                <div>
                  <div className="flex items-center gap-2">
                    <span className="font-bold tracking-tight text-sm text-white">NEXUS</span>
                    <span className="text-[10px] font-mono uppercase px-1.5 py-0.5 rounded bg-indigo-500/15 text-indigo-300 border border-indigo-500/30">
                      TS v0.2
                    </span>
                  </div>
                  <p className="text-[11px] text-slate-400">Super-Agent Control Plane</p>
                </div>
              </div>

          {/* Navigation */}
          <nav className="space-y-1">
            {adminTabs.map(({ id, label, icon: Icon, badge }) => (
              <SidebarButton
                key={id}
                active={activeTab === id}
                onClick={() => setActiveTab(id)}
                icon={<Icon className="w-4 h-4" />}
                label={label}
                badge={badge}
                badgeColor={id === 'trajectory' ? 'emerald' : 'indigo'}
              />
            ))}
          </nav>
        </div>

        {/* Bottom Identity & Daemon Card */}
        <div className="space-y-3 pt-4 border-t border-slate-800/80">
          <div className="rounded-xl bg-[#0e131f] border border-slate-800/90 p-3 text-xs space-y-1.5">
            <div className="flex items-center justify-between">
              <span className="text-slate-400 flex items-center gap-1.5">
                <span className="w-2 h-2 rounded-full bg-emerald-400 animate-pulse" />
                飞书 Bot
              </span>
              <span className="font-semibold text-slate-200">
                {overview?.config?.feishu?.bot_name || '奈克斯'}
              </span>
            </div>
            <div className="flex items-center justify-between">
              <span className="text-slate-400 flex items-center gap-1.5">
                <GitBranch className="w-3.5 h-3.5 text-indigo-400" />
                独立 GitHub
              </span>
              <code className="text-emerald-300 font-mono text-[11px]">
                @{identityStatus?.github?.agent_login || overview?.config?.github?.bot_login || '未配置'}
              </code>
            </div>
            <div className="flex items-center justify-between">
              <span className="text-slate-400">默认迭代仓库</span>
              <code className="text-indigo-300 font-mono text-[11px]">
                {overview?.config?.default_repo || 'xdlkc/nexus'}
              </code>
            </div>
          </div>

          <label className="flex items-center justify-between px-2 text-xs text-slate-400 cursor-pointer">
            <span>自动刷新 · 实时轨迹</span>
            <input
              type="checkbox"
              checked={autoRefresh}
              onChange={(e) => setAutoRefresh(e.target.checked)}
              className="accent-indigo-500 rounded"
            />
          </label>
        </div>
      </aside>

      {/* MAIN WORKSPACE */}
      <div className="flex-1 flex flex-col min-w-0">
        <nav className="lg:hidden flex items-center gap-3 px-3 py-2 border-b border-slate-800">
          <select
            aria-label="后台页面"
            value={activeTab}
            onChange={(event) => setActiveTab(event.target.value as ActiveTab)}
            className="min-w-0 flex-1 rounded-lg px-2 py-2 text-sm bg-slate-900 border border-slate-700"
          >
            {adminTabs.map(({ id, label }) => <option key={id} value={id}>{label}</option>)}
          </select>
          <label className="flex items-center gap-1.5 text-xs text-slate-300">
            <input type="checkbox" checked={autoRefresh} onChange={(e) => setAutoRefresh(e.target.checked)} />
            自动刷新
          </label>
        </nav>

        {/* TOP COMMAND HEADER */}
        <header className={`${activeTab === 'tickets' ? 'flex' : 'hidden md:flex'} lg:sticky top-11 z-20 border-b border-slate-800/80 bg-[#07090e]/85 backdrop-blur-xl px-3 sm:px-6 py-3.5 flex-wrap items-center justify-between gap-4`}>
          <form onSubmit={handleQuickDispatch} className="flex-1 min-w-0 basis-80 max-w-2xl flex items-center gap-2">
            <div className="relative flex-1">
              <Sparkles className="w-4 h-4 text-indigo-400 absolute left-3.5 top-1/2 -translate-y-1/2" />
              <input
                type="text"
                value={quickPrompt}
                onChange={(e) => setQuickPrompt(e.target.value)}
                placeholder="直接向奈克斯下达任务 (支持 [codex:xhigh] / [claude-code:high] 内联指令)..."
                className="w-full pl-10 pr-4 py-2 rounded-xl bg-[#0d121d] border border-slate-800 focus:border-indigo-500/70 focus:outline-none text-xs text-slate-100 placeholder:text-slate-500 transition"
              />
            </div>
            <button
              type="submit"
              disabled={dispatching}
              className="inline-flex items-center gap-1.5 px-4 py-2 rounded-xl bg-indigo-600 hover:bg-indigo-500 disabled:opacity-50 text-xs font-semibold text-white shadow-lg shadow-indigo-600/20 transition cursor-pointer"
            >
              <Send className="w-3.5 h-3.5" />
              派发任务
            </button>
          </form>

          {/* Accept Mode Segmented Control */}
          <div className="flex items-center gap-3">
            <span className="text-xs text-slate-400">准入模式:</span>
            <div className="inline-flex rounded-xl bg-[#0d121d] p-1 border border-slate-800">
              {(['off', 'observe', 'auto'] as AcceptMode[]).map((m) => (
                <button
                  key={m}
                  type="button"
                  disabled={pending.has('切换准入模式')}
                  onClick={() => runAction('切换准入模式', () => handleAcceptModeChange(m))}
                  className={`px-3 py-1 rounded-lg text-xs font-medium transition cursor-pointer ${
                    acceptMode === m
                      ? m === 'auto'
                        ? 'bg-emerald-500/20 text-emerald-300 border border-emerald-500/40'
                        : 'bg-indigo-500/20 text-indigo-300 border border-indigo-500/40'
                      : 'text-slate-400 hover:text-slate-200'
                  }`}
                >
                  {m.toUpperCase()}
                </button>
              ))}
            </div>
          </div>
        </header>

        {/* CONTENT BODY */}
        <main className="p-3 sm:p-6 space-y-6 max-w-[1600px] w-full mx-auto">
          <div className={`${activeTab === 'tickets' ? 'grid' : 'hidden md:grid'} grid-cols-2 xl:grid-cols-4 gap-2 sm:gap-4`}>
            <KpiCard
              title="活跃工单 / 历史总工单"
              value={`${openTicketCount} / ${tickets.length}`}
              subtitle="多态 Worker 并发池 (保留 1 个人类唤醒槽)"
              icon={<Layers className="w-4 h-4 text-indigo-400" />}
              accent="indigo"
            />
            <KpiCard
              title="GitHub 身份"
              value={`@${identityStatus?.github?.agent_login || overview?.config?.github?.bot_login || '未配置'}`}
              subtitle={identityStatus ? `宿主机 @${identityStatus.github.host_login || '未知'} · ${identityStatus.github.isolated ? '已隔离' : '共享登录'}` : '可在身份设置中探测'}
              icon={<Shield className="w-4 h-4 text-emerald-400" />}
              accent="emerald"
            />
            <KpiCard
              title="Tier-1 Jev 分诊引擎"
              value={overview?.config?.jev ? 'TypeSafe 远端模型' : '本地启发式规则'}
              subtitle={`Model: ${overview?.config?.jev?.model || 'heuristic-jev-v1'}`}
              icon={<Cpu className="w-4 h-4 text-amber-400" />}
              accent="amber"
            />
            <KpiCard
              title="监听仓库 · 飞书群 · 钉钉群"
              value={`${overview?.config?.github?.repos?.length || 0} Repos · ${overview?.config?.feishu?.chat_ids?.length || 0} 飞书 · ${overview?.config?.dingtalk?.chat_ids?.length || 0} 钉钉`}
              subtitle={(overview?.config?.github?.repos || []).join(' · ')}
              icon={<GitPullRequest className="w-4 h-4 text-cyan-400" />}
              accent="cyan"
            />
          </div>

          {/* TAB 1: TICKETS & POLYMORPHIC WORKER ASSIGNMENTS */}
          {activeTab === 'tickets' && (
            <div className="space-y-4">
              {/* Filter Bar */}
              <div className="space-y-3 bg-[#0c1018] border border-slate-800/80 rounded-2xl p-4 text-xs">
                <div className="grid grid-cols-2 sm:flex sm:flex-wrap items-center gap-2">
                  <div className="relative col-span-2 flex-1 min-w-0 basis-64">
                    <Search className="w-4 h-4 text-slate-500 absolute left-3 top-1/2 -translate-y-1/2" />
                    <input
                      type="text"
                      aria-label="搜索工单"
                      value={ticketFilters.search}
                      onChange={(e) => changeTicketFilters({ search: e.target.value })}
                      placeholder="搜索工单 ID、标题、GitHub Issue # 或 PR..."
                      className="w-full pl-9 pr-3 py-1.5 rounded-xl bg-[#070a10] border border-slate-800 text-xs text-slate-200 focus:border-indigo-500/60 focus:outline-none"
                    />
                  </div>
                  <select
                    aria-label="工单状态"
                    value={ticketFilters.status}
                    onChange={(e) => changeTicketFilters({ status: e.target.value as TicketFilters['status'] })}
                    className="px-2 py-1.5 rounded-xl bg-[#070a10] border border-slate-800 text-slate-200"
                  >
                    <option value="all">全部状态</option>
                    <option value="open">未关闭</option>
                    <option value="closed">已关闭</option>
                  </select>
                  <select
                    aria-label="最新分配的执行引擎"
                    value={ticketFilters.harness}
                    onChange={(e) => changeTicketFilters({ harness: e.target.value as TicketFilters['harness'] })}
                    className="px-2 py-1.5 rounded-xl bg-[#070a10] border border-slate-800 text-slate-200"
                  >
                    <option value="all">全部引擎</option>
                    {TICKET_HARNESSES.map((h) => <option key={h} value={h}>{h}</option>)}
                  </select>
                  <button
                    type="button"
                    onClick={() => setTicketFilters(DEFAULT_TICKET_FILTERS)}
                    className="px-2 py-1.5 rounded-xl max-sm:border border-slate-800 text-slate-400 hover:text-slate-100 cursor-pointer"
                  >
                    重置筛选
                  </button>
                  <button
                    type="button"
                    onClick={loadOverview}
                    className="inline-flex items-center justify-center gap-1.5 px-3 py-1.5 rounded-xl border border-slate-800 bg-slate-900/80 hover:bg-slate-800 text-xs text-slate-300 transition cursor-pointer"
                  >
                    <RefreshCw className="w-3.5 h-3.5" /> 刷新列表
                  </button>
                </div>
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <div className="flex items-center gap-1.5 bg-[#070a10] p-1 rounded-xl border border-slate-800 flex-wrap min-w-0 max-sm:w-full">
                    <Filter className="w-3.5 h-3.5 text-slate-500 ml-2" />
                    {repoFilterOptions.map((r) => (
                      <button
                        key={r}
                        type="button"
                        aria-pressed={ticketFilters.repo === r}
                        onClick={() => changeTicketFilters({ repo: r })}
                        className={`px-2.5 py-1 rounded-lg text-xs font-medium transition cursor-pointer break-all ${
                          ticketFilters.repo === r
                            ? 'bg-indigo-500/20 text-indigo-300 border border-indigo-500/30'
                            : 'text-slate-400 hover:text-slate-200'
                        }`}
                      >
                        {r === 'all' ? '全部仓库' : r}
                      </button>
                    ))}
                  </div>
                  <form
                    className="flex items-center gap-2 min-w-0 max-sm:w-full"
                    onSubmit={(e) => {
                      e.preventDefault();
                      handleTicketViewChange(viewName, ticketFilters);
                    }}
                  >
                    <input
                      aria-label="视图名称"
                      value={viewName}
                      onChange={(e) => setViewName(e.target.value)}
                      placeholder="视图名称"
                      className="flex-1 min-w-0 px-3 py-1.5 rounded-xl bg-[#070a10] border border-slate-800 text-slate-200 focus:border-indigo-500/60 focus:outline-none"
                    />
                    <button
                      type="submit"
                      disabled={!viewName.trim()}
                      className="shrink-0 px-3 py-1.5 rounded-xl bg-indigo-600 hover:bg-indigo-500 text-white font-medium cursor-pointer"
                    >
                      {savedViews.has(viewName.trim()) ? '更新视图' : '保存视图'}
                    </button>
                  </form>
                </div>
                {savedViews.size > 0 && (
                  <div className="flex flex-wrap items-center gap-2 border-t border-slate-800 pt-3">
                    <span className="text-slate-400">已保存的视图</span>
                    {Array.from(savedViews, ([name, filters]) => (
                      <div key={name} className="inline-flex items-center min-w-0 rounded-lg bg-indigo-500/10 border border-indigo-500/25">
                        <button
                          type="button"
                          title={name}
                          onClick={() => setTicketFilters(filters)}
                          className="max-w-64 truncate pl-3 pr-2 py-1.5 rounded-l-lg text-indigo-300 hover:bg-indigo-500/20 hover:text-white cursor-pointer"
                        >
                          {name}
                        </button>
                        <button
                          type="button"
                          aria-label={`删除视图 ${name}`}
                          title={`删除视图 ${name}`}
                          onClick={() => handleTicketViewChange(name, null)}
                          className="p-2 rounded-r-lg text-slate-400 hover:text-rose-300 hover:bg-rose-500/10 cursor-pointer"
                        >
                          <Trash2 className="w-3 h-3" />
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              {/* Tickets Table */}
              <div className="rounded-2xl border border-slate-800/90 bg-[#0b0f17] overflow-hidden shadow-xl">
                <div className="overflow-x-auto">
                  <table className="w-full text-left border-collapse">
                    <thead>
                      <tr className="border-b border-slate-800/90 bg-[#0e131f]/70 text-[11px] font-semibold uppercase tracking-wider text-slate-400">
                        <th className="py-3.5 px-4">工单 ID / 时间</th>
                        <th className="py-3.5 px-4">任务标题 &amp; 绑定仓库 / PR</th>
                        <th className="py-3.5 px-4">执行状态</th>
                        <th className="py-3.5 px-4">多态引擎 (Harness × Model)</th>
                        <th className="py-3.5 px-4">最新 Worker 汇报总结</th>
                        <th className="py-3.5 px-4 text-right">操作</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-slate-800/60 text-xs">
                      {filteredTickets.length === 0 && (
                        <tr>
                          <td colSpan={6} className="py-8 text-center text-slate-400">没有匹配的工单</td>
                        </tr>
                      )}
                      {filteredTickets.map((t) => {
                        const lastAsg = latestAssignment(t);
                        const target = lastAsg?.target;
                        const report = lastAsg?.latest_report;
                        const prFollow = t.follows?.find((f) => f.thread_key.startsWith('github:pr:'));
                        const prUrl =
                          report?.pull_request_url ||
                          (prFollow
                            ? `https://github.com/${prFollow.thread_key
                                .replace('github:pr:', '')
                                .replace('#', '/pull/')}`
                            : null);

                        return (
                          <tr
                            key={t.id}
                            className="hover:bg-slate-800/25 transition-colors group"
                          >
                            <td className="py-3.5 px-4 align-top whitespace-nowrap">
                              <div className="font-mono font-semibold text-indigo-300">{t.id}</div>
                              <div className="text-[11px] text-slate-500 font-mono mt-0.5">
                                {t.short_name}
                              </div>
                              <div className="text-[10px] text-slate-500 mt-0.5">
                                {formatShortTime(t.created_at)}
                              </div>
                            </td>

                            <td className="py-3.5 px-4 align-top max-w-md">
                              <div className="font-medium text-slate-100 leading-snug break-words">
                                {t.title}
                              </div>
                              <div className="flex flex-wrap items-center gap-1.5 mt-2">
                                <span className="inline-flex items-center gap-1 text-[11px] font-mono px-2 py-0.5 rounded-md bg-indigo-500/10 text-indigo-300 border border-indigo-500/25">
                                  <GitBranch className="w-3 h-3" />
                                  {t.repo || 'xdlkc/nexus'}
                                </span>

                                {prUrl && (
                                  <a
                                    href={prUrl}
                                    target="_blank"
                                    rel="noreferrer"
                                    className="inline-flex items-center gap-1 text-[11px] font-mono px-2 py-0.5 rounded-md bg-emerald-500/15 text-emerald-300 border border-emerald-500/30 hover:bg-emerald-500/25 transition"
                                  >
                                    <GitPullRequest className="w-3 h-3" />
                                    {prFollow
                                      ? prFollow.thread_key.replace('github:pr:', '')
                                      : '查看 PR'}
                                    <ExternalLink className="w-2.5 h-2.5" />
                                  </a>
                                )}
                              </div>
                            </td>

                            <td className="py-3.5 px-4 align-top whitespace-nowrap">
                              {!isTicketOpen(t) ? (
                                <span className="inline-flex items-center gap-1 text-[11px] px-2.5 py-0.5 rounded-full bg-slate-800 text-slate-300 border border-slate-700">
                                  已关闭 ({t.ended?.outcome || t.resolution || 'completed'})
                                </span>
                              ) : report?.status === 'ready' ? (
                                <span className="inline-flex items-center gap-1 text-[11px] px-2.5 py-0.5 rounded-full bg-emerald-500/15 text-emerald-300 border border-emerald-500/30">
                                  <CheckCircle2 className="w-3 h-3" /> 已就绪 (Ready)
                                </span>
                              ) : report?.question ? (
                                <span className="inline-flex items-center gap-1 text-[11px] px-2.5 py-0.5 rounded-full bg-amber-500/15 text-amber-300 border border-amber-500/35">
                                  等待拍板
                                </span>
                              ) : (
                                <span className="inline-flex items-center gap-1.5 text-[11px] px-2.5 py-0.5 rounded-full bg-amber-500/15 text-amber-300 border border-amber-500/30">
                                  <span className="w-1.5 h-1.5 rounded-full bg-amber-400 animate-ping" />
                                  {t.phase || '执行中 (Working)'}
                                </span>
                              )}
                            </td>

                            <td className="py-3.5 px-4 align-top whitespace-nowrap">
                              {target ? (
                                <div className="inline-flex items-center gap-1.5 font-mono text-[11px] px-2.5 py-1 rounded-lg bg-[#070a10] border border-slate-800 text-slate-200">
                                  <Bot className="w-3.5 h-3.5 text-indigo-400" />
                                  <span>{target.harness}</span>
                                  <span className="text-slate-600">/</span>
                                  <span className="text-cyan-300">{target.model}</span>
                                  <span className="px-1.5 py-0.2 rounded bg-indigo-500/20 text-indigo-300 text-[10px]">
                                    {target.think_effort}
                                  </span>
                                </div>
                              ) : (
                                <span className="text-slate-500">未分配</span>
                              )}
                            </td>

                            <td className="py-3.5 px-4 align-top max-w-md">
                              <p className="text-xs text-slate-300 leading-relaxed line-clamp-3 whitespace-pre-wrap">
                                {report?.summary || '正在启动 Worker 执行任务...'}
                              </p>
                            </td>

                            <td className="py-3.5 px-4 align-top text-right whitespace-nowrap">
                              <div className="inline-flex items-center gap-1.5">
                                <button
                                  type="button"
                                  onClick={() => openTrajectoryDrawer(t.id)}
                                  className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg bg-indigo-500/15 hover:bg-indigo-500/25 text-indigo-300 border border-indigo-500/30 text-xs font-medium transition cursor-pointer"
                                >
                                  <Terminal className="w-3.5 h-3.5" />
                                  内部轨迹
                                </button>
                                {isTicketOpen(t) && (
                                  <>
                                    <button
                                      type="button"
                                      onClick={() => openSwitchModal(t)}
                                      className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-lg bg-slate-800 hover:bg-slate-700 text-slate-200 text-xs transition cursor-pointer"
                                    >
                                      热切换
                                    </button>
                                    <button
                                      type="button"
                                      onClick={() => handleStopTicket(t.id)}
                                      className="inline-flex items-center gap-1 px-2 py-1.5 rounded-lg bg-rose-500/10 hover:bg-rose-500/20 text-rose-300 border border-rose-500/25 text-xs transition cursor-pointer"
                                      title="终止工单"
                                    >
                                      <Square className="w-3 h-3" />
                                    </button>
                                  </>
                                )}
                              </div>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              </div>
            </div>
          )}

          {/* TAB 2: FULL-SCREEN WORKER TRAJECTORY STUDIO */}
          {activeTab === 'trajectory' && (
            <div className="space-y-4">
              <div className="rounded-2xl border border-slate-800/90 bg-[#0b0f17] p-5">
                <div className="flex flex-wrap items-center justify-between gap-4 mb-4">
                  <div>
                    <h2 className="text-base font-semibold text-white flex items-center gap-2">
                      <Terminal className="w-4 h-4 text-emerald-400" />
                      Worker 内部执行轨迹分析器 (Step-by-Step Internal Trajectory)
                    </h2>
                    <p className="text-xs text-slate-400 mt-0.5">
                      实时查看工具调用、文件变更和验证进度。刷新轨迹可查看完整执行记录。
                    </p>
                  </div>

                  <div className="flex flex-wrap items-center gap-2">
                    <SearchableSelect
                      value={selectedTraceTicketId}
                      onChange={(val) => {
                        setSelectedTraceTicketId(val);
                        setTraceAssignmentId('');
                      }}
                      options={tickets.map((t) => ({
                        value: t.id,
                        label: `${t.id} · [${t.repo || 'nexus'}] ${t.title.slice(0, 48)}`,
                        badge: isTicketOpen(t) ? 'open' : 'closed',
                      }))}
                      searchPlaceholder="搜索工单号、仓库或标题..."
                      allowCustom={false}
                      className="w-full sm:min-w-[340px]"
                    />

                    <button
                      type="button"
                      onClick={refreshTrace}
                      className="inline-flex items-center gap-1.5 px-3.5 py-2 rounded-xl bg-indigo-600 hover:bg-indigo-500 text-xs font-medium text-white transition cursor-pointer"
                    >
                      <RefreshCw className="w-3.5 h-3.5" /> 刷新轨迹
                    </button>
                  </div>
                </div>

                {traceError && <p role="alert" className="text-xs text-amber-300">无法更新轨迹。{traceError}</p>}
                {traceAssignmentId && (
                  <div className="mb-3 flex items-center gap-3 text-xs text-slate-300">
                    仓库经验依据 <code>{traceAssignmentId}</code>
                    <button type="button" className="text-indigo-300 hover:underline"
                      onClick={() => setTraceAssignmentId('')}>查看工单全部轨迹</button>
                  </div>
                )}
                {/* Step Kind Filter Pills */}
                <div className="flex flex-wrap items-center justify-between gap-2 pb-4 mb-4 border-b border-slate-800/80">
                  <div className="flex flex-wrap items-center gap-1.5">
                    {[
                      { id: 'all', label: '全部步骤' },
                      { id: 'preflight', label: '启动检查' },
                      { id: 'thinking', label: '💭 思考推理 (Thinking)' },
                      { id: 'tool_call', label: '🔧 命令/工具调用 (Exec)' },
                      { id: 'file_change', label: '文件变更' },
                      { id: 'verification', label: '测试与验证' },
                      { id: 'tool_result', label: '📤 命令输出 (Stdout)' },
                      { id: 'usage', label: '📊 Token 统计' },
                      { id: 'finish', label: '✅ 完成汇报' },
                    ].map((f) => (
                      <button
                        key={f.id}
                        type="button"
                        onClick={() => setTraceKindFilter(f.id)}
                        className={`px-3 py-1 rounded-lg text-xs font-medium transition cursor-pointer ${
                          traceKindFilter === f.id
                            ? 'bg-indigo-500/20 text-indigo-300 border border-indigo-500/40'
                            : 'bg-[#070a10] text-slate-400 hover:text-slate-200 border border-slate-800'
                        }`}
                      >
                        {f.label}
                      </button>
                    ))}
                  </div>

                  <span className="text-xs font-mono text-slate-400">
                    共 {traceSteps.length} 个内部步骤
                  </span>
                </div>

                <div className="space-y-1">
                  {traceSteps
                    .filter((s) => matchesTraceKind(s, traceKindFilter))
                    .map((step) => (
                      <StepTimelineItem key={traceStepKey(step)} step={step} />
                    ))}
                </div>
              </div>
            </div>
          )}

          {/* TAB 3: CONVERSATION & OUTBOX STREAM */}
          {activeTab === 'conversation' && (
            <div className="rounded-2xl border border-slate-800/90 bg-[#0b0f17] p-5 space-y-3">
              <h2 className="text-base font-semibold text-white mb-2">
                群聊上下文与机器人实时回复流 (Chronological Stream)
              </h2>
              <div className="space-y-3">
                {chatStream.map((item) => (
                  <div
                    key={item.id}
                    className={`rounded-xl border p-3.5 ${
                      item.role === 'user'
                        ? 'border-slate-800 bg-[#080b12]'
                        : item.role === 'thinking'
                        ? 'border-amber-500/25 bg-amber-500/5'
                        : 'border-indigo-500/30 bg-indigo-500/5'
                    }`}
                  >
                    <div className="flex items-center justify-between text-xs text-slate-400 mb-1.5">
                      <span className="font-semibold text-slate-200">{item.title}</span>
                      <span className="font-mono text-[11px]">{formatShortTime(item.at)}</span>
                    </div>
                    <p className="text-xs text-slate-200 whitespace-pre-wrap leading-relaxed">
                      {item.text}
                    </p>
                  </div>
                ))}
              </div>
            </div>
          )}

          {/* TAB 4: DECISIONS & JEV PLAYGROUND */}
          {activeTab === 'decisions' && (
            <div className="space-y-5">
              <SignalInbox autoRefresh={autoRefresh} onResolved={ticketId => {
                notify(ticketId ? `已批准信号，工单 ${ticketId}` : '已忽略信号');
                void loadOverview();
              }} />
              <div className="rounded-2xl border border-slate-800/90 bg-[#0b0f17] p-5">
                <h3 className="text-sm font-semibold text-white mb-3">
                  在线测试 Tier-1 Jev 分诊器 (测试唤醒、防注入、任务分类与复杂度评估)
                </h3>
                <div className="flex gap-2">
                  <input
                    type="text"
                    value={jevTestInput}
                    onChange={(e) => setJevTestInput(e.target.value)}
                    className="flex-1 px-3.5 py-2 rounded-xl bg-[#070a10] border border-slate-800 text-xs text-slate-100"
                  />
                  <button
                    type="button"
                    disabled={!jevTestInput.trim() || pending.has('分诊')}
                    onClick={() => runAction('分诊', async () => {
                      setJevTestOutput(null);
                      const res = await testJevTriage(jevTestInput);
                      setJevTestOutput(JSON.stringify(res, null, 2));
                    })}
                    className="px-4 py-2 rounded-xl bg-indigo-600 hover:bg-indigo-500 text-xs font-semibold text-white cursor-pointer"
                  >
                    {pending.has('分诊') ? '分诊中…' : '运行 Jev 分诊'}
                  </button>
                </div>
                {jevTestOutput && (
                  <pre className="mt-3 p-3.5 rounded-xl bg-[#070a10] border border-slate-800 text-[11px] font-mono text-emerald-300 overflow-x-auto">
                    {jevTestOutput}
                  </pre>
                )}
              </div>

              <div className="rounded-2xl border border-slate-800/90 bg-[#0b0f17] overflow-x-auto">
                <table className="w-full text-left border-collapse text-xs">
                  <thead>
                    <tr className="border-b border-slate-800 bg-[#0e131f]/70 text-[11px] text-slate-400 uppercase">
                      <th className="py-3 px-4">决策 ID</th>
                      <th className="py-3 px-4">时间</th>
                      <th className="py-3 px-4">动作 (Outcome)</th>
                      <th className="py-3 px-4">关联工单</th>
                      <th className="py-3 px-4">目标引擎</th>
                      <th className="py-3 px-4">路由原因</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-slate-800/60">
                    {decisionList.map((d) => (
                      <tr key={d.id} className="hover:bg-slate-800/20">
                        <td className="py-3 px-4 font-mono text-indigo-300">{d.id}</td>
                        <td className="py-3 px-4 font-mono text-slate-400">{formatShortTime(d.at)}</td>
                        <td className="py-3 px-4">
                          <span className="px-2 py-0.5 rounded-full bg-indigo-500/15 text-indigo-300 border border-indigo-500/30 text-[11px]">
                            {d.outcome}
                          </span>
                        </td>
                        <td className="py-3 px-4 font-mono text-emerald-300">{d.ticket_id || '-'}</td>
                        <td className="py-3 px-4 font-mono text-slate-300">
                          {d.target
                            ? `${d.target.harness}:${d.target.model}:${d.target.think_effort}`
                            : '-'}
                        </td>
                        <td className="py-3 px-4 text-slate-300">{d.reason}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}

          {/* TAB 5: PERSISTENT MEMORY */}
          {activeTab === 'memory' && (
            <div className="rounded-2xl border border-slate-800/90 bg-[#0b0f17] p-5 space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div>
                  <h2 className="text-base font-semibold text-white">
                    长期记忆
                  </h2>
                  <p className="text-xs text-slate-400 mt-0.5">
                    Worker 启动时会读取 MEMORY.md。{memoryDirty ? '当前有未保存的修改。' : ''}
                  </p>
                </div>
                <button
                  type="button"
                  disabled={!memoryDirty || pending.has('保存记忆')}
                  onClick={() => runAction('保存记忆', async () => {
                    await saveMemoryContent(memoryDraft);
                    setMemoryDirty(false);
                    notify('MEMORY.md 已保存');
                    await loadOverview();
                  })}
                  className="px-4 py-2 rounded-xl bg-indigo-600 hover:bg-indigo-500 text-xs font-semibold text-white cursor-pointer"
                >
                  保存 MEMORY.md
                </button>
              </div>
              <textarea
                rows={18}
                aria-label="长期记忆"
                readOnly={pending.has('保存记忆')}
                value={memoryDraft}
                onChange={(e) => {
                  setMemoryDraft(e.target.value);
                  setMemoryDirty(true);
                }}
                className="w-full p-4 rounded-xl bg-[#070a10] border border-slate-800 font-mono text-xs text-slate-200 focus:border-indigo-500/60 focus:outline-none leading-relaxed"
              />
              {overview && (
                <RepoLessons config={overview.config} tickets={tickets} autoRefresh={autoRefresh}
                  onEvidence={(ticketId, assignmentId) => {
                    setSelectedTraceTicketId(ticketId);
                    setTraceAssignmentId(assignmentId);
                    setTraceKindFilter('all');
                    setActiveTab('trajectory');
                  }} />
              )}
            </div>
          )}

          {/* TAB 6: SETTINGS & AGENT IDENTITY */}
          {activeTab === 'settings' && (
            <div className="space-y-6">
              <BudgetGovernor autoRefresh={autoRefresh} tickets={overview?.state.tickets} />
              <IdentityMatrix
                status={identityStatus}
                loading={identityLoading}
                error={identityError}
                onRefresh={loadIdentity}
              />

              <fieldset disabled={pending.has('保存配置')} className="min-w-0 rounded-2xl border border-slate-800/90 bg-[#0b0f17] p-6 space-y-6">
                <div className="flex flex-wrap items-center justify-between gap-3 border-b border-slate-800 pb-4">
                  <div>
                    <h2 className="text-base font-semibold text-white">
                      奈克斯独立身份、仓库绑定与双引擎路由配置
                    </h2>
                    <p className="text-xs text-slate-400 mt-0.5">
                      修改后点击右侧按钮即刻热更新 `.nexus/config.json` 与 `.nexus/worker-bin/*` 隔离垫片。
                    </p>
                  </div>
                  <button
                    type="button"
                    disabled={!cfgDirty || pending.has('保存配置')}
                    onClick={() => runAction('保存配置', handleSaveConfig)}
                    className="px-5 py-2.5 rounded-xl bg-indigo-600 hover:bg-indigo-500 text-xs font-semibold text-white shadow-lg shadow-indigo-600/25 cursor-pointer"
                  >
                    保存并热更新配置
                  </button>
                </div>

                {/* Section 1: Isolated Agent Identity */}
                <div>
                  <h3 className="text-xs font-semibold uppercase tracking-wider text-indigo-400 mb-3">
                    1. 奈克斯独立身份与 CLI 工作空间隔离 (`agent_identity`)
                  </h3>
                  <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-4 gap-4">
                    <FormField label="Git 提交用户名 (`git_user_name`)">
                      <input
                        type="text"
                        value={gitUserName}
                        onChange={(e) => {
                          setGitUserName(e.target.value);
                          setCfgDirty(true);
                        }}
                        className="form-input"
                      />
                    </FormField>
                    <FormField label="Git 提交邮箱 (`git_user_email`)">
                      <input
                        type="text"
                        value={gitUserEmail}
                        onChange={(e) => {
                          setGitUserEmail(e.target.value);
                          setCfgDirty(true);
                        }}
                        className="form-input"
                      />
                    </FormField>
                    <FormField label="奈克斯独立 GitHub 账号 (`github.bot_login`)">
                      <input
                        type="text"
                        value={githubBotLogin}
                        onChange={(e) => {
                          setGithubBotLogin(e.target.value);
                          setCfgDirty(true);
                        }}
                        className="form-input"
                      />
                    </FormField>
                    <FormField label="飞书独立 CLI Profile (`feishu.profile`)">
                      <input
                        type="text"
                        value={feishuProfile}
                        onChange={(e) => {
                          setFeishuProfile(e.target.value);
                          setCfgDirty(true);
                        }}
                        className="form-input"
                      />
                    </FormField>
                  </div>
                </div>

                {/* Section 2: Repositories, Feishu & DingTalk Wake */}
                <div>
                  <h3 className="text-xs font-semibold uppercase tracking-wider text-cyan-400 mb-3">
                    2. 仓库绑定、飞书群与钉钉群唤醒配置
                  </h3>
                  <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-4">
                    <FormField label="绑定 GitHub 仓库 (`github.repos`，逗号分隔)">
                      <input
                        type="text"
                        value={githubRepos}
                        onChange={(e) => {
                          setGithubRepos(e.target.value);
                          setCfgDirty(true);
                        }}
                        className="form-input"
                      />
                    </FormField>
                    <FormField label="默认迭代仓库 (`default_repo`)">
                      <input
                        type="text"
                        value={defaultRepo}
                        onChange={(e) => {
                          setDefaultRepo(e.target.value);
                          setCfgDirty(true);
                        }}
                        className="form-input"
                      />
                    </FormField>
                    <FormField label="免 @ 唤醒词 (`wake_keywords`)">
                      <input
                        type="text"
                        value={wakeKeywords}
                        onChange={(e) => {
                          setWakeKeywords(e.target.value);
                          setCfgDirty(true);
                        }}
                        className="form-input"
                      />
                    </FormField>
                    <FormField label="飞书监听群 ID (`feishu.chat_ids`)">
                      <input
                        type="text"
                        value={chatIds}
                        onChange={(e) => {
                          setChatIds(e.target.value);
                          setCfgDirty(true);
                        }}
                        className="form-input"
                      />
                    </FormField>
                    <FormField label="钉钉监听群 ID (`dingtalk.chat_ids`)">
                      <input
                        type="text"
                        value={dingtalkChatIds}
                        onChange={(e) => {
                          setDingtalkChatIds(e.target.value);
                          setCfgDirty(true);
                        }}
                        className="form-input"
                      />
                    </FormField>
                    <FormField label="钉钉机器人 Code (`dingtalk.robot_code`)">
                      <input
                        type="text"
                        value={dingtalkRobotCode}
                        onChange={(e) => {
                          setDingtalkRobotCode(e.target.value);
                          setCfgDirty(true);
                        }}
                        className="form-input"
                      />
                    </FormField>
                  </div>
                </div>

                {/* Section 3: Default Execution Engine & Jev */}
                <div>
                  <h3 className="text-xs font-semibold uppercase tracking-wider text-amber-400 mb-3">
                    3. 默认 Worker 引擎与 Tier-1 Jev / Tier-2 Router 分诊配置
                  </h3>
                  {(() => {
                    const { providers, models, thinkEfforts } = getEngineCatalogOptions(
                      defHarness,
                      defProvider,
                      defModel,
                      defThink,
                      harnessCatalogs
                    );
                    const routerOpts = getEngineCatalogOptions(
                      'pi-native',
                      routerProvider,
                      routerModel,
                      routerThink,
                      harnessCatalogs
                    );
                    return (
                      <>
                        <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-4 gap-4 mb-4">
                          <FormField label="默认 Harness 驱动器">
                            <SearchableSelect
                              value={defHarness}
                              onChange={(val) => {
                                const nextH = val as HarnessKind;
                                setDefHarness(nextH);
                                const nextOpts = getEngineCatalogOptions(
                                  nextH,
                                  defProvider,
                                  defModel,
                                  defThink,
                                  harnessCatalogs,
                                  true
                                );
                                setDefProvider(nextOpts.recommendedProvider);
                                setDefModel(nextOpts.recommendedModel);
                                setDefThink(nextOpts.recommendedThink);
                                setTargetDirty(true);
                                setCfgDirty(true);
                              }}
                              options={[
                                { value: 'codex', label: 'codex (OpenAI Codex CLI)' },
                                { value: 'claude-code', label: 'claude-code (Claude Code CLI)' },
                                { value: 'pi-native', label: 'pi-native (内置原生 ReAct)' },
                                { value: 'pi-rpc', label: 'pi-rpc (Pi Agent RPC)' },
                                { value: 'opencode', label: 'opencode (OpenCode CLI)' },
                                { value: 'agy', label: 'agy (Google Antigravity CLI)' },
                              ]}
                              searchPlaceholder="筛选 Harness..."
                              allowCustom={false}
                            />
                          </FormField>

                          <FormField label={`默认 Provider (跟随 ${defHarness} · 支持筛选)`}>
                            <SearchableSelect
                              value={defProvider}
                              onChange={(nextP) => {
                                setDefProvider(nextP);
                                const nextOpts = getEngineCatalogOptions(
                                  defHarness,
                                  nextP,
                                  defModel,
                                  defThink,
                                  harnessCatalogs,
                                  false,
                                  true
                                );
                                setDefModel(nextOpts.recommendedModel);
                                setTargetDirty(true);
                                setCfgDirty(true);
                              }}
                              options={providers.map((p) => ({
                                value: p,
                                label: p,
                                badge: `${(harnessCatalogs[defHarness]?.providers?.[p] || []).length || ''} 模型`,
                              }))}
                              searchPlaceholder={`在 ${defHarness} 的 Provider 中筛选...`}
                            />
                          </FormField>

                          <FormField label={`默认 Model (跟随 ${defHarness}/${defProvider} · 支持筛选)`}>
                            <SearchableSelect
                              value={defModel}
                              onChange={(nextM) => {
                                setDefModel(nextM);
                                setTargetDirty(true);
                                setCfgDirty(true);
                              }}
                              options={models}
                              searchPlaceholder={`输入关键字筛选 ${defProvider} 下的模型...`}
                            />
                          </FormField>

                          <FormField label={`默认思考程度 (跟随 ${defHarness})`}>
                            <SearchableSelect
                              value={defThink}
                              onChange={(nextT) => {
                                setDefThink(nextT as ThinkEffort);
                                setTargetDirty(true);
                                setCfgDirty(true);
                              }}
                              options={thinkEfforts.map((te) => ({
                                value: te,
                                label: formatThinkLabel(defHarness, te),
                              }))}
                              searchPlaceholder="筛选思考程度..."
                              allowCustom={false}
                            />
                          </FormField>
                        </div>

                        <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-6 gap-4 mb-4">
                          <FormField label="Jev 运行协议 (`jev.protocol`)">
                            <SearchableSelect
                              value={jevMode}
                              onChange={(val) => {
                                setJevMode(val);
                                setCfgDirty(true);
                              }}
                              options={[
                                { value: 'heuristic', label: '本地启发式规则分诊 (零延迟)' },
                                { value: 'typesafe-system-one', label: '远端 TypeSafe System-One' },
                                { value: 'openrouter-system-one', label: '远端 OpenRouter System-One' },
                                { value: 'openai-decisions', label: '远端 OpenAI Decisions' },
                              ]}
                              allowCustom={false}
                            />
                          </FormField>

                          <FormField label="Jev 接口地址 (`jev.base_url`)">
                            <input
                              type="text"
                              value={jevBaseUrl}
                              onChange={(e) => {
                                setJevBaseUrl(e.target.value);
                                setCfgDirty(true);
                              }}
                              placeholder="https://api.typesafe.ai/v1"
                              className="form-input"
                            />
                          </FormField>

                          <FormField label="Jev 模型 (`jev.model`)">
                            <SearchableSelect
                              value={jevModel}
                              onChange={(val) => {
                                setJevModel(val);
                                setCfgDirty(true);
                              }}
                              options={[
                                { value: 'jev-1', label: 'jev-1 (TypeSafe 官方分诊模型)' },
                                { value: 'typesafe/jev-1', label: 'typesafe/jev-1 (OpenRouter)' },
                                { value: 'gpt-4o-mini', label: 'gpt-4o-mini (OpenAI Decisions)' },
                                { value: 'heuristic-jev-v1', label: 'heuristic-jev-v1 (本地规则)' },
                              ]}
                            />
                          </FormField>

                          <FormField label="Tier-2 Router Provider">
                            <SearchableSelect
                              value={routerProvider}
                              onChange={(nextP) => {
                                setRouterProvider(nextP);
                                const nextR = getEngineCatalogOptions(
                                  'pi-native',
                                  nextP,
                                  routerModel,
                                  routerThink,
                                  harnessCatalogs,
                                  false,
                                  true
                                );
                                setRouterModel(nextR.recommendedModel);
                                setCfgDirty(true);
                              }}
                              options={routerOpts.providers}
                              searchPlaceholder="筛选 Router Provider (如 hub)..."
                            />
                          </FormField>

                          <FormField label={`Tier-2 Router Model (${routerProvider})`}>
                            <SearchableSelect
                              value={routerModel}
                              onChange={(nextM) => {
                                setRouterModel(nextM);
                                setCfgDirty(true);
                              }}
                              options={routerOpts.models}
                              searchPlaceholder={`筛选 ${routerProvider} 下的模型...`}
                            />
                          </FormField>

                          <FormField label="Tier-2 Router 思考程度">
                            <SearchableSelect
                              value={routerThink}
                              onChange={(val) => {
                                setRouterThink(val as ThinkEffort);
                                setCfgDirty(true);
                              }}
                              options={[
                                { value: 'low', label: 'low (轻量推理)' },
                                { value: 'medium', label: 'medium (标准推理)' },
                                { value: 'high', label: 'high (深度推理)' },
                              ]}
                              allowCustom={false}
                            />
                          </FormField>
                        </div>
                      </>
                    );
                  })()}
                </div>
              </fieldset>
            </div>
          )}

          {/* TAB 7: TOOLCHAIN & IDENTITY MATRIX */}
          {activeTab === 'toolchain' && (
            <div className="space-y-5">
              {overview && <WorkspaceProfiles config={overview.config} onSaved={loadOverview} />}
              <IdentityMatrix
                status={identityStatus}
                loading={identityLoading}
                error={identityError}
                onRefresh={loadIdentity}
              />

              <div className="rounded-2xl border border-slate-800/90 bg-[#0b0f17] overflow-x-auto">
                <div className="p-4 border-b border-slate-800 font-semibold text-sm text-white">
                  宿主机 CLI 工具链安装探针
                </div>
                <table className="w-full text-left border-collapse text-xs">
                  <thead>
                    <tr className="border-b border-slate-800 bg-[#0e131f]/70 text-[11px] text-slate-400 uppercase">
                      <th className="py-3 px-4">CLI 二进制</th>
                      <th className="py-3 px-4">状态</th>
                      <th className="py-3 px-4">探测版本详情</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-slate-800/60">
                    {(overview?.toolchain || []).map((tl) => (
                      <tr key={tl.binary}>
                        <td className="py-3 px-4 font-mono text-indigo-300">{tl.binary}</td>
                        <td className="py-3 px-4">
                          {tl.installed ? (
                            <span className="px-2 py-0.5 rounded-full bg-emerald-500/15 text-emerald-300 border border-emerald-500/30 text-[11px]">
                              已就绪
                            </span>
                          ) : (
                            <span className="px-2 py-0.5 rounded-full bg-amber-500/15 text-amber-300 border border-amber-500/30 text-[11px]">
                              未安装
                            </span>
                          )}
                        </td>
                        <td className="py-3 px-4 font-mono text-slate-300">{tl.version_or_note}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}
        </main>
        </div>
        </div>
      )}

      {/* SLIDE-OVER TRAJECTORY DRAWER */}
      {viewMode === 'admin' && drawerTicketId && (
        <div className="fixed inset-0 z-[55] flex justify-end bg-black/60 backdrop-blur-sm">
          <div className="w-full max-w-3xl bg-[#090d15] border-l border-slate-800 h-full flex flex-col shadow-2xl">
            <div className="p-4 border-b border-slate-800 flex items-center justify-between">
              <div>
                <div className="flex items-center gap-2">
                  <span className="font-mono text-xs font-bold px-2 py-0.5 rounded bg-indigo-500/20 text-indigo-300">
                    {drawerTicketId}
                  </span>
                  <h3 className="text-sm font-semibold text-white truncate max-w-lg">
                    {drawerTrace?.title || 'Worker 内部执行轨迹'}
                  </h3>
                </div>
                <p className="text-[11px] text-slate-400 mt-0.5">
                  共 {drawerTrace?.steps?.length || 0} 个执行步骤 · {autoRefresh ? '自动刷新中' : '已暂停刷新'}
                </p>
              </div>
              <div className="flex items-center gap-2">
                <button type="button" onClick={refreshDrawer} title="刷新轨迹" aria-label="刷新轨迹"
                  className="p-1.5 text-slate-400 hover:text-white">
                  <RefreshCw className="w-4 h-4" />
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setSelectedTraceTicketId(drawerTicketId);
                    setTraceAssignmentId('');
                    setDrawerTicketId(null);
                    setActiveTab('trajectory');
                  }}
                  className="px-2.5 py-1 rounded-lg bg-slate-800 hover:bg-slate-700 text-xs text-slate-200 cursor-pointer"
                >
                  全屏打开
                </button>
                <button
                  type="button"
                  aria-label="关闭轨迹"
                  onClick={() => setDrawerTicketId(null)}
                  className="p-1.5 rounded-lg hover:bg-slate-800 text-slate-400 hover:text-white cursor-pointer"
                >
                  <X className="w-4 h-4" />
                </button>
              </div>
            </div>

            <div className="flex-1 overflow-y-auto p-5">
              {drawerError && <p role="alert" className="text-xs text-amber-300">无法更新轨迹。{drawerError}</p>}
              {drawerLoading ? (
                <div className="text-xs text-slate-400 py-8 text-center">正在加载内部轨迹...</div>
              ) : (drawerTrace?.steps || []).length === 0 ? (
                <div className="text-xs text-slate-400 py-8 text-center">暂无轨迹步骤</div>
              ) : (
                (drawerTrace?.steps || []).map((step) => (
                  <StepTimelineItem key={traceStepKey(step)} step={step} />
                ))
              )}
            </div>
          </div>
        </div>
      )}

      {/* MID-FLIGHT SWITCH TARGET MODAL */}
      {switchModalTicket && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 backdrop-blur-sm p-4">
          <div className="w-full max-w-md rounded-2xl border border-slate-800 bg-[#0c111d] p-5 space-y-4 shadow-2xl">
            <div className="flex items-center justify-between">
              <h3 className="text-sm font-semibold text-white">
                热切换工单执行引擎 ({switchModalTicket.id})
              </h3>
              <button
                onClick={() => setSwitchModalTicket(null)}
                className="text-slate-400 hover:text-white"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            {(() => {
              const { providers, models, thinkEfforts } = getEngineCatalogOptions(
                switchHarness,
                switchProvider,
                switchModel,
                switchThink,
                harnessCatalogs
              );
              return (
                <div className="space-y-3 text-xs">
                  <FormField label="目标 Harness">
                    <SearchableSelect
                      value={switchHarness}
                      onChange={(val) => {
                        const nextH = val as HarnessKind;
                        setSwitchHarness(nextH);
                        const nextOpts = getEngineCatalogOptions(
                          nextH,
                          switchProvider,
                          switchModel,
                          switchThink,
                          harnessCatalogs,
                          true
                        );
                        setSwitchProvider(nextOpts.recommendedProvider);
                        setSwitchModel(nextOpts.recommendedModel);
                        setSwitchThink(nextOpts.recommendedThink);
                      }}
                      options={[
                        { value: 'codex', label: 'codex (OpenAI Codex CLI)' },
                        { value: 'claude-code', label: 'claude-code (Claude Code CLI)' },
                        { value: 'pi-native', label: 'pi-native (内置原生 ReAct)' },
                        { value: 'pi-rpc', label: 'pi-rpc (Pi Agent RPC)' },
                        { value: 'opencode', label: 'opencode (OpenCode CLI)' },
                        { value: 'agy', label: 'agy (Google Antigravity CLI)' },
                      ]}
                      allowCustom={false}
                    />
                  </FormField>
                  <FormField label={`Provider (跟随 ${switchHarness} · 支持筛选)`}>
                    <SearchableSelect
                      value={switchProvider}
                      onChange={(nextP) => {
                        setSwitchProvider(nextP);
                        const nextOpts = getEngineCatalogOptions(
                          switchHarness,
                          nextP,
                          switchModel,
                          switchThink,
                          harnessCatalogs,
                          false,
                          true
                        );
                        setSwitchModel(nextOpts.recommendedModel);
                      }}
                      options={providers}
                      searchPlaceholder={`筛选 ${switchHarness} 的 Provider...`}
                    />
                  </FormField>
                  <FormField label={`Model (跟随 ${switchHarness}/${switchProvider} · 支持筛选)`}>
                    <SearchableSelect
                      value={switchModel}
                      onChange={(nextM) => setSwitchModel(nextM)}
                      options={models}
                      searchPlaceholder={`输入关键字筛选 ${switchProvider} 模型...`}
                    />
                  </FormField>
                  <FormField label={`思考程度 (跟随 ${switchHarness})`}>
                    <SearchableSelect
                      value={switchThink}
                      onChange={(nextT) => setSwitchThink(nextT as ThinkEffort)}
                      options={thinkEfforts.map((te) => ({
                        value: te,
                        label: formatThinkLabel(switchHarness, te),
                      }))}
                      allowCustom={false}
                    />
                  </FormField>
                  <FormField label="切换原因 (写入 Handoff 卡片)">
                    <input
                      type="text"
                      value={switchReason}
                      onChange={(e) => setSwitchReason(e.target.value)}
                      className="form-input"
                    />
                  </FormField>
                </div>
              );
            })()}

            <div className="flex justify-end gap-2 pt-2">
              <button
                type="button"
                onClick={() => setSwitchModalTicket(null)}
                className="px-3.5 py-1.5 rounded-xl bg-slate-800 text-xs text-slate-300"
              >
                取消
              </button>
              <button
                type="button"
                disabled={pending.has('热切换')}
                onClick={() => runAction('热切换', async () => {
                  await switchWorkerTarget({
                    ticket_id: switchModalTicket.id,
                    harness: switchHarness,
                    provider: switchProvider,
                    model: switchModel,
                    think_effort: switchThink,
                    reason: switchReason,
                  });
                  setSwitchModalTicket(null);
                  notify(`已热切换 ${switchModalTicket.id} 执行引擎！`);
                  await loadOverview();
                })}
                className="px-4 py-1.5 rounded-xl bg-indigo-600 hover:bg-indigo-500 text-xs font-semibold text-white"
              >
                确认热切换
              </button>
            </div>
          </div>
        </div>
      )}

      {/* TOAST */}
      {toast && (
        <div role="status" className="pointer-events-none fixed max-w-[calc(100vw-2.5rem)] top-14 right-5 z-[60] px-4 py-2.5 rounded-xl bg-indigo-600 text-white text-xs font-medium shadow-xl border border-indigo-400/30">
          {toast}
        </div>
      )}
    </div>
  );
}

const SidebarButton: React.FC<{
  active: boolean;
  onClick: () => void;
  icon: React.ReactNode;
  label: string;
  badge?: string;
  badgeColor?: 'indigo' | 'emerald';
}> = ({ active, onClick, icon, label, badge, badgeColor = 'indigo' }) => (
  <button
    type="button"
    onClick={onClick}
    aria-current={active ? 'page' : undefined}
    className={`w-full flex items-center justify-between px-3 py-2.5 rounded-xl text-xs font-medium transition cursor-pointer ${
      active
        ? 'bg-indigo-600/15 text-indigo-300 border border-indigo-500/30 shadow-sm'
        : 'text-slate-400 hover:text-slate-200 hover:bg-slate-800/40 border border-transparent'
    }`}
  >
    <span className="flex items-center gap-2.5">
      {icon}
      <span>{label}</span>
    </span>
    {badge && (
      <span
        className={`text-[10px] font-mono px-1.5 py-0.5 rounded-md ${
          badgeColor === 'emerald'
            ? 'bg-emerald-500/15 text-emerald-300 border border-emerald-500/30'
            : 'bg-slate-800 text-slate-300'
        }`}
      >
        {badge}
      </span>
    )}
  </button>
);

const KpiCard: React.FC<{
  title: string;
  value: string;
  subtitle: string;
  icon: React.ReactNode;
  accent: 'indigo' | 'emerald' | 'amber' | 'cyan';
}> = ({ title, value, subtitle, icon }) => (
  <div className="rounded-2xl border border-slate-800/80 bg-gradient-to-b from-[#0d121d] to-[#090d15] p-4 shadow-md">
    <div className="flex items-center justify-between text-xs text-slate-400 mb-1.5">
      <span>{title}</span>
      <div className="p-1.5 rounded-lg bg-slate-800/80 border border-slate-700/60">{icon}</div>
    </div>
    <div className="text-lg font-bold text-white tracking-tight truncate">{value}</div>
    <div className="text-[11px] text-slate-500 mt-1 truncate">{subtitle}</div>
  </div>
);

const FormField: React.FC<{ label: string; children: React.ReactNode }> = ({
  label,
  children,
}) => (
  <div className="space-y-1">
    <label className="block text-[11px] font-medium text-slate-400">{label}</label>
    <div className="[&_.form-input]:w-full [&_.form-input]:px-3 [&_.form-input]:py-2 [&_.form-input]:rounded-xl [&_.form-input]:bg-[#070a10] [&_.form-input]:border [&_.form-input]:border-slate-800 [&_.form-input]:text-xs [&_.form-input]:text-slate-100 [&_.form-input:focus]:border-indigo-500/60 [&_.form-input:focus]:outline-none">
      {children}
    </div>
  </div>
);

const HUB_DEFAULT_MODELS = [
  'glm/glm-5.3',
  'glm/glm-5.3-flash',
  'glm/glm-5.3-flashx',
  'deepseek/deepseek-flash',
  'deepseek/deepseek-v4-pro',
  'kimi/k3.1-pro',
  'kimi/k3.1-pro-highspeed',
  'longcat/LongCat-2.5',
  'minimax/MiniMax-M3.1-Flash',
  'zenmux/anthropic/claude-sonnet-5.5',
  'zenmux/anthropic/claude-opus-5.5',
  'zenmux/anthropic/claude-haiku-5.5',
  'zenmux/meta/muse-wonder-1.0',
  'zenmux/inclusionai/ling-3.1-flash',
  'zenmux/xiaomi/mimo-v2.6-flash',
  'zenmux/xiaomi/mimo-v2.6-pro',
];

const FALLBACK_HARNESS_CATALOGS: Record<string, HarnessCatalog> = {
  codex: {
    default_provider: 'openai',
    default_model: 'gpt-6-astra',
    default_think_effort: 'high',
    think_efforts: ['minimal', 'low', 'medium', 'high', 'xhigh'],
    providers: {
      openai: ['gpt-6-astra', 'gpt-6.1-sol', 'gpt-6-luna', 'gpt-5.6-sol', 'gpt-5.3-codex', 'o3-pro'],
    },
  },
  'claude-code': {
    default_provider: 'hub',
    default_model: 'zenmux/anthropic/claude-sonnet-5.5',
    default_think_effort: 'high',
    think_efforts: ['low', 'medium', 'high', 'xhigh'],
    providers: {
      hub: HUB_DEFAULT_MODELS,
      anthropic: ['claude-sonnet-4-6', 'claude-opus-4-6', 'claude-haiku-4-5'],
    },
  },
  'pi-rpc': {
    default_provider: 'hub',
    default_model: 'glm/glm-5.3',
    default_think_effort: 'high',
    think_efforts: ['off', 'minimal', 'low', 'medium', 'high', 'xhigh'],
    providers: {
      hub: HUB_DEFAULT_MODELS,
      'kimi-coding': ['k3.1-pro', 'k3.1-pro-highspeed'],
      anthropic: ['claude-sonnet-4-6', 'claude-opus-4-6', 'claude-haiku-4-5', 'claude-sonnet-5-5', 'claude-opus-5-5'],
      openai: ['gpt-6-astra', 'gpt-6.1-sol', 'gpt-6-luna', 'gpt-5.6-sol'],
      xai: ['grok-4.7', 'grok-4.6'],
    },
  },
  'pi-native': {
    default_provider: 'hub',
    default_model: 'glm/glm-5.3',
    default_think_effort: 'high',
    think_efforts: ['minimal', 'low', 'medium', 'high', 'xhigh'],
    providers: {
      hub: HUB_DEFAULT_MODELS,
      'kimi-coding': ['k3.1-pro', 'k3.1-pro-highspeed'],
      anthropic: ['claude-sonnet-4-6', 'claude-opus-4-6', 'claude-haiku-4-5', 'claude-sonnet-5-5', 'claude-opus-5-5'],
      openai: ['gpt-6-astra', 'gpt-6.1-sol', 'gpt-6-luna', 'gpt-5.6-sol'],
      xai: ['grok-4.7', 'grok-4.6'],
    },
  },
  opencode: {
    default_provider: 'hub',
    default_model: 'glm/glm-5.3',
    default_think_effort: 'medium',
    think_efforts: ['low', 'medium', 'high'],
    providers: {
      hub: HUB_DEFAULT_MODELS,
      anthropic: ['claude-sonnet-5-5', 'claude-opus-5-5', 'claude-sonnet-4-6', 'claude-opus-4-6'],
      openai: ['gpt-6-astra', 'gpt-6.1-sol', 'gpt-5.6-luna'],
    },
  },
  agy: {
    default_provider: 'google',
    default_model: 'gemini-4-carbon-high',
    default_think_effort: 'high',
    think_efforts: ['low', 'medium', 'high', 'xhigh'],
    providers: {
      google: [
        'gemini-4-carbon-high',
        'gemini-4-neon-high',
        'gemini-4-hydrogen-high',
        'gemini-pro-orchestrator',
      ],
    },
  },
};

function formatThinkLabel(harness: HarnessKind, te: ThinkEffort): string {
  if (harness === 'claude-code' && te === 'xhigh') {
    return 'xhigh (--effort max · Claude 极限推理)';
  }
  switch (te) {
    case 'off':
      return 'off (关闭思考)';
    case 'minimal':
      return 'minimal (极简推理)';
    case 'low':
      return 'low (轻量推理)';
    case 'medium':
      return 'medium (标准推理)';
    case 'high':
      return 'high (深度推理)';
    case 'xhigh':
      return 'xhigh (极限推理)';
  }
}

function getEngineCatalogOptions(
  harness: HarnessKind,
  currentProvider: string,
  currentModel: string,
  currentThink: ThinkEffort,
  harnessCatalogs: Record<string, HarnessCatalog>,
  resetHarness = false,
  resetProvider = false
): {
  providers: string[];
  models: string[];
  thinkEfforts: ThinkEffort[];
  recommendedProvider: string;
  recommendedModel: string;
  recommendedThink: ThinkEffort;
} {
  const cat = harnessCatalogs[harness] || FALLBACK_HARNESS_CATALOGS[harness] || FALLBACK_HARNESS_CATALOGS.codex;
  const providerKeys = Object.keys(cat.providers);

  const recommendedProvider = resetHarness
    ? cat.default_provider || providerKeys[0] || 'openai'
    : providerKeys.includes(currentProvider)
    ? currentProvider
    : cat.default_provider || providerKeys[0] || 'openai';

  const providers =
    !resetHarness && currentProvider && !providerKeys.includes(currentProvider)
      ? [currentProvider, ...providerKeys]
      : providerKeys;

  const activeProvider = resetHarness || resetProvider ? recommendedProvider : currentProvider || recommendedProvider;
  const providerModels = cat.providers[activeProvider] || [];

  const recommendedModel = resetHarness
    ? activeProvider === cat.default_provider && providerModels.includes(cat.default_model)
      ? cat.default_model
      : providerModels[0] || cat.default_model
    : resetProvider
    ? providerModels[0] || cat.default_model
    : providerModels.includes(currentModel)
    ? currentModel
    : providerModels[0] || cat.default_model;

  const models =
    !resetHarness && !resetProvider && currentModel && !providerModels.includes(currentModel)
      ? [currentModel, ...providerModels]
      : providerModels;

  const thinkEfforts = cat.think_efforts?.length
    ? cat.think_efforts
    : (['low', 'medium', 'high'] as ThinkEffort[]);

  const recommendedThink = resetHarness
    ? cat.default_think_effort || thinkEfforts[0] || 'medium'
    : thinkEfforts.includes(currentThink)
    ? currentThink
    : cat.default_think_effort || thinkEfforts[0] || 'medium';

  return {
    providers,
    models,
    thinkEfforts,
    recommendedProvider,
    recommendedModel,
    recommendedThink,
  };
}

function formatShortTime(iso?: string): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString('zh-CN', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  });
}
