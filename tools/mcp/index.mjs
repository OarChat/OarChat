#!/usr/bin/env node
/**
 * OarChat Pulse — Zero-Dependency Standalone MCP Server (stdio JSON-RPC 2.0)
 *
 * Compatible with pvuv.ai environment variables:
 *   OARCHAT_PULSE_API_URL (or PVUV_API_URL)  — e.g. https://app.oarchat.com
 *   OARCHAT_PULSE_TOKEN   (or PVUV_TOKEN)    — read-only `oca_live_*` API token
 *   OARCHAT_WORKSPACE_ID                     — workspace UUID (for site list & ranking)
 *
 * Strictly isolated outside `apps/` to preserve Pure Rust NSH design-guard invariants.
 */

import readline from 'node:readline';

const RAW_API_URL = (process.env.OARCHAT_PULSE_API_URL || process.env.PVUV_API_URL || '').trim();
const API_TOKEN = (process.env.OARCHAT_PULSE_TOKEN || process.env.PVUV_TOKEN || '').trim();
const DEFAULT_WORKSPACE_ID = (process.env.OARCHAT_WORKSPACE_ID || '').trim();

const SITE_ID_RE = /^[a-zA-Z0-9_-]{1,64}$/;
const UUID_RE = /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/;
const VALID_PERIODS = new Set(['today', '24h', '7d', '30d', '90d']);
const VALID_VERDICTS = new Set(['clean', 'suspect', 'bot', 'crawler']);
const VALID_DIMENSIONS = new Set([
  'source',
  'sources',
  'referrer',
  'page',
  'pages',
  'channel',
  'channels',
  'country',
  'countries',
  'region',
  'regions',
  'city',
  'cities',
  'device',
  'devices',
  'browser',
  'browsers',
  'os',
  'screen',
  'screens',
  'utm_source',
  'utm_campaign',
  'campaign',
  'campaigns',
  'utm_medium',
  'medium',
  'ft_source',
  'event',
  'events',
]);

const CROSS_FILTER_SCHEMA_PROPS = {
  source: { type: 'string' },
  page: { type: 'string' },
  country: { type: 'string' },
  region: { type: 'string' },
  city: { type: 'string' },
  device: { type: 'string' },
  browser: { type: 'string' },
  os: { type: 'string' },
  screen: { type: 'string' },
  channel: { type: 'string' },
  utm_source: { type: 'string' },
  utm_campaign: { type: 'string' },
  utm_medium: { type: 'string' },
  ft_source: { type: 'string' },
};

