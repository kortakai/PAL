# Reforged browser storage (PAL v3)
The existing published Windows manifest at `https://aethro.net/downloads/ar-launcher-stuff/reforged-client.json` is the source of truth for shared MPQ files. The browser downloader selects Data/*.mpq (including locale subdirectories), uses the existing resumable downloader, checks size and SHA-256, and records verified archives under PAL's app-local-data directory `reforged-browser/archives/<sha256>/`. It does not download Windows executable files or modify WTF or addon settings.

- Quick Play: launch immediately using the existing authenticated block streaming path.
- Play & download: launch immediately and start downloading all shared archives concurrently with gameplay.
- Download before playing: finish and verify the shared archive list before opening the game.
- Verify & repair: rehash stored archives and replace damaged or absent ones.

Archives with unchanged hashes are reused across restarts and game releases. Old hash directories are retained for now; do not assume disk usage equals the current manifest. Partial downloads resume on subsequent attempts. Windows native installation remains separate; deduplication/import, explicit pause and bandwidth controls, disk cleanup, addon overlays and account-specific settings synchronization remain separate implementation tasks.

The website's cache install script must be run with `--manifest /path/to/current/reforged-client.json` after staging the exact same archives in the browser server's data root. It verifies that the full MPQ inventory matches before modifying the bridge. Do not use a bundled/stale manifest to deploy new game data. The embedded page requests matching archive ranges using a narrowly scoped Tauri IPC capability. Missing or incompatible archives fall back to authenticated streaming. Existing regular-browser caching is unchanged.

Before release, compile the launcher, confirm all normal launcher commands still work, test remote IPC access and denied commands, compare native and browser archive inventories, then exercise fresh installs, reconnects, interrupted downloads, corrupted files and manifest changes on each supported desktop OS.
