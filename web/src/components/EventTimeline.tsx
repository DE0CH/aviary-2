import { useMemo, useState } from 'react';
import {
  Brain,
  Check,
  ChevronDown,
  ChevronRight,
  FileCode2,
  GitCommitHorizontal,
  HelpCircle,
  Layers,
  Server,
  ShieldAlert,
  Wrench,
  X,
} from 'lucide-react';
import type { CapturedEvent } from '../contracts/CapturedEvent';
import type { PendingPromptRecord } from '../contracts/PendingPromptRecord';
import type { JsonValue } from '../contracts/serde_json/JsonValue';
import { FailureCategoryBadge } from './StatusBadges';

interface EventTimelineProps {
  events: CapturedEvent[];
  pendingPrompts: PendingPromptRecord[];
  onAnswerPrompt: (promptId: string, answer: JsonValue) => Promise<void>;
  onSelectFileTab: () => void;
  onSelectDiffTurn: (turnIndex: number) => void;
}

export function EventTimeline({
  events,
  pendingPrompts,
  onAnswerPrompt,
  onSelectFileTab,
  onSelectDiffTurn,
}: EventTimelineProps) {
  const toolResultsByCallId = useMemo(() => {
    const map = new Map<
      string,
      { output: unknown; is_error: boolean; duration_ms: bigint }
    >();
    for (const ev of events) {
      if (ev.kind.type === 'tool_call_result') {
        map.set(ev.kind.call_id, {
          output: ev.kind.output,
          is_error: ev.kind.is_error,
          duration_ms: ev.kind.duration_ms,
        });
      }
    }
    return map;
  }, [events]);

  const promptStatusById = useMemo(() => {
    const map = new Map<string, PendingPromptRecord>();
    for (const p of pendingPrompts) {
      map.set(p.id, p);
    }
    return map;
  }, [pendingPrompts]);

  if (events.length === 0) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-2 text-center text-zinc-500">
        <Server className="h-8 w-8 text-zinc-700" />
        <p className="text-sm font-medium text-zinc-300">Sandbox is idle</p>
        <p className="max-w-sm text-xs text-zinc-500">
          Send a message below to allocate an ephemeral AWS EC2 sandbox in ap-southeast-1 and
          start streaming normalized harness events.
        </p>
      </div>
    );
  }

  return (
    <div className="mx-auto flex w-full max-w-4xl flex-col gap-3 px-5 py-6">
      {events.map((ev) => {
        const k = ev.kind;
        switch (k.type) {
          case 'user_message':
            return (
              <div
                key={ev.id}
                className="ml-auto max-w-[85%] rounded-xl border border-cyan-500/25 bg-cyan-950/30 px-4 py-3 text-sm text-zinc-100 shadow-sm"
              >
                <div className="mb-1 flex items-center justify-between gap-4 font-mono text-[10px] uppercase tracking-wider text-cyan-400/80">
                  <span>{ev.turn_index > 0 ? `You · Turn ${ev.turn_index}` : 'You'}</span>
                  <span>#{String(ev.seq)}</span>
                </div>
                <p className="whitespace-pre-wrap leading-relaxed">{k.text}</p>
              </div>
            );

          case 'reasoning_delta':
            return <ReasoningCard key={ev.id} text={k.text} />;

          case 'text_delta':
            return (
              <div
                key={ev.id}
                className="rounded-xl border border-zinc-800/80 bg-zinc-900/60 px-4 py-3 text-sm leading-relaxed text-zinc-100"
              >
                <p className="whitespace-pre-wrap">{k.text}</p>
              </div>
            );

          case 'tool_call_start': {
            const res = toolResultsByCallId.get(k.call_id);
            return (
              <ToolCallCard
                key={ev.id}
                toolName={k.tool_name}
                input={k.input}
                result={res}
              />
            );
          }

          case 'tool_call_result':
            // Rendered inline inside paired ToolCallCard
            return null;

          case 'artifact_produced':
            return (
              <button
                key={ev.id}
                type="button"
                onClick={onSelectFileTab}
                className="flex items-center justify-between rounded-lg border border-emerald-500/25 bg-emerald-950/20 px-3.5 py-2.5 text-left transition hover:border-emerald-500/50 hover:bg-emerald-950/35"
              >
                <div className="flex items-center gap-2.5">
                  <FileCode2 className="h-4 w-4 text-emerald-400" />
                  <div>
                    <div className="font-mono text-xs font-medium text-emerald-200">
                      {k.path}
                    </div>
                    <div className="font-mono text-[11px] text-zinc-500">
                      {k.content_type} · {String(k.size_bytes)} B · sha256:{k.sha256.slice(0, 12)}
                    </div>
                  </div>
                </div>
                <span className="font-mono text-[11px] text-emerald-400">Inspect →</span>
              </button>
            );

          case 'user_input_request': {
            const rec = promptStatusById.get(k.prompt_id);
            return (
              <PromptRequestCard
                key={ev.id}
                promptId={k.prompt_id}
                title={k.title}
                body={k.body}
                kind={k.kind}
                record={rec}
                onAnswer={onAnswerPrompt}
              />
            );
          }

          case 'user_input_resolved':
            return (
              <div
                key={ev.id}
                className="flex items-center gap-2 text-xs text-zinc-500"
              >
                <Check className="h-3.5 w-3.5 text-emerald-400" />
                <span>
                  Prompt resolved with{' '}
                  <code className="rounded bg-zinc-900 px-1.5 py-0.5 font-mono text-zinc-300">
                    {JSON.stringify(k.answer)}
                  </code>
                </span>
              </div>
            );

          case 'sandbox_lifecycle':
            return (
              <div
                key={ev.id}
                className="flex items-center gap-2 py-0.5 font-mono text-[11px] text-zinc-500"
              >
                <span className="h-px flex-1 bg-zinc-800/80" />
                <Server className="h-3 w-3 text-zinc-500" />
                <span>
                  sandbox:{k.state} — {k.detail}
                </span>
                <span className="h-px flex-1 bg-zinc-800/80" />
              </div>
            );

          case 'context_compacted':
            return (
              <div
                key={ev.id}
                className="flex items-center gap-2 font-mono text-[11px] text-indigo-400/80"
              >
                <Layers className="h-3 w-3" />
                <span>
                  Context compacted at idle boundary: {String(k.before_bytes)} B →{' '}
                  {String(k.after_bytes)} B
                </span>
              </div>
            );

          case 'turn_complete':
            return (
              <div
                key={ev.id}
                className="flex items-center justify-between border-t border-zinc-800/60 pt-2 font-mono text-[11px] text-zinc-500"
              >
                <span>Turn complete</span>
                <span>
                  {String(k.input_tokens)} in / {String(k.output_tokens)} out ·{' '}
                  {String(k.duration_ms)} ms
                </span>
              </div>
            );

          case 'turn_failed':
            return (
              <div
                key={ev.id}
                className="rounded-lg border border-rose-500/30 bg-rose-950/30 p-3.5 text-sm"
              >
                <div className="mb-1.5 flex items-center gap-2">
                  <FailureCategoryBadge category={k.category} />
                  <span className="font-mono text-xs text-rose-300">{k.code}</span>
                </div>
                <p className="text-xs text-rose-200/90">{k.message}</p>
              </div>
            );

          case 'background_task_update':
            return (
              <div
                key={ev.id}
                className="flex items-center justify-between rounded-md border border-zinc-800 bg-zinc-900/50 px-3 py-1.5 font-mono text-xs text-zinc-400"
              >
                <span>
                  [{k.status}] {k.label}
                </span>
                <span className="text-zinc-500">{k.summary}</span>
              </div>
            );

          case 'checkpoint_created':
            return (
              <button
                key={ev.id}
                type="button"
                onClick={() => onSelectDiffTurn(k.turn_index)}
                className="flex items-center justify-between rounded-lg border border-cyan-500/25 bg-cyan-950/15 px-3.5 py-2 text-left transition hover:border-cyan-500/50 hover:bg-cyan-950/30"
              >
                <div className="flex items-center gap-2.5">
                  <GitCommitHorizontal className="h-4 w-4 text-cyan-400" />
                  <div>
                    <div className="font-mono text-xs font-medium text-cyan-100">
                      Turn {k.turn_index} Checkpoint · {k.files_changed}{' '}
                      {k.files_changed === 1 ? 'file' : 'files'}
                    </div>
                    <div className="font-mono text-[11px] text-zinc-500">
                      <span className="text-emerald-400">+{k.insertions}</span>{' '}
                      <span className="text-rose-400">-{k.deletions}</span> · {k.git_ref}
                    </div>
                  </div>
                </div>
                <span className="font-mono text-[11px] text-cyan-300">View Diff →</span>
              </button>
            );
        }
      })}
    </div>
  );
}

