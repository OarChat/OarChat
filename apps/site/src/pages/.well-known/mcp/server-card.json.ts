import type { APIRoute } from 'astro';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../../lib/site';

/**
 * MCP Server Card (`/.well-known/mcp/server-card.json`)
 * Declares OarChat's browser-native WebMCP tools and machine-readable static resources
 * cleanly and truthfully (zero unimplemented remote endpoints).
 */
export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');

  const card = {
    $schema: 'https://static.modelcontextprotocol.io/schemas/v1/server-card.schema.json',
    version: '1.2',
    protocolVersion: '2025-06-18',
    name: 'com.oarchat/site-tools',
    title: 'OarChat WebMCP & Machine Knowledge Card',
    description:
      'Browser-native WebMCP tools (calculate_slack_savings, get_oarchat_benchmarks, get_oarchat_pricing, open_cloud_workspace_signup) plus structured Markdown and JSON knowledge resources for OarChat.',
    websiteUrl: `${origin}/`,
    updated: SITE_LAST_MODIFIED,
    serverInfo: {
      name: 'com.oarchat/site-tools',
      title: 'OarChat WebMCP & Machine Knowledge Card',
      version: '1.2.0',
      description:
        'Provides live TCO calculation, reproducible 2026 desktop RAM benchmarks, 4-tier flat pricing ($0 Self-Hosted, $0 Cloud Free 5 GB, flat Cloud Team/Business), Germany/EU GDPR specs, and Slack migration skills.',
      websiteUrl: `${origin}/docs/`,
    },
    transport: {
      type: 'webmcp',
      url: `${origin}/`,
      description:
        'Browser-native tools registered via document.modelContext / navigator.modelContext on every public page of oarchat.com; static machine resources available over HTTPS GET.',
    },
    capabilities: {
      tools: true,
      resources: true,
      prompts: false,
    },
    tools: [
      {
        name: 'calculate_slack_savings',
        description:
          'Calculate annual and 3-year team chat savings comparing Slack Pro, Slack Business+ (SSO Tax), or Mattermost Pro against OarChat $0 AGPLv3 Self-Hosted, permanent $0 Cloud Free (5 GB), and flat Cloud ($288/yr Team, $948/yr Business).',
      },
      {
        name: 'get_oarchat_benchmarks',
        description:
          'Return reproducible 2026 desktop RAM, cold start, and channel-switch benchmarks comparing OarChat (55 MB Pure Rust) vs Slack, Microsoft Teams, Rocket.Chat, Mattermost, and Zulip.',
      },
      {
        name: 'get_oarchat_pricing',
        description:
          'Return OarChat 4-tier flat pricing: Self-Hosted AGPLv3 ($0 forever, 1,500 free/mo push relay, optional $9/mo pack), Cloud Free ($0/mo forever, 5 GB EU R2, Desktop & Web alerts), Cloud Team ($288/yr or $29/mo, Founding 100 $199/yr, native iOS/Android push), Cloud Business ($948/yr or $99/mo, SSO/SCIM/SIEM). Net USD excl. VAT/GST.',
      },
      {
        name: 'open_cloud_workspace_signup',
        description:
          'Open the accessible OarChat Cloud Workspace creation dialog (Cloud Free $0 forever or Cloud Team/Business) and optionally pre-fill email, workspace name, and deployment mode for human confirmation.',
      },
    ],
    resources: [
      { uri: `${origin}/llms.txt`, name: 'LLMs Index', mimeType: 'text/plain' },
      { uri: `${origin}/llms-full.txt`, name: 'Complete Markdown Reference', mimeType: 'text/plain' },
      { uri: `${origin}/api/catalog.json`, name: 'Structured Product & Benchmark JSON', mimeType: 'application/json' },
      { uri: `${origin}/openapi.json`, name: 'OarChat REST API OpenAPI 3.1 Spec', mimeType: 'application/openapi+json' },
      { uri: `${origin}/.well-known/agent-skills/index.json`, name: 'Agent Skills Discovery Index', mimeType: 'application/json' },
    ],
  };

  return new Response(JSON.stringify(card, null, 2) + '\n', {
    headers: { 'Content-Type': 'application/json; charset=utf-8' },
  });
};
