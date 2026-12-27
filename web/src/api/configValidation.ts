import type { NexusConfig } from '../types/nexus';

const repoComponent = (value: string) => Boolean(value) && !/[^A-Za-z0-9_.-]/.test(value) && value !== '.' && value !== '..';

export const repositoryFormat = '使用 owner/repo 或 GitHub 仓库网址。';
export const defaultRepositoryFormat = '使用 owner/repo、GitHub 仓库网址或已配置的本地仓库别名。';
export const gitEmailFormat = '请输入有效的 Git 提交邮箱，例如 name@example.com。';

export function githubRepo(value: string): string | undefined {
  const input = value.trim();
  const url = /^(?:https?):\/\/github\.com\//i.exec(input);
  const repo = url
    ? input.slice(url[0].length).split(/[?#]/, 1)[0].replace(/\/$/, '').replace(/\.git$/, '')
    : input;
  const parts = repo.split('/');
  return parts.length === 2 && parts.every(repoComponent) ? repo : undefined;
}

export function isLocalRepoAlias(repo: string, repositories: NexusConfig['repositories']): boolean {
  return repoComponent(repo) && Object.hasOwn(repositories, repo);
}

export function isGitEmail(email: string): boolean {
  // Match the single-address syntax of HTML's email input.
  return /^[A-Za-z0-9.!#$%&'*+/=?^_`{|}~-]+@[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*$/.test(email.trim());
}

export function githubRepoLink(value: string, config: Pick<NexusConfig, 'repositories'>): string | undefined {
  let repo = githubRepo(value);
  if (!repo && isLocalRepoAlias(value, config.repositories)) {
    const checkout = config.repositories[value];
    const matches = new Set(Object.entries(config.repositories)
      .filter(([, path]) => path === checkout)
      .map(([name]) => githubRepo(name))
      .filter(name => name !== undefined));
    if (matches.size === 1) repo = [...matches][0];
  }
  return repo ? `https://github.com/${repo}` : undefined;
}
