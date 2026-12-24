import type { APIRoute } from 'astro';
import { renderGuidePlaybookMarkdown } from '../../data/guidePlaybooks';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  return new Response(
    renderGuidePlaybookMarkdown('slack-alternatives-for-nonprofits', origin, SITE_LAST_MODIFIED),
    { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } },
  );
};
