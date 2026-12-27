import type { NexusConfig } from '../types/nexus';

type Fields = Record<string, unknown>;
export type Edits = Record<string, { before: unknown; after: unknown }>;

export function configFields(config: NexusConfig): Fields {
  return {
    feishu_profile: config.feishu.profile ?? '',
    github_bot_login: config.github.bot_login,
    wake_keywords: config.feishu.wake_keywords,
    chat_ids: config.feishu.chat_ids,
    dingtalk_chat_ids: config.dingtalk?.chat_ids ?? [],
    dingtalk_robot_code: config.dingtalk?.robot_code ?? '',
    github_repos: config.github.repos,
    default_repo: config.default_repo ?? '',
    agent_identity: config.agent_identity,
    default_target: config.proactive_rules[0]?.default_target ?? null,
    jev: config.jev ?? null,
    router_llm: config.router_llm,
  };
}

function object(value: unknown): value is Fields {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

// Compare with the version actually displayed when editing started. Lists and
// enable/disable transitions are atomic. Unedited secrets stay out of requests.
export function configEdits(base: Fields, draft: Fields): Edits {
  const edits: Edits = {};
  for (const [field, after] of Object.entries(draft)) {
    const before = base[field];
    if (after === undefined) continue;
    if (object(before) && object(after)) {
      for (const [key, value] of Object.entries(after)) {
        if (before[key] !== value) edits[`${field}.${key}`] = { before: before[key], after: value };
      }
    } else if (JSON.stringify(before) !== JSON.stringify(after)) {
      edits[field] = { before, after };
    }
  }
  return edits;
}

const labels: Record<string, string> = {
  'agent_identity.git_user_name': 'Git 提交用户名', 'agent_identity.git_user_email': 'Git 提交邮箱',
  default_repo: '默认仓库', github_repos: 'GitHub 仓库', github_bot_login: 'GitHub 账号',
  feishu_profile: '飞书 Profile', chat_ids: '飞书群', dingtalk_chat_ids: '钉钉群',
  dingtalk_robot_code: '钉钉机器人 Code', wake_keywords: '唤醒词', default_target: '默认执行引擎',
};

export async function saveEdits(edits: Edits, confirm: (message: string) => boolean): Promise<NexusConfig | null> {
  const changes = { ...edits };
  for (let attempt = 0; ; attempt++) {
    const res = await fetch('/api/config', {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ edits: changes }),
    });
    const data = await res.json().catch(() => null);
    if (attempt === 0 && res.status === 409 && object(data?.conflicts)) {
      const details = Object.entries(data.conflicts).map(([field, current]) => {
        const name = labels[field] || field;
        if (!changes[field]) throw Error('冲突字段已变化，请重新保存');
        changes[field] = { ...changes[field], before: current };
        if (field === 'jev' || /token|api_key/.test(field)) return name;
        return `${name}　服务器 ${JSON.stringify(current)}，本页 ${JSON.stringify(changes[field].after)}`;
      });
      if (!confirm(`其他页面已修改相同字段。\n${details.join('\n')}\n确定使用本页的值，取消则保留草稿继续编辑。`)) return null;
      // Check the exact values the user just reviewed, even for a confirmed overwrite.
      continue;
    }
    if (!res.ok || data?.ok !== true || !data.config) throw Error(data?.error || `配置保存失败 (HTTP ${res.status})`);
    return data.config;
  }
}
