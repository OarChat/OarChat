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

const API_URL = (process.env.OARCHAT_PULSE_API_URL || process.env.PVUV_API_URL || '').trim().replace(/\/+$/, '');
const API_TOKEN = (process.env.OARCHAT_PULSE_TOKEN || process.env.PVUV_TOKEN || '').trim();
const DEFAULT_WORKSPACE_ID = (process.env.OARCHAT_WORKSPACE_ID || '').trim();

const SITE_ID_RE = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$/;
const UUID_RE = /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/;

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
        source: { type: 'string' },
        page: { type: 'string' },
        country: { type: 'string' },
        device: { type: 'string' },
      },
    },
  },
  {
    name: 'pulse_breakdown',
    description: 'Get top dimension breakdown (source, page, channel, country, device, browser, os, utm_campaign, event, ft_source).',
    inputSchema: {
      type: 'object',
      required: ['site_id', 'dimension'],
      properties: {
        site_id: { type: 'string' },
        dimension: { type: 'string' },
        period: { type: 'string', enum: ['today', '24h', '7d', '30d', '90d'], default: '7d' },
        limit: { type: 'integer', default: 15 },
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
        verdict: { type: 'string', enum: ['clean', 'suspect', 'bot', 'crawler'] },
        limit: { type: 'integer', default: 25 },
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
    throw new InvalidParamsError('Invalid site_id: must match ^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$');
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

async function pulseFetch(path, params = {}) {
  if (!API_URL || !API_TOKEN) {
    throw new Error('Missing OARCHAT_PULSE_API_URL (or PVUV_API_URL) / OARCHAT_PULSE_TOKEN (or PVUV_TOKEN)');
  }
  const url = new URL(API_URL + path);
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && String(v).trim() !== '') {
      url.searchParams.set(k, String(v));
    }
  }
  const res = await fetch(url, {
    method: 'GET',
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
        period: args.period || '7d',
        source: args.source,
        page: args.page,
        country: args.country,
        device: args.device,
      });
    }
    case 'pulse_breakdown': {
      const sid = validateSiteId(args.site_id);
      return pulseFetch(`/v1/analytics/sites/${encodeURIComponent(sid)}/breakdown`, {
        dimension: args.dimension || 'source',
        period: args.period || '7d',
        limit: args.limit || 15,
      });
    }
    case 'pulse_quality': {
      const sid = validateSiteId(args.site_id);
      return pulseFetch(`/v1/analytics/sites/${encodeURIComponent(sid)}/quality`, {
        period: args.period || '7d',
      });
    }
    case 'pulse_adguard': {
      const sid = validateSiteId(args.site_id);
      return pulseFetch(`/v1/analytics/sites/${encodeURIComponent(sid)}/adguard`);
    }
    case 'pulse_vitals': {
      const sid = validateSiteId(args.site_id);
      return pulseFetch(`/v1/analytics/sites/${encodeURIComponent(sid)}/vitals`, {
        period: args.period || '7d',
      });
    }
    case 'pulse_visitors': {
      const sid = validateSiteId(args.site_id);
      return pulseFetch(`/v1/analytics/sites/${encodeURIComponent(sid)}/visitors`, {
        verdict: args.verdict,
        limit: args.limit || 25,
      });
    }
    case 'pulse_ranking': {
      const ws = validateWorkspaceId(args.workspace_id);
      return pulseFetch(`/v1/workspaces/${encodeURIComponent(ws)}/analytics/ranking`, {
        period: args.period || '7d',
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
