import type { AnswerPromptRequest } from './contracts/AnswerPromptRequest';
import type { BootstrapResponse } from './contracts/BootstrapResponse';
import type { CapturedEvent } from './contracts/CapturedEvent';
import type { ConversationDetail } from './contracts/ConversationDetail';
import type { ConversationSummary } from './contracts/ConversationSummary';
import type { CreateConversationRequest } from './contracts/CreateConversationRequest';
import type { CreateProjectRequest } from './contracts/CreateProjectRequest';
import type { ErrorEnvelope } from './contracts/ErrorEnvelope';
import type { ForkConversationRequest } from './contracts/ForkConversationRequest';
import type { InterruptRequest } from './contracts/InterruptRequest';
import type { PendingPromptRecord } from './contracts/PendingPromptRecord';
import type { Project } from './contracts/Project';
import type { SearchResponse } from './contracts/SearchResponse';
import type { SendMessageRequest } from './contracts/SendMessageRequest';
import type { TurnRangeDiffResponse } from './contracts/TurnRangeDiffResponse';
import type { UpdateProjectRequest } from './contracts/UpdateProjectRequest';
import type { UserProfile } from './contracts/UserProfile';

export interface AuthMeResponse {
  authenticated: boolean;
  oauth_configured: boolean;
  auth_provider?: string;
  user: UserProfile | null;
}

export class ApiError extends Error {
  status: number;
  envelope?: ErrorEnvelope;

  constructor(status: number, message: string, envelope?: ErrorEnvelope) {
    super(message);
    this.status = status;
    this.envelope = envelope;
  }
}

async function request<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, {
    credentials: 'same-origin',
    headers: {
      'Content-Type': 'application/json',
      ...(init?.headers ?? {}),
    },
    ...init,
  });

  if (!res.ok) {
    let envelope: ErrorEnvelope | undefined;
    try {
      envelope = (await res.json()) as ErrorEnvelope;
    } catch {
      // non-json error body
    }
    throw new ApiError(
      res.status,
      envelope?.message ?? `HTTP ${res.status}`,
      envelope,
    );
  }

  if (res.status === 204) {
    return undefined as T;
  }
  return (await res.json()) as T;
}

export const api = {
  authMe: () => request<AuthMeResponse>('/auth/me'),
  logout: () => request<void>('/auth/logout', { method: 'POST' }),
  bootstrap: () => request<BootstrapResponse>('/api/v1/bootstrap'),
  listProjects: () => request<Project[]>('/api/v1/projects'),
  createProject: (body: CreateProjectRequest) =>
    request<Project>('/api/v1/projects', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  updateProject: (id: string, body: UpdateProjectRequest) =>
    request<Project>(`/api/v1/projects/${id}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  deleteProject: (id: string) =>
    request<void>(`/api/v1/projects/${id}`, {
      method: 'DELETE',
    }),
  listConversations: () => request<ConversationSummary[]>('/api/v1/conversations'),
  createConversation: (body: CreateConversationRequest) =>
    request<ConversationSummary>('/api/v1/conversations', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  getConversation: (id: string) =>
    request<ConversationDetail>(`/api/v1/conversations/${id}`),
  getConversationDiff: (id: string, from: number, to?: number) => {
    const qs = to !== undefined ? `from=${from}&to=${to}` : `from=${from}`;
    return request<TurnRangeDiffResponse>(`/api/v1/conversations/${id}/diff?${qs}`);
  },
  sendMessage: (id: string, body: SendMessageRequest) =>
    request<CapturedEvent>(`/api/v1/conversations/${id}/messages`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  answerPrompt: (id: string, promptId: string, body: AnswerPromptRequest) =>
    request<PendingPromptRecord>(
      `/api/v1/conversations/${id}/prompts/${promptId}/answer`,
      {
        method: 'POST',
        body: JSON.stringify(body),
      },
    ),
  interrupt: (id: string, body: InterruptRequest = { reason: null }) =>
    request<void>(`/api/v1/conversations/${id}/interrupt`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  forkConversation: (id: string, body: ForkConversationRequest) =>
    request<ConversationSummary>(`/api/v1/conversations/${id}/fork`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  stopSandbox: (id: string) =>
    request<void>(`/api/v1/conversations/${id}/sandbox/stop`, {
      method: 'POST',
    }),
  search: (q: string) =>
    request<SearchResponse>(`/api/v1/search?q=${encodeURIComponent(q)}`),
};

export function subscribeConversationEvents(
  conversationId: string,
  afterSeq: number,
  onEvent: (event: CapturedEvent) => void,
): () => void {
  const source = new EventSource(
    `/api/v1/conversations/${conversationId}/events?after_seq=${afterSeq}`,
    { withCredentials: true },
  );
  source.onmessage = (msg) => {
    try {
      const parsed = JSON.parse(msg.data) as CapturedEvent;
      onEvent(parsed);
    } catch {
      // ignore malformed keepalives
    }
  };
  return () => {
    source.close();
  };
}
