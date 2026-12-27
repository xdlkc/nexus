export type AcceptMode = 'off' | 'observe' | 'auto';
export type HarnessKind = 'codex' | 'claude-code' | 'pi-native' | 'pi-rpc' | 'opencode' | 'agy';
export type ThinkEffort = 'off' | 'minimal' | 'low' | 'medium' | 'high' | 'xhigh';
export type TicketPhase = 'reproducing' | 'fixing' | 'awaiting_review' | 'awaiting_info' | 'blocked';
export type ReportStatus = 'progress' | 'ready' | 'waiting' | 'blocked' | 'failed' | 'dropped';

export interface ExecutionTarget {
  harness: HarnessKind;
  provider: string;
  model: string;
  think_effort: ThinkEffort;
}

export interface WorkerReport {
  status: ReportStatus;
  summary: string;
  question?: string | null;
  pull_request_thread_key?: string | null;
  pull_request_url?: string | null;
  at: string;
}

export interface Assignment {
  id: string;
  ticket_id?: string;
  target: ExecutionTarget;
  worktree_dir: string;
  status: 'pending' | 'running' | 'ended';
  interrupted_by_restart?: boolean;
  started_at: string;
  ended_at?: string | null;
  end_reason?: string | null;
  latest_report?: WorkerReport | null;
}

export interface FollowedThread {
  thread_key: string;
  own: boolean;
  closed?: string | null;
}

export interface TicketEnd {
  outcome: string;
  by_person_stop: boolean;
  reason: string;
  at: string;
}

export interface TicketInputKind {
  type: string;
  trigger_id?: string;
  thread_key?: string;
  text_preview?: string;
  text?: string;
  assignment_id?: string;
  question?: string;
  answer?: string;
  previous_assignment_id?: string;
  previous_target?: ExecutionTarget;
  previous_summary?: string;
  git_status_diff?: string;
}

export interface TicketInput {
  id: string;
  kind: TicketInputKind;
  from_person: boolean;
  read_by_worker: boolean;
  handed_back_reason?: string | null;
  at: string;
}

export interface Thread {
  thread_key: string;
  source_id: string;
  source_kind: string;
  label: string;
  trigger_ids: string[];
  subscribed_tickets: string[];
  context_only_tickets: string[];
  queued_trigger_ids: string[];
  decision_ids: string[];
  closed_outcome?: { outcome: string; at: string } | null;
}

export interface Ticket {
  id: string;
  plan_id?: string | null;
  short_name: string;
  title: string;
  repo?: string | null;
  origin_trigger_id?: string;
  origin_thread_key?: string;
  status?: 'open' | 'closed';
  resolution?: string | null;
  phase?: TicketPhase | null;
  ended?: TicketEnd | null;
  inputs?: TicketInput[];
  subscriptions: string[];
  follows: FollowedThread[];
  assignments: Assignment[];
  delivery_error?: string | null;
  created_at: string;
  updated_at?: string;
}

export interface Trigger {
  id: string;
  source_id: string;
  source_kind: string;
  external_id: string;
  thread_key: string;
  actor_id: string;
  actor_is_bot: boolean;
  addressed_agent: boolean;
  text: string;
  reply_to_trigger_id?: string | null;
  inline_target?: Partial<ExecutionTarget> | null;
  reply_channel?: {
    kind: string;
    source_id?: string;
    source_kind?: string;
    repo?: string;
    number?: number;
    pull_number?: number;
    chat_id?: string;
    conversation_id?: string;
    thread_id?: string | null;
    [key: string]: unknown;
  } | null;
  at: string;
  meta?: Record<string, unknown>;
}

export interface OutboxMessage {
  id: string;
  ticket_id?: string | null;
  purpose?: 'acknowledgement' | 'answer' | 'result' | 'attention' | 'pull_end_notice' | string;
  body: string;
  status: 'pending' | 'sent' | 'failed' | 'dropped';
  attempts: number;
  last_error?: string | null;
  created_at: string;
}

export interface DecisionRecord {
  id: string;
  trigger_ids: string[];
  outcome: string;
  ticket_id?: string | null;
  target?: ExecutionTarget | null;
  reason: string;
  would_accept_rule_ids: string[];
  at: string;
}

export interface AgentIdentityConfig {
  git_user_name: string;
  git_user_email: string;
  github_agent_token?: string | null;
  isolate_gh_config: boolean;
  gws_account?: string | null;
  dws_profile?: string | null;
}

export interface HttpJevConfig {
  protocol: string;
  base_url: string;
  model: string;
  api_key: string;
}

export interface RouterLlmConfig {
  provider: string;
  model: string;
  think_effort: ThinkEffort;
  max_turns: number;
}

export type WorkspaceProfile =
  | { profile: 'disabled' }
  | { profile: 'rust-locked' }
  | { profile: 'rust-web'; bootstrap: boolean };

