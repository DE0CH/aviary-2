import { useCallback, useEffect, useRef, useState } from 'react';
import {
  Bell,
  ChevronDown,
  ChevronRight,
  FolderGit2,
  FolderPlus,
  GitFork,
  LogOut,
  PanelRight,
  Plus,
  Search,
  Send,
  Shield,
  Square,
  TerminalSquare,
  Trash2,
  X,
} from 'lucide-react';
import { api, subscribeConversationEvents, type AuthMeResponse } from './api';
import type { BootstrapResponse } from './contracts/BootstrapResponse';
import type { CapturedEvent } from './contracts/CapturedEvent';
import type { ConversationDetail } from './contracts/ConversationDetail';
import type { ConversationSummary } from './contracts/ConversationSummary';
import type { EffortLevel } from './contracts/EffortLevel';
import type { HarnessKind } from './contracts/HarnessKind';
import type { InteractionMode } from './contracts/InteractionMode';
import type { Project } from './contracts/Project';
import type { SearchHit } from './contracts/SearchHit';
import { EventTimeline } from './components/EventTimeline';
import { InspectorDrawer, type InspectorTab } from './components/InspectorDrawer';
import { HarnessBadge, SandboxLed, SandboxStatePill } from './components/StatusBadges';

const EFFORT_OPTIONS: Array<{ value: EffortLevel; label: string }> = [
  { value: 'low', label: 'Effort: Low' },
  { value: 'medium', label: 'Effort: Med' },
  { value: 'high', label: 'Effort: High' },
  { value: 'xhigh', label: 'Effort: XHigh' },
];

const MODE_OPTIONS: Array<{ value: InteractionMode; label: string }> = [
  { value: 'auto', label: 'Mode: Auto' },
  { value: 'plan', label: 'Mode: Plan' },
  { value: 'accept_edits', label: 'Mode: Accept Edits' },
];

