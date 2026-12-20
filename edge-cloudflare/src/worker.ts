/// <reference types="@cloudflare/workers-types" />

/**
 * Aviary 2 — Role 1: Thin Client Edge on Cloudflare Workers (aviary.deyaochen.com)
 *
 * Strictly obeys the Thin-Edge rule:
 * - Serves the static Mission Control React SPA globally close to users
 * - Terminates end-user auth via Cloudflare Access (`Cf-Access-Jwt-Assertion` RS256 JWKS verification)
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
  CF_ACCESS_TEAM_DOMAIN?: string;
  CF_ACCESS_AUD?: string;
  AVIARY_EDGE_AUTH_SECRET: string;
  AVIARY_INTERNAL_AUTH_SECRET?: string;
}

interface UserProfile {
  id: string;
  login: string;
  avatar_url: string | null;
}

interface AccessJwtClaims {
  aud: string[] | string;
  email?: string;
  sub?: string;
  exp: number;
  iss?: string;
}

interface JwkCertsResponse {
  keys: Array<JsonWebKey & { kid?: string; alg?: string }>;
}

const textDecoder = new TextDecoder();
const textEncoder = new TextEncoder();

// In-isolate JWKS cache for Cloudflare Access public signing keys
let cachedJwks: { fetchedAt: number; keys: Map<string, CryptoKey> } | null = null;

function base64UrlDecode(str: string): Uint8Array {
  const pad = str.length % 4 === 0 ? '' : '='.repeat(4 - (str.length % 4));
  const b64 = str.replace(/-/g, '+').replace(/_/g, '/') + pad;
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

async function getAccessPublicKey(teamDomain: string, kid: string): Promise<CryptoKey | null> {
  const now = Date.now();
  if (cachedJwks && now - cachedJwks.fetchedAt < 300_000) {
    const hit = cachedJwks.keys.get(kid);
    if (hit) return hit;
  }

  const host = teamDomain.replace(/^https?:\/\//, '').replace(/\/$/, '');
  const resp = await fetch(`https://${host}/cdn-cgi/access/certs`);
  if (!resp.ok) return null;
  const body = (await resp.json()) as JwkCertsResponse;
  const map = new Map<string, CryptoKey>();
  for (const jwk of body.keys ?? []) {
    if (!jwk.kid) continue;
    try {
      const key = await crypto.subtle.importKey(
        'jwk',
        jwk,
        { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' },
        false,
        ['verify'],
      );
      map.set(jwk.kid, key);
    } catch {
      // skip non-RSA keys
    }
  }
  cachedJwks = { fetchedAt: now, keys: map };
  return map.get(kid) ?? null;
}

async function verifyCloudflareAccessJwt(
  jwt: string,
  teamDomain: string,
  expectedAud: string,
): Promise<UserProfile | null> {
  const parts = jwt.split('.');
  if (parts.length !== 3) return null;
  const [headerB64, payloadB64, sigB64] = parts;
  try {
    const header = JSON.parse(textDecoder.decode(base64UrlDecode(headerB64))) as {
      alg?: string;
      kid?: string;
    };
    if (header.alg !== 'RS256' || !header.kid) return null;

    const key = await getAccessPublicKey(teamDomain, header.kid);
    if (!key) return null;

    const valid = await crypto.subtle.verify(
      'RSASSA-PKCS1-v1_5',
      key,
      base64UrlDecode(sigB64),
      textEncoder.encode(`${headerB64}.${payloadB64}`),
    );
    if (!valid) return null;

    const claims = JSON.parse(
      textDecoder.decode(base64UrlDecode(payloadB64)),
    ) as AccessJwtClaims;

    if (claims.exp < Math.floor(Date.now() / 1000)) return null;

    const audList = Array.isArray(claims.aud) ? claims.aud : [claims.aud];
    if (!audList.includes(expectedAud)) return null;

    const email = claims.email ?? claims.sub ?? 'user';
    const login = email.includes('@') ? email.split('@')[0] : email;
    return {
      id: `cf:${claims.sub ?? email}`,
      login,
      avatar_url: null,
    };
  } catch {
    return null;
  }
}

async function resolveUser(request: Request, env: Env): Promise<UserProfile | null> {
  const jwt = request.headers.get('cf-access-jwt-assertion');
  if (!jwt) return null;

  if (env.CF_ACCESS_TEAM_DOMAIN && env.CF_ACCESS_AUD) {
    return verifyCloudflareAccessJwt(jwt, env.CF_ACCESS_TEAM_DOMAIN, env.CF_ACCESS_AUD);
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
        oauth_configured: Boolean(env.CF_ACCESS_TEAM_DOMAIN && env.CF_ACCESS_AUD),
        auth_provider: 'cloudflare_access',
        user,
      });
    }

    if (url.pathname === '/auth/login' && request.method === 'GET') {
      // Cloudflare Access intercepts protected routes automatically at the edge
      return Response.redirect(`${env.PUBLIC_BASE_URL.replace(/\/$/, '')}/`, 302);
    }

    if (url.pathname === '/auth/logout' && request.method === 'POST') {
      return jsonResponse({ logout_url: '/cdn-cgi/access/logout' }, 200);
    }

    // Pass-through canonical Conversation Server API + SSE streams
    if (url.pathname.startsWith('/api/v1/')) {
      const user = await resolveUser(request, env);
      if (!user) {
        return jsonResponse(
          {
            category: 'policy_refusal',
            code: 'unauthenticated',
            message: 'Cloudflare Access authentication required',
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
          lower === 'cf-access-jwt-assertion' ||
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
