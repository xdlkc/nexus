import { useLayoutEffect, useMemo, useRef, useSyncExternalStore } from 'react';
import { ArrowUp, ChevronDown, Cpu, GitBranch, ListChecks } from 'lucide-react';
import { sendWorkspaceMessage } from '../api/client';
import type { HarnessCatalog, HarnessKind, ThinkEffort } from '../types/nexus';
import { emptyTask, type TaskDraft, type TaskStore } from '../workspaceState';
import type { Channel } from './WorkspaceShell';

interface Props {
  tasks: TaskStore;
  composerRepo: string;
  setTaskRepo: (repo: string) => void;
  channel: Channel;
  configuredRepos: string[];
  unconfigured: boolean;
  botName: string;
  composerInput: React.RefObject<HTMLTextAreaElement | null>;
  defaultActorId: string;
  harnessCatalogs: Record<string, HarnessCatalog>;
  showEnginePicker: boolean;
  setShowEnginePicker: React.Dispatch<React.SetStateAction<boolean>>;
  onSplit?: (snapshot: TaskDraft) => void;
  onCompare: (prompt: string) => void;
  onSent: (repo: string) => void;
  onRefresh: () => Promise<void>;
  onNotify: (msg: string) => void;
}

export function TaskComposer({ tasks, composerRepo, setTaskRepo, channel, configuredRepos, unconfigured,
  botName, composerInput, defaultActorId, harnessCatalogs, showEnginePicker, setShowEnginePicker,
  onSplit, onCompare, onSent, onRefresh, onNotify }: Props) {
  const brief = channel.kind === 'briefing';
  const taskDrafts = useSyncExternalStore(tasks.subscribe, tasks.getSnapshot);
  const updateTasks = tasks.dispatch;
  const { draft, sending: composerSending, error: composerError } = taskDrafts.get(composerRepo) ?? emptyTask;
  const { text: composerText, harness: overrideHarness, model: overrideModel, think: overrideThink } = draft;
  const editTask = (patch: Partial<TaskDraft>) => updateTasks({ type: 'edit', repo: composerRepo, patch });
  const displayedDraft = useRef(draft);
  useLayoutEffect(() => { displayedDraft.current = draft; }, [draft]);

  const handleSendMainMessage = async () => {
    const trimmed = composerText.trim();
    if (!trimmed || composerSending) return;
    const targetRepo = composerRepo;
    const origin = location.hash;
    const input = composerInput.current;
    const finish = { type: 'finish', repo: targetRepo, snapshot: draft } as const;
    updateTasks({ type: 'sending', repo: targetRepo });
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
        repo: targetRepo,
        actorId: defaultActorId,
        inlineTarget,
      });
    } catch (err) {
      updateTasks({ ...finish, error: `发送失败，${err instanceof Error ? err.message : '未知错误'}` });
      return;
    }
    // A late receipt must not pull the user out of another channel or editor.
    const current = location.hash === origin && input && composerInput.current === input && displayedDraft.current === draft;
    updateTasks(finish);
    if (current) onSent(targetRepo);
    onNotify(targetRepo ? `已发送到 #${targetRepo}，奈克斯正在后台接单处理` : '已发送，奈克斯正在后台接单处理');
    await onRefresh();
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

  return <div className="composer">
    <div className="task-presets">
      <button type="button" onClick={() => onCompare(composerText.trim())}>给我两版</button>
      {[
        { label: '排查 Bug 并提 PR', text: '帮我排查并修复这个问题，补齐测试并提交 PR：' },
        { label: '实现新功能', text: '请帮我设计并实现以下新功能：' },
        { label: '审查代码', text: '请对这个模块做一次全面代码审查并给出重构方案：' },
        { label: '整理今日进展', text: '帮我总结一下当前仓库最近的工单进展和待办事项。' },
      ].map(chip => (
        <button key={chip.label} type="button" onClick={() => {
          editTask({ text: composerText.trim() ? composerText + '\n' + chip.text : chip.text });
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
              const cat = harnessCatalogs[nextH];
              editTask({ harness: nextH, model: cat?.default_model || '', think: cat?.default_think_effort || '' });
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
                onChange={(e) => editTask({ model: e.target.value })}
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
                onChange={(e) => editTask({ think: e.target.value })}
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
        onChange={(e) => editTask({ text: e.target.value })}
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
            value={composerRepo} onChange={e => setTaskRepo(e.target.value)}>
            {composerRepo && !configuredRepos.includes(composerRepo) && <option>{composerRepo}</option>}
            {unconfigured && <option value="">未绑定仓库</option>}
            {configuredRepos.map(repo => <option key={repo}>{repo}</option>)}
          </select>
        </label>
        <button type="button" aria-expanded={showEnginePicker} title={overrideModel || '选择执行引擎'}
          className="action engine" onClick={() => setShowEnginePicker(v => !v)}>
          <Cpu /><span className="truncate">{overrideHarness
            ? <>{overrideHarness}{overrideModel && <span className="hidden sm:inline"> / {overrideModel}</span>}</> : '自动路由'}</span><ChevronDown />
        </button>
        {onSplit && composerText.trim() && (
          <button type="button" className="action split-task" disabled={composerSending}
            onClick={() => onSplit(draft)}><ListChecks />拆成多件</button>
        )}
        <button type="button" className="primary" aria-label="发送给奈克斯" title="Enter 发送，Shift + Enter 换行"
          disabled={!composerText.trim() || composerSending} onClick={handleSendMainMessage}>
          <ArrowUp />{composerSending ? '派发中…' : <span>发送</span>}
        </button>
      </div>
    </div>
  </div>;
}
