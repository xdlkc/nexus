import { GitBranch, GitFork, MessageSquare, FolderLock, RefreshCw, ShieldCheck } from 'lucide-react';
import type { IdentityStatusResponse, Verification } from '../types/nexus';

const labels = { verified: '已验证', unconfigured: '未配置', unprobed: '未探测', failed: '探测失败' };

function IdentityCard({ name, Icon, verification, fields, isolation }: {
  name: string;
  Icon: typeof GitFork;
  verification?: Verification;
  fields: [string, string | null | undefined][];
  isolation?: string;
}) {
  const state = verification ?? (fields.some(([,value]) => value?.trim()) ? 'unprobed' : 'unconfigured');
  const color = state === 'verified' ? 'text-emerald-300' : state === 'failed' ? 'text-rose-300' : 'text-amber-300';
  return <section aria-label={name} className="rounded-xl border border-slate-800/90 bg-field/90 p-3.5 text-xs">
    <div className="flex flex-wrap items-center justify-between mb-3 gap-2">
      <h4 className="inline-flex items-center gap-1.5 font-semibold text-slate-200">
        <Icon className="size-4 text-indigo-400" />{name}
      </h4>
      <span className={color}>{labels[state]}</span>
    </div>
    <dl className="space-y-2">
      {fields.map(([label,value]) => <div key={label} className="flex justify-between gap-2">
        <dt className="text-slate-400 shrink-0">{label}</dt>
        <dd className="font-mono text-slate-200 break-all text-right">{value?.trim() || '未配置'}</dd>
      </div>)}
    </dl>
    {isolation && <p className="mt-3 border-t border-slate-800/80 pt-2 text-slate-400 break-all">{isolation}</p>}
  </section>;
}

export function IdentityMatrix({ status, loading, error, onRefresh }: {
  status: IdentityStatusResponse | null;
  loading: boolean;
  error: string | null;
  onRefresh: () => void;
}) {
  const data = !loading && !error && status?.ok ? status : null;
  const { git, github, feishu, dws, gws } = data ?? {};
  return <div className="rounded-2xl border border-slate-800/90 bg-panel p-5">
    <div className="flex flex-wrap items-center justify-between gap-3 mb-4">
      <div>
        <h3 className="text-sm font-semibold text-slate-100 flex items-center gap-2">
          <ShieldCheck className="size-5 text-indigo-400" />宿主机与独立工作空间身份
        </h3>
        {data && <p className="text-xs text-slate-400 mt-1 break-all">
          独立目录 <code>{data.workspace.agent_home}</code> · 垫片目录 <code>{data.workspace.worker_bin}</code>
        </p>}
      </div>
      <button type="button" disabled={loading} onClick={onRefresh} className="action">
        <RefreshCw className={loading ? 'animate-spin' : ''} />重新探测身份
      </button>
    </div>
    {data && git && github && feishu && dws && gws ? (
      <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-3.5">
        <IdentityCard name="GitHub CLI" Icon={GitFork} verification={github.agent_authenticated ? 'verified' : 'failed'}
          fields={[[ '宿主机', github.host_login ], [ 'Worker', github.agent_authenticated ? github.agent_login : github.agent_note ]]}
          isolation={github.isolated ? github.login_cmd : '共享宿主机配置'} />
        <IdentityCard name="Git 提交身份" Icon={GitBranch} verification={git.agent_name && git.agent_email ? 'verified' : 'failed'}
          fields={[[ '宿主机', [git.host_name, git.host_email].filter(Boolean).join(' · ') ], [ '提交人', git.agent_name ], [ '邮箱', git.agent_email ]]}
          isolation={git.isolated ? data.workspace.gitconfig_path : undefined} />
        <IdentityCard name="飞书 CLI" Icon={MessageSquare} verification={feishu.verification}
          fields={[[ 'Profile', feishu.profile ], [ '机器人 ID', feishu.bot_open_id ], [ '名称', feishu.bot_name ]]}
          isolation={feishu.isolated && feishu.profile ? '独立 Profile' : undefined} />
        <IdentityCard name="钉钉 DWS" Icon={FolderLock} verification={dws.verification}
          fields={[[ 'Profile', dws.profile ], [ 'RobotCode', dws.robot_code ], [ '机器人 ID', dws.bot_open_id ], [ '群 ID', dws.chat_ids?.join(', ') ]]}
          isolation={dws.isolated && dws.profile ? dws.config_dir : undefined} />
        <IdentityCard name="Google Workspace (GWS)" Icon={FolderLock} verification={gws.verification}
          fields={[[ '账号', gws.account ]]} isolation={gws.isolated && gws.account ? gws.config_dir : undefined} />
      </div>
    ) : <p role="status" className="text-sm text-slate-400">
      {loading ? '正在探测身份与工作空间…' : error || status ? `身份探测失败。${error || '请重新探测'}` : '身份未探测'}
    </p>}
  </div>;
}
