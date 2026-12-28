import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import http from 'node:http';
import path from 'node:path';
import readline from 'node:readline';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const MCP_ENTRYPOINT = path.join(__dirname, 'index.mjs');

async function withMcpHarness(fn) {
  const requests = [];
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1');
    requests.push({
      pathname: url.pathname,
      searchParams: Object.fromEntries(url.searchParams.entries()),
      auth: req.headers.authorization,
    });
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ ok: true, pathname: url.pathname, params: Object.fromEntries(url.searchParams.entries()) }));
  });

  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();

  const child = spawn(process.execPath, [MCP_ENTRYPOINT], {
    env: {
      ...process.env,
      OARCHAT_PULSE_API_URL: `http://127.0.0.1:${port}`,
      OARCHAT_PULSE_TOKEN: 'oca_live_test_token',
      OARCHAT_WORKSPACE_ID: '00000000-0000-4000-8000-000000000001',
    },
    stdio: ['pipe', 'pipe', 'pipe'],
  });

  const rl = readline.createInterface({ input: child.stdout });
  const pending = new Map();
  rl.on('line', (line) => {
    const msg = JSON.parse(line);
    const waiter = pending.get(msg.id);
    if (waiter) {
      pending.delete(msg.id);
      waiter(msg);
    }
  });

  let nextId = 1;
  const rpc = (method, params) =>
    new Promise((resolve, reject) => {
      const id = nextId++;
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`RPC timeout for ${method}`));
      }, 5000);
      pending.set(id, (msg) => {
        clearTimeout(timer);
        resolve(msg);
      });
      child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
    });

  try {
    await fn({ rpc, requests });
  } finally {
    rl.close();
    child.stdin.end();
    child.kill();
    await new Promise((resolve) => server.close(resolve));
  }
}

test('pulse_visitors schema includes period and forwards period query param', async () => {
  await withMcpHarness(async ({ rpc, requests }) => {
    const listRes = await rpc('tools/list');
    const visitorsTool = listRes.result.tools.find((t) => t.name === 'pulse_visitors');
    assert.ok(visitorsTool, 'pulse_visitors tool must be listed');
    assert.deepEqual(visitorsTool.inputSchema.properties.period, {
      type: 'string',
      enum: ['today', '24h', '7d', '30d', '90d'],
      default: '7d',
    });

    const defaultRes = await rpc('tools/call', {
      name: 'pulse_visitors',
      arguments: { site_id: 'site_1' },
    });
    assert.equal(defaultRes.error, undefined);
    assert.equal(requests.at(-1).pathname, '/v1/analytics/sites/site_1/visitors');
    assert.deepEqual(requests.at(-1).searchParams, { period: '7d', limit: '25' });

    const explicitRes = await rpc('tools/call', {
      name: 'pulse_visitors',
      arguments: { site_id: 'site_1', period: '30d', verdict: 'bot', limit: 40 },
    });
    assert.equal(explicitRes.error, undefined);
    assert.deepEqual(requests.at(-1).searchParams, { period: '30d', verdict: 'bot', limit: '40' });

    const badPeriod = await rpc('tools/call', {
      name: 'pulse_visitors',
      arguments: { site_id: 'site_1', period: '365d' },
    });
    assert.equal(badPeriod.error?.code, -32602);
  });
});

test('pulse_breakdown and pulse_visitors validate limit strictly', async () => {
  await withMcpHarness(async ({ rpc, requests }) => {
    // Valid defaults & integer / integer-string limits
    const defBreakdown = await rpc('tools/call', {
      name: 'pulse_breakdown',
      arguments: { site_id: 'site_1', dimension: 'page' },
    });
    assert.equal(defBreakdown.error, undefined);
    assert.equal(requests.at(-1).searchParams.limit, '15');

    const strBreakdown = await rpc('tools/call', {
      name: 'pulse_breakdown',
      arguments: { site_id: 'site_1', dimension: 'page', limit: '50' },
    });
    assert.equal(strBreakdown.error, undefined);
    assert.equal(requests.at(-1).searchParams.limit, '50');

    const nullVisitors = await rpc('tools/call', {
      name: 'pulse_visitors',
      arguments: { site_id: 'site_1', limit: null },
    });
    assert.equal(nullVisitors.error, undefined);
    assert.equal(requests.at(-1).searchParams.limit, '25');

    const countBefore = requests.length;

    for (const badLimit of [0, -5, 1.5, 'abc', '', '15px', '0', '-1', 51, '51', true, {}]) {
      const res = await rpc('tools/call', {
        name: 'pulse_breakdown',
        arguments: { site_id: 'site_1', dimension: 'page', limit: badLimit },
      });
      assert.equal(
        res.error?.code,
        -32602,
        `pulse_breakdown must reject invalid limit ${JSON.stringify(badLimit)}`,
      );
    }

    for (const badLimit of [0, -5, 1.5, 'abc', '', 101, '101', false]) {
      const res = await rpc('tools/call', {
        name: 'pulse_visitors',
        arguments: { site_id: 'site_1', limit: badLimit },
      });
      assert.equal(
        res.error?.code,
        -32602,
        `pulse_visitors must reject invalid limit ${JSON.stringify(badLimit)}`,
      );
    }

    assert.equal(requests.length, countBefore, 'invalid limit calls must not hit upstream');
  });
});
