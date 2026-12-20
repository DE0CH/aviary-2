import { useEffect, useState } from 'react';
import {
  Activity,
  FileCode2,
  GitCompareArrows,
  GitFork,
  ListTree,
  PowerOff,
  ShieldCheck,
} from 'lucide-react';
import { api } from '../api';
import type { ConversationDetail } from '../contracts/ConversationDetail';
import type { TurnRangeDiffResponse } from '../contracts/TurnRangeDiffResponse';
import { HarnessBadge, SandboxStatePill } from './StatusBadges';

export type InspectorTab = 'diffs' | 'files' | 'telemetry' | 'trace';

export function InspectorDrawer({
  detail,
  activeTab,
  onTabChange,
  selectedDiffTurn,
  onSelectDiffTurn,
  onStopSandbox,
}: {
  detail: ConversationDetail | null;
  activeTab: InspectorTab;
  onTabChange: (tab: InspectorTab) => void;
  selectedDiffTurn: number | null;
  onSelectDiffTurn: (turn: number | null) => void;
  onStopSandbox: () => Promise<void>;
}) {
  const [cidFilter, setCidFilter] = useState('');
  const [fromTurn, setFromTurn] = useState(0);
  const [toTurn, setToTurn] = useState<number>(0);
  const [rangeDiff, setRangeDiff] = useState<TurnRangeDiffResponse | null>(null);
  const [loadingDiff, setLoadingDiff] = useState(false);

  const checkpoints = detail?.checkpoints ?? [];
  const maxTurn = checkpoints.reduce((acc, c) => Math.max(acc, c.turn_index), 0);

  useEffect(() => {
    if (selectedDiffTurn !== null && selectedDiffTurn > 0) {
      setFromTurn(Math.max(0, selectedDiffTurn - 1));
      setToTurn(selectedDiffTurn);
    } else if (maxTurn > 0) {
      setFromTurn(0);
      setToTurn(maxTurn);
    } else {
      setFromTurn(0);
      setToTurn(0);
    }
  }, [detail?.summary.id, maxTurn, selectedDiffTurn]);

  useEffect(() => {
    if (!detail || activeTab !== 'diffs' || maxTurn === 0 || toTurn <= fromTurn) {
      setRangeDiff(null);
      return;
    }
    let cancelled = false;
    setLoadingDiff(true);
    api
      .getConversationDiff(detail.summary.id, fromTurn, toTurn)
      .then((res) => {
        if (!cancelled) setRangeDiff(res);
      })
      .catch(() => {
        if (!cancelled) setRangeDiff(null);
      })
      .finally(() => {
        if (!cancelled) setLoadingDiff(false);
      });
    return () => {
      cancelled = true;
    };
  }, [detail, activeTab, fromTurn, toTurn, maxTurn]);

  if (!detail) {
    return (
      <aside className="flex w-84 shrink-0 flex-col border-l border-zinc-800/80 bg-zinc-950/90 p-4 text-xs text-zinc-500">
        Select a conversation to inspect per-turn Git diffs, workspace files, EC2 sandbox
        telemetry, and strict contract traces.
      </aside>
    );
  }

  const latestBootMs = [...detail.events]
    .reverse()
    .find((e) => e.kind.type === 'sandbox_lifecycle' && e.kind.boot_ms != null);
  const bootMs =
    latestBootMs &&
    latestBootMs.kind.type === 'sandbox_lifecycle' &&
    latestBootMs.kind.boot_ms != null
      ? Number(latestBootMs.kind.boot_ms)
      : null;

  const filteredEvents = cidFilter.trim()
    ? detail.events.filter((e) =>
        e.correlation_id.toLowerCase().includes(cidFilter.trim().toLowerCase()),
      )
    : detail.events;

  const turnNumbers = checkpoints.map((c) => c.turn_index);

  return (
    <aside className="flex w-96 shrink-0 flex-col border-l border-zinc-800/80 bg-zinc-950">
      <div className="flex border-b border-zinc-800/80 px-1.5 pt-2">
        {(
          [
            ['diffs', 'Diffs', GitCompareArrows, checkpoints.length],
            ['files', 'Files', FileCode2, detail.files.length],
            ['telemetry', 'Sandbox', Activity, null],
            ['trace', 'Trace', ListTree, detail.events.length],
          ] as const
        ).map(([id, label, Icon, count]) => (
          <button
            key={id}
            type="button"
            onClick={() => onTabChange(id)}
            className={`flex flex-1 items-center justify-center gap-1 border-b-2 pb-2 text-[11px] font-medium transition ${
              activeTab === id
                ? 'border-cyan-400 text-zinc-100'
                : 'border-transparent text-zinc-500 hover:text-zinc-300'
            }`}
          >
            <Icon className="h-3.5 w-3.5" />
            <span>{label}</span>
            {count !== null && (
              <span className="rounded bg-zinc-800 px-1 font-mono text-[10px] text-zinc-400">
                {count}
              </span>
            )}
          </button>
        ))}
      </div>

      <div className="flex-1 overflow-y-auto p-3.5 text-xs">
        {activeTab === 'diffs' && (
          <div className="space-y-3">
            {checkpoints.length === 0 ? (
              <div className="rounded-lg border border-zinc-800/80 bg-zinc-900/40 p-3 text-zinc-500">
                No Git checkpoints captured yet. File edits made during any agent turn are
                automatically snapshotted as per-turn diffs.
              </div>
            ) : (
              <>
                <div className="flex flex-wrap items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => {
                      onSelectDiffTurn(null);
                      setFromTurn(0);
                      setToTurn(maxTurn);
                    }}
                    className={`rounded-md border px-2 py-1 font-mono text-[10px] transition ${
                      fromTurn === 0 && toTurn === maxTurn
                        ? 'border-cyan-500/50 bg-cyan-500/15 text-cyan-200'
                        : 'border-zinc-800 bg-zinc-900 text-zinc-400 hover:text-zinc-200'
                    }`}
                  >
                    All (0→{maxTurn})
                  </button>
                  {checkpoints.map((cp) => {
                    const active = fromTurn === cp.turn_index - 1 && toTurn === cp.turn_index;
                    return (
                      <button
                        key={cp.id}
                        type="button"
                        onClick={() => {
                          onSelectDiffTurn(cp.turn_index);
                          setFromTurn(Math.max(0, cp.turn_index - 1));
                          setToTurn(cp.turn_index);
                        }}
                        className={`rounded-md border px-2 py-1 font-mono text-[10px] transition ${
                          active
                            ? 'border-cyan-500/50 bg-cyan-500/15 text-cyan-200'
                            : 'border-zinc-800 bg-zinc-900 text-zinc-400 hover:text-zinc-200'
                        }`}
                      >
                        T{cp.turn_index}{' '}
                        <span className="text-emerald-400">+{cp.insertions}</span>{' '}
                        <span className="text-rose-400">-{cp.deletions}</span>
                      </button>
                    );
                  })}
                </div>

                <div className="flex items-center gap-2 rounded-lg border border-zinc-800 bg-zinc-900/60 px-2.5 py-1.5 font-mono text-[11px]">
                  <span className="text-zinc-500">Range</span>
                  <select
                    aria-label="From turn"
                    value={fromTurn}
                    onChange={(e) => {
                      const nextFrom = Number(e.target.value);
                      onSelectDiffTurn(null);
                      setFromTurn(nextFrom);
                      if (toTurn <= nextFrom) {
                        setToTurn(maxTurn);
                      }
                    }}
                    className="rounded border border-zinc-700 bg-zinc-950 px-1.5 py-0.5 text-zinc-200"
                  >
                    <option value={0}>Turn 0 (base)</option>
                    {turnNumbers
                      .filter((t) => t < maxTurn)
                      .map((t) => (
                        <option key={t} value={t}>
                          Turn {t}
                        </option>
                      ))}
                  </select>
                  <span className="text-zinc-600">→</span>
                  <select
                    aria-label="To turn"
                    value={toTurn}
                    onChange={(e) => {
                      onSelectDiffTurn(null);
                      setToTurn(Number(e.target.value));
                    }}
                    className="rounded border border-zinc-700 bg-zinc-950 px-1.5 py-0.5 text-zinc-200"
                  >
                    {turnNumbers
                      .filter((t) => t > fromTurn)
                      .map((t) => (
                        <option key={t} value={t}>
                          Turn {t}
                        </option>
                      ))}
                  </select>
                </div>

                {loadingDiff ? (
                  <div className="py-6 text-center font-mono text-[11px] text-zinc-500">
                    Loading unified diff…
                  </div>
                ) : rangeDiff ? (
                  <div className="space-y-2">
                    <div className="flex items-center justify-between font-mono text-[11px] text-zinc-400">
                      <span>{rangeDiff.files_changed} file change(s)</span>
                      <span>
                        <span className="text-emerald-400">+{rangeDiff.insertions}</span>{' '}
                        <span className="text-rose-400">-{rangeDiff.deletions}</span>
                      </span>
                    </div>
                    <UnifiedDiffView diff={rangeDiff.diff} />
                  </div>
                ) : (
                  <div className="text-zinc-500">Select a valid turn range to view diff.</div>
                )}
              </>
            )}
          </div>
        )}

        {activeTab === 'files' && (
          <div className="space-y-2">
            {detail.files.length === 0 ? (
              <p className="text-zinc-500">No workspace artifacts produced yet.</p>
            ) : (
              detail.files.map((f) => (
                <div
                  key={f.id}
                  className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-2.5"
                >
                  <div className="flex items-center gap-2 font-mono text-zinc-200">
                    <FileCode2 className="h-3.5 w-3.5 text-emerald-400" />
                    <span className="truncate">{f.path}</span>
                  </div>
                  <div className="mt-1 font-mono text-[10px] text-zinc-500">
                    {f.content_type} · {String(f.size_bytes)} B
                  </div>
                  <div className="mt-0.5 truncate font-mono text-[10px] text-zinc-600">
                    sha256: {f.sha256}
                  </div>
                </div>
              ))
            )}
          </div>
        )}

        {activeTab === 'telemetry' && (
          <div className="space-y-4">
            <div className="rounded-lg border border-zinc-800 bg-zinc-900/50 p-3">
              <div className="mb-2 flex items-center justify-between">
                <span className="font-mono text-[10px] uppercase tracking-wider text-zinc-500">
                  Lifecycle
                </span>
                <SandboxStatePill state={detail.summary.sandbox_state} bootMs={bootMs} />
              </div>
              <dl className="space-y-1.5 font-mono text-[11px]">
                <div className="flex justify-between gap-2">
                  <dt className="text-zinc-500">Harness</dt>
                  <dd>
                    <HarnessBadge harness={detail.summary.harness} compact />
                  </dd>
                </div>
                <div className="flex justify-between gap-2">
                  <dt className="text-zinc-500">Model</dt>
                  <dd className="truncate text-zinc-200">{detail.summary.model}</dd>
                </div>
                <div className="flex justify-between gap-2">
                  <dt className="text-zinc-500">Effort / Mode</dt>
                  <dd className="text-zinc-300">
                    {detail.summary.effort ?? 'default'} ·{' '}
                    {detail.summary.interaction_mode ?? 'auto'}
                  </dd>
                </div>
                <div className="flex justify-between gap-2">
                  <dt className="text-zinc-500">Turns</dt>
                  <dd className="text-zinc-200">{detail.summary.turn_count}</dd>
                </div>
                <div className="flex justify-between gap-2">
                  <dt className="text-zinc-500">Lease Epoch</dt>
                  <dd className="text-zinc-200">#{String(detail.summary.lease_epoch)}</dd>
                </div>
                <div className="flex justify-between gap-2">
                  <dt className="text-zinc-500">Sandbox ID</dt>
                  <dd className="truncate text-zinc-300">
                    {detail.summary.active_sandbox_id
                      ? detail.summary.active_sandbox_id.slice(0, 13)
                      : 'none'}
                  </dd>
                </div>
                <div className="flex justify-between gap-2">
                  <dt className="text-zinc-500">Compute</dt>
                  <dd className="text-zinc-400">AWS EC2 · ap-southeast-1</dd>
                </div>
              </dl>
            </div>

            <div className="rounded-lg border border-emerald-500/20 bg-emerald-950/15 p-3">
              <div className="mb-1 flex items-center gap-1.5 font-medium text-emerald-300">
                <ShieldCheck className="h-3.5 w-3.5" />
                Zero-Trust Boundary
              </div>
              <p className="text-[11px] leading-relaxed text-zinc-400">
                Sandboxes hold zero long-lived secrets. All egress traverses WireGuard to{' '}
                <code className="text-zinc-300">aviary-gateway</code> with Ed25519 JWKS
                verification and active-lease fencing.
              </p>
            </div>

            {detail.fork_summary && (
              <div className="rounded-lg border border-zinc-800 bg-zinc-900/50 p-3">
                <div className="mb-1 flex items-center gap-1.5 font-medium text-zinc-300">
                  <GitFork className="h-3.5 w-3.5 text-cyan-400" />
                  Fork Context Seed
                </div>
                <p className="whitespace-pre-wrap font-mono text-[10px] text-zinc-400">
                  {detail.fork_summary}
                </p>
              </div>
            )}

            {detail.summary.active_sandbox_id && (
              <button
                type="button"
                onClick={onStopSandbox}
                className="flex w-full items-center justify-center gap-2 rounded-lg border border-rose-500/30 bg-rose-500/10 py-2 font-medium text-rose-300 transition hover:bg-rose-500/20"
              >
                <PowerOff className="h-3.5 w-3.5" />
                Stop / Recycle Sandbox
              </button>
            )}
          </div>
        )}

        {activeTab === 'trace' && (
          <div className="space-y-2.5">
            <input
              type="text"
              value={cidFilter}
              onChange={(e) => setCidFilter(e.target.value)}
              placeholder="Filter by correlation ID…"
              className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-1.5 font-mono text-[11px] text-zinc-200 placeholder-zinc-500 focus:border-cyan-500/50 focus:outline-none"
            />
            {filteredEvents.map((ev) => (
              <div
                key={ev.id}
                className="rounded-md border border-zinc-800/80 bg-zinc-900/50 p-2 font-mono text-[10px]"
              >
                <div className="flex items-center justify-between text-zinc-300">
                  <span>
                    #{String(ev.seq)} {ev.kind.type}
                  </span>
                  <span className="text-zinc-500">
                    T{ev.turn_index} · ep:{String(ev.lease_epoch)}
                  </span>
                </div>
                <div className="mt-0.5 truncate text-zinc-500">cid: {ev.correlation_id}</div>
              </div>
            ))}
          </div>
        )}
      </div>
    </aside>
  );
}

