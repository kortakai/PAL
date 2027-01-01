export type SharingPreferences = { character: boolean; location: boolean; activity: boolean };
export type DisplayPresence = { details: string | null; state: string | null };
export const PRIVATE_PRESENCE: SharingPreferences = { character: false, location: false, activity: false };

export function parseSharingPreferences(raw: string | null): SharingPreferences {
  try {
    const value = JSON.parse(raw ?? '{}');
    return { character: value?.character === true, location: value?.location === true, activity: value?.activity === true };
  } catch {
    return { ...PRIVATE_PRESENCE };
  }
}

function clean(value: unknown): string {
  return typeof value === 'string' ? value.replace(/[\u0000-\u001f\u007f]/g, '').trim() : '';
}

export function formatReforgedPresence(raw: unknown, sharing: SharingPreferences): DisplayPresence | null {
  if (!sharing.character && !sharing.location && !sharing.activity) return null;
  if (!raw || typeof raw !== 'object') return null;
  const candidate = (raw as Record<string, unknown>).presence;
  if (!candidate || typeof candidate !== 'object') return null;
  const presence = candidate as Record<string, unknown>;
  if (presence.status === 'character_selection') {
    return { details: null, state: 'At character selection' };
  }
  if (presence.status !== 'in_world') return null;
  const name = clean(presence.name);
  const race = clean(presence.race);
  const className = clean(presence.class);
  const level = typeof presence.level === 'number' && Number.isInteger(presence.level) && presence.level > 0
    ? 'Level ' + presence.level : '';
  const identity = [level, race, className].filter(Boolean).join(' ');
  const details = sharing.character && name ? [name, identity].filter(Boolean).join(' · ') : null;
  const location = sharing.location ? clean(presence.location) : '';
  let activity = '';
  if (sharing.activity) {
    switch (presence.activity) {
      case 'world': activity = location ? 'Exploring' : 'Adventuring in Azeroth'; break;
      case 'dungeon': activity = 'Dungeon'; break;
      case 'raid': activity = 'Raid'; break;
      case 'battleground': activity = 'Battleground'; break;
      case 'arena': activity = 'Arena'; break;
      case 'timewalking': activity = 'Timewalking'; break;
      case 'mythic_plus': {
        const tier = presence.mythicTier;
        activity = typeof tier === 'number' && Number.isInteger(tier) && tier > 0 ? 'Mythic+ ' + tier : 'Mythic+';
        break;
      }
    }
  }
  const state = activity === 'Exploring' && location ? 'Exploring ' + location
    : [activity, location].filter(Boolean).join(' · ');
  return details || state ? { details, state: state || null } : null;
}
