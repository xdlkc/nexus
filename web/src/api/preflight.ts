import type { NexusConfig, WorkspaceProfile } from '../types/nexus';
import { postAction } from './client.ts';

export function fullName(repo: string) {
  const parts = repo.split('/');
  return parts.length === 2 && parts.every(part =>
    part !== '.' && part !== '..' && /^[A-Za-z0-9_.-]+$/.test(part));
}

export function workspaceRepositories(config: NexusConfig) {
  return [...new Set([
    ...config.github.repos,
    ...Object.keys(config.repositories),
    config.default_repo ?? '',
    ...Object.keys(config.workspace_profiles ?? {}),
  ].filter(fullName))].sort();
}

export function profileFor(config: NexusConfig, repo: string): WorkspaceProfile {
  return config.workspace_profiles?.[repo] ?? { profile: 'disabled' };
}

export function sameProfile(a: WorkspaceProfile, b: WorkspaceProfile) {
  return a.profile === b.profile &&
    (a.profile !== 'rust-web' || (b.profile === 'rust-web' && a.bootstrap === b.bootstrap));
}

export async function saveWorkspaceProfile(repo: string, selection: WorkspaceProfile) {
  if (!fullName(repo)) throw new Error('请选择完整的 owner/repo 仓库名');
  const response = await postAction('/api/config', { workspace_profiles: { [repo]: selection } });
  const config = response.config as NexusConfig | undefined;
  const confirmed = config?.workspace_profiles?.[repo];
  if (!confirmed || !sameProfile(confirmed, selection)) {
    throw new Error('服务未确认该仓库的启动检查配置');
  }
}

export function preflightResult(detail: string) {
  try {
    const result = JSON.parse(detail);
    if (typeof result?.passed === 'boolean' && typeof result.message === 'string') {
      return { passed: result.passed as boolean, message: result.message as string };
    }
  } catch {
    // Keep a readable plain-text fallback for older traces.
  }
  return null;
}
