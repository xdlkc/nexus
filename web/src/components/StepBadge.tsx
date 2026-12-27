import React, { useState } from 'react';
import {
  Brain,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Cpu,
  AlertTriangle,
  Play,
  Terminal,
  FileCode2,
  ListChecks,
  MessageSquare,
} from 'lucide-react';
import type { WorkerTraceStep } from '../types/nexus';
import { preflightResult } from '../api/preflight';

export const StepTimelineItem = React.memo(function StepTimelineItem({ step, defaultExpanded = false }: {
  step: WorkerTraceStep;
  defaultExpanded?: boolean;
}) {
  const check = step.kind === 'preflight' ? preflightResult(step.detail) : null;
  const detail = check?.message ?? step.detail ?? '';
  const isLong = detail.length > 260 || detail.split('\n').length > 6;
  const [manualExpansion, setExpanded] = useState<boolean>();
  const expanded = manualExpansion ?? (check?.passed === false || defaultExpanded || !isLong);

  const { delta } = step;
  const kind = delta?.kind === 'file_change' || delta?.kind === 'verification' ? delta.kind : step.kind;
  const meta = getStepMeta(check?.passed === false ? 'preflight_failed' : kind);

  return (
    <div className="relative pl-7 pb-4 last:pb-0 group">
      {/* Vertical connector */}
      <div className="absolute left-[11px] top-6 bottom-0 w-px bg-slate-800/90 group-last:hidden" />
      {/* Node icon */}
      <div
        className={`absolute left-0 top-1 w-6 h-6 rounded-full flex items-center justify-center border ${meta.ringClass} ${meta.bgClass}`}
      >
        {meta.icon}
      </div>

      <div className="@container trace-step rounded-xl border border-slate-800/80 bg-panel/90 hover:border-slate-700/80 transition-colors p-3.5 shadow-sm">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex min-w-0 flex-wrap @sm:flex-nowrap items-center gap-2">
            <span className="shrink-0 whitespace-nowrap text-xs font-mono px-1.5 py-0.5 rounded bg-slate-800/90 text-slate-400">
              {step.seq == null ? 'LIVE' : `#${step.seq}`}
            </span>
            <span
              className={`max-w-full truncate shrink-0 text-xs font-medium px-2 py-0.5 rounded-full border ${meta.badgeClass}`}
            >
              {meta.label}
            </span>
            <span className={`min-w-0 basis-full @sm:basis-auto text-[13px] font-medium text-slate-200 ${step.kind === 'file_change' || check ? 'break-all' : '@sm:truncate'}`} title={step.title}>
              {step.title}
            </span>
          </div>

          <div className="flex items-center gap-1.5 flex-wrap text-xs text-muted font-mono min-w-0 @max-sm:w-full">
            <span className="max-w-full">{step.assignment_id}</span>
            <span>·</span>
            <span>{formatTime(step.at)}</span>
            {isLong && (
              <button
                type="button"
                aria-expanded={expanded}
                onClick={() => setExpanded(!expanded)}
                className="ml-auto inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded bg-slate-800/70 hover:bg-slate-700/70 text-slate-300 transition"
              >
                {expanded ? (
                  <>
                    <ChevronDown className="w-3 h-3" /> 收起
                  </>
                ) : (
                  <>
                    <ChevronRight className="w-3 h-3" /> 展开<span className="hidden @sm:inline">（{detail.length} 字符）</span>
                  </>
                )}
              </button>
            )}
          </div>
        </div>

        {delta && (delta.tool || delta.path || delta.exit_code != null) && (
          <div className="mt-2 flex flex-wrap items-center gap-2 text-[11px] font-mono">
            {delta.tool && <span className="text-cyan-300">{delta.tool}</span>}
            {delta.path && !step.title.includes(delta.path) && (
              <span className="break-all text-slate-300">{delta.path}</span>
            )}
            {delta.exit_code != null && (
              <span className={delta.exit_code === 0 ? 'text-emerald-300' : 'text-rose-300'}>
                EXIT {delta.exit_code}
              </span>
            )}
          </div>
        )}

        {detail && (
          <div className="mt-2.5">
            {step.kind === 'thinking' ? (
              <div className="text-xs leading-relaxed text-amber-100/90 bg-amber-500/5 border border-amber-500/20 rounded-lg px-3 py-2 whitespace-pre-wrap">
                {expanded ? detail : detail.slice(0, 260) + (isLong ? ' …' : '')}
              </div>
            ) : (
              <pre tabIndex={expanded && isLong ? 0 : undefined}
                className="text-xs leading-relaxed font-mono text-slate-300 bg-field border border-slate-800/90 rounded-lg p-3 whitespace-pre-wrap break-words max-h-96 overflow-auto">
                {expanded ? detail : detail.slice(0, 260) + (isLong ? '\n…（展开查看完整输出）' : '')}
              </pre>
            )}
          </div>
        )}
      </div>
    </div>
  );
});

