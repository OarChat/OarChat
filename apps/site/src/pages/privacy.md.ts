import type { APIRoute } from 'astro';
import { renderLegalMarkdown } from '../data/legal';
import { SITE_URL } from '../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  return new Response(renderLegalMarkdown('privacy', origin), {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
};
