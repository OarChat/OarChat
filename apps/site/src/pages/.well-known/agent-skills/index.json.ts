import type { APIRoute } from 'astro';
import { buildAgentSkills, sha256Digest } from '../../../lib/agentSkills';
import { SITE_URL } from '../../../lib/site';

/**
 * Agent Skills Discovery Index v0.2.0 (`/.well-known/agent-skills/index.json`)
 * SHA-256 digests are computed at build time from the exact SKILL.md bytes.
 */
export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const skills = buildAgentSkills(origin);

  const indexPayload = {
    $schema: 'https://schemas.agentskills.io/discovery/0.2.0/schema.json',
    skills: skills.map((s) => ({
      name: s.name,
      type: 'skill-md',
      description: s.description,
      url: `/.well-known/agent-skills/${s.name}/SKILL.md`,
      digest: sha256Digest(s.markdown),
    })),
  };

  return new Response(JSON.stringify(indexPayload, null, 2) + '\n', {
    headers: { 'Content-Type': 'application/json; charset=utf-8' },
  });
};
