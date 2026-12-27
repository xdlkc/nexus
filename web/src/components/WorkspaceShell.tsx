import { useLayoutEffect, useRef, type MouseEvent, type ReactNode } from 'react';
import {
  Activity, Bot, CheckCheck, ChevronDown, ChevronRight, FolderGit2, Globe, Inbox, Layers,
  ListChecks, MessageCircle, MessagesSquare, Orbit, Radio, Settings2, GitPullRequest, X,
  type LucideIcon,
} from 'lucide-react';
import type { TeamTask } from '../api/dependencies';
import type { NexusOverview } from '../types/nexus';

const sources = {
  feishu: { label: '飞书群聊', icon: MessageCircle },
  dingtalk: { label: '钉钉群聊', icon: Radio },
  github: { label: 'GitHub', icon: GitPullRequest },
  web: { label: 'Web 工作台', icon: Globe },
};

export type Channel =
  | { kind: 'briefing' | 'inbox' | 'general' | 'active' }
  | { kind: 'repo'; repo: string; initialTasks?: TeamTask[] }
  | { kind: 'source'; source: keyof typeof sources };

export function channelName(channel: Channel) {
  switch (channel.kind) {
    case 'briefing': return '交接简报';
    case 'inbox': return '待办与审批';
    case 'active': return '正在执行';
    case 'general': return '全部话题';
    case 'repo': return channel.repo;
    case 'source': return sources[channel.source].label;
  }
}

export function channelHash(channel: Channel) {
  const path = channel.kind === 'repo' ? 'repo/' + encodeURIComponent(channel.repo)
    : channel.kind === 'source' ? 'source/' + channel.source : channel.kind;
  return path === 'briefing' ? '#workspace' : '#workspace/' + path;
}

export function readChannel(overview: NexusOverview | null): Channel {
  const [scope, kind, id] = window.location.hash.split('/');
  if (scope === '#workspace') {
    if (kind === 'general' || kind === 'active' || kind === 'inbox') return { kind };
    if (kind === 'source' && Object.hasOwn(sources, id)) return { kind, source: id as keyof typeof sources };
    if (kind === 'repo') {
      const repo = workspaceRepos(overview).find(repo => encodeURIComponent(repo) === id);
      if (repo) return { kind, repo };
    }
  }
  return { kind: overview?.briefing ? 'briefing' : 'general' };
}

export function workspaceRepos(overview: NexusOverview | null) {
  const repos = new Set(overview?.config.github.repos.filter(repo => repo.trim()));
  if (overview?.config.default_repo) repos.add(overview.config.default_repo);
  for (const { repo } of Object.values(overview?.state.tickets ?? {})) {
    if (repo?.trim()) repos.add(repo);
  }
  return repos.size ? Array.from(repos) : ['xdlkc/nexus'];
}

export function Brand() {
  return <div className="brand" translate="no"><Orbit aria-hidden="true" /> Nexus</div>;
}

// Native focus restoration only works if close() runs while the dialog is
// connected. Passive effect cleanup runs too late, after React removes it.
export function useModal() {
  const ref = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const dialog = ref.current!;
    const opener = document.activeElement;
    const tool = opener instanceof HTMLElement && opener.dataset.tool;
    dialog.showModal();
    return () => {
      dialog.close();
      // A successful action may remove the opener or its entire parent.
      // Let any new dialog or navigation take focus before falling back.
      queueMicrotask(() => {
        if (document.activeElement !== document.body) return;
        const parent = Array.from(document.querySelectorAll('dialog[open]')).at(-1);
        const candidates = [
          opener,
          parent?.querySelector('button:enabled, textarea:enabled, input:enabled'),
          tool && document.querySelector(`.briefing [data-tool="${tool}"]`),
          tool && document.querySelector('.mobile-nav button'),
          document.querySelector('.thread [aria-pressed=true]'),
          document.querySelector('.toolbar .new-task'),
          document.getElementById('main'),
        ];
        for (const node of candidates) {
          if (node instanceof HTMLElement && node.isConnected) node.focus();
          if (document.activeElement !== document.body) break;
        }
      });
    };
  }, []);
  return ref;
}

