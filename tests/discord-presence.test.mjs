import { test } from 'node:test';
import assert from 'node:assert/strict';
import { formatReforgedPresence, parseSharingPreferences, PRIVATE_PRESENCE } from '../src/lib/discord-presence.ts';

const all = { character: true, location: true, activity: true };
const sample = { presence: { status: 'in_world', name: 'Lumina', level: 80, race: 'Human',
  class: 'Paladin', location: 'The Deadmines', activity: 'mythic_plus', mythicTier: 7 } };

test('all disclosure options are explicitly opt-in', () => {
  assert.deepEqual(parseSharingPreferences(null), PRIVATE_PRESENCE);
  assert.deepEqual(parseSharingPreferences('{"character":"true","location":true}'),
    { character: false, location: true, activity: false });
  assert.equal(formatReforgedPresence(sample, PRIVATE_PRESENCE), null);
});
test('each toggle independently removes private data', () => {
  assert.deepEqual(formatReforgedPresence(sample, all), {
    details: 'Lumina · Level 80 Human Paladin', state: 'Mythic+ 7 · The Deadmines'
  });
  assert.deepEqual(formatReforgedPresence(sample, { ...PRIVATE_PRESENCE, character: true }), {
    details: 'Lumina · Level 80 Human Paladin', state: null
  });
  assert.deepEqual(formatReforgedPresence(sample, { ...PRIVATE_PRESENCE, location: true }), {
    details: null, state: 'The Deadmines'
  });
  assert.deepEqual(formatReforgedPresence(sample, { ...PRIVATE_PRESENCE, activity: true }), {
    details: null, state: 'Mythic+ 7'
  });
});
test('selection and stale, ambiguous or unavailable data do not expose a character', () => {
  assert.deepEqual(formatReforgedPresence({ presence: { status: 'character_selection', name: 'Old' } }, all),
    { details: null, state: 'At character selection' });
  for (const status of ['offline', 'ambiguous', 'unavailable']) {
    assert.equal(formatReforgedPresence({ presence: { ...sample.presence, status } }, all), null);
  }
  assert.equal(formatReforgedPresence({ characters: [sample.presence] }, all), null);
});
test('world, timewalking and other modes use the appropriate location or activity', () => {
  assert.equal(formatReforgedPresence({ presence: { ...sample.presence, activity: 'world', location: 'Stormwind City' } }, all).state, 'Exploring Stormwind City');
  assert.equal(formatReforgedPresence({ presence: { ...sample.presence, activity: 'timewalking' } }, all).state, 'Timewalking · The Deadmines');
  for (const [mode, label] of [['dungeon','Dungeon'], ['raid','Raid'], ['battleground','Battleground'], ['arena','Arena']]) {
    assert.equal(formatReforgedPresence({ presence: { ...sample.presence, activity: mode } }, all).state, label + ' · The Deadmines');
  }
});
