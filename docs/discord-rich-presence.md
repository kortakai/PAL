# Discord Rich Presence (PAL 3.0.2)

Uses local Discord desktop IPC without account linking. Enabled by default; users can disable it in Launcher settings. No character or account details are included. Discord's own activity privacy settings still apply.

- Launcher: 1588615428438229175 (PAL open)
- Reforged: 1588616249208737926 (tracked Windows process or embedded window)
- Dominion: 1588617654262829169 (embedded window)
- Kalismor: 1588617985256464387 (built-in TCP or WebSocket terminal)

The most recently detected game wins. Closing it restores the earlier activity and timer. Images use existing public repo assets pinned to the source revision; Discord application icons are the fallback if artwork is rejected. Standalone browser sessions, external Kalismor clients and games launched outside PAL are not tracked. An open game window or terminal transport does not prove successful character login. PAL must remain running.

Desktop acceptance checks:
1. Start PAL with Discord open; verify app name, timer and artwork.
2. Open/close both Reforged client modes and Dominion.
3. Connect/disconnect the Kalismor terminal; test multiple open games and timer restoration.
4. Disable presence, restart PAL, verify preference persists, then re-enable.
5. Quit/reopen Discord; verify recovery. Quit PAL; verify custom presence disappears.
6. Check artwork, buttons and privacy from a second Discord account.
7. Verify the signed installers and latest.json advertise 3.0.2.


## PAL 3.0.3: Reforged live presence

Three separate opt-in settings (character, zone/instance, and activity), saved per Aethro account on the local device. The launcher requests the authenticated Reforged presence profile only while a locally tracked Reforged runtime is open and at least one setting is enabled. Refreshes approximately every 30 seconds; unavailable/ambiguous/offline data clears details. In-game details are never persisted, and the Rust worker expires them after 40 seconds. Changes update the same Discord activity with its original start time. The account status indicates character selection only when there is an active realm session and no online character. No coordinates, tokens, account ID or email are sent to Discord.

Deployment order: apply the characters SQL from aethro-wow-server (feature/whe256-allegiance-session, rev_20270101_01_launcher_presence.sql), rebuild/install the server with the Timewalking module, enable AethroLauncherPresence.Enable=1 in its config, deploy the updated Mythic_Server.lua, restart the realm, deploy playaethro main's authenticated presence API, then verify the signed PAL app-v3.0.3 release. Until the server/API are deployed, PAL safely shows generic Reforged presence. Character information is derived from the linked account, not a client-device-specific realm session.

Acceptance tests: enable each option separately; check actual character, level, race/class, custom zones, normal dungeon, raid, battleground, arena, active Mythic+ tier and Timewalking; switch characters, return to selection, disconnect, disable each option, log out, change accounts, and interrupt network access. Confirm no stale character details survive and elapsed game time does not reset.