const TOOLS = [
  {
    name: 'pulse_list_sites',
    description: 'List OarChat Pulse sites in a workspace (with live online counts and today PV/clean ratio).',
    inputSchema: {
      type: 'object',
      properties: {
        workspace_id: { type: 'string', description: 'Workspace UUID (defaults to OARCHAT_WORKSPACE_ID)' },
      },
    },
  },
  {
    name: 'pulse_overview',
    description: 'Get clean UV, clean PV, human rate, risk rate, engaged bounce rate, clean depth, realtime online count, and series for a site.',
    inputSchema: {
      type: 'object',
      required: ['site_id'],
      properties: {
        site_id: { type: 'string' },
        period: { type: 'string', enum: ['today', '24h', '7d', '30d', '90d'], default: '7d' },
        ...CROSS_FILTER_SCHEMA_PROPS,
      },
    },
  },
  {
    name: 'pulse_breakdown',
    description: 'Get top dimension breakdown (source, page, channel, country, region, city, device, browser, os, screen, utm_source, utm_campaign, utm_medium, event, ft_source).',
    inputSchema: {
      type: 'object',
      required: ['site_id', 'dimension'],
      properties: {
        site_id: { type: 'string' },
        dimension: {
          type: 'string',
          enum: [
            'source',
            'page',
            'channel',
            'country',
            'region',
            'city',
            'device',
            'browser',
            'os',
            'screen',
            'utm_source',
            'utm_campaign',
            'utm_medium',
            'ft_source',
            'event',
          ],
        },
        period: { type: 'string', enum: ['today', '24h', '7d', '30d', '90d'], default: '7d' },
        limit: { type: 'integer', default: 15, minimum: 1, maximum: 50 },
        ...CROSS_FILTER_SCHEMA_PROPS,
      },
    },
  },
  {
    name: 'pulse_quality',
    description: 'Inspect 3-layer IVT traffic quality breakdown, triggered bot signals, verified crawlers, and edge HTML gap.',
    inputSchema: {
      type: 'object',
      required: ['site_id'],
      properties: {
        site_id: { type: 'string' },
        period: { type: 'string', enum: ['today', '24h', '7d', '30d', '90d'], default: '7d' },
      },
    },
  },
  {
    name: 'pulse_adguard',
    description: 'Inspect current AdGuard tier, shadow mode status, and estimated block rates across loose/balanced/strict tiers.',
    inputSchema: {
      type: 'object',
      required: ['site_id'],
      properties: {
        site_id: { type: 'string' },
        period: { type: 'string', enum: ['today', '24h', '7d', '30d', '90d'], default: '7d' },
      },
    },
  },
  {
    name: 'pulse_vitals',
    description: 'Get Core Web Vitals (P75 LCP, INP, CLS, FCP, TTFB) and slowest pages.',
    inputSchema: {
      type: 'object',
      required: ['site_id'],
      properties: {
        site_id: { type: 'string' },
        period: { type: 'string', enum: ['today', '24h', '7d', '30d', '90d'], default: '7d' },
      },
    },
  },
  {
    name: 'pulse_visitors',
    description: 'Inspect recent visitors ranked by IVT bot score (clean, suspect, bot, crawler).',
    inputSchema: {
      type: 'object',
      required: ['site_id'],
      properties: {
        site_id: { type: 'string' },
        period: { type: 'string', enum: ['today', '24h', '7d', '30d', '90d'], default: '7d' },
        verdict: { type: 'string', enum: ['clean', 'suspect', 'bot', 'crawler'] },
        limit: { type: 'integer', default: 25, minimum: 1, maximum: 100 },
      },
    },
  },
  {
    name: 'pulse_ranking',
    description: 'Compare multi-site external net clean traffic vs internal mutual referrals across a workspace.',
    inputSchema: {
      type: 'object',
      properties: {
        workspace_id: { type: 'string' },
        period: { type: 'string', enum: ['today', '24h', '7d', '30d', '90d'], default: '7d' },
      },
    },
  },
];

class InvalidParamsError extends Error {
  constructor(message) {
    super(message);
    this.code = -32602;
  }
}

function validateSiteId(raw) {
  const s = typeof raw === 'string' ? raw.trim() : '';
  if (!SITE_ID_RE.test(s)) {
    throw new InvalidParamsError('Invalid site_id: must match ^[a-zA-Z0-9_-]{1,64}$');
  }
  return s;
}

function validateWorkspaceId(raw) {
  const s = (typeof raw === 'string' && raw.trim() ? raw : DEFAULT_WORKSPACE_ID).trim();
  if (!UUID_RE.test(s)) {
    throw new InvalidParamsError('Invalid workspace_id: must be a valid UUID (or set OARCHAT_WORKSPACE_ID)');
  }
  return s;
}

function validatePeriod(raw) {
  if (raw === undefined || raw === null || String(raw).trim() === '') return '7d';
  const p = String(raw).trim().toLowerCase();
  if (!VALID_PERIODS.has(p)) {
    throw new InvalidParamsError('Invalid period: must be one of today, 24h, 7d, 30d, 90d');
  }
  return p;
}

function validateDimension(raw) {
  const d = typeof raw === 'string' && raw.trim() ? raw.trim().toLowerCase() : 'source';
  if (!VALID_DIMENSIONS.has(d)) {
    throw new InvalidParamsError(`Invalid dimension: ${d}`);
  }
  return d;
}

