import { useCallback, useEffect, useRef, useState } from 'react';
import {
  Bell,
  GitFork,
  LogOut,
  PanelRight,
  Plus,
  Search,
  Send,
  Shield,
  Square,
  TerminalSquare,
} from 'lucide-react';
import { api, subscribeConversationEvents, type AuthMeResponse } from './api';
import type { BootstrapResponse } from './contracts/BootstrapResponse';
import type { CapturedEvent } from './contracts/CapturedEvent';
import type { ConversationDetail } from './contracts/ConversationDetail';
import type { ConversationSummary } from './contracts/ConversationSummary';
import type { HarnessKind } from './contracts/HarnessKind';
import type { SearchHit } from './contracts/SearchHit';
import { EventTimeline } from './components/EventTimeline';
import { InspectorDrawer, type InspectorTab } from './components/InspectorDrawer';
import { NewConversationModal } from './components/NewConversationModal';
import { HarnessBadge, SandboxLed, SandboxStatePill } from './components/StatusBadges';

export function App() {
  const [auth, setAuth] = useState<AuthMeResponse | null>(null);
  const [bootstrap, setBootstrap] = useState<BootstrapResponse | null>(null);
  const [conversations, setConversations] = useState<ConversationSummary[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<ConversationDetail | null>(null);
  const [showInspector, setShowInspector] = useState(true);
  const [inspectorTab, setInspectorTab] = useState<InspectorTab>('telemetry');
  const [showNewModal, setShowNewModal] = useState(false);

  const [composer, setComposer] = useState('');
  const [sending, setSending] = useState(false);

  const [searchQuery, setSearchQuery] = useState('');
  const [searchHits, setSearchHits] = useState<SearchHit[] | null>(null);

  const threadEndRef = useRef<HTMLDivElement | null>(null);

  const refreshConversations = useCallback(async () => {
    const list = await api.listConversations();
    setConversations(list);
    return list;
  }, []);

  const loadConversation = useCallback(async (id: string) => {
    const d = await api.getConversation(id);
    setDetail(d);
    return d;
  }, []);

  useEffect(() => {
    let mounted = true;
    (async () => {
      const me = await api.authMe();
      if (!mounted) return;
      setAuth(me);
      if (me.authenticated) {
        const [boot, list] = await Promise.all([api.bootstrap(), api.listConversations()]);
        if (!mounted) return;
        setBootstrap(boot);
        setConversations(list);
        if (list.length > 0) {
          setSelectedId(list[0].id);
        }
      }
    })();
    return () => {
      mounted = false;
    };
  }, []);

  // Load detail + subscribe to live SSE stream whenever selectedId changes
  useEffect(() => {
    if (!selectedId) {
      setDetail(null);
      return;
    }
    let unsubscribe: (() => void) | null = null;
    let cancelled = false;

    (async () => {
      const d = await loadConversation(selectedId);
      if (cancelled) return;
      const lastSeq = d.events.length > 0 ? Number(d.events[d.events.length - 1].seq) : 0;

      unsubscribe = subscribeConversationEvents(selectedId, lastSeq, (ev: CapturedEvent) => {
        setDetail((prev) => {
          if (!prev || prev.summary.id !== selectedId) return prev;
          if (prev.events.some((e) => e.id === ev.id)) return prev;
          const nextSummary = { ...prev.summary };
          if (ev.kind.type === 'sandbox_lifecycle') {
            nextSummary.sandbox_state = ev.kind.state;
            if (ev.sandbox_id) nextSummary.active_sandbox_id = ev.sandbox_id;
          }
          const nextFiles = [...prev.files];
          if (ev.kind.type === 'artifact_produced') {
            nextFiles.push({
              id: ev.kind.file_id,
              conversation_id: ev.conversation_id,
              path: ev.kind.path,
              content_type: ev.kind.content_type,
              size_bytes: ev.kind.size_bytes,
              sha256: ev.kind.sha256,
              created_at: ev.created_at,
            });
          }
          const nextPrompts = [...prev.pending_prompts];
          if (ev.kind.type === 'user_input_request') {
            nextPrompts.push({
              id: ev.kind.prompt_id,
              conversation_id: ev.conversation_id,
              title: ev.kind.title,
              body: ev.kind.body,
              kind: ev.kind.kind,
              status: 'pending',
              answer: null,
              created_at: ev.created_at,
              resolved_at: null,
            });
          } else if (ev.kind.type === 'user_input_resolved') {
            const { prompt_id, answer } = ev.kind;
            const idx = nextPrompts.findIndex((p) => p.id === prompt_id);
            if (idx >= 0) {
              nextPrompts[idx] = {
                ...nextPrompts[idx],
                status: 'resolved',
                answer,
              };
            }
          }
          return {
            ...prev,
            summary: nextSummary,
            events: [...prev.events, ev],
            files: nextFiles,
            pending_prompts: nextPrompts,
          };
        });
        void refreshConversations();
      });
    })();

    return () => {
      cancelled = true;
      if (unsubscribe) unsubscribe();
    };
  }, [selectedId, loadConversation, refreshConversations]);

  useEffect(() => {
    threadEndRef.current?.scrollIntoView({ behavior: 'smooth' });
  }, [detail?.events.length]);

  useEffect(() => {
    const trimmed = searchQuery.trim();
    if (!trimmed) {
      setSearchHits(null);
      return;
    }
    const timer = setTimeout(async () => {
      const res = await api.search(trimmed);
      setSearchHits(res.hits);
    }, 200);
    return () => clearTimeout(timer);
  }, [searchQuery]);

  if (!auth) {
    return (
      <div className="flex h-full items-center justify-center bg-zinc-950 font-mono text-xs text-zinc-500">
        Connecting to Aviary 2 Edge…
      </div>
    );
  }

  if (!auth.authenticated) {
    return (
      <div className="flex h-full flex-col items-center justify-center bg-zinc-950 p-6">
        <div className="w-full max-w-md rounded-2xl border border-zinc-800 bg-zinc-900/60 p-8 text-center shadow-2xl">
          <div className="mx-auto mb-4 flex h-12 w-12 items-center justify-center rounded-xl border border-cyan-500/30 bg-cyan-500/10">
            <TerminalSquare className="h-6 w-6 text-cyan-400" />
          </div>
          <h1 className="text-xl font-semibold tracking-tight text-zinc-100">Aviary 2</h1>
          <p className="mt-2 text-xs leading-relaxed text-zinc-400">
            Zero-trust multi-harness agent platform running Claude Code &amp; Antigravity in
            ephemeral AWS EC2 sandboxes.
          </p>
          <a
            href="/auth/login"
            className="mt-6 inline-flex w-full items-center justify-center gap-2 rounded-lg bg-zinc-100 px-4 py-2.5 text-sm font-semibold text-zinc-950 transition hover:bg-white"
          >
            {auth.auth_provider === 'cloudflare_access'
              ? 'Sign in with Cloudflare Access'
              : 'Sign in with GitHub'}
          </a>
        </div>
      </div>
    );
  }

  const handleSend = async () => {
    if (!selectedId || !composer.trim() || sending) return;
    const text = composer.trim();
    setComposer('');
    setSending(true);
    try {
      await api.sendMessage(selectedId, { text, attachments: [] });
      await loadConversation(selectedId);
      await refreshConversations();
    } finally {
      setSending(false);
    }
  };

  const handleForkToOtherHarness = async () => {
    if (!detail) return;
    const target: HarnessKind =
      detail.summary.harness === 'claude_code' ? 'antigravity' : 'claude_code';
    const forked = await api.forkConversation(detail.summary.id, {
      target_harness: target,
      target_model: null,
      title: null,
    });
    await refreshConversations();
    setSelectedId(forked.id);
  };

  const latestBootMs = detail
    ? [...detail.events]
        .reverse()
        .find((e) => e.kind.type === 'sandbox_lifecycle' && e.kind.boot_ms != null)
    : null;
  const bootMs =
    latestBootMs && latestBootMs.kind.type === 'sandbox_lifecycle' && latestBootMs.kind.boot_ms != null
      ? Number(latestBootMs.kind.boot_ms)
      : null;

  return (
    <div className="flex h-full flex-col bg-zinc-950 text-zinc-100">
      {/* Top Mission Control Bar */}
      <header className="flex h-12 shrink-0 items-center justify-between border-b border-zinc-800/80 bg-zinc-950 px-4">
        <div className="flex items-center gap-3">
          <div className="flex items-center gap-2 font-semibold tracking-tight">
            <span className="flex h-6 w-6 items-center justify-center rounded-md border border-cyan-500/40 bg-cyan-500/15 text-cyan-300">
              <TerminalSquare className="h-3.5 w-3.5" />
            </span>
            <span className="text-sm">{bootstrap?.deployment_name ?? 'Aviary 2'}</span>
          </div>
          <span className="rounded border border-zinc-800 bg-zinc-900 px-1.5 py-0.5 font-mono text-[10px] text-zinc-400">
            contract v{bootstrap?.contract_version ?? '1'}
          </span>
          <span className="hidden items-center gap-1 rounded border border-emerald-500/20 bg-emerald-500/5 px-2 py-0.5 font-mono text-[10px] text-emerald-400/90 md:inline-flex">
            <Shield className="h-3 w-3" />
            zero-trust · sin/ap-southeast-1
          </span>
        </div>

        {/* Global FTS Search */}
        <div className="relative mx-4 w-full max-w-sm">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-zinc-500" />
          <input
            type="text"
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            placeholder="Search conversations & events…"
            className="w-full rounded-lg border border-zinc-800 bg-zinc-900/80 py-1.5 pr-3 pl-8 text-xs text-zinc-200 placeholder-zinc-500 focus:border-cyan-500/50 focus:outline-none"
          />
          {searchHits && (
            <div className="absolute top-10 right-0 left-0 z-40 max-h-72 overflow-y-auto rounded-xl border border-zinc-800 bg-zinc-950 p-1.5 shadow-2xl">
              {searchHits.length === 0 ? (
                <div className="p-2 text-xs text-zinc-500">No matches</div>
              ) : (
                searchHits.map((hit, i) => (
                  <button
                    key={`${hit.conversation_id}-${i}`}
                    type="button"
                    onClick={() => {
                      setSelectedId(hit.conversation_id);
                      setSearchQuery('');
                      setSearchHits(null);
                    }}
                    className="flex w-full flex-col gap-0.5 rounded-lg p-2 text-left hover:bg-zinc-900"
                  >
                    <div className="flex items-center justify-between">
                      <span className="text-xs font-medium text-zinc-200">
                        {hit.conversation_title}
                      </span>
                      <HarnessBadge harness={hit.harness} compact />
                    </div>
                    <span className="truncate font-mono text-[11px] text-zinc-500">
                      {hit.snippet}
                    </span>
                  </button>
                ))
              )}
            </div>
          )}
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setShowInspector((v) => !v)}
            title="Toggle Inspector Drawer"
            className={`rounded-md border p-1.5 transition ${
              showInspector
                ? 'border-cyan-500/40 bg-cyan-500/10 text-cyan-300'
                : 'border-zinc-800 text-zinc-400 hover:text-zinc-200'
            }`}
          >
            <PanelRight className="h-4 w-4" />
          </button>

          {auth.user && (
            <div className="flex items-center gap-2 rounded-lg border border-zinc-800 bg-zinc-900/70 py-1 pr-2 pl-2.5 text-xs">
              <span className="font-mono text-zinc-300">{auth.user.login}</span>
              <button
                type="button"
                onClick={async () => {
                  if (auth.auth_provider === 'cloudflare_access') {
                    window.location.href = '/cdn-cgi/access/logout';
                    return;
                  }
                  await api.logout();
                  window.location.reload();
                }}
                title="Sign out"
                className="text-zinc-500 hover:text-zinc-200"
              >
                <LogOut className="h-3.5 w-3.5" />
              </button>
            </div>
          )}
        </div>
      </header>

      {/* Main 3-Pane IDE Mission Control Body */}
      <div className="flex min-h-0 flex-1">
        {/* Left Conversation Rail */}
        <aside className="flex w-68 shrink-0 flex-col border-r border-zinc-800/80 bg-zinc-950">
          <div className="p-3">
            <button
              type="button"
              onClick={() => setShowNewModal(true)}
              className="flex w-full items-center justify-center gap-1.5 rounded-lg bg-cyan-500 py-2 text-xs font-semibold text-zinc-950 transition hover:bg-cyan-400"
            >
              <Plus className="h-4 w-4" />
              New Conversation
            </button>
          </div>

          <div className="flex-1 space-y-1 overflow-y-auto px-2 pb-3">
            {conversations.length === 0 ? (
              <div className="px-3 py-6 text-center text-xs text-zinc-500">
                No conversations yet. Launch your first Claude Code or Antigravity sandbox above.
              </div>
            ) : (
              conversations.map((c) => (
                <button
                  key={c.id}
                  type="button"
                  onClick={() => setSelectedId(c.id)}
                  className={`flex w-full flex-col gap-1.5 rounded-lg border px-2.5 py-2 text-left transition ${
                    selectedId === c.id
                      ? 'border-zinc-700 bg-zinc-900 text-zinc-100'
                      : 'border-transparent text-zinc-400 hover:bg-zinc-900/50 hover:text-zinc-200'
                  }`}
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex min-w-0 items-center gap-2">
                      <SandboxLed state={c.sandbox_state} />
                      <span className="truncate text-xs font-medium">{c.title}</span>
                    </div>
                    {c.pending_prompt_count > 0 && (
                      <span className="inline-flex items-center gap-0.5 rounded-full bg-amber-500/20 px-1.5 py-0.5 font-mono text-[10px] text-amber-300">
                        <Bell className="h-2.5 w-2.5" />
                        {c.pending_prompt_count}
                      </span>
                    )}
                  </div>
                  <div className="flex items-center justify-between">
                    <HarnessBadge harness={c.harness} compact />
                    <span className="truncate font-mono text-[10px] text-zinc-500">{c.model}</span>
                  </div>
                </button>
              ))
            )}
          </div>
        </aside>

        {/* Center Streaming Thread Workspace */}
        <main className="flex min-w-0 flex-1 flex-col bg-[#0c0c0f]">
          {detail ? (
            <>
              {/* Conversation Header */}
              <div className="flex h-12 shrink-0 items-center justify-between border-b border-zinc-800/80 bg-zinc-950/70 px-5">
                <div className="flex min-w-0 items-center gap-2.5">
                  <h2 className="truncate text-sm font-semibold text-zinc-100">
                    {detail.summary.title}
                  </h2>
                  <HarnessBadge harness={detail.summary.harness} />
                  <span className="hidden font-mono text-[11px] text-zinc-500 sm:inline">
                    {detail.summary.model}
                  </span>
                </div>
                <div className="flex items-center gap-2">
                  <SandboxStatePill state={detail.summary.sandbox_state} bootMs={bootMs} />
                  <button
                    type="button"
                    onClick={handleForkToOtherHarness}
                    title="Fork into a new conversation using the other harness"
                    className="inline-flex items-center gap-1 rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-1 text-xs text-zinc-300 transition hover:border-cyan-500/40 hover:text-cyan-200"
                  >
                    <GitFork className="h-3.5 w-3.5" />
                    Fork to{' '}
                    {detail.summary.harness === 'claude_code' ? 'Antigravity' : 'Claude Code'}
                  </button>
                </div>
              </div>

              {/* Streaming Events */}
              <div className="flex-1 overflow-y-auto">
                <EventTimeline
                  events={detail.events}
                  pendingPrompts={detail.pending_prompts}
                  onAnswerPrompt={async (promptId, answer) => {
                    await api.answerPrompt(detail.summary.id, promptId, { answer });
                    await loadConversation(detail.summary.id);
                    await refreshConversations();
                  }}
                  onSelectFileTab={() => {
                    setShowInspector(true);
                    setInspectorTab('files');
                  }}
                />
                <div ref={threadEndRef} />
              </div>

              {/* Composer */}
              <div className="border-t border-zinc-800/80 bg-zinc-950/90 p-3.5">
                <div className="mx-auto flex max-w-4xl items-end gap-2">
                  <textarea
                    rows={2}
                    value={composer}
                    onChange={(e) => setComposer(e.target.value)}
                    onKeyDown={(e) => {
                      if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                        e.preventDefault();
                        void handleSend();
                      }
                    }}
                    placeholder={`Message ${detail.summary.harness === 'claude_code' ? 'Claude Code' : 'Antigravity'}… (⌘/Ctrl+Enter to send)`}
                    className="flex-1 resize-none rounded-xl border border-zinc-800 bg-zinc-900 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-500 focus:border-cyan-500/60 focus:outline-none"
                  />
                  {detail.summary.sandbox_state === 'ready' && (
                    <button
                      type="button"
                      onClick={() => api.interrupt(detail.summary.id)}
                      title="Interrupt active turn"
                      className="rounded-xl border border-zinc-800 bg-zinc-900 p-3 text-zinc-400 transition hover:border-rose-500/40 hover:text-rose-300"
                    >
                      <Square className="h-4 w-4" />
                    </button>
                  )}
                  <button
                    type="button"
                    disabled={sending || !composer.trim()}
                    onClick={() => void handleSend()}
                    className="inline-flex items-center gap-1.5 rounded-xl bg-cyan-500 px-4 py-3 text-xs font-semibold text-zinc-950 transition hover:bg-cyan-400 disabled:opacity-40"
                  >
                    <Send className="h-4 w-4" />
                    Send
                  </button>
                </div>
              </div>
            </>
          ) : (
            <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center">
              <TerminalSquare className="h-10 w-10 text-zinc-700" />
              <h2 className="text-base font-semibold text-zinc-200">Aviary 2 Mission Control</h2>
              <p className="max-w-md text-xs leading-relaxed text-zinc-500">
                Create a conversation to launch an isolated, zero-trust AWS EC2 sandbox with
                Claude Code or Antigravity.
              </p>
              <button
                type="button"
                onClick={() => setShowNewModal(true)}
                className="mt-1 inline-flex items-center gap-1.5 rounded-lg bg-cyan-500 px-4 py-2 text-xs font-semibold text-zinc-950 hover:bg-cyan-400"
              >
                <Plus className="h-4 w-4" />
                New Conversation
              </button>
            </div>
          )}
        </main>

        {/* Right Inspector Drawer */}
        {showInspector && (
          <InspectorDrawer
            detail={detail}
            activeTab={inspectorTab}
            onTabChange={setInspectorTab}
            onStopSandbox={async () => {
              if (!detail) return;
              await api.stopSandbox(detail.summary.id);
              await loadConversation(detail.summary.id);
              await refreshConversations();
            }}
          />
        )}
      </div>

      {showNewModal && (
        <NewConversationModal
          harnesses={bootstrap?.harnesses ?? []}
          onClose={() => setShowNewModal(false)}
          onCreate={async (payload) => {
            const created = await api.createConversation(payload);
            await refreshConversations();
            setSelectedId(created.id);
          }}
        />
      )}
    </div>
  );
}
