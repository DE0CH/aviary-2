/// <reference types="@cloudflare/workers-types" />

/**
 * Aviary 2 — Role 1: Thin Client Edge on Cloudflare Workers (aviary.deyaochen.com)
 *
 * Strictly obeys the Thin-Edge rule:
 * - Serves the static Mission Control React SPA globally close to users
 * - Terminates GitHub OAuth with HMAC-SHA256 HttpOnly Secure cookies
 * - Caches lightweight bootstrap reads for 5 seconds at the edge
 * - Strips untrusted `x-aviary-*` headers, stamps verified user identity, and
 *   streams canonical API + SSE traffic straight through to `aviary-server`
 *   on Hetzner Talos K8s (`https://api.aviary.deyaochen.com`) with ZERO domain re-modeling.
 */

export interface Env {
  ASSETS: Fetcher;
  PUBLIC_BASE_URL: string;
  ORIGIN_SERVER_URL: string;
  ORIGIN_ORCHESTRATOR_URL?: string;
  ALLOWED_GITHUB_LOGINS?: string;
  GITHUB_OAUTH_CLIENT_ID: string;
  GITHUB_OAUTH_CLIENT_SECRET: string;
  SESSION_SIGNING_SECRET: string;
  AVIARY_EDGE_AUTH_SECRET: string;
  AVIARY_INTERNAL_AUTH_SECRET?: string;
}

interface UserProfile {
  id: string;
  login: string;
  avatar_url: string | null;
}

interface SessionPayload extends UserProfile {
  exp: number;
}

const SESSION_COOKIE = 'aviary_session';
const encoder = new TextEncoder();

function base64UrlEncode(bytes: Uint8Array): string {
  let bin = '';
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

function base64UrlDecode(str: string): Uint8Array {
  const pad = str.length % 4 === 0 ? '' : '='.repeat(4 - (str.length % 4));
  const b64 = str.replace(/-/g, '+').replace(/_/g, '/') + pad;
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

async function hmacKey(secret: string): Promise<CryptoKey> {
  return crypto.subtle.importKey(
    'raw',
    encoder.encode(secret),
    { name: 'HMAC', hash: 'SHA-256' },
    false,
    ['sign', 'verify'],
  );
}

async function signSession(user: UserProfile, secret: string): Promise<string> {
  const payload: SessionPayload = {
    ...user,
    exp: Math.floor(Date.now() / 1000) + 86400 * 7,
  };
  const encoded = base64UrlEncode(encoder.encode(JSON.stringify(payload)));
  const key = await hmacKey(secret);
  const sig = new Uint8Array(await crypto.subtle.sign('HMAC', key, encoder.encode(encoded)));
  return `${encoded}.${base64UrlEncode(sig)}`;
}

async function verifySession(raw: string, secret: string): Promise<UserProfile | null> {
  const dot = raw.indexOf('.');
  if (dot <= 0) return null;
  const encoded = raw.slice(0, dot);
  const sigB64 = raw.slice(dot + 1);
  try {
    const key = await hmacKey(secret);
    const ok = await crypto.subtle.verify(
      'HMAC',
      key,
      base64UrlDecode(sigB64),
      encoder.encode(encoded),
    );
    if (!ok) return null;
    const payload = JSON.parse(
      new TextDecoder().decode(base64UrlDecode(encoded)),
    ) as SessionPayload;
    if (payload.exp < Math.floor(Date.now() / 1000)) return null;
    return {
      id: payload.id,
      login: payload.login,
      avatar_url: payload.avatar_url ?? null,
    };
  } catch {
    return null;
  }
}

async function resolveUser(request: Request, env: Env): Promise<UserProfile | null> {
  const cookieHeader = request.headers.get('cookie');
  if (!cookieHeader) return null;
  for (const part of cookieHeader.split(';')) {
    const trimmed = part.trim();
    if (trimmed.startsWith(`${SESSION_COOKIE}=`)) {
      const raw = trimmed.slice(SESSION_COOKIE.length + 1);
      const user = await verifySession(raw, env.SESSION_SIGNING_SECRET);
      if (user) return user;
    }
  }
  return null;
}

function jsonResponse(body: unknown, status = 200, extraHeaders?: Record<string, string>): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      'content-type': 'application/json; charset=utf-8',
      ...extraHeaders,
    },
  });
}

