import type { APIRoute, GetStaticPaths } from 'astro';
import { buildAgentSkills } from '../../../../lib/agentSkills';
import { SITE_URL } from '../../../../lib/site';

export const getStaticPaths: GetStaticPaths = () => {
  const skills = buildAgentSkills(SITE_URL);
  return skills.map((s) => ({
    params: { skill: s.name },
  }));
};

export const GET: APIRoute = ({ params, site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const skills = buildAgentSkills(origin);
  const match = skills.find((s) => s.name === params.skill);
  if (!match) {
    return new Response('Skill not found\n', { status: 404 });
  }
  return new Response(match.markdown, {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
};
