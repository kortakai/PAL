import type { LauncherNewsItem, NewsFeedId } from './types';

export const COMMUNITY_ANNOUNCEMENTS_URL = 'https://community.aethro.net/play/forums/announcements';
const THREAD_URL = /^https:\/\/community\.aethro\.net\/play\/forums\/threads\/[a-zA-Z0-9_-]+$/;

type AnnouncementRow = { title: string; url: string; summary: string; publishedAt: string; categories: string[] };

export function matchesNewsFeed(item: LauncherNewsItem, feedId: NewsFeedId): boolean {
  return item.feedId === feedId || (item.feedIds?.includes(feedId) ?? false);
}

function categoriesFor(row: AnnouncementRow): NewsFeedId[] {
  const text = [...row.categories, row.title].join(' ').replace(/[-_]/g, ' ').toLowerCase();
  const ids: NewsFeedId[] = [];
  if (/\breforged\b/.test(text)) ids.push('aethro-reforged');
  if (/\b(?:aethro online|kalismor)\b/.test(text)) ids.push('aethro-online');
  if (/\bdominion\b/.test(text)) ids.push('dominion');
  if (/\b(?:launcher|pal)\b/.test(text)) ids.push('play-aethro-launcher');
  return ids.length ? ids : ['play-aethro-launcher'];
}

export function normalizeCommunityAnnouncements(rows: AnnouncementRow[]): LauncherNewsItem[] {
  const seen = new Set<string>();
  const result: LauncherNewsItem[] = [];
  // Preserve the board's ordering (including pinned announcements). Never
  // manufacture a publication date when the upstream board omits one.
  for (const row of rows) {
    const url = row.url.trim();
    const title = row.title.trim();
    if (!title || !THREAD_URL.test(url) || seen.has(url)) continue;
    seen.add(url);
    const feedIds = categoriesFor(row);
    const date = Date.parse(row.publishedAt);
    result.push({
      id: url,
      feedId: feedIds[0],
      feedIds,
      feedName: 'Aethro Community',
      title,
      summary: row.summary.trim().slice(0, 220) || 'Read the announcement on Aethro Community.',
      publishedAt: Number.isFinite(date) ? new Date(date).toISOString() : '',
      url,
      source: 'forum'
    });
    if (result.length >= 30) break;
  }
  return result;
}
