import { useState } from 'react';
import { ListChecks } from 'lucide-react';
import { profileFor, sameProfile, saveWorkspaceProfile, workspaceRepositories } from '../api/preflight';
import type { NexusConfig, WorkspaceProfile } from '../types/nexus';

type Refresh = () => Promise<void>;

export function WorkspaceProfiles({ config, onSaved }: { config: NexusConfig; onSaved: Refresh }) {
  const repos = workspaceRepositories(config);
  return (
    <section className="rounded-2xl border border-slate-800/90 bg-[#0b0f17] text-xs">
      <div className="p-5">
        <h3 className="flex items-center gap-2 text-sm font-semibold text-slate-100">
          <ListChecks className="h-4 w-4 text-indigo-300" /> 工作区启动检查
        </h3>
        <p className="mt-1.5 text-slate-400 leading-relaxed">
          在工作树准备好后、调用模型前检查环境。检查失败时保留未读输入，在执行轨迹中显示修复建议。
        </p>
      </div>
      {repos.length === 0 && (
        <p className="px-5 pb-5 text-slate-400">请先在系统设置中添加 owner/repo 格式的仓库。</p>
      )}
      {repos.map(repo => (
        <RepositoryProfile key={repo} repo={repo} saved={profileFor(config, repo)} onSaved={onSaved} />
      ))}
    </section>
  );
}

function RepositoryProfile({ repo, saved, onSaved }: { repo: string; saved: WorkspaceProfile; onSaved: Refresh }) {
  // Polls may change the saved value while a repository has an unsaved edit.
  const [draft, setDraft] = useState<WorkspaceProfile | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const selection = draft ?? saved;
  const dirty = !sameProfile(selection, saved);

  function edit(next: WorkspaceProfile) {
    setDraft(sameProfile(next, saved) ? null : next);
    setError('');
  }

  async function save() {
    if (saving || !dirty) return;
    setSaving(true);
    setError('');
    try {
      await saveWorkspaceProfile(repo, selection);
      await onSaved();
      setDraft(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : '请检查服务状态');
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="border-t border-slate-800 px-5 py-4">
      <div className="flex flex-wrap items-center gap-3">
        <span className="flex-1 min-w-36 break-all font-mono text-indigo-300">{repo}</span>
        <select
          aria-label={`${repo} 启动检查`}
          value={selection.profile}
          disabled={saving}
          onChange={event => {
            const profile = event.target.value;
            edit(profile === 'rust-web' ? { profile, bootstrap: false }
              : { profile: profile === 'rust-locked' ? profile : 'disabled' });
          }}
          className="rounded-lg border border-slate-700 bg-[#080b11] px-3 py-2 text-slate-200"
        >
          <option value="disabled">关闭 (disabled)</option>
          <option value="rust-locked">Rust (rust-locked)</option>
          <option value="rust-web">Rust + Web (rust-web)</option>
        </select>
        <button type="button" disabled={!dirty || saving} onClick={save} aria-label={`保存 ${repo} 启动检查`}
          className="rounded-lg bg-indigo-600 px-3.5 py-2 font-medium text-white enabled:hover:bg-indigo-500">
          {saving ? '保存中…' : '保存'}
        </button>
      </div>
      {selection.profile !== 'disabled' && (
        <p className="mt-2 text-slate-400 leading-relaxed">
          检查 Cargo.lock，运行 <code>cargo metadata --locked</code>。
          {selection.profile === 'rust-web' && ' 同时检查 web/package-lock.json、Node 和 npm。'}
        </p>
      )}
      {selection.profile === 'rust-web' && (
        <label className="mt-2 flex items-center gap-2 text-slate-300">
          <input type="checkbox" checked={selection.bootstrap} disabled={saving}
            aria-label={`${repo} 自动安装 Web 依赖`}
            onChange={event => edit({ profile: 'rust-web', bootstrap: event.target.checked })} />
          仅在缺少 web/node_modules 时运行 npm ci --ignore-scripts
        </label>
      )}
      {error && <p role="alert" className="mt-2 text-rose-300">保存失败。{error}</p>}
    </div>
  );
}
