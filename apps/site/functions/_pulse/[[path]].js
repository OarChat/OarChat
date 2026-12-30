/**
 * Cloudflare Pages Function: First-Party OarChat Pulse Reverse Proxy (`/_pulse/*`)
 *
 * Mirrors the recommended Caddy first-party reverse proxy:
 *   - Routes `https://oarchat.com/_pulse/*` -> `https://api.oarchat.com/_pulse/*`
 *   - Injects `X-Oar-Proxy-Token` from Cloudflare Pages encrypted secret `OARCHAT_PULSE_PROXY_TOKEN`
 *     (ONLY on ingest/verify requests, never on public static `/f.js` fetches)
 *   - Injects `X-Oar-Client-IP` (`CF-Connecting-IP`), `X-Oar-Client-HTTP-Version` (`request.cf.httpProtocol`),
 *     and `X-Oar-Client-Country` / `X-Oar-Client-Region` / `X-Oar-Client-City` (`request.cf`)
 *   - Strictly allowlists Pulse collection routes (`/f.js`, `/in`, `/v`, `/:site/in`, `/:site/v`)
 *     and strips caller-supplied cookies, auth headers, and spoofed proxy headers.
 */

const DEFAULT_PULSE_ORIGIN = 'https://api.oarchat.com';
const SITE_ID_RE = /^[a-zA-Z0-9_-]{1,64}$/;
const ISO_COUNTRY_RE = /^[A-Z]{2}$/;
const MAX_POST_BODY_BYTES = 64 * 1024;
const UPSTREAM_TIMEOUT_MS = 5000;

const FORWARDED_REQUEST_HEADERS = [
  'user-agent',
  'accept',
  'accept-language',
  'content-type',
  'origin',
  'referer',
  'purpose',
  'sec-purpose',
  'x-purpose',
  'x-moz',
  'sec-fetch-site',
  'sec-fetch-mode',
  'sec-fetch-dest',
  'sec-ch-ua',
  'sec-ch-ua-mobile',
  'sec-ch-ua-platform',
  'sec-ch-ua-platform-version',
  'sec-ch-ua-arch',
  'sec-ch-ua-model',
  'sec-ch-ua-full-version-list',
];

const CONDITIONAL_GET_HEADERS = ['if-none-match', 'if-modified-since'];

const FORWARDED_RESPONSE_HEADERS = [
  'content-type',
  'cache-control',
  'etag',
  'last-modified',
  'vary',
  'access-control-allow-origin',
  'access-control-allow-methods',
  'access-control-allow-headers',
  'access-control-max-age',
];

export function resolvePulseUpstreamPath(pathname, method) {
  const upper = (method || 'GET').toUpperCase();
  if (pathname === '/_pulse/f.js') {
    if (upper === 'GET' || upper === 'HEAD') return { path: '/_pulse/f.js', status: 200 };
    return { path: null, status: 405, allow: 'GET, HEAD' };
  }

  const isIngest =
    pathname === '/_pulse/in' ||
    pathname === '/_pulse/v' ||
    (() => {
      const m = /^\/_pulse\/([^/]+)\/(in|v)$/.exec(pathname);
      return Boolean(m && SITE_ID_RE.test(m[1]));
    })();

  if (isIngest) {
    if (upper === 'POST' || upper === 'OPTIONS') return { path: pathname, status: 200 };
    return { path: null, status: 405, allow: 'POST, OPTIONS' };
  }

  return { path: null, status: 404 };
}

export function normalizeClientHttpVersion(cf) {
  const raw = cf && typeof cf.httpProtocol === 'string' ? cf.httpProtocol.trim() : '';
  if (!raw || raw.length > 24) return 'HTTP/2.0';
  if (raw === 'HTTP/2') return 'HTTP/2.0';
  if (raw === 'HTTP/3') return 'HTTP/3.0';
  return raw;
}

export function normalizeGeoCountry(cf, headers) {
  const raw =
    (cf && typeof cf.country === 'string' && cf.country) ||
    (headers && typeof headers.get === 'function' && headers.get('CF-IPCountry')) ||
    '';
  const code = raw.trim().toUpperCase();
  if (!ISO_COUNTRY_RE.test(code) || code === 'XX' || code === 'T1' || code === 'ZZ') {
    return '';
  }
  return code;
}

export function encodeGeoHeaderValue(raw) {
  if (typeof raw !== 'string') return '';
  const cleaned = raw.replace(/[\x00-\x1F\x7F]+/g, ' ').replace(/\s+/g, ' ').trim();
  if (!cleaned || /^unknown$/i.test(cleaned) || /^xx$/i.test(cleaned) || cleaned === '-') {
    return '';
  }
  const clipped = Array.from(cleaned).slice(0, 96).join('');
  return clipped.replace(/[^\x20-\x7E]|%/gu, (ch) => {
    try {
      return encodeURIComponent(ch);
    } catch {
      return '';
    }
  });
}

