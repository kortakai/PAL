# Reforged launcher SSO protocol 1

PAL requests a temporary SRP credential only if both the account profile and the verified client manifest advertise protocol 1. The manifest's launch object must include `"ssoProtocol": 1` only after a compatible Wow.exe is published. The website flag and authserver flag remain disabled until then.

The Rust backend handles the credential; it is not returned to the UI, written into Config.wtf, or included in command-line arguments.

Windows and Linux: the game process receives the `AETHRO_REFORGED_SSO` environment variable. Linux uses Wine.

macOS: the WoWSilicon shortcut does not inherit PAL's child environment. PAL creates an exclusive mode-0600 file named `.aethro-launcher-sso` in the selected game directory. The native client must read and remove it immediately. PAL removes an unconsumed file after five minutes while running; expired files must never be used, including after a launcher exit. Volumes without private file permissions are rejected.

Both handoffs use five newline-delimited ASCII fields:
```
AETHRO-SSO-1
CANONICAL_ACCOUNT
@32_HEX_SELECTOR
40_HEX_SRP_EXPONENT
ISSUED_UNIX_SECONDS
```

The client must validate the fields and age, consume the handoff once, clear its environment copy, and keep the canonical account name for SRP proof, reconnect, and world authentication. Only the initial AUTH_LOGON_CHALLENGE username field carries the selector. The server enforces one-use and expiry. Direct launches without a handoff retain normal manual password login.

No release manifest is changed by this commit.
