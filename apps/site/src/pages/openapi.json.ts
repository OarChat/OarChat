import type { APIRoute } from 'astro';
import { SITE_LAST_MODIFIED, SITE_URL, SUPPORT_EMAIL } from '../lib/site';

/**
 * OpenAPI 3.1.0 Specification (`/openapi.json`)
 * Accurately documents OarChat's public AgentReady discovery endpoints AND real
 * self-hosted/cloud REST API v1 + SCIM 2.0 routes from `backend/src/api.rs`.
 */
export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');

  const spec = {
    openapi: '3.1.0',
    info: {
      title: 'OarChat Public Discovery & Workspace REST API',
      version: '1.0.10',
      summary: 'Machine-readable catalog endpoints and OarChat single-binary Rust/Axum Workspace REST API v1 & SCIM 2.0.',
      description:
        'Documents both the public static AgentReady knowledge endpoints on oarchat.com and the core REST v1, SSO/SAML 2.0, SCIM 2.0, Magic Link Guests, Waffo Billing, and Multi-Platform Migration endpoints exposed by `oarchat-server` (`backend/src/api.rs`).',
      contact: {
        name: 'OarChat Support & Engineering',
        email: SUPPORT_EMAIL,
        url: `${origin}/docs/`,
      },
      license: {
        name: 'AGPL-3.0-only',
        url: 'https://www.gnu.org/licenses/agpl-3.0.html',
      },
    },
    servers: [
      {
        url: origin,
        description: 'Official OarChat website & machine-readable discovery endpoints',
      },
      {
        url: 'https://{workspaceHost}',
        description: 'Self-hosted AGPLv3 ($0 forever) or Official Cloud OarChat server (default local port :8091)',
        variables: {
          workspaceHost: {
            default: 'chat.yourcompany.com',
            description: 'Hostname of your OarChat server instance',
          },
        },
      },
    ],
    tags: [
      { name: 'Agent Discovery', description: 'Public AgentReady static JSON, Markdown, and skill manifests.' },
      { name: 'Health', description: 'Server liveness, readiness, and Prometheus metrics.' },
      { name: 'Auth & Push', description: 'Password, OAuth, live demo sandbox, and VAPID / native mobile push.' },
      { name: 'Workspaces & Channels', description: 'Workspaces, channels, messages, threads, and full-text search.' },
      { name: 'Webhooks & Integrations', description: 'Incoming CI/CD webhooks and official 1-click integration templates.' },
      { name: 'External Guests', description: 'Single-channel and multi-channel Magic Link external guest access.' },
      { name: 'Enterprise SSO & SCIM', description: 'OIDC / SAML 2.0 SSO, SCIM 2.0 provisioning, and SIEM audit streaming.' },
      { name: 'Billing', description: 'Flat-rate workspace Waffo Pancake checkout and billing portal.' },
      { name: 'Migration & Portability', description: '6-platform lossless import (Slack, Mattermost, Zulip, Rocket.Chat, Discord, OarChat) and Zero-Peek Slack-compatible ZIP export.' },
    ],
    paths: {
      '/api/catalog.json': {
        get: {
          tags: ['Agent Discovery'],
          operationId: 'getProductCatalog',
          summary: 'Fetch structured OarChat 4-tier pricing ($0 Self-Hosted, $0 Cloud Free 5 GB, flat Cloud Team/Business), 2026 benchmarks, security, and 6-competitor facts as JSON',
          responses: {
            '200': {
              description: 'Structured JSON catalog of OarChat product facts',
              content: { 'application/json': { schema: { type: 'object' } } },
            },
          },
        },
      },
      '/.well-known/api-catalog': {
        get: {
          tags: ['Agent Discovery'],
          operationId: 'getApiCatalog',
          summary: 'RFC 9727 API Catalog linkset',
          responses: {
            '200': {
              description: 'RFC 9727 application/linkset+json document',
              content: { 'application/linkset+json': { schema: { type: 'object' } } },
            },
          },
        },
      },
      '/.well-known/agent-skills/index.json': {
        get: {
          tags: ['Agent Discovery'],
          operationId: 'getAgentSkillsIndex',
          summary: 'Agent Skills Discovery v0.2.0 index with SHA-256 digests',
          responses: {
            '200': {
              description: 'List of published OarChat SKILL.md workflows and SHA-256 digests',
              content: { 'application/json': { schema: { type: 'object' } } },
            },
          },
        },
      },
      '/healthz': {
        get: {
          tags: ['Health'],
          operationId: 'getHealth',
          summary: 'Liveness probe for oarchat-server',
          responses: { '200': { description: 'Server process is healthy' } },
        },
      },
      '/readyz': {
        get: {
          tags: ['Health'],
          operationId: 'getReadiness',
          summary: 'Readiness probe verifying PostgreSQL 16 connectivity',
          responses: { '200': { description: 'Server is ready to accept traffic' } },
        },
      },
      '/v1/auth/demo': {
        post: {
          tags: ['Auth & Push'],
          operationId: 'demoLogin',
          summary: 'Sign into an ephemeral demo sandbox workspace when DEMO_SANDBOX_MODE is enabled on the server',
          responses: { '200': { description: 'Sandbox session issued' } },
        },
      },
      '/v1/push/vapid-public-key': {
        get: {
          tags: ['Auth & Push'],
          operationId: 'getVapidPublicKey',
          summary: 'Fetch the server VAPID public key for free browser Web Push subscriptions',
          responses: { '200': { description: 'VAPID public key returned' } },
        },
      },
      '/v1/me/push_devices': {
        put: {
          tags: ['Auth & Push'],
          operationId: 'registerPushDevice',
          summary: 'Register an APNs, FCM, UnifiedPush, or browser Web Push device token',
          security: [{ bearerAuth: [] }],
          responses: { '200': { description: 'Push device registered' } },
        },
      },
      '/v1/workspaces': {
        get: {
          tags: ['Workspaces & Channels'],
          operationId: 'listWorkspaces',
          summary: 'List workspaces accessible to the authenticated user',
          security: [{ bearerAuth: [] }],
          responses: { '200': { description: 'List of workspaces' } },
        },
      },
      '/v1/workspaces/{workspace_id}/channels': {
        get: {
          tags: ['Workspaces & Channels'],
          operationId: 'listChannels',
          summary: 'List channels in a workspace',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'workspace_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '200': { description: 'Channel list with monotonic last_seq and unread counts' } },
        },
      },
      '/v1/channels/{channel_id}/messages': {
        get: {
          tags: ['Workspaces & Channels'],
          operationId: 'listMessages',
          summary: 'Paginate messages in a channel',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'channel_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '200': { description: 'Ordered channel messages' } },
        },
        post: {
          tags: ['Workspaces & Channels'],
          operationId: 'sendMessage',
          summary: 'Post a message to a channel',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'channel_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          requestBody: {
            required: true,
            content: {
              'application/json': {
                schema: {
                  type: 'object',
                  required: ['text'],
                  properties: {
                    text: { type: 'string', description: 'Message body (Markdown supported)' },
                    client_msg_id: { type: 'string', format: 'uuid', description: 'Idempotency key for offline outbox retries' },
                  },
                },
              },
            },
          },
          responses: { '201': { description: 'Created message with assigned monotonic seq' } },
        },
      },
      '/v1/hooks/{token}': {
        post: {
          tags: ['Webhooks & Integrations'],
          operationId: 'postIncomingWebhook',
          summary: 'Post a release, CI, or monitoring notification via Incoming Webhook',
          parameters: [{ name: 'token', in: 'path', required: true, schema: { type: 'string' } }],
          requestBody: {
            required: true,
            content: {
              'application/json': {
                schema: {
                  type: 'object',
                  required: ['text'],
                  properties: { text: { type: 'string' } },
                },
              },
            },
          },
          responses: { '200': { description: 'Webhook message accepted' } },
        },
      },
      '/v1/workspaces/{workspace_id}/integrations/templates': {
        get: {
          tags: ['Webhooks & Integrations'],
          operationId: 'listIntegrationTemplates',
          summary: 'List official 1-click integration templates (GitHub, GitLab, Linear, Sentry, /meet)',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'workspace_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '200': { description: 'Available integration templates' } },
        },
      },
      '/v1/workspaces/{workspace_id}/guests': {
        get: {
          tags: ['External Guests'],
          operationId: 'listWorkspaceGuests',
          summary: 'List single-channel and multi-channel external Magic Link guests in a workspace',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'workspace_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '200': { description: 'External guest list' } },
        },
        post: {
          tags: ['External Guests'],
          operationId: 'createWorkspaceGuest',
          summary: 'Invite an external client or contractor via passwordless Magic Link (zero per-seat fees)',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'workspace_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '201': { description: 'Guest invited and Magic Link issued' } },
        },
      },
      '/v1/auth/magic-link/redeem': {
        post: {
          tags: ['External Guests'],
          operationId: 'redeemGuestMagicLink',
          summary: 'Redeem a one-time external guest Magic Link token into a scoped session',
          responses: { '200': { description: 'Scoped guest session issued' } },
        },
      },
      '/v1/workspaces/{workspace_id}/sso': {
        get: {
          tags: ['Enterprise SSO & SCIM'],
          operationId: 'getWorkspaceSso',
          summary: 'Read workspace OIDC / SAML 2.0 SSO & white-label login configuration',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'workspace_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '200': { description: 'Workspace SSO settings' } },
        },
        put: {
          tags: ['Enterprise SSO & SCIM'],
          operationId: 'updateWorkspaceSso',
          summary: 'Configure OIDC or SAML 2.0 IdP settings (Google, Entra ID, Okta, Keycloak) on Cloud Business or Self-Hosted',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'workspace_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '200': { description: 'Updated SSO configuration' } },
        },
      },
      '/v1/auth/sso/discover': {
        get: {
          tags: ['Enterprise SSO & SCIM'],
          operationId: 'discoverWorkspaceSso',
          summary: 'Discover OIDC / SAML 2.0 login flow by workspace slug or email domain',
          responses: { '200': { description: 'Discovered SSO provider metadata' } },
        },
      },
      '/scim/v2/Users': {
        get: {
          tags: ['Enterprise SSO & SCIM'],
          operationId: 'scimListUsers',
          summary: 'SCIM 2.0 user directory listing for automated IdP sync (Okta / Entra ID)',
          security: [{ bearerAuth: [] }],
          responses: { '200': { description: 'SCIM 2.0 ListResponse of users' } },
        },
        post: {
          tags: ['Enterprise SSO & SCIM'],
          operationId: 'scimCreateUser',
          summary: 'Provision a workspace member via SCIM 2.0',
          security: [{ bearerAuth: [] }],
          responses: { '201': { description: 'Provisioned SCIM user resource' } },
        },
      },
      '/scim/v2/Groups': {
        get: {
          tags: ['Enterprise SSO & SCIM'],
          operationId: 'scimListGroups',
          summary: 'SCIM 2.0 group directory listing for channel-membership sync',
          security: [{ bearerAuth: [] }],
          responses: { '200': { description: 'SCIM 2.0 ListResponse of groups' } },
        },
      },
      '/v1/workspaces/{workspace_id}/audit_logs/stream': {
        get: {
          tags: ['Enterprise SSO & SCIM'],
          operationId: 'streamSiemAuditLogs',
          summary: 'Stream workspace security audit logs in NDJSON/JSON for SIEM ingestion (zero private DM bodies)',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'workspace_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '200': { description: 'Paginated SIEM audit log stream' } },
        },
      },
      '/v1/workspaces/{workspace_id}/billing': {
        get: {
          tags: ['Billing'],
          operationId: 'getWorkspaceBilling',
          summary: 'Inspect workspace plan tier, trial/grace lifecycle, storage usage, and available Waffo offers',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'workspace_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '200': { description: 'Workspace billing summary and entitlements' } },
        },
      },
      '/v1/workspaces/{workspace_id}/billing/checkout': {
        post: {
          tags: ['Billing'],
          operationId: 'createBillingCheckout',
          summary: 'Create a Waffo Pancake checkout session for Cloud Team, Cloud Business, storage add-ons, or the optional Push Relay Pack (.oar-license)',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'workspace_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '200': { description: 'Authenticated Waffo checkout session URL' } },
        },
      },
      '/v1/search': {
        get: {
          tags: ['Workspaces & Channels'],
          operationId: 'searchWorkspace',
          summary: 'Full-text PostgreSQL search across messages, threads, and files (no 90-day cutoff)',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'q', in: 'query', required: true, schema: { type: 'string' } },
            { name: 'workspace_id', in: 'query', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '200': { description: 'Matching messages and file results' } },
        },
      },
      '/v1/workspaces/{workspace_id}/imports/upload': {
        post: {
          tags: ['Migration & Portability'],
          operationId: 'uploadWorkspaceImportArchive',
          summary: 'Upload a Slack, Mattermost, Zulip, Rocket.Chat, DiscordChatExporter, or OarChat archive for lossless import',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'workspace_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '201': { description: 'Import job queued for dry-run preview and execution' } },
        },
      },
      '/v1/workspaces/{workspace_id}/exports': {
        post: {
          tags: ['Migration & Portability'],
          operationId: 'createWorkspaceExport',
          summary: 'Trigger a 1-click Slack-compatible ZIP workspace export (public & workspace channels plus DMs with unanimous participant consent under Zero-Peek privacy)',
          security: [{ bearerAuth: [] }],
          parameters: [
            { name: 'workspace_id', in: 'path', required: true, schema: { type: 'string', format: 'uuid' } },
          ],
          responses: { '201': { description: 'Export job created' } },
        },
      },
    },
    components: {
      securitySchemes: {
        bearerAuth: {
          type: 'http',
          scheme: 'bearer',
          bearerFormat: 'JWT',
          description: 'OarChat JWT access token issued via /v1/auth/login, OAuth, OIDC/SAML 2.0 SSO, or SCIM/SIEM bearer token.',
        },
      },
    },
    'x-updated': SITE_LAST_MODIFIED,
  };

  return new Response(JSON.stringify(spec, null, 2) + '\n', {
    headers: { 'Content-Type': 'application/openapi+json; charset=utf-8' },
  });
};
