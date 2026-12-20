import {
  AlertTriangle,
  CheckCircle2,
  CircleDashed,
  Cpu,
  Loader2,
  Sparkles,
  Square,
  Terminal,
} from 'lucide-react';
import type { FailureCategory } from '../contracts/FailureCategory';
import type { HarnessKind } from '../contracts/HarnessKind';
import type { SandboxState } from '../contracts/SandboxState';

export function HarnessBadge({
  harness,
  compact = false,
}: {
  harness: HarnessKind;
  compact?: boolean;
}) {
  if (harness === 'claude_code') {
    return (
      <span className="inline-flex items-center gap-1 rounded border border-amber-500/30 bg-amber-500/10 px-1.5 py-0.5 font-mono text-[11px] font-medium text-amber-300">
        <Terminal className="h-3 w-3" />
        {compact ? 'Claude' : 'Claude Code'}
      </span>
    );
  }
  if (harness === 'antigravity') {
    return (
      <span className="inline-flex items-center gap-1 rounded border border-cyan-500/30 bg-cyan-500/10 px-1.5 py-0.5 font-mono text-[11px] font-medium text-cyan-300">
        <Sparkles className="h-3 w-3" />
        Antigravity
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-1 rounded border border-violet-500/30 bg-violet-500/10 px-1.5 py-0.5 font-mono text-[11px] font-medium text-violet-300">
      <Cpu className="h-3 w-3" />
      Synthetic
    </span>
  );
}

export function SandboxStatePill({
  state,
  bootMs,
}: {
  state: SandboxState;
  bootMs?: number | null;
}) {
  switch (state) {
    case 'ready':
      return (
        <span className="inline-flex items-center gap-1.5 rounded-full border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-0.5 font-mono text-[11px] text-emerald-300">
          <CheckCircle2 className="h-3 w-3" />
          Ready
          {bootMs != null && (
            <span className="text-emerald-400/70">({(bootMs / 1000).toFixed(1)}s)</span>
          )}
        </span>
      );
    case 'starting':
      return (
        <span className="inline-flex items-center gap-1.5 rounded-full border border-amber-500/30 bg-amber-500/10 px-2.5 py-0.5 font-mono text-[11px] text-amber-300">
          <Loader2 className="h-3 w-3 animate-spin" />
          Starting EC2…
        </span>
      );
    case 'stopped':
      return (
        <span className="inline-flex items-center gap-1.5 rounded-full border border-zinc-700 bg-zinc-800/70 px-2.5 py-0.5 font-mono text-[11px] text-zinc-400">
          <Square className="h-2.5 w-2.5" />
          Stopped
        </span>
      );
    case 'absent':
    default:
      return (
        <span className="inline-flex items-center gap-1.5 rounded-full border border-zinc-800 bg-zinc-900 px-2.5 py-0.5 font-mono text-[11px] text-zinc-500">
          <CircleDashed className="h-3 w-3" />
          Absent
        </span>
      );
  }
}

export function SandboxLed({ state }: { state: SandboxState }) {
  const cls =
    state === 'ready'
      ? 'bg-emerald-400 shadow-[0_0_8px_rgba(52,211,153,0.6)]'
      : state === 'starting'
        ? 'bg-amber-400 animate-pulse'
        : 'bg-zinc-600';
  return <span className={`inline-block h-2 w-2 shrink-0 rounded-full ${cls}`} />;
}

export function FailureCategoryBadge({ category }: { category: FailureCategory }) {
  const styles: Record<FailureCategory, string> = {
    infrastructure: 'border-rose-500/40 bg-rose-500/15 text-rose-300',
    model_provider: 'border-orange-500/40 bg-orange-500/15 text-orange-300',
    policy_refusal: 'border-yellow-500/40 bg-yellow-500/15 text-yellow-300',
    agent_tool: 'border-fuchsia-500/40 bg-fuchsia-500/15 text-fuchsia-300',
  };
  return (
    <span
      className={`inline-flex items-center gap-1 rounded border px-1.5 py-0.5 font-mono text-[10px] uppercase tracking-wider ${styles[category]}`}
    >
      <AlertTriangle className="h-3 w-3" />
      {category.replace('_', ' ')}
    </span>
  );
}