// Native dialogs keep the underlying workspace inert, including during nested flows.
export function Modal({ label, className = '', children, onClose }: {
  label: string; className?: string; children: ReactNode; onClose: () => void;
}) {
  const ref = useModal();
  return <dialog ref={ref} className={'modal ' + className} aria-label={label}
    onCancel={e => { e.preventDefault(); onClose(); }}
    onClick={e => {
      if (e.target !== e.currentTarget) return;
      const rect = e.currentTarget.getBoundingClientRect();
      if (e.clientX < rect.left || e.clientX > rect.right || e.clientY < rect.top || e.clientY > rect.bottom) onClose();
    }}>
    {children}
  </dialog>;
}

// Keep normal link behavior for new tabs and modifier clicks.
export function interceptNavigation(onNavigate: () => void) {
  return (event: MouseEvent<HTMLAnchorElement>) => {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    onNavigate();
  };
}

export function NavItem({ icon: Icon, label, count, active, href, onClick, title }: {
  icon: LucideIcon; label: string; count?: number; active?: boolean; href?: string; onClick?: () => void; title?: string;
}) {
  const content = <>
    <Icon aria-hidden="true" /><span className={title ? 'min-w-0 [overflow-wrap:anywhere]' : 'truncate'}>{label}</span>
    {!!count && <span className="nav-count">{count}</span>}
  </>;
  const props = { className: 'nav-item', title: title || label, 'aria-label': title, 'aria-current': active ? 'page' as const : undefined };
  return href
    ? <a {...props} href={href} onClick={onClick && interceptNavigation(onClick)}>{content}</a>
    : <button {...props} type="button" onClick={onClick}>{content}</button>;
}

interface RailProps {
  overview: NexusOverview;
  channel: Channel;
  unread: number;
  stats: { activeCount: number; inboxCount: number; repoActiveCounts: Record<string, number>; repoInboxCounts: Record<string, number> };
  repos: string[];
  threads: number;
  onPlans: () => void;
  onClose: () => void;
  onNavigate: (channel: Channel) => void;
}

export function WorkspaceRail({ overview, channel, repos, unread, stats, threads, onClose, onPlans, onNavigate }: RailProps) {
  const { config, plans } = overview;
  function item(target: Channel, icon: LucideIcon, count?: number) {
    const label = channelName(target);
    const href = channelHash(target);
    return <NavItem key={href} href={href} icon={icon} label={label}
      active={channelHash(channel) === href} title={target.kind === 'repo' ? label : undefined} count={count} onClick={() => onNavigate(target)} />;
  }
  return <>
    <div className="rail-heading">
      <Brand />
      <button type="button" className="icon-btn lg:hidden" aria-label="关闭导航" onClick={onClose}><X /></button>
    </div>
    <nav className="rail-list" aria-label="主导航">
      <h2>工作台</h2>
      {overview.briefing && item({ kind: 'briefing' }, Inbox, unread)}
      {item({ kind: 'inbox' }, CheckCheck, stats.inboxCount)}
      {item({ kind: 'active' }, Activity, stats.activeCount)}
      {plans && <NavItem icon={ListChecks} label="多件托付" count={plans.remaining} onClick={onPlans} />}
      <h2>协作频道</h2>
      {item({ kind: 'general' }, MessagesSquare, threads)}
      {repos.map(repo => item({ kind: 'repo', repo }, FolderGit2, stats.repoInboxCounts[repo] || stats.repoActiveCounts[repo]))}
      <details open>
        <summary>消息来源<ChevronDown size={14} /></summary>
        {(Object.keys(sources) as (keyof typeof sources)[]).map(source => item({ kind: 'source', source }, sources[source].icon))}
      </details>
    </nav>
    <div className="rail-foot">
      <div className="worker-info">
        <Bot size={19} /><strong className="truncate">@{config.feishu.bot_name || '奈克斯'}</strong>
        <span>并发 {stats.activeCount} / {config.max_concurrent_workers || 4}</span>
      </div>
      <NavItem href="#admin" label="工单与轨迹" icon={Layers} />
      <NavItem href="#admin/settings" label="设置与治理" icon={Settings2} />
    </div>
  </>;
}

export function PageHeading({ title, children }: { title: string; children?: ReactNode }) {
  return <div className="page-heading"><h1>{title}</h1>{children}</div>;
}

export function Breadcrumb({ group, name }: { group: string; name: string }) {
  return <div className="breadcrumb"><span>{group}</span><ChevronRight size={14} /><strong className="truncate">{name}</strong></div>;
}
