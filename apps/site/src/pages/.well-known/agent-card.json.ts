import type { APIRoute } from 'astro';
import { GITHUB_URL, SITE_LAST_MODIFIED, SITE_URL, SUPPORT_EMAIL } from '../../lib/site';

/**
 * A2A (Agent-to-Agent) Protocol v1.0 Agent Card (`/.well-known/agent-card.json`)
 * Declares OarChat's machine-readable product knowledge, WebMCP tools, and public documentation interfaces.
 */
export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');

  const card = {
    name: 'OarChat Product & Deployment Agent Interface',
    description:
      'Machine-readable product catalog, 2026 desktop RAM/speed benchmarks, Slack/Teams/Discord TCO evaluator, Germany/EU GDPR security documentation, and self-hosting guides for OarChat (55 MB Pure Rust AGPLv3 open-source Slack alternative).',
    version: '1.2.0',
    updated: SITE_LAST_MODIFIED,
    documentationUrl: `${origin}/docs/`,
    provider: {
      organization: 'OarChat',
      url: origin,
      supportContact: SUPPORT_EMAIL,
      repositoryUrl: GITHUB_URL,
    },
    supportedInterfaces: [
      {
        url: `${origin}/api/catalog.json`,
        protocolBinding: 'REST',
        protocolVersion: '1.0',
      },
      {
        url: `${origin}/llms.txt`,
        protocolBinding: 'MARKDOWN',
        protocolVersion: '1.0',
      },
    ],
    capabilities: {
      streaming: false,
      pushNotifications: false,
      extendedAgentCard: false,
      webMcp: true,
      markdownNegotiation: true,
    },
    defaultInputModes: ['application/json', 'text/plain'],
    defaultOutputModes: ['application/json', 'text/markdown', 'text/plain'],
    skills: [
      {
        id: 'oarchat-tco-evaluator',
        name: 'Team Chat TCO & Slack SSO Tax Evaluator',
        description:
          'Computes annual and 3-year costs comparing Slack Pro/Business+, Microsoft Teams, and Mattermost against OarChat 4-tier flat pricing ($0 AGPLv3 Self-Hosted · $0 Cloud Free 5 GB · $288/yr Team · $948/yr Business).',
        tags: ['pricing', 'slack-alternative', 'tco-calculator', 'zero-sso-tax'],
        examples: [
          'Calculate annual savings for a 100-person team moving from Slack Business+ with SAML SSO to OarChat.',
          'How much does OarChat cost for 50 employees and 20 external clients?',
        ],
        inputModes: ['application/json'],
        outputModes: ['application/json', 'text/markdown'],
      },
      {
        id: 'oarchat-self-host',
        name: 'AGPLv3 Self-Hosting & Architecture Advisor',
        description:
          'Provides exact 5-minute 2-container Docker Compose setup (Rust + PostgreSQL 16), European VPS sizing ($14-$32/mo), 1,500 free/mo ID-Only mobile push relay, and optional $9/mo high-volume push relay pack.',
        tags: ['self-hosted', 'docker', 'postgresql', 'gdpr', 'agplv3'],
        examples: [
          'How do I self-host OarChat in 2 containers with official mobile push notifications?',
        ],
        inputModes: ['text/plain'],
        outputModes: ['text/markdown'],
      },
      {
        id: 'oarchat-migrate-slack',
        name: 'Lossless Slack History Migration Guide',
        description:
          'Walks teams through exporting Slack ZIP archives before the 90-day cutoff and importing channels, 1-level threads, reactions, and attachments into OarChat.',
        tags: ['slack-migration', '90-day-limit', 'data-portability', 'zero-lock-in'],
        examples: [
          'How do we migrate 150,000 Slack messages and files to OarChat without losing threads?',
        ],
        inputModes: ['text/plain'],
        outputModes: ['text/markdown'],
      },
    ],
  };

  return new Response(JSON.stringify(card, null, 2) + '\n', {
    headers: { 'Content-Type': 'application/json; charset=utf-8' },
  });
};