export default {
  async fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    const url = new URL(request.url);
    const correlationId = request.headers.get('x-correlation-id') ?? crypto.randomUUID();

    if (url.pathname === '/healthz') {
      return new Response('ok', { status: 200 });
    }

    if (url.pathname === '/auth/me' && request.method === 'GET') {
      const user = await resolveUser(request, env);
      return jsonResponse({
        authenticated: user !== null,
        oauth_configured: Boolean(env.GITHUB_OAUTH_CLIENT_ID),
        user,
      });
    }

    if (url.pathname === '/auth/login' && request.method === 'GET') {
      if (!env.GITHUB_OAUTH_CLIENT_ID) {
        return new Response('GitHub OAuth is not configured', { status: 503 });
      }
      const redirectUri = `${env.PUBLIC_BASE_URL.replace(/\/$/, '')}/auth/callback`;
      const state = crypto.randomUUID();
      const ghUrl =
        `https://github.com/login/oauth/authorize` +
        `?client_id=${encodeURIComponent(env.GITHUB_OAUTH_CLIENT_ID)}` +
        `&redirect_uri=${encodeURIComponent(redirectUri)}` +
        `&scope=read:user` +
        `&state=${encodeURIComponent(state)}`;
      return Response.redirect(ghUrl, 302);
    }

    if (url.pathname === '/auth/callback' && request.method === 'GET') {
      const code = url.searchParams.get('code');
      if (!code) return new Response('Missing OAuth code', { status: 400 });

      const tokenResp = await fetch('https://github.com/login/oauth/access_token', {
        method: 'POST',
        headers: {
          Accept: 'application/json',
          'Content-Type': 'application/x-www-form-urlencoded',
          'User-Agent': 'aviary-2-edge-cloudflare/0.1',
        },
        body: new URLSearchParams({
          client_id: env.GITHUB_OAUTH_CLIENT_ID,
          client_secret: env.GITHUB_OAUTH_CLIENT_SECRET,
          code,
        }),
      });

      if (!tokenResp.ok) {
        return new Response('GitHub OAuth token exchange failed', { status: 502 });
      }
      const tokenJson = (await tokenResp.json()) as { access_token?: string };
      if (!tokenJson.access_token) {
        return new Response('GitHub OAuth returned no access token', { status: 502 });
      }

      const userResp = await fetch('https://api.github.com/user', {
        headers: {
          Accept: 'application/vnd.github+json',
          Authorization: `Bearer ${tokenJson.access_token}`,
          'User-Agent': 'aviary-2-edge-cloudflare/0.1',
        },
      });
      if (!userResp.ok) {
        return new Response('GitHub user lookup failed', { status: 502 });
      }
      const ghUser = (await userResp.json()) as {
        id: number;
        login: string;
        avatar_url?: string;
      };

      const allowed = (env.ALLOWED_GITHUB_LOGINS ?? '')
        .split(',')
        .map((s) => s.trim().toLowerCase())
        .filter(Boolean);
      if (allowed.length > 0 && !allowed.includes(ghUser.login.toLowerCase())) {
        return new Response('GitHub user is not allowlisted for this Aviary 2 deployment', {
          status: 403,
        });
      }

      const profile: UserProfile = {
        id: `github:${ghUser.id}`,
        login: ghUser.login,
        avatar_url: ghUser.avatar_url ?? null,
      };
      const signed = await signSession(profile, env.SESSION_SIGNING_SECRET);
      const cookie = `${SESSION_COOKIE}=${signed}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=604800`;

      return new Response(null, {
        status: 302,
        headers: {
          Location: '/',
          'Set-Cookie': cookie,
        },
      });
    }

    if (url.pathname === '/auth/logout' && request.method === 'POST') {
      return new Response(null, {
        status: 204,
        headers: {
          'Set-Cookie': `${SESSION_COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0`,
        },
      });
    }

    // Pass-through canonical Conversation Server API + SSE streams
    if (url.pathname.startsWith('/api/v1/')) {
      const user = await resolveUser(request, env);
      if (!user) {
        return jsonResponse(
          {
            category: 'policy_refusal',
            code: 'unauthenticated',
            message: 'Please sign in with GitHub',
            correlation_id: correlationId,
            retryable: false,
          },
          401,
        );
      }

      // Short-TTL (5s) bootstrap read cache at Cloudflare Edge
      const isBootstrap = request.method === 'GET' && url.pathname === '/api/v1/bootstrap';
      const cacheKey = new Request(
        `${url.origin}/__edge_cache/bootstrap/${encodeURIComponent(user.id)}`,
      );
      if (isBootstrap) {
        const cached = await caches.default.match(cacheKey);
        if (cached) {
          const hit = new Response(cached.body, cached);
          hit.headers.set('x-aviary-edge-cache', 'hit');
          hit.headers.set('x-correlation-id', correlationId);
          return hit;
        }
      }

      // Non-blocking warm hint to Orchestrator when opening a conversation
      const convMatch = /^\/api\/v1\/conversations\/([0-9a-f-]{36})$/i.exec(url.pathname);
      if (
        request.method === 'GET' &&
        convMatch &&
        env.ORIGIN_ORCHESTRATOR_URL &&
        env.AVIARY_INTERNAL_AUTH_SECRET
      ) {
        const hintUrl = `${env.ORIGIN_ORCHESTRATOR_URL.replace(/\/$/, '')}/internal/v1/warm-hints`;
        ctx.waitUntil(
          fetch(hintUrl, {
            method: 'POST',
            headers: {
              'content-type': 'application/json',
              'x-aviary-internal-auth': env.AVIARY_INTERNAL_AUTH_SECRET,
              'x-correlation-id': correlationId,
            },
            body: JSON.stringify({
              user_id: user.id,
              conversation_id: convMatch[1],
              harness: null,
            }),
          }).catch(() => undefined),
        );
      }

      // Strip ALL untrusted x-aviary-* headers and stamp verified identity
      const upstreamHeaders = new Headers();
      for (const [k, v] of request.headers.entries()) {
        const lower = k.toLowerCase();
        if (
          lower.startsWith('x-aviary-') ||
          lower === 'host' ||
          lower === 'cookie' ||
          lower === 'cf-connecting-ip' ||
          lower === 'content-length'
        ) {
          continue;
        }
        upstreamHeaders.set(k, v);
      }
      upstreamHeaders.set('x-correlation-id', correlationId);
      upstreamHeaders.set('x-aviary-user-id', user.id);
      upstreamHeaders.set('x-aviary-user-login', user.login);
      upstreamHeaders.set('x-aviary-user-avatar', user.avatar_url ?? '');
      upstreamHeaders.set('x-aviary-edge-auth', env.AVIARY_EDGE_AUTH_SECRET);

      const upstreamUrl = `${env.ORIGIN_SERVER_URL.replace(/\/$/, '')}${url.pathname}${url.search}`;
      const upstreamResp = await fetch(upstreamUrl, {
        method: request.method,
        headers: upstreamHeaders,
        body:
          request.method === 'GET' || request.method === 'HEAD' ? undefined : request.body,
      });

      const respHeaders = new Headers(upstreamResp.headers);
      respHeaders.set('x-correlation-id', correlationId);

      if (isBootstrap && upstreamResp.ok) {
        const bodyBytes = await upstreamResp.arrayBuffer();
        const toCache = new Response(bodyBytes, {
          status: 200,
          headers: {
            'content-type': 'application/json; charset=utf-8',
            'cache-control': 'public, max-age=5',
          },
        });
        ctx.waitUntil(caches.default.put(cacheKey, toCache));
        respHeaders.set('x-aviary-edge-cache', 'miss');
        return new Response(bodyBytes, { status: 200, headers: respHeaders });
      }

      return new Response(upstreamResp.body, {
        status: upstreamResp.status,
        headers: respHeaders,
      });
    }

    // All other paths fall through to Cloudflare Static Assets (Mission Control SPA)
    return env.ASSETS.fetch(request);
  },
};
