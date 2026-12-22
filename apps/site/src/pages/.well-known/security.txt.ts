import type { APIRoute } from 'astro';
import { SITE_URL, SUPPORT_EMAIL } from '../../lib/site';

/**
 * RFC 9116 Security Policy & Vulnerability Disclosure (`/.well-known/security.txt`)
 */
export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');

  const body = `# OarChat Security Disclosure Policy (RFC 9116)
Contact: mailto:${SUPPORT_EMAIL}
Expires: 2027-12-31T23:59:59.000Z
Preferred-Languages: en, zh
Canonical: ${origin}/.well-known/security.txt
Policy: ${origin}/security/
Hiring: ${origin}/docs/
`;

  return new Response(body, {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
};