function validateLimit(raw, defaultVal, maxVal) {
  if (raw === undefined || raw === null) return defaultVal;
  let parsed;
  if (typeof raw === 'number') {
    if (!Number.isInteger(raw)) {
      throw new InvalidParamsError(`Invalid limit: must be an integer between 1 and ${maxVal}`);
    }
    parsed = raw;
  } else if (typeof raw === 'string' && /^-?\d+$/.test(raw.trim())) {
    parsed = Number.parseInt(raw.trim(), 10);
  } else {
    throw new InvalidParamsError(`Invalid limit: must be an integer between 1 and ${maxVal}`);
  }
  if (!Number.isSafeInteger(parsed) || parsed < 1 || parsed > maxVal) {
    throw new InvalidParamsError(`Invalid limit: must be an integer between 1 and ${maxVal}`);
  }
  return parsed;
}

function extractCrossFilters(args) {
  const out = {};
  for (const key of Object.keys(CROSS_FILTER_SCHEMA_PROPS)) {
    if (args[key] !== undefined && args[key] !== null && String(args[key]).trim() !== '') {
      out[key] = String(args[key]).trim();
    }
  }
  return out;
}

function resolveSafeApiUrl(rawBase, endpointPath) {
  let base;
  try {
    base = new URL(rawBase);
  } catch {
    throw new Error('Invalid OARCHAT_PULSE_API_URL: must be a valid http(s) URL');
  }
  if (base.protocol !== 'https:' && base.protocol !== 'http:') {
    throw new Error('Invalid OARCHAT_PULSE_API_URL protocol: only https:// or http:// are allowed');
  }
  base.search = '';
  base.hash = '';
  const basePath = base.pathname.replace(/\/+$/, '');
  const cleanEndpoint = endpointPath.startsWith('/') ? endpointPath : `/${endpointPath}`;
  base.pathname = `${basePath}${cleanEndpoint}`;
  return base;
}

async function pulseFetch(path, params = {}) {
  if (!RAW_API_URL || !API_TOKEN) {
    throw new Error('Missing OARCHAT_PULSE_API_URL (or PVUV_API_URL) / OARCHAT_PULSE_TOKEN (or PVUV_TOKEN)');
  }
  const url = resolveSafeApiUrl(RAW_API_URL, path);
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && String(v).trim() !== '') {
      url.searchParams.set(k, String(v));
    }
  }
  // `redirect: 'error'` prevents Authorization Bearer tokens from leaking across HTTP redirects.
  const res = await fetch(url, {
    method: 'GET',
    redirect: 'error',
    headers: {
      Authorization: `Bearer ${API_TOKEN}`,
      Accept: 'application/json',
    },
    signal: AbortSignal.timeout(15_000),
  });
  const text = await res.text();
  if (!res.ok) {
    throw new Error(`HTTP ${res.status}: ${text.slice(0, 300)}`);
  }
  try {
    return JSON.parse(text);
  } catch {
    throw new Error(`Invalid JSON response from server: ${text.slice(0, 200)}`);
  }
}

