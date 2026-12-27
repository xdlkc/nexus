import { useEffect, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { getToolchain } from '../api/client';
import type { ToolProbe } from '../types/nexus';

const labels = { ready: '已就绪', missing: '未安装', failed: '探测失败', timeout: '探测超时' };

export function Toolchain() {
  const [tools, setTools] = useState<ToolProbe[]>([]);
  const [attempt, setAttempt] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    setLoading(true);
    setError('');
    getToolchain(attempt > 0, signal)
      .then(data => { if (!signal.aborted) setTools(data); })
      .catch(e => { if (!signal.aborted) setError(e.message || '工具探测失败'); })
      .finally(() => { if (!signal.aborted) setLoading(false); });
    return () => controller.abort();
  }, [attempt]);

  return <div className="rounded-2xl border border-slate-800/90 bg-panel overflow-x-auto">
    <div className="flex items-center justify-between gap-2 p-4 border-b border-slate-800 font-semibold text-sm text-white">
      宿主机 CLI 工具链
      <button type="button" className="action" disabled={loading} onClick={() => setAttempt(n => n + 1)}>
        <RefreshCw className={loading ? 'animate-spin' : ''} />{loading ? '正在探测…' : '重新探测工具'}
      </button>
    </div>
    {error && <p role="alert" className="p-4 text-sm text-rose-300">工具探测失败。{error}</p>}
    <ToolRows tools={tools} />
  </div>;
}

export function ToolRows({ tools }: { tools: ToolProbe[] }) {
  return <table className="w-full text-left border-collapse text-xs">
    <thead>
      <tr className="border-b border-slate-800 bg-panel/70 text-slate-400">
        <th className="py-3 px-4">CLI 二进制</th>
        <th className="py-3 px-4">状态</th>
        <th className="py-3 px-4">探测版本详情</th>
      </tr>
    </thead>
    <tbody className="divide-y divide-slate-800/60">
      {tools.map(tool => {
        const status = tool.status ?? (tool.installed ? 'ready' : 'missing');
        return <tr key={tool.binary}>
          <td className="py-3 px-4 font-mono text-indigo-300">{tool.binary}</td>
          <td className={`py-3 px-4 ${status === 'ready' ? 'text-emerald-300' : 'text-amber-300'}`}>{labels[status]}</td>
          <td className="py-3 px-4 font-mono text-slate-300">{tool.version_or_note}</td>
        </tr>;
      })}
    </tbody>
  </table>;
}
