import { useState } from 'react';
import { Rocket, X } from 'lucide-react';
import type { HarnessCatalogItem } from '../contracts/HarnessCatalogItem';
import type { HarnessKind } from '../contracts/HarnessKind';
import { HarnessBadge } from './StatusBadges';

export function NewConversationModal({
  harnesses,
  onClose,
  onCreate,
}: {
  harnesses: HarnessCatalogItem[];
  onClose: () => void;
  onCreate: (payload: {
    title: string;
    harness: HarnessKind;
    model: string;
    initial_message: string | null;
  }) => Promise<void>;
}) {
  const defaultHarness = harnesses[0]?.kind ?? 'claude_code';
  const [title, setTitle] = useState('');
  const [harness, setHarness] = useState<HarnessKind>(defaultHarness);
  const selectedMeta = harnesses.find((h) => h.kind === harness) ?? harnesses[0];
  const [model, setModel] = useState(selectedMeta?.default_model ?? '');
  const [initialMessage, setInitialMessage] = useState('');
  const [submitting, setSubmitting] = useState(false);

  const handleHarnessChange = (next: HarnessKind) => {
    setHarness(next);
    const meta = harnesses.find((h) => h.kind === next);
    if (meta) setModel(meta.default_model);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setSubmitting(true);
    try {
      await onCreate({
        title: title.trim() || 'New Mission',
        harness,
        model,
        initial_message: initialMessage.trim() ? initialMessage.trim() : null,
      });
      onClose();
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-sm">
      <div className="w-full max-w-lg rounded-2xl border border-zinc-800 bg-zinc-950 shadow-2xl">
        <div className="flex items-center justify-between border-b border-zinc-800 px-5 py-3.5">
          <div className="flex items-center gap-2 text-sm font-semibold text-zinc-100">
            <Rocket className="h-4 w-4 text-cyan-400" />
            New Isolated Conversation
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded p-1 text-zinc-500 hover:bg-zinc-900 hover:text-zinc-200"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="space-y-4 p-5">
          <div>
            <label className="mb-1.5 block text-xs font-medium text-zinc-400">Title</label>
            <input
              type="text"
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              placeholder="e.g. Implement WireGuard policy tests"
              autoFocus
              className="w-full rounded-lg border border-zinc-800 bg-zinc-900 px-3 py-2 text-sm text-zinc-100 placeholder-zinc-500 focus:border-cyan-500/60 focus:outline-none"
            />
          </div>

          <div>
            <label className="mb-1.5 block text-xs font-medium text-zinc-400">
              Pluggable Harness (one per conversation)
            </label>
            <div className="grid grid-cols-2 gap-2.5">
              {harnesses.map((h) => (
                <button
                  key={h.kind}
                  type="button"
                  onClick={() => handleHarnessChange(h.kind)}
                  className={`rounded-xl border p-3 text-left transition ${
                    harness === h.kind
                      ? 'border-cyan-500/60 bg-cyan-950/25'
                      : 'border-zinc-800 bg-zinc-900/50 hover:border-zinc-700'
                  }`}
                >
                  <HarnessBadge harness={h.kind} />
                  <p className="mt-1.5 text-[11px] leading-snug text-zinc-400">{h.description}</p>
                </button>
              ))}
            </div>
          </div>

          {selectedMeta && (
            <div>
              <label className="mb-1.5 block text-xs font-medium text-zinc-400">Model</label>
              <select
                value={model}
                onChange={(e) => setModel(e.target.value)}
                className="w-full rounded-lg border border-zinc-800 bg-zinc-900 px-3 py-2 font-mono text-xs text-zinc-100 focus:border-cyan-500/60 focus:outline-none"
              >
                {selectedMeta.models.map((m) => (
                  <option key={m} value={m}>
                    {m}
                  </option>
                ))}
              </select>
            </div>
          )}

          <div>
            <label className="mb-1.5 block text-xs font-medium text-zinc-400">
              Initial Prompt (optional — starts EC2 boot immediately)
            </label>
            <textarea
              rows={3}
              value={initialMessage}
              onChange={(e) => setInitialMessage(e.target.value)}
              placeholder="What should the agent build or investigate?"
              className="w-full rounded-lg border border-zinc-800 bg-zinc-900 px-3 py-2 text-sm text-zinc-100 placeholder-zinc-500 focus:border-cyan-500/60 focus:outline-none"
            />
          </div>

          <div className="flex justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg border border-zinc-800 px-3.5 py-2 text-xs font-medium text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200"
            >
              Cancel
            </button>
            <button
              type="submit"
              disabled={submitting}
              className="rounded-lg bg-cyan-500 px-4 py-2 text-xs font-semibold text-zinc-950 transition hover:bg-cyan-400 disabled:opacity-50"
            >
              {submitting ? 'Creating…' : 'Launch Conversation'}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
