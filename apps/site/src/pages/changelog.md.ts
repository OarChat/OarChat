import type { APIRoute } from 'astro';
import { renderChangelogMarkdown } from '../data/changelog';
import { SITE_URL } from '../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  return new Response(renderChangelogMarkdown(origin), {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
};