function formatTime(iso?: string): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleTimeString('zh-CN', { hour12: false });
}

function getStepMeta(kind: string) {
  switch (kind) {
    case 'launch':
      return {
        label: '启动',
        icon: <Play className="w-3 h-3 text-indigo-400" />,
        ringClass: 'border-indigo-500/40',
        bgClass: 'bg-indigo-500/10',
        badgeClass: 'bg-indigo-500/10 text-indigo-300 border-indigo-500/30',
      };
    case 'thinking':
      return {
        label: '思考',
        icon: <Brain className="w-3 h-3 text-amber-400" />,
        ringClass: 'border-amber-500/40',
        bgClass: 'bg-amber-500/10',
        badgeClass: 'bg-amber-500/10 text-amber-300 border-amber-500/30',
      };
    case 'tool_execution':
    case 'tool_call':
      return {
        label: '工具调用',
        icon: <Terminal className="w-3 h-3 text-cyan-400" />,
        ringClass: 'border-cyan-500/40',
        bgClass: 'bg-cyan-500/10',
        badgeClass: 'bg-cyan-500/10 text-cyan-300 border-cyan-500/30',
      };
    case 'preflight':
    case 'verification':
      return {
        label: kind === 'preflight' ? '启动检查' : '验证',
        icon: <ListChecks className="w-3 h-3 text-sky-400" />,
        ringClass: 'border-sky-500/40',
        bgClass: 'bg-sky-500/10',
        badgeClass: 'bg-sky-500/10 text-sky-300 border-sky-500/30',
      };
    case 'file_change':
    case 'tool_result':
      return {
        label: kind === 'file_change' ? '文件变更' : '输出',
        icon: <FileCode2 className="w-3 h-3 text-emerald-400" />,
        ringClass: 'border-emerald-500/40',
        bgClass: 'bg-emerald-500/10',
        badgeClass: 'bg-emerald-500/10 text-emerald-300 border-emerald-500/30',
      };
    case 'usage':
      return {
        label: 'Token 用量',
        icon: <Cpu className="w-3 h-3 text-purple-400" />,
        ringClass: 'border-purple-500/40',
        bgClass: 'bg-purple-500/10',
        badgeClass: 'bg-purple-500/10 text-purple-300 border-purple-500/30',
      };
    case 'terminal':
    case 'finish':
      return {
        label: kind === 'terminal' ? '结束' : '就绪',
        icon: <CheckCircle2 className="w-3 h-3 text-emerald-400" />,
        ringClass: 'border-emerald-500/50',
        bgClass: 'bg-emerald-500/15',
        badgeClass: 'bg-emerald-500/15 text-emerald-300 border-emerald-500/40',
      };
    case 'preflight_failed':
    case 'error':
      return {
        label: kind === 'preflight_failed' ? '启动检查失败' : '错误',
        icon: <AlertTriangle className="w-3 h-3 text-rose-400" />,
        ringClass: 'border-rose-500/50',
        bgClass: 'bg-rose-500/15',
        badgeClass: 'bg-rose-500/15 text-rose-300 border-rose-500/40',
      };
    default:
      return {
        label: kind.toUpperCase(),
        icon: <MessageSquare className="w-3 h-3 text-slate-400" />,
        ringClass: 'border-slate-600',
        bgClass: 'bg-slate-800',
        badgeClass: 'bg-slate-800 text-slate-300 border-slate-700',
      };
  }
}
