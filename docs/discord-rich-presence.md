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