export interface NexusConfig {
  state_dir: string;
  worktree_root: string;
  http_addr: string;
  accept_mode: AcceptMode;
  max_concurrent_workers: number;
  default_repo?: string | null;
  repositories: Record<string, string>;
  workspace_profiles?: Record<string, WorkspaceProfile>;
  allowed_actors: string[];
  feishu: {
    source_id: string;
    chat_ids: string[];
    bot_open_id?: string | null;
    bot_name: string;
    profile?: string | null;
    reply_in_thread: boolean;
    wake_keywords: string[];
    ack_reaction?: string | null;
  };
  dingtalk?: {
    source_id: string;
    chat_ids: string[];
    robot_code?: string | null;
    bot_open_id?: string | null;
    bot_name: string;
    profile?: string | null;
    wake_keywords: string[];
    ack_reaction?: string | null;
  };
  github: {
    source_id: string;
    repos: string[];
    bot_login: string;
    followed_pr_threads: string[];
  };
  agent_identity: AgentIdentityConfig;
  proactive_rules: Array<{
    id: string;
    name: string;
    description: string;
    match_criteria: string;
    enabled: boolean;
    default_target?: ExecutionTarget | null;
  }>;
  router_llm: RouterLlmConfig;
  jev?: HttpJevConfig | null;
}

export interface ToolProbe {
  status?: 'ready' | 'missing' | 'failed' | 'timeout';
  binary: string;
  installed: boolean;
  version_or_note: string;
}

export interface TeamTickets {
  specialist_ids: [string, string];
  integration_id: string;
}

export interface NexusOverview {
  feedback?: { revision: number; pending: number } | null;
  plans?: import('../api/plans').PlanDigest | null;
  retest?: import('../api/retest').RetestIndex | null;
  briefing?: Record<string, import('../api/briefing').BriefItem>;
  team_dispatch_presets?: Record<string, ExecutionTarget>;
  state: {
    accept_mode?: AcceptMode | null;
    triggers: Record<string, Trigger>;
    threads?: Record<string, Thread>;
    tickets: Record<string, Ticket>;
    approvals?: Record<string, import('../api/approvals').ApprovalRequest>;
    dependencies?: Record<string, { child_id: string; prerequisite_ids: string[]; created_at: string }>;
    team_dispatches?: Record<string, TeamTickets & { request: { repo: string } }>;
    decisions: Record<string, DecisionRecord>;
    outbox: Record<string, OutboxMessage>;
  };
  config: NexusConfig;
  memory: string;
  toolchain: ToolProbe[];
}

export interface TraceDelta {
  cursor: number;
  assignment_id: string;
  at: string;
  kind: 'tool_execution' | 'file_change' | 'verification' | 'usage' | 'terminal';
  tool: string | null;
  path: string | null;
  exit_code: number | null;
  title: string;
}

export interface WorkerTraceStep {
  // Only persisted steps have a harness sequence. It can restart on fallback.
  seq?: number;
  at: string;
  assignment_id: string;
  ticket_id: string;
  kind: 'launch' | 'thinking' | 'tool_call' | 'tool_result' | 'usage' | 'finish' | 'error' | 'message' | string;
  title: string;
  detail: string;
  delta?: TraceDelta;
}

export interface WorkerTraceResponse {
  ok: boolean;
  ticket_id?: string;
  title?: string;
  short_name?: string;
  assignments?: Assignment[];
  live?: { assignment_id: string; cursor: number } | null;
  steps: WorkerTraceStep[];
}

export type Verification = 'verified' | 'unconfigured' | 'unprobed' | 'failed';

export interface IdentityStatusResponse {
  ok: boolean;
  workspace: {
    state_dir: string;
    agent_home: string;
    worker_bin: string;
    gitconfig_path: string;
    gh_config_dir: string;
    gws_config_dir: string;
    dws_config_dir: string;
  };
  git: {
    host_name: string;
    host_email: string;
    agent_name: string;
    agent_email: string;
    isolated: boolean;
  };
  github: {
    host_login: string;
    agent_login: string;
    configured_bot_login: string;
    agent_authenticated: boolean;
    agent_note: string;
    isolated: boolean;
    has_dedicated_token: boolean;
    has_isolated_hosts_yml: boolean;
    login_cmd: string;
  };
  feishu: {
    verification?: Verification;
    bot_name: string;
    bot_open_id?: string | null;
    profile?: string | null;
    isolated: boolean;
  };
  gws: {
    verification?: Verification;
    account?: string | null;
    config_dir: string;
    isolated: boolean;
  };
  dws: {
    verification?: Verification;
    profile?: string | null;
    robot_code?: string | null;
    bot_open_id?: string | null;
    chat_ids?: string[];
    config_dir: string;
    isolated: boolean;
  };
}

export interface PiModelRow {
  provider: string;
  model: string;
}

export interface HarnessCatalog {
  default_provider: string;
  default_model: string;
  default_think_effort: ThinkEffort;
  think_efforts: ThinkEffort[];
  providers: Record<string, string[]>;
}

export interface WorkerModelsResponse {
  models: PiModelRow[];
  harnesses: Record<string, HarnessCatalog>;
}
