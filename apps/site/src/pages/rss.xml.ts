import type { APIRoute } from 'astro';
import { CHANGELOG_DATA } from '../data/changelog';
import { SITE_NAME, SITE_URL, SUPPORT_EMAIL } from '../lib/site';

function escapeXml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const data = CHANGELOG_DATA.en;
  const lastBuild = data.entries[0]?.rfc822Date ?? 'Sun, 20 Dec 2026 09:00:00 GMT';

  const items = data.entries
    .map((entry) => {
      const link = `${origin}/changelog/#${entry.id}`;
      const body = `${entry.summary}\n\nHighlights:\n${entry.highlights.map((h) => `- ${h}`).join('\n')}`;
      return [
        '    <item>',
        `      <title>${escapeXml(`${entry.version} — ${entry.title}`)}</title>`,
        `      <link>${escapeXml(link)}</link>`,
        `      <guid isPermaLink="true">${escapeXml(link)}</guid>`,
        `      <pubDate>${escapeXml(entry.rfc822Date)}</pubDate>`,
        `      <category>${escapeXml(entry.category)}</category>`,
        `      <description>${escapeXml(body)}</description>`,
        '    </item>',
      ].join('\n');
    })
    .join('\n');

  const xml = `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:atom="http://www.w3.org/2005/Atom">
  <channel>
    <title>${escapeXml(`${SITE_NAME} Changelog & Releases`)}</title>
    <link>${escapeXml(`${origin}/changelog/`)}</link>
    <atom:link href="${escapeXml(`${origin}/rss.xml`)}" rel="self" type="application/rss+xml" />
    <description>${escapeXml(data.description)}</description>
    <language>en</language>
    <managingEditor>${escapeXml(`${SUPPORT_EMAIL} (${SITE_NAME})`)}</managingEditor>
    <lastBuildDate>${escapeXml(lastBuild)}</lastBuildDate>
${items}
  </channel>
</rss>
`;

  return new Response(xml, {
    headers: { 'Content-Type': 'application/rss+xml; charset=utf-8' },
  });
};
