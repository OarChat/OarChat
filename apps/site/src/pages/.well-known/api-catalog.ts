import type { APIRoute } from 'astro';
import { SITE_URL } from '../../lib/site';

/**
 * RFC 9727 API Catalog (`/.well-known/api-catalog`)
 * Media type: application/linkset+json; profile="https://www.rfc-editor.org/info/rfc9727"
 */
export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');

  const catalog = {
    linkset: [
      {
        anchor: `${origin}/v1`,
        'service-desc': [
          {
            href: `${origin}/openapi.json`,
            type: 'application/openapi+json',
          },
        ],
        'service-doc': [
          {
            href: `${origin}/docs/`,
            type: 'text/html',
          },
          {
            href: `${origin}/docs/index.md`,
            type: 'text/markdown',
          },
        ],
        status: [
          {
            href: `${origin}/healthz`,
            type: 'application/json',
          },
        ],
      },
      {
        anchor: `${origin}/api/catalog.json`,
        'service-desc': [
          {
            href: `${origin}/openapi.json`,
            type: 'application/openapi+json',
          },
        ],
        'service-doc': [
          {
            href: `${origin}/llms.txt`,
            type: 'text/plain',
          },
          {
            href: `${origin}/llms-full.txt`,
            type: 'text/plain',
          },
        ],
      },
      {
        anchor: `${origin}/.well-known/agent-skills/index.json`,
        'service-doc': [
          {
            href: `${origin}/.well-known/agent-card.json`,
            type: 'application/json',
          },
          {
            href: `${origin}/.well-known/mcp/server-card.json`,
            type: 'application/json',
          },
        ],
      },
    ],
  };

  return new Response(JSON.stringify(catalog, null, 2) + '\n', {
    headers: {
      'Content-Type': 'application/linkset+json; profile="https://www.rfc-editor.org/info/rfc9727"; charset=utf-8',
    },
  });
};