export function App() {
  const [auth, setAuth] = useState<AuthMeResponse | null>(null);
  const [bootstrap, setBootstrap] = useState<BootstrapResponse | null>(null);
  const [projects, setProjects] = useState<Project[]>([]);
  const [conversations, setConversations] = useState<ConversationSummary[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [draftProjectId, setDraftProjectId] = useState<string | null>(null);
  const [detail, setDetail] = useState<ConversationDetail | null>(null);
  const [showInspector, setShowInspector] = useState(true);
  const [inspectorTab, setInspectorTab] = useState<InspectorTab>('telemetry');
  const [selectedDiffTurn, setSelectedDiffTurn] = useState<number | null>(null);

  // Inline new project creator (no modal)
  const [showNewProject, setShowNewProject] = useState(false);
  const [newProjName, setNewProjName] = useState('');
  const [newProjRepo, setNewProjRepo] = useState('');
  const [newProjBranch, setNewProjBranch] = useState('main');
  const [creatingProject, setCreatingProject] = useState(false);
  const [collapsedProjects, setCollapsedProjects] = useState<Record<string, boolean>>({});

  // Inline bottom composer harness + model + effort + mode picker
  const [selectedHarness, setSelectedHarness] = useState<HarnessKind>('claude_code');
  const [selectedModel, setSelectedModel] = useState<string>('');
  const [selectedEffort, setSelectedEffort] = useState<EffortLevel>('high');
  const [selectedMode, setSelectedMode] = useState<InteractionMode>('auto');
  const [composer, setComposer] = useState('');
  const [sending, setSending] = useState(false);

  const [searchQuery, setSearchQuery] = useState('');
  const [searchHits, setSearchHits] = useState<SearchHit[] | null>(null);

  const threadEndRef = useRef<HTMLDivElement | null>(null);
  const composerRef = useRef<HTMLTextAreaElement | null>(null);

  const harnesses = bootstrap?.harnesses ?? [];
  const activeHarnessMeta =
    harnesses.find((h) => h.kind === selectedHarness) ?? harnesses[0] ?? null;

  const refreshConversations = useCallback(async () => {
    const list = await api.listConversations();
    setConversations(list);
    return list;
  }, []);

  const refreshProjects = useCallback(async () => {
    const list = await api.listProjects();
    setProjects(list);
    return list;
  }, []);

  const loadConversation = useCallback(async (id: string) => {
    const d = await api.getConversation(id);
    setDetail(d);
    setSelectedHarness(d.summary.harness);
    setSelectedModel(d.summary.model);
    if (d.summary.effort) setSelectedEffort(d.summary.effort);
    if (d.summary.interaction_mode) setSelectedMode(d.summary.interaction_mode);
    return d;
  }, []);

  useEffect(() => {
    let mounted = true;
    (async () => {
      const me = await api.authMe();
      if (!mounted) return;
      setAuth(me);
      if (me.authenticated) {
        const [boot, list, projs] = await Promise.all([
          api.bootstrap(),
          api.listConversations(),
          api.listProjects(),
        ]);
        if (!mounted) return;
        setBootstrap(boot);
        setConversations(list);
        setProjects(projs);
        if (boot.harnesses.length > 0) {
          setSelectedHarness(boot.harnesses[0].kind);
          setSelectedModel(boot.harnesses[0].default_model);
        }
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
          if (ev.turn_index > nextSummary.turn_count) {
            nextSummary.turn_count = ev.turn_index;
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
          const nextCheckpoints = [...prev.checkpoints];
          if (ev.kind.type === 'checkpoint_created') {
            nextCheckpoints.push({
              id: ev.id,
              conversation_id: ev.conversation_id,
              turn_index: ev.kind.turn_index,
              git_ref: ev.kind.git_ref,
              files_changed: ev.kind.files_changed,
              insertions: ev.kind.insertions,
              deletions: ev.kind.deletions,
              diff: ev.kind.diff,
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
            checkpoints: nextCheckpoints,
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

  const handleHarnessPick = (nextHarness: HarnessKind) => {
    setSelectedHarness(nextHarness);
    const meta = harnesses.find((h) => h.kind === nextHarness);
    if (meta) {
      setSelectedModel(meta.default_model);
    }
  };

  const handleStartNewDraft = (projectId: string | null = null) => {
    setSelectedId(null);
    setDetail(null);
    setDraftProjectId(projectId);
    setSelectedDiffTurn(null);
    setComposer('');
    setTimeout(() => composerRef.current?.focus(), 0);
  };

  const handleCreateProject = async () => {
    const name = newProjName.trim();
    if (!name || creatingProject) return;
    setCreatingProject(true);
    try {
      const created = await api.createProject({
        name,
        repo_url: newProjRepo.trim() || null,
        default_branch: newProjBranch.trim() || 'main',
        scripts: [],
        default_model_selection: null,
      });
      await refreshProjects();
      setNewProjName('');
      setNewProjRepo('');
      setNewProjBranch('main');
      setShowNewProject(false);
      handleStartNewDraft(created.id);
    } finally {
      setCreatingProject(false);
    }
  };

  const handleDeleteProject = async (projectId: string) => {
    await api.deleteProject(projectId);
    if (draftProjectId === projectId) setDraftProjectId(null);
    await Promise.all([refreshProjects(), refreshConversations()]);
  };

  const isSwitchingHarness = Boolean(detail && selectedHarness !== detail.summary.harness);

  const handleSend = async () => {
    const text = composer.trim();
    if (!text || sending) return;
    setComposer('');
    setSending(true);
    try {
      if (!selectedId || !detail) {
        const created = await api.createConversation({
          project_id: draftProjectId,
          title: null,
          harness: selectedHarness,
          model: selectedModel || null,
          effort: selectedEffort,
          interaction_mode: selectedMode,
          initial_message: text,
        });
        await refreshConversations();
        setSelectedId(created.id);
        setTimeout(() => {
          void refreshConversations();
          void loadConversation(created.id);
        }, 2500);
      } else if (selectedHarness !== detail.summary.harness) {
        const forked = await api.forkConversation(detail.summary.id, {
          target_harness: selectedHarness,
          target_model: selectedModel || null,
          effort: selectedEffort,
          interaction_mode: selectedMode,
          title: null,
          initial_message: text,
        });
        await refreshConversations();
        setSelectedId(forked.id);
      } else {
        await api.sendMessage(selectedId, {
          text,
          attachments: [],
          effort: selectedEffort,
          interaction_mode: selectedMode,
        });
        await loadConversation(selectedId);
        await refreshConversations();
      }
    } finally {
      setSending(false);
    }
  };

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

  const activeDraftProject = draftProjectId
    ? projects.find((p) => p.id === draftProjectId) ?? null
    : null;
  const activeConversationProject = detail?.summary.project_id
    ? projects.find((p) => p.id === detail.summary.project_id) ?? null
    : null;

  const latestBootMs = detail
    ? [...detail.events]
        .reverse()
        .find((e) => e.kind.type === 'sandbox_lifecycle' && e.kind.boot_ms != null)
    : null;
  const bootMs =
    latestBootMs &&
    latestBootMs.kind.type === 'sandbox_lifecycle' &&
    latestBootMs.kind.boot_ms != null
      ? Number(latestBootMs.kind.boot_ms)
      : null;

  const projectIds = new Set(projects.map((p) => p.id));
  const unassignedConversations = conversations.filter(
    (c) => !c.project_id || !projectIds.has(c.project_id),
  );

  const renderConversationRow = (c: ConversationSummary) => (
    <button
      key={c.id}
      type="button"
      onClick={() => {
        setSelectedDiffTurn(null);
        setSelectedId(c.id);
      }}
      className={`flex w-full flex-col gap-1 rounded-lg border px-2.5 py-2 text-left transition ${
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
      <div className="flex items-center justify-between gap-1.5">
        <HarnessBadge harness={c.harness} compact />
        <span className="truncate font-mono text-[10px] text-zinc-500">{c.model}</span>
      </div>
    </button>
  );

  const composerBox = (
    <div className="mx-auto w-full max-w-4xl">
      {isSwitchingHarness && (
        <div className="mb-2 flex items-center gap-2 rounded-lg border border-cyan-500/30 bg-cyan-950/30 px-3 py-1.5 text-xs text-cyan-200">
          <GitFork className="h-3.5 w-3.5 shrink-0 text-cyan-400" />
          <span>
            Switching to{' '}
            <strong>{activeHarnessMeta?.display_name ?? selectedHarness}</strong> — your next
            message will continue cleanly in a forked thread seeded with prior context &amp; files.
          </span>
        </div>
      )}

      {!detail && activeDraftProject && (
        <div className="mb-2 inline-flex items-center gap-1.5 rounded-lg border border-zinc-700/80 bg-zinc-900 px-2.5 py-1 font-mono text-[11px] text-zinc-300">
          <FolderGit2 className="h-3.5 w-3.5 text-cyan-400" />
          <span>Project: {activeDraftProject.name}</span>
          {activeDraftProject.repo_url && (
            <span className="text-zinc-500">({activeDraftProject.default_branch})</span>
          )}
          <button
            type="button"
            onClick={() => setDraftProjectId(null)}
            className="ml-1 text-zinc-500 hover:text-zinc-200"
          >
            <X className="h-3 w-3" />
          </button>
        </div>
      )}

      <div className="rounded-2xl border border-zinc-800 bg-zinc-900/90 shadow-lg transition focus-within:border-cyan-500/50">
        <textarea
          ref={composerRef}
          rows={detail ? 2 : 4}
          value={composer}
          onChange={(e) => setComposer(e.target.value)}
          onKeyDown={(e) => {
            if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
              e.preventDefault();
              void handleSend();
            }
          }}
          placeholder={
            detail
              ? `Message ${activeHarnessMeta?.display_name ?? 'agent'}… (⌘/Ctrl+Enter to send)`
              : 'Describe what you want to build, debug, or deploy… (title is generated automatically)'
          }
          className="w-full resize-none bg-transparent px-4 pt-3.5 pb-2 text-sm text-zinc-100 placeholder-zinc-500 focus:outline-none"
        />

        {/* Bottom inline Harness + Model + Effort + Mode dropdown bar */}
        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-zinc-800/80 px-3 py-2">
          <div className="flex flex-wrap items-center gap-1.5">
            {/* Harness Dropdown */}
            <div className="relative">
              <select
                aria-label="Select harness"
                value={selectedHarness}
                onChange={(e) => handleHarnessPick(e.target.value as HarnessKind)}
                className="appearance-none rounded-lg border border-zinc-700/80 bg-zinc-950 py-1 pr-6 pl-2.5 font-mono text-[11px] font-medium text-zinc-200 transition hover:border-zinc-600 focus:border-cyan-500/60 focus:outline-none"
              >
                {harnesses.map((h) => (
                  <option key={h.kind} value={h.kind}>
                    {h.display_name}
                  </option>
                ))}
              </select>
              <ChevronDown className="pointer-events-none absolute top-1/2 right-1.5 h-3 w-3 -translate-y-1/2 text-zinc-400" />
            </div>

            {/* Model Dropdown */}
            {activeHarnessMeta && (
              <div className="relative">
                <select
                  aria-label="Select model"
                  value={selectedModel || activeHarnessMeta.default_model}
                  onChange={(e) => setSelectedModel(e.target.value)}
                  className="max-w-[210px] appearance-none truncate rounded-lg border border-zinc-800 bg-zinc-950 py-1 pr-6 pl-2.5 font-mono text-[11px] text-zinc-300 transition hover:border-zinc-700 focus:border-cyan-500/60 focus:outline-none"
                >
                  {activeHarnessMeta.models.map((m) => (
                    <option key={m} value={m}>
                      {m}
                    </option>
                  ))}
                </select>
                <ChevronDown className="pointer-events-none absolute top-1/2 right-1.5 h-3 w-3 -translate-y-1/2 text-zinc-500" />
              </div>
            )}

            {/* Effort Dropdown */}
            <div className="relative">
              <select
                aria-label="Select effort level"
                value={selectedEffort}
                onChange={(e) => setSelectedEffort(e.target.value as EffortLevel)}
                className="appearance-none rounded-lg border border-zinc-800 bg-zinc-950 py-1 pr-6 pl-2 font-mono text-[11px] text-zinc-400 transition hover:border-zinc-700 hover:text-zinc-200 focus:border-cyan-500/60 focus:outline-none"
              >
                {EFFORT_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
              <ChevronDown className="pointer-events-none absolute top-1/2 right-1.5 h-3 w-3 -translate-y-1/2 text-zinc-500" />
            </div>

            {/* Interaction Mode Dropdown */}
            <div className="relative">
              <select
                aria-label="Select interaction mode"
                value={selectedMode}
                onChange={(e) => setSelectedMode(e.target.value as InteractionMode)}
                className="appearance-none rounded-lg border border-zinc-800 bg-zinc-950 py-1 pr-6 pl-2 font-mono text-[11px] text-zinc-400 transition hover:border-zinc-700 hover:text-zinc-200 focus:border-cyan-500/60 focus:outline-none"
              >
                {MODE_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
              <ChevronDown className="pointer-events-none absolute top-1/2 right-1.5 h-3 w-3 -translate-y-1/2 text-zinc-500" />
            </div>
          </div>

          <div className="flex items-center gap-2">
            {detail && detail.summary.sandbox_state === 'ready' && (
              <button
                type="button"
                onClick={() => api.interrupt(detail.summary.id)}
                title="Interrupt active turn"
                className="rounded-lg border border-zinc-800 bg-zinc-950 p-1.5 text-zinc-400 transition hover:border-rose-500/40 hover:text-rose-300"
              >
                <Square className="h-3.5 w-3.5" />
              </button>
            )}
            <button
              type="button"
              disabled={sending || !composer.trim()}
              onClick={() => void handleSend()}
              className="inline-flex items-center gap-1.5 rounded-lg bg-cyan-500 px-3.5 py-1.5 text-xs font-semibold text-zinc-950 transition hover:bg-cyan-400 disabled:opacity-40"
            >
              <Send className="h-3.5 w-3.5" />
              {sending ? 'Sending…' : isSwitchingHarness ? 'Switch & Send' : 'Send'}
            </button>
          </div>
        </div>
      </div>
    </div>
  );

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
        {/* Left Projects & Threads Rail */}
        <aside className="flex w-72 shrink-0 flex-col border-r border-zinc-800/80 bg-zinc-950">
          <div className="flex items-center gap-1.5 p-3">
            <button
              type="button"
              onClick={() => handleStartNewDraft(null)}
              className="flex flex-1 items-center justify-center gap-1.5 rounded-lg bg-cyan-500 py-2 text-xs font-semibold text-zinc-950 transition hover:bg-cyan-400"
            >
              <Plus className="h-4 w-4" />
              New Thread
            </button>
            <button
              type="button"
              onClick={() => setShowNewProject((v) => !v)}
              title="New Project"
              className={`rounded-lg border p-2 transition ${
                showNewProject
                  ? 'border-cyan-500/50 bg-cyan-500/15 text-cyan-300'
                  : 'border-zinc-800 bg-zinc-900 text-zinc-400 hover:border-zinc-700 hover:text-zinc-200'
              }`}
            >
              <FolderPlus className="h-4 w-4" />
            </button>
          </div>

          {showNewProject && (
            <div className="mx-3 mb-3 space-y-2 rounded-xl border border-zinc-800 bg-zinc-900/80 p-2.5">
              <div className="font-mono text-[10px] uppercase tracking-wider text-zinc-400">
                New Project
              </div>
              <input
                type="text"
                value={newProjName}
                onChange={(e) => setNewProjName(e.target.value)}
                placeholder="Project name (e.g. aviary-2)"
                className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100 placeholder-zinc-600 focus:border-cyan-500/50 focus:outline-none"
              />
              <input
                type="text"
                value={newProjRepo}
                onChange={(e) => setNewProjRepo(e.target.value)}
                placeholder="Git repo URL (optional)"
                className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 font-mono text-[11px] text-zinc-200 placeholder-zinc-600 focus:border-cyan-500/50 focus:outline-none"
              />
              <div className="flex items-center gap-1.5">
                <input
                  type="text"
                  value={newProjBranch}
                  onChange={(e) => setNewProjBranch(e.target.value)}
                  placeholder="main"
                  className="w-24 rounded-md border border-zinc-800 bg-zinc-950 px-2 py-1 font-mono text-[11px] text-zinc-300 focus:border-cyan-500/50 focus:outline-none"
                />
                <button
                  type="button"
                  disabled={creatingProject || !newProjName.trim()}
                  onClick={() => void handleCreateProject()}
                  className="flex-1 rounded-md bg-cyan-500 py-1 text-xs font-semibold text-zinc-950 transition hover:bg-cyan-400 disabled:opacity-40"
                >
                  {creatingProject ? 'Creating…' : 'Create'}
                </button>
              </div>
            </div>
          )}

          <div className="flex-1 space-y-3 overflow-y-auto px-2 pb-3">
            {/* Project-grouped threads */}
            {projects.map((proj) => {
              const projConvs = conversations.filter((c) => c.project_id === proj.id);
              const collapsed = Boolean(collapsedProjects[proj.id]);
              return (
                <div key={proj.id} className="space-y-1">
                  <div className="group flex items-center justify-between px-1.5 py-1">
                    <button
                      type="button"
                      onClick={() =>
                        setCollapsedProjects((prev) => ({ ...prev, [proj.id]: !collapsed }))
                      }
                      className="flex min-w-0 items-center gap-1.5 text-left text-[11px] font-semibold text-zinc-300 hover:text-zinc-100"
                    >
                      {collapsed ? (
                        <ChevronRight className="h-3 w-3 shrink-0 text-zinc-500" />
                      ) : (
                        <ChevronDown className="h-3 w-3 shrink-0 text-zinc-500" />
                      )}
                      <FolderGit2 className="h-3.5 w-3.5 shrink-0 text-cyan-400/90" />
                      <span className="truncate">{proj.name}</span>
                      <span className="font-mono text-[10px] font-normal text-zinc-600">
                        {projConvs.length}
                      </span>
                    </button>
                    <div className="flex items-center gap-1 opacity-70 group-hover:opacity-100">
                      <button
                        type="button"
                        onClick={() => handleStartNewDraft(proj.id)}
                        title={`New thread in ${proj.name}`}
                        className="rounded p-0.5 text-zinc-400 hover:bg-zinc-800 hover:text-cyan-300"
                      >
                        <Plus className="h-3.5 w-3.5" />
                      </button>
                      <button
                        type="button"
                        onClick={() => void handleDeleteProject(proj.id)}
                        title={`Delete ${proj.name}`}
                        className="rounded p-0.5 text-zinc-600 hover:bg-zinc-800 hover:text-rose-400"
                      >
                        <Trash2 className="h-3 w-3" />
                      </button>
                    </div>
                  </div>
                  {!collapsed && (
                    <div className="space-y-1 pl-2">
                      {projConvs.length === 0 ? (
                        <div className="px-2.5 py-1 text-[11px] text-zinc-600">No threads yet</div>
                      ) : (
                        projConvs.map(renderConversationRow)
                      )}
                    </div>
                  )}
                </div>
              );
            })}

            {/* Unassigned threads */}
            <div className="space-y-1">
              {projects.length > 0 && (
                <div className="px-2 py-1 font-mono text-[10px] uppercase tracking-wider text-zinc-600">
                  General
                </div>
              )}
              {unassignedConversations.length === 0 && projects.length === 0 ? (
                <div className="px-3 py-6 text-center text-xs text-zinc-500">
                  No conversations yet. Type a prompt on the right to start one.
                </div>
              ) : (
                unassignedConversations.map(renderConversationRow)
              )}
            </div>
          </div>
        </aside>

        {/* Center Workspace */}
        <main className="flex min-w-0 flex-1 flex-col bg-[#0c0c0f]">
          {detail ? (
            <>
              {/* Conversation Header */}
              <div className="flex h-12 shrink-0 items-center justify-between border-b border-zinc-800/80 bg-zinc-950/70 px-5">
                <div className="flex min-w-0 items-center gap-2.5">
                  {activeConversationProject && (
                    <span className="inline-flex items-center gap-1 rounded border border-zinc-800 bg-zinc-900 px-1.5 py-0.5 font-mono text-[10px] text-cyan-300">
                      <FolderGit2 className="h-3 w-3" />
                      {activeConversationProject.name}
                    </span>
                  )}
                  <h2 className="truncate text-sm font-semibold text-zinc-100">
                    {detail.summary.title}
                  </h2>
                  <HarnessBadge harness={detail.summary.harness} />
                  <span className="hidden font-mono text-[11px] text-zinc-500 sm:inline">
                    {detail.summary.model}
                  </span>
                </div>
                <SandboxStatePill state={detail.summary.sandbox_state} bootMs={bootMs} />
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
                  onSelectDiffTurn={(turnIndex) => {
                    setSelectedDiffTurn(turnIndex);
                    setShowInspector(true);
                    setInspectorTab('diffs');
                  }}
                />
                <div ref={threadEndRef} />
              </div>

              {/* Bottom Composer */}
              <div className="border-t border-zinc-800/80 bg-zinc-950/90 p-3.5">{composerBox}</div>
            </>
          ) : (
            /* Clean Instant Blank Session View — Straight into the Prompt Box */
            <div className="flex flex-1 flex-col items-center justify-center p-6">
              <div className="mb-6 text-center">
                <div className="mx-auto mb-3 flex h-11 w-11 items-center justify-center rounded-xl border border-cyan-500/30 bg-cyan-500/10">
                  <TerminalSquare className="h-5 w-5 text-cyan-400" />
                </div>
                <h2 className="text-lg font-semibold tracking-tight text-zinc-100">
                  What are we building?
                </h2>
                <p className="mt-1 text-xs text-zinc-500">
                  Pick your harness, model, effort &amp; mode below — title is auto-generated on
                  send, and an isolated EC2 sandbox boots on demand.
                </p>
              </div>
              {composerBox}
            </div>
          )}
        </main>

        {/* Right Inspector Drawer */}
        {showInspector && (
          <InspectorDrawer
            detail={detail}
            activeTab={inspectorTab}
            onTabChange={setInspectorTab}
            selectedDiffTurn={selectedDiffTurn}
            onSelectDiffTurn={setSelectedDiffTurn}
            onStopSandbox={async () => {
              if (!detail) return;
              await api.stopSandbox(detail.summary.id);
              await loadConversation(detail.summary.id);
              await refreshConversations();
            }}
          />
        )}
      </div>
    </div>
  );
}
