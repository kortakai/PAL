# Play Aethro Launcher Starter

Tauri v2 + React starter for the Play Aethro desktop launcher.

Current features:

- Hero/login screen
- Aethro username/email + password login flow
- Discord browser-login start flow placeholder
- Saved launcher session token
- Auto-refresh shape for saved sessions
- Logout
- RSS news tabs for Play Aethro, Aethro Online, and Shadows of Aethro
- Game cards for Shadows of Aethro and Aethro Online
- Website/Discord external buttons
- Rust-side RSS/API requests to reduce webview CORS pain

## Run locally

```bash
npm install
npm run tauri dev
```

## Local API override

By default the launcher calls:

```txt
https://aethro.net/api
```

For a local backend:

```bash
VITE_AETHRO_API_BASE=http://localhost:3000/api npm run tauri dev
```

## Important security note

The launcher stores remembered Aethro sessions in browser `localStorage` so players remain signed in between launches.

Do not save raw passwords. Ever.

## Backend endpoints expected

See `docs/API_CONTRACT.md`.

## Build installers

```bash
npm run tauri build
```

### Reforged in PAL v3.0.0

Windows players can choose the native x64 client or the embedded browser. macOS (Apple Silicon and Intel) and Linux use the embedded browser. Native WoWSilicon and Wine are no longer packaged or offered. Existing game installations are not deleted; compatible MPQ files may be imported and verified.

The browser supports Quick Play, Play & Download and Download Before Playing, a persistent archive cache, and the integrated addon manager. The browser site and server bridge must be deployed with their matching v3 changes before testing the integrated client. See [browser storage](docs/reforged-browser-storage.md).

Build Apple Silicon and Intel macOS installers without any bundled game runtime:

```bash
npm run tauri build -- --target aarch64-apple-darwin
npm run tauri build -- --target x86_64-apple-darwin
```

## Aethro OAuth login

This starter now uses the existing Aethro OAuth endpoints from `aethro.net`. Register the dev callback URL below in the Aethro product config before testing real login:

```text
http://127.0.0.1:38987/oauth/callback
```

See `docs/AETHRO_OAUTH.md` for the details.
