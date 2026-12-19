import test from 'node:test';
import assert from 'node:assert/strict';
import { normalizeCommunityAnnouncements, matchesNewsFeed } from '../src/lib/community-news.ts';

const thread = (slug, overrides = {}) => ({
  title: 'Community update', url: 'https://community.aethro.net/play/forums/threads/' + slug,
  summary: '', publishedAt: '', categories: [], ...overrides
});

test('accepts only canonical community threads and deduplicates without inventing dates', () => {
  const rows = [
    thread('first', { title: 'Reforged and PAL update', categories: ['Aethro Reforged', 'Play Aethro Launcher'] }),
    thread('first'),
    thread('old', { url: 'https://playaethro.online/news/old' }),
    thread('fake', { url: 'https://community.aethro.net.example.org/play/forums/threads/fake' }),
    thread('second', { publishedAt: 'Fri, 18 Dec 2026 12:00:00 +0000' })
  ];
  const result = normalizeCommunityAnnouncements(rows);
  assert.equal(result.length, 2);
  assert.equal(result[0].publishedAt, '');
  assert.equal(result[1].publishedAt, '2026-12-18T12:00:00.000Z');
  assert.equal(result[0].source, 'forum');
  assert.ok(matchesNewsFeed(result[0], 'aethro-reforged'));
  assert.ok(matchesNewsFeed(result[0], 'play-aethro-launcher'));
  assert.ok(!matchesNewsFeed(result[0], 'aethro-online'));
});

test('recognizes game categories and leaves general announcements general', () => {
  const result = normalizeCommunityAnnouncements([
    thread('online', { categories: ['Aethro Online'] }),
    thread('dominion', { title: 'Dominion beta news' }),
    thread('general', { publishedAt: 'invalid' })
  ]);
  assert.deepEqual(result.map(item => item.feedId), ['aethro-online', 'dominion', 'play-aethro-launcher']);
  assert.equal(result[2].publishedAt, '');
});