function ReasoningCard({ text }: { text: string }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="rounded-lg border border-zinc-800/80 bg-zinc-900/40">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-400 hover:text-zinc-200"
      >
        {open ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronRight className="h-3.5 w-3.5" />}
        <Brain className="h-3.5 w-3.5 text-violet-400" />
        <span className="font-mono text-[11px] text-violet-300/90">Reasoning</span>
        {!open && (
          <span className="truncate text-zinc-500">
            — {text.slice(0, 90)}
            {text.length > 90 ? '…' : ''}
          </span>
        )}
      </button>
      {open && (
        <div className="border-t border-zinc-800/70 px-3.5 py-2.5 font-mono text-xs whitespace-pre-wrap text-zinc-400">
          {text}
        </div>
      )}
    </div>
  );
}

function ToolCallCard({
  toolName,
  input,
  result,
}: {
  toolName: string;
  input: unknown;
  result?: { output: unknown; is_error: boolean; duration_ms: bigint };
}) {
  const [open, setOpen] = useState(false);
  return (
    <div className="rounded-lg border border-zinc-800 bg-zinc-900/70">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className="flex w-full items-center justify-between px-3 py-2 text-left text-xs hover:bg-zinc-800/40"
      >
        <div className="flex items-center gap-2">
          {open ? (
            <ChevronDown className="h-3.5 w-3.5 text-zinc-500" />
          ) : (
            <ChevronRight className="h-3.5 w-3.5 text-zinc-500" />
          )}
          <Wrench className="h-3.5 w-3.5 text-cyan-400" />
          <span className="font-mono font-medium text-zinc-200">{toolName}</span>
        </div>
        <div className="flex items-center gap-2 font-mono text-[11px]">
          {result ? (
            <>
              <span className={result.is_error ? 'text-rose-400' : 'text-emerald-400'}>
                {result.is_error ? 'error' : 'ok'}
              </span>
              <span className="text-zinc-500">{String(result.duration_ms)}ms</span>
            </>
          ) : (
            <span className="text-amber-400">running…</span>
          )}
        </div>
      </button>
      {open && (
        <div className="grid gap-2 border-t border-zinc-800 p-3 font-mono text-[11px]">
          <div>
            <div className="mb-1 text-[10px] uppercase tracking-wider text-zinc-500">Input</div>
            <pre className="overflow-x-auto rounded bg-zinc-950 p-2 text-zinc-300">
              {JSON.stringify(input, null, 2)}
            </pre>
          </div>
          {result && (
            <div>
              <div className="mb-1 text-[10px] uppercase tracking-wider text-zinc-500">Output</div>
              <pre className="overflow-x-auto rounded bg-zinc-950 p-2 text-zinc-300">
                {JSON.stringify(result.output, null, 2)}
              </pre>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function PromptRequestCard({
  promptId,
  title,
  body,
  kind,
  record,
  onAnswer,
}: {
  promptId: string;
  title: string;
  body: string;
  kind:
    | { type: 'question'; options: string[]; multi_select: boolean }
    | { type: 'approval'; action: string; details: string };
  record?: PendingPromptRecord;
  onAnswer: (promptId: string, answer: JsonValue) => Promise<void>;
}) {
  const [submitting, setSubmitting] = useState(false);
  const resolved = record?.status === 'resolved';

  const submit = async (ans: JsonValue) => {
    setSubmitting(true);
    try {
      await onAnswer(promptId, ans);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div
      className={`rounded-xl border p-4 ${
        resolved
          ? 'border-zinc-800 bg-zinc-900/40 opacity-75'
          : 'border-amber-500/40 bg-amber-950/20 shadow-[0_0_24px_rgba(245,158,11,0.08)]'
      }`}
    >
      <div className="mb-1.5 flex items-center justify-between">
        <div className="flex items-center gap-2">
          {kind.type === 'approval' ? (
            <ShieldAlert className="h-4 w-4 text-amber-400" />
          ) : (
            <HelpCircle className="h-4 w-4 text-cyan-400" />
          )}
          <span className="text-sm font-semibold text-zinc-100">{title}</span>
        </div>
        <span className="font-mono text-[10px] uppercase tracking-wider text-amber-300">
          {resolved ? 'Resolved' : 'Action Required'}
        </span>
      </div>
      <p className="mb-3 text-xs text-zinc-300">{body}</p>

      {kind.type === 'approval' && (
        <div className="mb-3 rounded bg-zinc-950/80 px-2.5 py-2 font-mono text-[11px] text-zinc-400">
          <div>action: {kind.action}</div>
          <div>details: {kind.details}</div>
        </div>
      )}

      {!resolved && (
        <div className="flex flex-wrap gap-2">
          {kind.type === 'approval' ? (
            <>
              <button
                type="button"
                disabled={submitting}
                onClick={() => submit({ approved: true })}
                className="inline-flex items-center gap-1.5 rounded-md bg-emerald-600 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-emerald-500 disabled:opacity-50"
              >
                <Check className="h-3.5 w-3.5" /> Approve
              </button>
              <button
                type="button"
                disabled={submitting}
                onClick={() => submit({ approved: false })}
                className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-900 px-3 py-1.5 text-xs font-medium text-zinc-300 transition hover:bg-zinc-800 disabled:opacity-50"
              >
                <X className="h-3.5 w-3.5" /> Reject
              </button>
            </>
          ) : (
            kind.options.map((opt) => (
              <button
                key={opt}
                type="button"
                disabled={submitting}
                onClick={() => submit({ choice: opt })}
                className="rounded-md border border-cyan-500/30 bg-cyan-500/10 px-3 py-1.5 text-xs font-medium text-cyan-200 transition hover:bg-cyan-500/20 disabled:opacity-50"
              >
                {opt}
              </button>
            ))
          )}
        </div>
      )}
    </div>
  );
}