function UnifiedDiffView({ diff }: { diff: string }) {
  if (!diff.trim()) {
    return (
      <div className="rounded-lg border border-zinc-800 bg-zinc-900/50 p-3 font-mono text-[11px] text-zinc-500">
        Empty diff
      </div>
    );
  }
  const lines = diff.split('\n');
  return (
    <div className="overflow-x-auto rounded-lg border border-zinc-800 bg-[#09090b] font-mono text-[10.5px] leading-relaxed">
      {lines.map((line, i) => {
        let cls = 'px-2.5 text-zinc-400 whitespace-pre';
        if (line.startsWith('diff --git') || line.startsWith('# Turn ')) {
          cls = 'mt-1 border-t border-zinc-800/80 bg-zinc-900/90 px-2.5 py-1 font-semibold text-zinc-200 whitespace-pre';
        } else if (line.startsWith('+++') || line.startsWith('---')) {
          cls = 'px-2.5 text-zinc-500 whitespace-pre';
        } else if (line.startsWith('@@')) {
          cls = 'bg-cyan-950/35 px-2.5 text-cyan-300 whitespace-pre';
        } else if (line.startsWith('+')) {
          cls = 'bg-emerald-950/35 px-2.5 text-emerald-300 whitespace-pre';
        } else if (line.startsWith('-')) {
          cls = 'bg-rose-950/35 px-2.5 text-rose-300 whitespace-pre';
        }
        return (
          <div key={i} className={cls}>
            {line || ' '}
          </div>
        );
      })}
    </div>
  );
}