async function handleToolCall(name, rawArgs) {
  const args = rawArgs !== null && typeof rawArgs === 'object' && !Array.isArray(rawArgs) ? rawArgs : {};
  switch (name) {
    case 'pulse_list_sites': {
      const ws = validateWorkspaceId(args.workspace_id);
      return pulseFetch(`/v1/workspaces/${encodeURIComponent(ws)}/analytics/sites`);
    }
    case 'pulse_overview': {
      const sid = validateSiteId(args.site_id);
      return pulseFetch(`/v1/analytics/sites/${encodeURIComponent(sid)}/overview`, {
        period: validatePeriod(args.period),
        ...extractCrossFilters(args),
      });
    }
    case 'pulse_breakdown': {
      const sid = validateSiteId(args.site_id);
      const lim = validateLimit(args.limit, 15, 50);
      return pulseFetch(`/v1/analytics/sites/${encodeURIComponent(sid)}/breakdown`, {
        dimension: validateDimension(args.dimension),
        period: validatePeriod(args.period),
        limit: lim,
        ...extractCrossFilters(args),
      });
    }
    case 'pulse_quality': {
      const sid = validateSiteId(args.site_id);
      return pulseFetch(`/v1/analytics/sites/${encodeURIComponent(sid)}/quality`, {
        period: validatePeriod(args.period),
      });
    }
    case 'pulse_adguard': {
      const sid = validateSiteId(args.site_id);
      return pulseFetch(`/v1/analytics/sites/${encodeURIComponent(sid)}/adguard`, {
        period: validatePeriod(args.period),
      });
    }
    case 'pulse_vitals': {
      const sid = validateSiteId(args.site_id);
      return pulseFetch(`/v1/analytics/sites/${encodeURIComponent(sid)}/vitals`, {
        period: validatePeriod(args.period),
      });
    }
    case 'pulse_visitors': {
      const sid = validateSiteId(args.site_id);
      let verdict;
      if (args.verdict !== undefined && args.verdict !== null && String(args.verdict).trim() !== '') {
        verdict = String(args.verdict).trim().toLowerCase();
        if (!VALID_VERDICTS.has(verdict)) {
          throw new InvalidParamsError('Invalid verdict: must be clean, suspect, bot, or crawler');
        }
      }
      const lim = validateLimit(args.limit, 25, 100);
      return pulseFetch(`/v1/analytics/sites/${encodeURIComponent(sid)}/visitors`, {
        period: validatePeriod(args.period),
        verdict,
        limit: lim,
      });
    }
    case 'pulse_ranking': {
      const ws = validateWorkspaceId(args.workspace_id);
      return pulseFetch(`/v1/workspaces/${encodeURIComponent(ws)}/analytics/ranking`, {
        period: validatePeriod(args.period),
      });
    }
    default:
      throw new InvalidParamsError(`Unknown tool: ${String(name)}`);
  }
}

function send(msg) {
  process.stdout.write(JSON.stringify(msg) + '\n');
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on('line', async (line) => {
  try {
    const trimmed = line.trim();
    if (!trimmed) return;
    let req;
    try {
      req = JSON.parse(trimmed);
    } catch {
      send({ jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } });
      return;
    }
    if (req === null || typeof req !== 'object' || Array.isArray(req)) {
      send({ jsonrpc: '2.0', id: null, error: { code: -32600, message: 'Invalid Request' } });
      return;
    }
    const { id, method, params } = req;
    const isNotification = id === undefined;

    if (typeof method !== 'string') {
      if (!isNotification) {
        send({ jsonrpc: '2.0', id, error: { code: -32600, message: 'Invalid Request: missing method' } });
      }
      return;
    }
    if (isNotification) {
      // JSON-RPC 2.0 notifications MUST NOT receive a response.
      return;
    }

    if (method === 'ping') {
      send({ jsonrpc: '2.0', id, result: {} });
      return;
    }
    if (method === 'initialize') {
      send({
        jsonrpc: '2.0',
        id,
        result: {
          protocolVersion: '2024-11-05',
          capabilities: { tools: {} },
          serverInfo: { name: 'oarchat-pulse-mcp', version: '1.0.0' },
        },
      });
      return;
    }
    if (method === 'tools/list') {
      send({ jsonrpc: '2.0', id, result: { tools: TOOLS } });
      return;
    }
    if (method === 'tools/call') {
      try {
        const data = await handleToolCall(params?.name, params?.arguments);
        send({
          jsonrpc: '2.0',
          id,
          result: {
            content: [{ type: 'text', text: JSON.stringify(data, null, 2) }],
          },
        });
      } catch (err) {
        if (err instanceof InvalidParamsError) {
          send({ jsonrpc: '2.0', id, error: { code: err.code, message: err.message } });
        } else {
          send({
            jsonrpc: '2.0',
            id,
            result: {
              isError: true,
              content: [{ type: 'text', text: String(err?.message || err) }],
            },
          });
        }
      }
      return;
    }
    send({
      jsonrpc: '2.0',
      id,
      error: { code: -32601, message: `Method not found: ${method}` },
    });
  } catch (err) {
    process.stderr.write(`MCP fatal line error: ${String(err?.message || err)}\n`);
  }
});