export function buildPulseUpstreamHeaders(request, env, isScriptGet) {
  const out = new Headers();
  for (const name of FORWARDED_REQUEST_HEADERS) {
    const val = request.headers.get(name);
    if (val) out.set(name, val);
  }
  if (isScriptGet) {
    for (const name of CONDITIONAL_GET_HEADERS) {
      const val = request.headers.get(name);
      if (val) out.set(name, val);
    }
    return out;
  }

  const proxyToken =
    env && typeof env.OARCHAT_PULSE_PROXY_TOKEN === 'string'
      ? env.OARCHAT_PULSE_PROXY_TOKEN.trim()
      : '';
  if (proxyToken) {
    out.set('X-Oar-Proxy-Token', proxyToken);
  }

  const clientIp = (request.headers.get('CF-Connecting-IP') || '').trim();
  if (clientIp) {
    out.set('X-Oar-Client-IP', clientIp);
  }

  out.set('X-Oar-Client-HTTP-Version', normalizeClientHttpVersion(request.cf));

  const country = normalizeGeoCountry(request.cf, request.headers);
  if (country) {
    out.set('X-Oar-Client-Country', country);
  }
  const region = encodeGeoHeaderValue(request.cf && request.cf.region);
  if (region) {
    out.set('X-Oar-Client-Region', region);
  }
  const city = encodeGeoHeaderValue(request.cf && request.cf.city);
  if (city) {
    out.set('X-Oar-Client-City', city);
  }
  return out;
}

function payloadTooLargeResponse() {
  return new Response('payload_too_large', {
    status: 413,
    headers: {
      'Cache-Control': 'no-store',
      'X-Content-Type-Options': 'nosniff',
    },
  });
}

async function readBoundedRequestBody(request, maxBytes) {
  if (request.body == null) {
    return new Uint8Array(0);
  }
  const reader = request.body.getReader();
  const chunks = [];
  let totalBytes = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value || value.byteLength === 0) continue;
      const chunk =
        value instanceof Uint8Array
          ? value
          : new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
      totalBytes += chunk.byteLength;
      if (totalBytes > maxBytes) {
        await reader.cancel();
        return null;
      }
      chunks.push(chunk);
    }
  } finally {
    reader.releaseLock();
  }
  if (chunks.length === 0) return new Uint8Array(0);
  if (chunks.length === 1) return chunks[0];
  const merged = new Uint8Array(totalBytes);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return merged;
}

function failOpenVerifyResponse(originHeader) {
  const headers = new Headers({
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
    'X-Content-Type-Options': 'nosniff',
    'Access-Control-Allow-Origin': originHeader || '*',
    Vary: 'Origin',
  });
  return new Response(JSON.stringify({ ok: true, reason: 'proxy_fail_open' }), {
    status: 200,
    headers,
  });
}

export async function onRequest(context) {
  const { request, env } = context;
  const method = request.method.toUpperCase();
  const url = new URL(request.url);
  const resolved = resolvePulseUpstreamPath(url.pathname, method);

  if (!resolved.path) {
    const headers = new Headers({
      'Cache-Control': 'no-store',
      'X-Content-Type-Options': 'nosniff',
    });
    if (resolved.allow) headers.set('Allow', resolved.allow);
    return new Response(null, { status: resolved.status, headers });
  }

  const originHeader = (request.headers.get('origin') || '').trim();
  const isScriptGet = resolved.path === '/_pulse/f.js';
  const isVerifyEndpoint =
    method === 'POST' &&
    (resolved.path === '/_pulse/v' || /^\/_pulse\/[^/]+\/v$/.test(resolved.path));

  const init = {
    method,
    headers: buildPulseUpstreamHeaders(request, env, isScriptGet),
    redirect: 'manual',
  };

  if (method === 'POST') {
    const declaredLen = parseInt(request.headers.get('content-length') || '0', 10);
    if (Number.isFinite(declaredLen) && declaredLen > MAX_POST_BODY_BYTES) {
      await request.body?.cancel?.();
      return payloadTooLargeResponse();
    }
    const bodyBuf = await readBoundedRequestBody(request, MAX_POST_BODY_BYTES);
    if (bodyBuf === null) {
      return payloadTooLargeResponse();
    }
    init.body = bodyBuf;
  }

  const origin = (
    env && typeof env.OARCHAT_PULSE_ORIGIN === 'string' && env.OARCHAT_PULSE_ORIGIN.trim()
      ? env.OARCHAT_PULSE_ORIGIN.trim()
      : DEFAULT_PULSE_ORIGIN
  ).replace(/\/+$/, '');
  const upstreamUrl = `${origin}${resolved.path}`;

  if (typeof AbortSignal !== 'undefined' && typeof AbortSignal.timeout === 'function') {
    init.signal = AbortSignal.timeout(UPSTREAM_TIMEOUT_MS);
  }

  const fetchImpl = (env && env.__PULSE_FETCH) || fetch;
  let upstreamRes;
  try {
    upstreamRes = await fetchImpl(upstreamUrl, init);
  } catch {
    if (isVerifyEndpoint) {
      return failOpenVerifyResponse(originHeader);
    }
    return new Response('upstream_unavailable', {
      status: 502,
      headers: {
        'Cache-Control': 'no-store',
        'X-Content-Type-Options': 'nosniff',
      },
    });
  }

  if (isVerifyEndpoint && upstreamRes.status >= 500) {
    await upstreamRes.body?.cancel?.();
    return failOpenVerifyResponse(originHeader);
  }

  const respHeaders = new Headers();
  for (const name of FORWARDED_RESPONSE_HEADERS) {
    const val = upstreamRes.headers.get(name);
    if (val) respHeaders.set(name, val);
  }
  respHeaders.set('X-Content-Type-Options', 'nosniff');
  if (!isScriptGet || (upstreamRes.status !== 200 && upstreamRes.status !== 304)) {
    respHeaders.set('Cache-Control', 'no-store');
  }

  if (method === 'HEAD') {
    await upstreamRes.body?.cancel?.();
  }

  return new Response(method === 'HEAD' ? null : upstreamRes.body, {
    status: upstreamRes.status,
    headers: respHeaders,
  });
}
