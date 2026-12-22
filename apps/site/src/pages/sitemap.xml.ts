import type { APIRoute } from 'astro';
import {
  PUBLIC_BASE_ROUTES,
  SITE_LAST_MODIFIED,
  SITE_URL,
  getAlternateUrls,
  localizePath,
} from '../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');

  const entries: string[] = [];
  for (const basePath of PUBLIC_BASE_ROUTES) {
    const alternates = getAlternateUrls(basePath, origin);
    const altXml = alternates
      .map((a) => `    <xhtml:link rel="alternate" hreflang="${a.hreflang}" href="${a.href}" />`)
      .join('\n');

    for (const locale of ['en', 'zh'] as const) {
      const loc = new URL(localizePath(basePath, locale), origin).toString();
      entries.push(
        `  <url>\n    <loc>${loc}</loc>\n    <lastmod>${SITE_LAST_MODIFIED}</lastmod>\n${altXml}\n  </url>`,
      );
    }
  }

  const xml =
    `<?xml version="1.0" encoding="UTF-8"?>\n` +
    `<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:xhtml="http://www.w3.org/1999/xhtml">\n` +
    `${entries.join('\n')}\n` +
    `</urlset>\n`;

  return new Response(xml, {
    headers: { 'Content-Type': 'application/xml; charset=utf-8' },
  });
};
