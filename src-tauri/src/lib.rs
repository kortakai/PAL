use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::{distributions::Alphanumeric, Rng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{Arc, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{Emitter, Manager};
mod discord_presence {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/discord_presence.rs"));
}
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream as TokioTcpStream,
    sync::{mpsc, Mutex},
    time::{sleep, timeout},
};

const HTTP_TIMEOUT_SECONDS: u64 = 12;
const DOWNLOAD_CONNECT_TIMEOUT_SECONDS: u64 = 30;
const DOWNLOAD_TIMEOUT_SECONDS: u64 = 300;
const REFORGED_DOWNLOAD_TIMEOUT_SECONDS: u64 = 1_800;
const REFORGED_MANIFEST_CACHE_SECONDS: u64 = 30;
const DOWNLOAD_MAX_ATTEMPTS: usize = 20;
const DOWNLOAD_RETRY_DELAY_SECONDS: u64 = 3;
const DOWNLOAD_MAX_RETRY_DELAY_SECONDS: u64 = 60;
const SHADOWS_MANIFEST_URL: &str = "https://aethro.net/launcher/shadows/stable/manifest.json";
const REFORGED_MANIFEST_URL: &str =
    "https://aethro.net/downloads/ar-launcher-stuff/reforged-client.json";
const REFORGED_LAUNCH_AUTHORIZATION_URL: &str =
    "https://playaethro.online/api/account/games/aethro-reforged/launch";
const SHADOWS_DOWNLOAD_PATH_PREFIX: &str = "/launcher/shadows/stable/files/";
const REFORGED_DOWNLOAD_PATH_PREFIX: &str = "/downloads/ar-launcher-stuff/Aethro_Reforged/";
const REFORGED_INSTALL_CONFIG_FILE: &str = "reforged-install.json";
const INSTALL_REPAIR_LOG_FILE: &str = "install-repair.log";
const REFORGED_DEVICE_FILE: &str = "reforged-device.json";
const REFORGED_CONFIG_RELATIVE_PATH: &str = "WTF/Config.wtf";
const REFORGED_DATA_REALMLIST_RELATIVE_PATH: &str = "Data/enUS/realmlist.wtf";
const REFORGED_D3D9_RELATIVE_PATH: &str = "d3d9.dll";
#[cfg(target_os = "windows")]
const REFORGED_DISABLED_D3D9_RELATIVE_PATH: &str = "d3d9.dll.disabled-by-aethro-launcher";
const REFORGED_WOWSILICON_RELATIVE_PATHS: &[&str] = &[
    "mods/winerosetta.dll",
    "mods/libSiliconPatch.dll",
    "DivxDecoder.dll",
    "DivxDecoder.dll.bak",
    "dlls.txt",
    "libDllLdr.dll",
    "mods/libDllLdr.dll",
];
#[cfg(not(target_os = "macos"))]
const REFORGED_MACOS_LOADER_RELATIVE_PATHS: &[&str] = &[
    "mods/winerosetta.dll",
    "mods/libSiliconPatch.dll",
    "dlls.txt",
    "libDllLdr.dll",
    "mods/libDllLdr.dll",
];
const REFORGED_REALMLIST_HOST: &str = "51.222.24.20";
const REFORGED_DEFAULT_MUSIC_VOLUME: &str = "0.30";
const BUNDLED_REFORGED_MANIFEST: &str = include_str!("../../manifests/reforged-client.json");
const AETHRO_GLOBAL_ADDON_RELATIVE_PATH: &str = "Interface/AddOns/AethroGlobal";
const AETHRO_SANCTUARY_ADDON_RELATIVE_PATH: &str = "Interface/AddOns/AethroSanctuary";
const OBSOLETE_REFORGED_ADDONS: &[(&str, &str)] = &[
    ("AethroGlobal", AETHRO_GLOBAL_ADDON_RELATIVE_PATH),
    ("AethroSanctuary", AETHRO_SANCTUARY_ADDON_RELATIVE_PATH),
];
const REQUIRED_REFORGED_ADDONS: &[&str] = &[
    "AethroParagon",
    "AethroTitles",
    "GuildVillageHelper",
    "ReagentBankUI",
];
const GAME_SERVER_STATUS_TIMEOUT_SECONDS: u64 = 2;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GameServerStatus {
    status: String,
    ping_ms: Option<u128>,
}

#[derive(Debug, Serialize, Deserialize)]
struct HashResult {
    path: String,
    sha256: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModpackFileStatus {
    path: String,
    status: String,
    expected_sha256: Option<String>,
    actual_sha256: Option<String>,
    size_bytes: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModpackCheckResult {
    game_id: String,
    display_name: String,
    channel: String,
    manifest_sha256: Option<String>,
    install_dir: String,
    total_files: usize,
    ok_files: usize,
    missing_files: usize,
    changed_files: usize,
    invalid_manifest_files: usize,
    ready: bool,
    files: Vec<ModpackFileStatus>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ShadowsRepairProgress {
    phase: String,
    message: String,
    current_file: Option<String>,
    current_index: usize,
    total_files: usize,
    downloaded_bytes: u64,
    total_bytes: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalMinecraftProfile {
    name: String,
    uuid: Option<String>,
    source: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalReforgedAccount {
    install_dir: Option<String>,
    is_client_installed: bool,
    account_name: Option<String>,
    source: Option<String>,
    config_path: Option<String>,
    message: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReforgedInstallConfig {
    install_dir: String,
    #[serde(default)]
    last_verified_manifest_sha256: Option<String>,
    #[serde(default)]
    macos_launch_shortcut: Option<String>,
    #[serde(default)]
    macos_launch_shortcut_name: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReforgedMacRuntime {
    supported: bool,
    apple_silicon: bool,
    app_installed: bool,
    app_version: Option<String>,
    shortcut_export_supported: bool,
    app_path: Option<String>,
    launch_shortcut: Option<String>,
    launch_shortcut_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ReforgedDeviceConfig {
    device_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShadowsManifest {
    game_id: String,
    channel: String,
    display_name: String,
    minecraft: Option<ShadowsManifestMinecraft>,
    launch: Option<ShadowsManifestLaunch>,
    remove_extra_files_under: Option<Vec<String>>,
    files: Vec<ShadowsManifestFile>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReforgedManifest {
    game_id: Option<String>,
    channel: Option<String>,
    display_name: Option<String>,
    launch: Option<ReforgedManifestLaunch>,
    files: Option<Vec<ShadowsManifestFile>>,
    browser_archives: Option<Vec<ShadowsManifestFile>>,
    #[serde(skip)]
    source_sha256: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReforgedManifestLaunch {
    executable: Option<String>,
    args: Option<Vec<String>>,
    sso_protocol: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShadowsManifestMinecraft {
    version: String,
    loader: String,
    loader_version: Option<String>,
    java_major: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShadowsManifestLaunch {
    jvm_args: Option<Vec<String>>,
    game_args: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShadowsManifestFile {
    path: String,
    url: Option<String>,
    sha256: String,
    size_bytes: Option<u64>,
    #[serde(default)]
    required: bool,
}

#[derive(Deserialize)]
struct ReforgedLaunchAuthorizationResponse {
    allowed: bool,
    sso: Option<ReforgedSsoCredential>,
}

// Deliberately not Debug or Serialize: credentials stay in the Rust backend.
#[derive(Deserialize)]
struct ReforgedSsoCredential {
    protocol: u32,
    account: String,
    selector: String,
    x: String,
}

impl ReforgedSsoCredential {
    fn handoff(&self) -> Result<String, String> {
        if self.protocol != 1
            || !(1..=32).contains(&self.account.len())
            || !self.account.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            || self.selector.len() != 33
            || !self.selector.starts_with('@')
            || !self.selector.as_bytes()[1..].iter().all(|b| b.is_ascii_hexdigit())
            || self.x.len() != 40
            || !self.x.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Reforged returned an invalid secure login credential.".to_string());
        }
        let issued = SystemTime::now().duration_since(UNIX_EPOCH)
            .map_err(|_| "Check your computer's date and time.".to_string())?.as_secs();
        Ok(format!("AETHRO-SSO-1\n{}\n{}\n{}\n{}\n", self.account, self.selector, self.x, issued))
    }
}

const REFORGED_SSO_ENV: &str = "AETHRO_REFORGED_SSO";
#[cfg(target_os = "macos")]
const REFORGED_SSO_FILE: &str = ".aethro-launcher-sso";

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn configure_reforged_sso(command: &mut Command, handoff: Option<&str>) {
    command.env_remove(REFORGED_SSO_ENV);
    if let Some(handoff) = handoff {
        command.env(REFORGED_SSO_ENV, handoff);
    }
}

// WoWSilicon is opened via a macOS Shortcut, not a child process that
// inherits PAL's environment. Use an exclusive, owner-only, short-lived
// handoff in the selected game directory instead.
#[cfg(target_os = "macos")]
fn write_reforged_mac_sso(install_dir: &Path, handoff: &str) -> Result<PathBuf, String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let path = install_dir.join(REFORGED_SSO_FILE);
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        if !metadata.is_file() || metadata.modified().ok()
            .and_then(|time| time.elapsed().ok()).map_or(true, |age| age < Duration::from_secs(300))
        {
            return Err("A Reforged secure login is already pending. Finish opening the game or try again in five minutes.".to_string());
        }
        fs::remove_file(&path).map_err(|_| "Unable to remove an expired Reforged login handoff.".to_string())?;
    }
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600)
        .open(&path).map_err(|_| "Unable to create the private Reforged login handoff.".to_string())?;
    let metadata = match file.metadata() {
        Ok(metadata) if metadata.permissions().mode() & 0o077 == 0 => metadata,
        _ => {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err("The Reforged installation volume does not support private login files.".to_string());
        }
    };
    if file.write_all(handoff.as_bytes()).is_err() || file.sync_all().is_err() {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err("Unable to write the Reforged login handoff.".to_string());
    }
    drop(file);
    let cleanup = path.clone();
    let identity = (metadata.dev(), metadata.ino());
    tauri::async_runtime::spawn(async move {
        sleep(Duration::from_secs(300)).await;
        if fs::symlink_metadata(&cleanup).ok().is_some_and(|m| (m.dev(), m.ino()) == identity) {
            let _ = fs::remove_file(cleanup);
        }
    });
    Ok(path)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReforgedLaunchPreparation {
    manifest_sha256: Option<String>,
    ready: bool,
    missing_critical_files: usize,
    sso_protocol: Option<u32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReforgedManifestUpdate {
    manifest_sha256: Option<String>,
    update_available: bool,
}

#[derive(Debug, Deserialize)]
struct FabricLoaderEntry {
    loader: FabricLoaderInfo,
}

#[derive(Debug, Deserialize)]
struct FabricLoaderInfo {
    version: String,
    stable: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OAuthLoginRequest {
    client_id: String,
    client_secret: String,
    redirect_uri: String,
    scope: String,
    #[serde(default)]
    use_pkce: bool,
    #[serde(default = "default_token_auth_method")]
    token_auth_method: TokenAuthMethod,
    authorize_url: String,
    token_url: String,
    userinfo_url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
enum TokenAuthMethod {
    ClientSecretBasic,
    ClientSecretPost,
    None,
}

fn default_token_auth_method() -> TokenAuthMethod {
    TokenAuthMethod::ClientSecretBasic
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    expires_at: Option<String>,
}

fn extract_token_response(value: serde_json::Value) -> Result<TokenResponse, String> {
    let candidate = value
        .get("data")
        .or_else(|| value.get("token"))
        .or_else(|| value.get("oauth"))
        .unwrap_or(&value)
        .clone();

    serde_json::from_value::<TokenResponse>(candidate.clone()).map_err(|e| {
        format!(
            "Unable to parse Aethro token response: {e}. Body: {}",
            candidate.to_string().chars().take(500).collect::<String>()
        )
    })
}

fn extract_user_info(value: serde_json::Value) -> Result<FlexibleUserInfo, String> {
    let candidate = value
        .get("data")
        .or_else(|| value.get("user"))
        .or_else(|| value.get("account"))
        .or_else(|| value.get("profile"))
        .unwrap_or(&value)
        .clone();

    serde_json::from_value::<FlexibleUserInfo>(candidate.clone()).map_err(|e| {
        format!(
            "Unable to parse Aethro user info response: {e}. Body: {}",
            candidate.to_string().chars().take(500).collect::<String>()
        )
    })
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct UserProfile {
    id: String,
    display_name: String,
    username: Option<String>,
    email: Option<String>,
    avatar_url: Option<String>,
    minecraft_name: Option<String>,
    minecraft_uuid: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthSession {
    access_token: String,
    refresh_token: Option<String>,
    expires_at: Option<String>,
    user: UserProfile,
}

#[derive(Default)]
struct MudTerminalState {
    sessions: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MudTerminalConnectRequest {
    host: String,
    port: u16,
    token: String,
    character_name: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MudTerminalConnectResponse {
    session_id: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MudTerminalOutput {
    session_id: String,
    data: String,
}

#[derive(Debug, Deserialize)]
struct FlexibleUserInfo {
    id: Option<serde_json::Value>,
    sub: Option<serde_json::Value>,
    #[serde(alias = "userId")]
    user_id: Option<serde_json::Value>,
    discord_user_id: Option<serde_json::Value>,
    username: Option<String>,
    discord_username: Option<String>,
    name: Option<String>,
    #[serde(alias = "displayName", alias = "display_name")]
    display_name: Option<String>,
    email: Option<String>,
    #[serde(alias = "avatarUrl", alias = "avatar_url")]
    avatar_url: Option<String>,
    avatar: Option<String>,
    picture: Option<String>,
    #[serde(
        alias = "minecraftName",
        alias = "minecraft_name",
        alias = "minecraft_username"
    )]
    minecraft_name: Option<String>,
    #[serde(alias = "minecraftUuid", alias = "minecraft_uuid")]
    minecraft_uuid: Option<String>,
}

fn random_string(len: usize) -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(len)
        .map(char::from)
        .collect()
}

fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn value_to_string(value: Option<serde_json::Value>) -> Option<String> {
    value.map(|v| match v {
        serde_json::Value::String(s) => s,
        serde_json::Value::Number(n) => n.to_string(),
        other => other.to_string(),
    })
}

fn user_profile_from_info(info: FlexibleUserInfo) -> UserProfile {
    let discord_user_id = value_to_string(info.discord_user_id);
    let username = info.username.or(info.discord_username);

    let id = value_to_string(info.sub)
        .or_else(|| value_to_string(info.id))
        .or_else(|| value_to_string(info.user_id))
        .or_else(|| discord_user_id.clone())
        .unwrap_or_else(|| "aethro-user".to_string());

    let display_name = info
        .display_name
        .clone()
        .or(info.name.clone())
        .or(username.clone())
        .or(discord_user_id)
        .or(info.email.clone())
        .unwrap_or_else(|| "Aethro Hero".to_string());

    UserProfile {
        id,
        display_name,
        username,
        email: info.email,
        avatar_url: info.avatar_url.or(info.avatar).or(info.picture),
        minecraft_name: info.minecraft_name,
        minecraft_uuid: info.minecraft_uuid,
    }
}

fn read_http_request(stream: &mut TcpStream) -> Result<String, String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(120)))
        .map_err(|e| format!("Unable to set OAuth callback timeout: {e}"))?;

    let mut buffer = [0_u8; 1024 * 1024];
    let size = stream
        .read(&mut buffer)
        .map_err(|e| format!("Unable to read OAuth callback: {e}"))?;

    String::from_utf8(buffer[..size].to_vec())
        .map_err(|e| format!("OAuth callback was not valid UTF-8: {e}"))
}

fn write_callback_response(stream: &mut TcpStream, ok: bool) -> Result<(), String> {
    let body = if ok {
        "<html><body style=\"font-family:system-ui;background:#06131f;color:#e8f7ff;padding:40px\"><h1>Play Aethro login received</h1><p>You can close this browser tab and return to the launcher to finish signing in.</p></body></html>"
    } else {
        "<html><body style=\"font-family:system-ui;background:#1f0606;color:#ffe8e8;padding:40px\"><h1>Play Aethro login failed</h1><p>Return to the launcher and try again.</p></body></html>"
    };

    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.as_bytes().len(),
        body
    );

    stream
        .write_all(response.as_bytes())
        .map_err(|e| format!("Unable to write OAuth callback response: {e}"))
}

fn callback_listener_from_redirect_uri(redirect_uri: &str) -> Result<(String, String), String> {
    let parsed = reqwest::Url::parse(redirect_uri)
        .map_err(|e| format!("Invalid OAuth redirect URI: {e}"))?;

    if parsed.scheme() != "http" {
        return Err("OAuth redirect URI must use http for the local callback.".to_string());
    }

    let host = parsed
        .host_str()
        .ok_or_else(|| "OAuth redirect URI is missing a host.".to_string())?;

    if host != "127.0.0.1" && host != "localhost" {
        return Err("OAuth redirect URI must use 127.0.0.1 or localhost.".to_string());
    }

    let port = parsed
        .port()
        .ok_or_else(|| "OAuth redirect URI must include an explicit local port.".to_string())?;

    Ok((format!("{host}:{port}"), parsed.path().to_string()))
}

fn parse_callback(
    request: &str,
    expected_state: &str,
    expected_path: &str,
) -> Result<String, String> {
    let first_line = request.lines().next().unwrap_or_default();
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default();

    if method != "GET" || path.is_empty() {
        return Err("OAuth callback did not contain a GET request.".to_string());
    }

    let parsed = reqwest::Url::parse(&format!("http://127.0.0.1{path}"))
        .map_err(|e| format!("Unable to parse OAuth callback URL: {e}"))?;

    if parsed.path() != expected_path {
        return Err(format!(
            "OAuth callback path did not match. Expected {expected_path}, received {}.",
            parsed.path()
        ));
    }

    let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();

    if let Some(error) = params.get("error") {
        return Err(format!("Aethro login returned an error: {error}"));
    }

    let state = params
        .get("state")
        .ok_or_else(|| "OAuth callback was missing state.".to_string())?;

    if state != expected_state {
        return Err(
            "OAuth callback state did not match. Login was cancelled for safety.".to_string(),
        );
    }

    params
        .get("code")
        .cloned()
        .ok_or_else(|| "OAuth callback was missing an authorization code.".to_string())
}

fn add_query(url: &str, params: &[(&str, String)]) -> Result<String, String> {
    let mut parsed = reqwest::Url::parse(url).map_err(|e| format!("Invalid OAuth URL: {e}"))?;
    {
        let mut query = parsed.query_pairs_mut();
        for (name, value) in params {
            query.append_pair(name, value);
        }
    }
    Ok(parsed.to_string())
}

fn is_real_sha256(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|c| c.is_ascii_hexdigit())
}

fn safe_join(base: &Path, relative: &str) -> Result<PathBuf, String> {
    let path = Path::new(relative);
    if path.is_absolute() {
        return Err(format!("Manifest path must be relative: {relative}"));
    }

    let mut joined = base.to_path_buf();
    for component in path.components() {
        match component {
            Component::Normal(part) => joined.push(part),
            Component::CurDir => {}
            _ => return Err(format!("Manifest path is not allowed: {relative}")),
        }
    }

    Ok(joined)
}

fn minecraft_launcher_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();

    if let Ok(appdata) = env::var("APPDATA") {
        dirs.push(PathBuf::from(appdata).join(".minecraft"));
    }

    if let Ok(home) = env::var("HOME") {
        let home = PathBuf::from(home);
        dirs.push(
            home.join("Library")
                .join("Application Support")
                .join("minecraft"),
        );
        dirs.push(home.join(".minecraft"));
    }

    dirs
}

fn primary_minecraft_launcher_dir() -> Result<PathBuf, String> {
    let dirs = minecraft_launcher_dirs();
    dirs.iter()
        .find(|dir| dir.exists())
        .cloned()
        .or_else(|| dirs.into_iter().next())
        .ok_or_else(|| "Unable to locate the Minecraft Launcher folder.".to_string())
}

fn json_string(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|field| field.as_str())
        .map(str::trim)
        .filter(|field| !field.is_empty())
        .map(str::to_string)
}

fn minecraft_profile_from_account(account: &serde_json::Value) -> Option<LocalMinecraftProfile> {
    let minecraft_profile = account.get("minecraftProfile");
    let name = minecraft_profile
        .and_then(|profile| json_string(profile, "name"))
        .or_else(|| json_string(account, "displayName"))
        .or_else(|| json_string(account, "username"))?;

    let uuid = minecraft_profile
        .and_then(|profile| json_string(profile, "id"))
        .or_else(|| json_string(account, "uuid"));

    Some(LocalMinecraftProfile {
        name,
        uuid,
        source: "Minecraft Launcher".to_string(),
    })
}

fn detect_from_launcher_accounts(path: &Path) -> Option<LocalMinecraftProfile> {
    let text = fs::read_to_string(path).ok()?;
    let json = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    let accounts = json.get("accounts")?.as_object()?;

    if let Some(active_id) = json_string(&json, "activeAccountLocalId") {
        if let Some(profile) = accounts
            .get(&active_id)
            .and_then(minecraft_profile_from_account)
        {
            return Some(profile);
        }
    }

    accounts.values().find_map(minecraft_profile_from_account)
}

fn detect_from_launcher_profiles(path: &Path) -> Option<LocalMinecraftProfile> {
    let text = fs::read_to_string(path).ok()?;
    let json = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    let auth_db = json.get("authenticationDatabase")?.as_object()?;

    auth_db.values().find_map(|account| {
        if let Some(name) = json_string(account, "displayName") {
            return Some(LocalMinecraftProfile {
                name,
                uuid: json_string(account, "uuid"),
                source: "Minecraft Launcher".to_string(),
            });
        }

        account
            .get("profiles")
            .and_then(|profiles| profiles.as_object())
            .and_then(|profiles| {
                profiles.values().find_map(|profile| {
                    json_string(profile, "displayName")
                        .or_else(|| json_string(profile, "name"))
                        .map(|name| LocalMinecraftProfile {
                            name,
                            uuid: json_string(profile, "id"),
                            source: "Minecraft Launcher".to_string(),
                        })
                })
            })
    })
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("Unable to open file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 128 * 1024];

    loop {
        let n = file
            .read(&mut buffer)
            .map_err(|e| format!("Unable to read file: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }

    Ok(format!("{:x}", hasher.finalize()))
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn manifest_text_sha256(text: &str) -> String {
    sha256_bytes(text.as_bytes())
}

fn load_bundled_shadows_manifest() -> Result<ShadowsManifest, String> {
    serde_json::from_str::<ShadowsManifest>(include_str!("../../manifests/shadows-stable.json"))
        .map_err(|e| format!("Unable to parse bundled Shadows manifest: {e}"))
}

async fn load_shadows_manifest() -> Result<ShadowsManifest, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECONDS))
        .build()
        .map_err(|e| format!("Unable to create Shadows manifest client: {e}"))?;
    let cache_bust = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let manifest_url = format!("{SHADOWS_MANIFEST_URL}?t={cache_bust}");

    match client.get(&manifest_url).send().await {
        Ok(response) if response.status().is_success() => {
            let text = response
                .text()
                .await
                .map_err(|e| format!("Unable to read remote Shadows manifest: {e}"))?;
            serde_json::from_str::<ShadowsManifest>(&text)
                .map_err(|e| format!("Unable to parse remote Shadows manifest: {e}"))
        }
        Ok(response) => {
            eprintln!(
                "Remote Shadows manifest returned HTTP {}; using bundled fallback.",
                response.status()
            );
            load_bundled_shadows_manifest()
        }
        Err(err) => {
            eprintln!("Remote Shadows manifest unavailable: {err}; using bundled fallback.");
            load_bundled_shadows_manifest()
        }
    }
}

async fn load_reforged_manifest() -> Result<ReforgedManifest, String> {
    fn load_bundled_reforged_manifest() -> Result<ReforgedManifest, String> {
        let mut manifest = serde_json::from_str::<ReforgedManifest>(BUNDLED_REFORGED_MANIFEST)
            .map_err(|e| format!("Unable to parse bundled Reforged manifest: {e}"))?;
        manifest.source_sha256 = Some(manifest_text_sha256(BUNDLED_REFORGED_MANIFEST));
        Ok(manifest)
    }

    fn has_file_list(manifest: &ReforgedManifest) -> bool {
        manifest
            .files
            .as_ref()
            .map(|files| !files.is_empty())
            .unwrap_or(false)
    }

    fn require_complete_file_list(manifest: ReforgedManifest) -> Result<ReforgedManifest, String> {
        if has_file_list(&manifest) {
            return Ok(manifest);
        }

        Err("Remote Reforged manifest is missing its required file list.".to_string())
    }

    static CACHE: OnceLock<Mutex<Option<(Instant, ReforgedManifest)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    let mut cached_manifest = cache.lock().await;
    if let Some((cached_at, manifest)) = cached_manifest.as_ref() {
        if cached_at.elapsed() < Duration::from_secs(REFORGED_MANIFEST_CACHE_SECONDS) {
            return Ok(manifest.clone());
        }
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECONDS))
        .build()
        .map_err(|e| format!("Unable to create Reforged manifest client: {e}"))?;
    let cache_bust = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let manifest_url = format!("{REFORGED_MANIFEST_URL}?t={cache_bust}");

    let manifest = match client.get(&manifest_url).send().await {
        Ok(response) if response.status().is_success() => {
            let text = response
                .text()
                .await
                .map_err(|e| format!("Unable to read remote Reforged manifest: {e}"))?;
            let mut manifest = serde_json::from_str::<ReforgedManifest>(&text)
                .map_err(|e| format!("Unable to parse remote Reforged manifest: {e}"))?;
            manifest.source_sha256 = Some(manifest_text_sha256(&text));
            require_complete_file_list(manifest)
        }
        Ok(response) => {
            eprintln!(
                "Remote Reforged manifest returned HTTP {}; using bundled fallback.",
                response.status()
            );
            load_bundled_reforged_manifest()
        }
        Err(err) => {
            eprintln!("Remote Reforged manifest unavailable: {err}; using bundled fallback.");
            load_bundled_reforged_manifest()
        }
    }?;

    *cached_manifest = Some((Instant::now(), manifest.clone()));
    Ok(manifest)
}

fn shadows_install_dir(
    app_handle: &tauri::AppHandle,
    manifest: &ShadowsManifest,
) -> Result<PathBuf, String> {
    Ok(app_handle
        .path()
        .app_data_dir()
        .map_err(|e| format!("Unable to locate launcher data folder: {e}"))?
        .join("instances")
        .join(&manifest.game_id)
        .join(&manifest.channel))
}

fn is_reforged_client_dir(path: &Path) -> bool {
    path.join("Wow.exe").exists()
        || path.join("WTF").join("Config.wtf").exists()
        || path.join("Data").exists()
}

fn is_valid_reforged_client_dir(path: &Path) -> bool {
    path.is_dir() && path.join("Wow.exe").is_file() && path.join("Data").is_dir()
}

fn reforged_install_config_path(app_handle: &tauri::AppHandle) -> Result<PathBuf, String> {
    let app_data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| format!("Unable to locate launcher data folder: {e}"))?;
    Ok(app_data_dir.join(REFORGED_INSTALL_CONFIG_FILE))
}

fn append_install_repair_log(
    app_handle: &tauri::AppHandle,
    game_name: &str,
    action: &str,
    message: impl AsRef<str>,
) {
    let result = (|| -> Result<(), String> {
        let app_data_dir = app_handle
            .path()
            .app_data_dir()
            .map_err(|e| format!("Unable to locate launcher data folder: {e}"))?;
        fs::create_dir_all(&app_data_dir)
            .map_err(|e| format!("Unable to create launcher data folder: {e}"))?;
        let log_path = app_data_dir.join(INSTALL_REPAIR_LOG_FILE);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or_default();
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|e| format!("Unable to open {}: {e}", log_path.display()))?;
        writeln!(log, "[{timestamp}] [{game_name}] [{action}] {}", message.as_ref())
            .map_err(|e| format!("Unable to write {}: {e}", log_path.display()))
    })();

    if let Err(error) = result {
        eprintln!("Install/repair logging failed: {error}");
    }
}

fn reforged_device_config_path(app_handle: &tauri::AppHandle) -> Result<PathBuf, String> {
    let app_data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| format!("Unable to locate launcher data folder: {e}"))?;
    Ok(app_data_dir.join(REFORGED_DEVICE_FILE))
}

fn generate_uuid_v4() -> String {
    let mut bytes = [0_u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

fn load_or_create_reforged_device_id_at(config_path: &Path) -> Result<String, String> {
    if config_path.exists() {
        let text = fs::read_to_string(config_path)
            .map_err(|e| format!("Unable to read Reforged device settings: {e}"))?;
        let config = serde_json::from_str::<ReforgedDeviceConfig>(&text)
            .map_err(|e| format!("Unable to parse Reforged device settings: {e}"))?;
        if is_uuid_v4(&config.device_id) {
            return Ok(config.device_id);
        }
        return Err("Reforged device settings are invalid. Reinstall the launcher to create a new device binding.".to_string());
    }

    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Unable to create launcher settings folder: {e}"))?;
    }
    let device_id = generate_uuid_v4();
    let config = ReforgedDeviceConfig { device_id: device_id.clone() };
    fs::write(
        config_path,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&config)
                .map_err(|e| format!("Unable to serialize Reforged device settings: {e}"))?
        ),
    )
    .map_err(|e| format!("Unable to save Reforged device settings: {e}"))?;

    Ok(device_id)
}

fn load_or_create_reforged_device_id(app_handle: &tauri::AppHandle) -> Result<String, String> {
    load_or_create_reforged_device_id_at(&reforged_device_config_path(app_handle)?)
}

fn is_uuid_v4(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes[8] == b'-'
        && bytes[13] == b'-'
        && bytes[18] == b'-'
        && bytes[23] == b'-'
        && bytes[14] == b'4'
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
        && bytes.iter().enumerate().all(|(index, byte)| {
            matches!(index, 8 | 13 | 18 | 23) || byte.is_ascii_hexdigit()
        })
}

fn load_reforged_install_config(
    app_handle: &tauri::AppHandle,
) -> Result<Option<ReforgedInstallConfig>, String> {
    let config_path = reforged_install_config_path(app_handle)?;
    if !config_path.exists() {
        return Ok(None);
    }

    let text = fs::read_to_string(&config_path).map_err(|e| {
        format!(
            "Unable to read Reforged install settings from {}: {e}",
            config_path.display()
        )
    })?;
    let config = serde_json::from_str::<ReforgedInstallConfig>(&text)
        .map_err(|e| format!("Unable to parse Reforged install settings: {e}"))?;

    Ok(Some(config))
}

fn load_saved_reforged_install_dir(
    app_handle: &tauri::AppHandle,
) -> Result<Option<PathBuf>, String> {
    Ok(load_reforged_install_config(app_handle)?
        .map(|config| PathBuf::from(config.install_dir)))
}

fn save_reforged_install_config(
    app_handle: &tauri::AppHandle,
    config: &ReforgedInstallConfig,
) -> Result<(), String> {
    let config_path = reforged_install_config_path(app_handle)?;
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Unable to create launcher settings folder: {e}"))?;
    }

    fs::write(
        &config_path,
        format!(
            "{}\n",
            serde_json::to_string_pretty(config)
                .map_err(|e| format!("Unable to serialize Reforged install settings: {e}"))?
        ),
    )
    .map_err(|e| format!("Unable to save Reforged install settings: {e}"))
}

fn save_reforged_install_dir(
    app_handle: &tauri::AppHandle,
    install_dir: &Path,
) -> Result<(), String> {
    let saved_config = load_reforged_install_config(app_handle)?;
    let config = ReforgedInstallConfig {
        install_dir: install_dir.to_string_lossy().to_string(),
        last_verified_manifest_sha256: None,
        macos_launch_shortcut: saved_config
            .as_ref()
            .and_then(|value| value.macos_launch_shortcut.clone()),
        macos_launch_shortcut_name: saved_config
            .and_then(|value| value.macos_launch_shortcut_name),
    };
    save_reforged_install_config(app_handle, &config)
}

fn detect_installed_wowsilicon_app() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut candidates = vec![PathBuf::from("/Applications/WoWSilicon.app")];
        if let Some(home) = env::var_os("HOME") {
            candidates.push(PathBuf::from(home).join("Applications/WoWSilicon.app"));
        }
        return candidates.into_iter().find(|path| path.join("Contents/Info.plist").is_file());
    }

    #[allow(unreachable_code)]
    None
}

fn locate_wowsilicon_app(app_handle: &tauri::AppHandle) -> Option<PathBuf> {
    let installed = detect_installed_wowsilicon_app();
    let bundled = app_handle
        .path()
        .resource_dir()
        .ok()
        .map(|resources| resources.join("wowsilicon/WoWSilicon.app"))
        .filter(|path| path.join("Contents/Info.plist").is_file());

    #[cfg(target_os = "macos")]
    if let (Some(installed_path), Some(bundled_path)) = (&installed, &bundled) {
        if let (Some(installed_version), Some(bundled_version)) = (
            wowsilicon_app_version(installed_path),
            wowsilicon_app_version(bundled_path),
        ) {
            if compare_dotted_versions(&bundled_version, &installed_version).is_gt() {
                return Some(bundled_path.clone());
            }
        }
    }

    installed.or(bundled)
}

#[cfg(target_os = "macos")]
fn wowsilicon_app_version(app_path: &Path) -> Option<String> {
    Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(app_path.join("Contents/Info.plist"))
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|version| version.trim().to_string())
        .filter(|version| !version.is_empty())
}

fn compare_dotted_versions(left: &str, right: &str) -> std::cmp::Ordering {
    let left_parts = left
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect::<Vec<_>>();
    let right_parts = right
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect::<Vec<_>>();
    for index in 0..left_parts.len().max(right_parts.len()) {
        let ordering = left_parts.get(index).copied().unwrap_or(0).cmp(
            &right_parts.get(index).copied().unwrap_or(0),
        );
        if !ordering.is_eq() {
            return ordering;
        }
    }
    std::cmp::Ordering::Equal
}

#[tauri::command]
fn get_reforged_mac_runtime(app_handle: tauri::AppHandle) -> Result<ReforgedMacRuntime, String> {
    let config = load_reforged_install_config(&app_handle)?;
    let detected_app = locate_wowsilicon_app(&app_handle);

    #[cfg(target_os = "macos")]
    let supported = true;
    #[cfg(not(target_os = "macos"))]
    let supported = false;

    #[cfg(target_os = "macos")]
    let app_version = detected_app.as_deref().and_then(wowsilicon_app_version);
    #[cfg(not(target_os = "macos"))]
    let app_version: Option<String> = None;
    let shortcut_export_supported = app_version
        .as_deref()
        .is_some_and(|version| !compare_dotted_versions(version, "3.2.2").is_lt());

    Ok(ReforgedMacRuntime {
        supported,
        apple_silicon: cfg!(target_arch = "aarch64"),
        app_installed: detected_app.is_some(),
        app_version,
        shortcut_export_supported,
        app_path: detected_app.map(|path| path.to_string_lossy().to_string()),
        launch_shortcut: config.as_ref().and_then(|value| value.macos_launch_shortcut.clone()),
        launch_shortcut_name: config.and_then(|value| value.macos_launch_shortcut_name),
    })
}

#[tauri::command]
fn set_reforged_macos_shortcut(
    app_handle: tauri::AppHandle,
    shortcut_path: String,
) -> Result<ReforgedMacRuntime, String> {
    #[cfg(target_os = "macos")]
    {
        let shortcut = PathBuf::from(&shortcut_path);
        if shortcut.extension().and_then(|value| value.to_str()) != Some("shortcut")
            || !shortcut.is_file()
        {
            return Err("Choose the .shortcut file exported by WoWSilicon for Reforged.".to_string());
        }

        let parsed_name = Command::new("/usr/bin/plutil")
            .args(["-extract", "WFWorkflowName", "raw", "-o", "-"])
            .arg(&shortcut)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty());
        let shortcut_name = parsed_name
            .or_else(|| shortcut.file_stem().map(|name| name.to_string_lossy().to_string()))
            .ok_or_else(|| "Unable to read the WoWSilicon shortcut name.".to_string())?;

        let mut config = load_reforged_install_config(&app_handle)?
            .ok_or_else(|| "Choose the Reforged install folder first.".to_string())?;
        config.macos_launch_shortcut = Some(shortcut.to_string_lossy().to_string());
        config.macos_launch_shortcut_name = Some(shortcut_name);
        save_reforged_install_config(&app_handle, &config)?;
        return get_reforged_mac_runtime(app_handle);
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app_handle, shortcut_path);
        Err("The WoWSilicon profile shortcut is only available on macOS.".to_string())
    }
}

#[tauri::command]
fn open_wowsilicon_app(app_handle: tauri::AppHandle) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let app_path = locate_wowsilicon_app(&app_handle)
            .ok_or_else(|| "WoWSilicon is missing. Repair this launcher installation or install WoWSilicon from its official release.".to_string())?;
        let status = Command::new("/usr/bin/open")
            .arg(&app_path)
            .status()
            .map_err(|error| format!("Unable to open WoWSilicon: {error}"))?;
        if status.success() {
            return Ok("WoWSilicon opened.".to_string());
        }
        return Err("macOS could not open WoWSilicon.".to_string());
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = app_handle;
        Err("WoWSilicon is available only on macOS.".to_string())
    }
}

#[tauri::command]
fn get_recent_wowsilicon_shortcut_directory() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let mut newest: Option<(SystemTime, PathBuf)> = None;
        for export_dir in fs::read_dir(env::temp_dir()).ok()?.flatten() {
            let dir_path = export_dir.path();
            if !export_dir.file_name().to_string_lossy().starts_with("WoWSilicon-Shortcut-") {
                continue;
            }
            let Ok(shortcuts) = fs::read_dir(&dir_path) else { continue };
            for shortcut in shortcuts.flatten() {
                let path = shortcut.path();
                if path.extension().and_then(|value| value.to_str()) != Some("shortcut") {
                    continue;
                }
                let Ok(modified) = shortcut.metadata().and_then(|metadata| metadata.modified()) else { continue };
                if newest.as_ref().is_none_or(|(last_modified, _)| modified > *last_modified) {
                    newest = Some((modified, dir_path.clone()));
                }
            }
        }
        return newest.map(|(_, directory)| directory.to_string_lossy().to_string());
    }

    #[cfg(not(target_os = "macos"))]
    None
}

fn save_verified_reforged_manifest(
    app_handle: &tauri::AppHandle,
    install_dir: &Path,
    manifest_sha256: Option<String>,
) -> Result<(), String> {
    let Some(mut config) = load_reforged_install_config(app_handle)? else {
        return Ok(());
    };

    if Path::new(&config.install_dir) != install_dir {
        return Ok(());
    }

    config.last_verified_manifest_sha256 = manifest_sha256;
    save_reforged_install_config(app_handle, &config)
}

fn required_reforged_install_dir(app_handle: &tauri::AppHandle) -> Result<PathBuf, String> {
    let install_dir = load_saved_reforged_install_dir(app_handle)?.ok_or_else(|| {
        "Choose where Aethro: Reforged should be installed first.".to_string()
    })?;

    if !install_dir.is_dir() {
        return Err(format!(
            "The selected Reforged folder no longer exists: {}.",
            install_dir.display()
        ));
    }

    Ok(install_dir)
}

fn check_manifest_files(
    _game_name: &str,
    game_id: &str,
    display_name: &str,
    channel: &str,
    manifest_files: &[ShadowsManifestFile],
    install_dir: &Path,
    app_handle: Option<&tauri::AppHandle>,
    progress_event: &str,
) -> Result<ModpackCheckResult, String> {
    let mut files = Vec::with_capacity(manifest_files.len());
    let total_bytes = manifest_files
        .iter()
        .filter_map(|file| file.size_bytes)
        .sum::<u64>();
    let mut checked_bytes = 0_u64;

    for (index, manifest_file) in manifest_files.iter().enumerate() {
        if !is_real_sha256(&manifest_file.sha256) {
            files.push(ModpackFileStatus {
                path: manifest_file.path.clone(),
                status: "invalidManifest".to_string(),
                expected_sha256: Some(manifest_file.sha256.clone()),
                actual_sha256: None,
                size_bytes: manifest_file.size_bytes,
            });
            checked_bytes += manifest_file.size_bytes.unwrap_or(0);
            if let Some(app_handle) = app_handle {
                emit_managed_progress(
                    app_handle,
                    progress_event,
                    "checking",
                    format!("Checking {}", manifest_file.path),
                    Some(manifest_file.path.clone()),
                    index + 1,
                    manifest_files.len(),
                    checked_bytes,
                    total_bytes,
                );
            }
            continue;
        }

        let file_path = safe_join(install_dir, &manifest_file.path)?;
        if !file_path.exists() {
            files.push(ModpackFileStatus {
                path: manifest_file.path.clone(),
                status: "missing".to_string(),
                expected_sha256: Some(manifest_file.sha256.clone()),
                actual_sha256: None,
                size_bytes: manifest_file.size_bytes,
            });
            checked_bytes += manifest_file.size_bytes.unwrap_or(0);
            if let Some(app_handle) = app_handle {
                emit_managed_progress(
                    app_handle,
                    progress_event,
                    "checking",
                    format!("Checking {}", manifest_file.path),
                    Some(manifest_file.path.clone()),
                    index + 1,
                    manifest_files.len(),
                    checked_bytes,
                    total_bytes,
                );
            }
            continue;
        }

        let actual_size = fs::metadata(&file_path)
            .map_err(|e| format!("Unable to inspect {}: {e}", file_path.display()))?
            .len();
        let size_matches = manifest_file
            .size_bytes
            .map_or(true, |expected| expected == actual_size);
        // A size mismatch already proves the file needs replacement. Avoid reading a
        // potentially multi-gigabyte archive from disk just to reach the same result.
        let actual_sha256 = if size_matches {
            Some(sha256_file(&file_path)?)
        } else {
            None
        };
        let status = if actual_sha256
            .as_deref()
            .is_some_and(|actual| actual.eq_ignore_ascii_case(&manifest_file.sha256))
        {
            "ok"
        } else {
            "changed"
        };

        files.push(ModpackFileStatus {
            path: manifest_file.path.clone(),
            status: status.to_string(),
            expected_sha256: Some(manifest_file.sha256.clone()),
            actual_sha256,
            size_bytes: manifest_file.size_bytes,
        });
        checked_bytes += manifest_file.size_bytes.unwrap_or(0);
        if let Some(app_handle) = app_handle {
            emit_managed_progress(
                app_handle,
                progress_event,
                "checking",
                format!("Checking {}", manifest_file.path),
                Some(manifest_file.path.clone()),
                index + 1,
                manifest_files.len(),
                checked_bytes,
                total_bytes,
            );
        }
    }

    let ok_files = files.iter().filter(|file| file.status == "ok").count();
    let missing_files = files.iter().filter(|file| file.status == "missing").count();
    let changed_files = files.iter().filter(|file| file.status == "changed").count();
    let invalid_manifest_files = files
        .iter()
        .filter(|file| file.status == "invalidManifest")
        .count();

    Ok(ModpackCheckResult {
        game_id: game_id.to_string(),
        display_name: display_name.to_string(),
        channel: channel.to_string(),
        manifest_sha256: None,
        install_dir: install_dir.to_string_lossy().to_string(),
        total_files: files.len(),
        ok_files,
        missing_files,
        changed_files,
        invalid_manifest_files,
        ready: missing_files == 0 && changed_files == 0 && invalid_manifest_files == 0,
        files,
    })
}

fn check_shadows_manifest_files(
    manifest: &ShadowsManifest,
    install_dir: &Path,
    app_handle: Option<&tauri::AppHandle>,
) -> Result<ModpackCheckResult, String> {
    check_manifest_files(
        "Shadows",
        &manifest.game_id,
        &manifest.display_name,
        &manifest.channel,
        &manifest.files,
        install_dir,
        app_handle,
        "shadows-repair-progress",
    )
}

fn reforged_manifest_files(manifest: &ReforgedManifest) -> &[ShadowsManifestFile] {
    manifest.files.as_deref().unwrap_or(&[])
}

fn is_unsupported_reforged_managed_file(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    normalized.eq_ignore_ascii_case(REFORGED_D3D9_RELATIVE_PATH)
        || normalized.eq_ignore_ascii_case(REFORGED_DATA_REALMLIST_RELATIVE_PATH)
}

fn active_reforged_manifest_files(manifest: &ReforgedManifest) -> Vec<ShadowsManifestFile> {
    reforged_manifest_files(manifest)
        .iter()
        .filter(|file| {
            !is_unsupported_reforged_managed_file(&file.path)
                && !is_wowsilicon_managed_file(&file.path)
        })
        .cloned()
        .collect()
}

fn is_wowsilicon_managed_file(path: &str) -> bool {
    let normalized = path.replace('\\', "/");

    #[cfg(target_os = "macos")]
    let managed_files = REFORGED_WOWSILICON_RELATIVE_PATHS;
    #[cfg(not(target_os = "macos"))]
    let managed_files = REFORGED_MACOS_LOADER_RELATIVE_PATHS;

    managed_files
        .iter()
        .any(|managed| normalized.eq_ignore_ascii_case(managed))
}

fn reforged_manifest_game_id(manifest: &ReforgedManifest) -> &str {
    manifest.game_id.as_deref().unwrap_or("reforged")
}

fn reforged_manifest_channel(manifest: &ReforgedManifest) -> &str {
    manifest.channel.as_deref().unwrap_or("stable-client")
}

fn reforged_manifest_display_name(manifest: &ReforgedManifest) -> &str {
    manifest
        .display_name
        .as_deref()
        .unwrap_or("Aethro: Reforged")
}

fn parse_wow_account_name(config_text: &str) -> Option<String> {
    config_text.lines().find_map(|line| {
        let trimmed = line.trim();
        let rest = trimmed.strip_prefix("SET accountName ")?;
        let account_name = rest.trim().trim_matches('"').trim();
        if account_name.is_empty() {
            None
        } else {
            Some(account_name.to_string())
        }
    })
}

fn reforged_config_path(install_dir: &Path) -> PathBuf {
    install_dir.join("WTF").join("Config.wtf")
}

fn is_wow_realm_list_line(line: &str) -> bool {
    line.trim()
        .to_ascii_lowercase()
        .starts_with("set realmlist ")
}

fn parse_wow_realm_list(config_text: &str) -> Option<String> {
    config_text.lines().find_map(|line| {
        let trimmed = line.trim();
        if !is_wow_realm_list_line(trimmed) {
            return None;
        }

        trimmed
            .split_once(' ')
            .and_then(|(_, rest)| rest.trim().split_once(' '))
            .map(|(_, value)| value.trim().trim_matches('"').trim().to_string())
            .filter(|value| !value.is_empty())
    })
}

fn check_reforged_realm_list_file(install_dir: &Path) -> ModpackFileStatus {
    let config_path = reforged_config_path(install_dir);
    let config_text = fs::read_to_string(&config_path).ok();
    let status = match config_text.as_deref().and_then(parse_wow_realm_list) {
        Some(realm_list) if realm_list.eq_ignore_ascii_case(REFORGED_REALMLIST_HOST) => "ok",
        Some(_) => "changed",
        None if config_path.exists() => "changed",
        None => "missing",
    };
    let size_bytes = config_text.as_ref().map(|text| text.len() as u64);

    ModpackFileStatus {
        path: REFORGED_CONFIG_RELATIVE_PATH.to_string(),
        status: status.to_string(),
        expected_sha256: None,
        actual_sha256: None,
        size_bytes,
    }
}

fn check_reforged_data_realm_list_file(install_dir: &Path) -> ModpackFileStatus {
    let config_path = install_dir.join(REFORGED_DATA_REALMLIST_RELATIVE_PATH);
    let config_text = fs::read_to_string(&config_path).ok();
    let status = match config_text.as_deref().and_then(parse_wow_realm_list) {
        Some(realm_list) if realm_list.eq_ignore_ascii_case(REFORGED_REALMLIST_HOST) => "ok",
        Some(_) => "changed",
        None if config_path.exists() => "changed",
        None => "missing",
    };
    let size_bytes = config_text.as_ref().map(|text| text.len() as u64);

    ModpackFileStatus {
        path: REFORGED_DATA_REALMLIST_RELATIVE_PATH.to_string(),
        status: status.to_string(),
        expected_sha256: None,
        actual_sha256: None,
        size_bytes,
    }
}

fn check_reforged_realm_list(
    install_dir: &Path,
    manifest: &ReforgedManifest,
    app_handle: Option<&tauri::AppHandle>,
) -> Result<ModpackCheckResult, String> {
    let mut files = vec![
        check_reforged_realm_list_file(install_dir),
        check_reforged_data_realm_list_file(install_dir),
    ];

    let managed_files = active_reforged_manifest_files(manifest);
    if !managed_files.is_empty() {
        let managed_result = check_manifest_files(
            "Reforged",
            reforged_manifest_game_id(manifest),
            reforged_manifest_display_name(manifest),
            reforged_manifest_channel(manifest),
            &managed_files,
            install_dir,
            app_handle,
            "reforged-repair-progress",
        )?;
        files.extend(managed_result.files);
    }

    let ok_files = files.iter().filter(|file| file.status == "ok").count();
    let missing_files = files.iter().filter(|file| file.status == "missing").count();
    let changed_files = files.iter().filter(|file| file.status == "changed").count();
    let invalid_manifest_files = files
        .iter()
        .filter(|file| file.status == "invalidManifest")
        .count();
    let total_files = files.len();

    Ok(ModpackCheckResult {
        game_id: reforged_manifest_game_id(manifest).to_string(),
        display_name: reforged_manifest_display_name(manifest).to_string(),
        channel: reforged_manifest_channel(manifest).to_string(),
        manifest_sha256: manifest.source_sha256.clone(),
        install_dir: install_dir.to_string_lossy().to_string(),
        total_files,
        ok_files,
        missing_files,
        changed_files,
        invalid_manifest_files,
        ready: missing_files == 0 && changed_files == 0 && invalid_manifest_files == 0,
        files,
    })
}

fn update_wow_config_setting(install_dir: &Path, key: &str, value: &str) -> Result<(), String> {
    let config_path = reforged_config_path(install_dir);
    let lines = fs::read_to_string(&config_path)
        .map(|text| text.lines().map(str::to_string).collect::<Vec<_>>())
        .unwrap_or_default();
    let desired_line = format!("SET {key} \"{value}\"");
    let setting_prefix = format!("SET {key} ");
    let mut updated_lines = Vec::with_capacity(lines.len() + 1);
    let mut found = false;

    for line in lines {
        if line.trim_start().starts_with(&setting_prefix) {
            if !found {
                updated_lines.push(desired_line.clone());
                found = true;
            }
            continue;
        }

        updated_lines.push(line);
    }

    if !found {
        updated_lines.push(desired_line);
    }

    let parent = config_path
        .parent()
        .ok_or_else(|| "Unable to resolve Reforged WTF folder.".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("Unable to create Reforged WTF folder: {e}"))?;
    fs::write(&config_path, format!("{}\n", updated_lines.join("\n")))
        .map_err(|e| format!("Unable to update Reforged config: {e}"))
}

fn update_reforged_realm_list(install_dir: &Path) -> Result<(), String> {
    update_wow_config_setting(install_dir, "realmList", REFORGED_REALMLIST_HOST)
}

fn update_reforged_data_realm_list(install_dir: &Path) -> Result<(), String> {
    let config_path = safe_join(install_dir, REFORGED_DATA_REALMLIST_RELATIVE_PATH)?;
    let parent = config_path
        .parent()
        .ok_or_else(|| "Unable to resolve Reforged Data realmlist folder.".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Unable to create Reforged Data realmlist folder: {e}"))?;
    fs::write(
        &config_path,
        format!("set realmlist {REFORGED_REALMLIST_HOST}\n"),
    )
    .map_err(|e| format!("Unable to update Reforged Data realmlist: {e}"))
}

fn update_reforged_addon_config(install_dir: &Path) -> Result<(), String> {
    update_wow_config_setting(install_dir, "checkAddonVersion", "0")
}

fn update_reforged_music_volume(install_dir: &Path) -> Result<(), String> {
    let config_path = reforged_config_path(install_dir);
    let current_volume = fs::read_to_string(&config_path).ok().and_then(|config| {
        config.lines().find_map(|line| {
            line.trim()
                .strip_prefix("SET Sound_MusicVolume ")
                .map(|value| value.trim().trim_matches('"').trim().to_string())
        })
    });
    let should_set_default = current_volume
        .as_deref()
        .and_then(|value| value.parse::<f32>().ok())
        .is_none_or(|volume| volume >= 0.99);

    if should_set_default {
        update_wow_config_setting(install_dir, "Sound_MusicVolume", REFORGED_DEFAULT_MUSIC_VOLUME)?;
    }

    Ok(())
}
#[cfg(target_os = "windows")]
fn disable_reforged_d3d9_dll(install_dir: &Path) -> Result<(), String> {
    let d3d9_path = safe_join(install_dir, REFORGED_D3D9_RELATIVE_PATH)?;
    if !d3d9_path.exists() {
        return Ok(());
    }

    let disabled_path = safe_join(install_dir, REFORGED_DISABLED_D3D9_RELATIVE_PATH)?;
    if disabled_path.exists() {
        fs::remove_file(&d3d9_path)
            .map_err(|e| format!("Unable to disable Reforged d3d9.dll: {e}"))?;
        return Ok(());
    }

    fs::rename(&d3d9_path, &disabled_path)
        .map_err(|e| format!("Unable to disable Reforged d3d9.dll: {e}"))
}

fn remove_obsolete_reforged_addons(install_dir: &Path) -> Result<(), String> {
    for (addon_name, relative_path) in OBSOLETE_REFORGED_ADDONS {
        let addon_path = safe_join(install_dir, relative_path)?;
        if addon_path.exists() {
            fs::remove_dir_all(&addon_path)
                .map_err(|e| format!("Unable to remove obsolete {addon_name} addon: {e}"))?;
        }
    }

    Ok(())
}

fn collect_reforged_addon_state_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }

    let entries =
        fs::read_dir(dir).map_err(|e| format!("Unable to read Reforged WTF folder: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Unable to read Reforged WTF entry: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_reforged_addon_state_files(&path, files)?;
            continue;
        }

        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("AddOns.txt"))
        {
            files.push(path);
        }
    }

    Ok(())
}

fn enable_reforged_addons_in_state_file(path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut lines = text.lines().map(str::to_string).collect::<Vec<_>>();

    lines.retain(|line| {
        line.split_once(':')
            .is_none_or(|(addon, _)| {
                !OBSOLETE_REFORGED_ADDONS
                    .iter()
                    .any(|(obsolete_addon, _)| addon.trim().eq_ignore_ascii_case(obsolete_addon))
            })
    });

    for addon in REQUIRED_REFORGED_ADDONS {
        let prefix = format!("{addon}:");
        let desired_line = format!("{addon}: enabled");
        let mut found = false;

        for line in &mut lines {
            if line.trim_start().starts_with(&prefix) {
                *line = desired_line.clone();
                found = true;
                break;
            }
        }

        if !found {
            lines.push(desired_line);
        }
    }

    fs::write(path, format!("{}\n", lines.join("\n")))
        .map_err(|e| format!("Unable to update Reforged addon state: {e}"))
}

fn enable_required_reforged_addons(install_dir: &Path) -> Result<(), String> {
    let account_dir = install_dir.join("WTF").join("Account");
    let mut addon_state_files = Vec::new();
    collect_reforged_addon_state_files(&account_dir, &mut addon_state_files)?;

    for addon_state_file in addon_state_files {
        enable_reforged_addons_in_state_file(&addon_state_file)?;
    }

    Ok(())
}

fn detect_reforged_account_in_dir(install_dir: &Path) -> Option<LocalReforgedAccount> {
    if !is_reforged_client_dir(install_dir) {
        return Some(LocalReforgedAccount {
            install_dir: Some(install_dir.to_string_lossy().to_string()),
            is_client_installed: false,
            account_name: None,
            source: None,
            config_path: None,
            message: Some("Folder selected. Install / Repair will download the Reforged client here.".to_string()),
        });
    }

    let config_path = reforged_config_path(install_dir);
    let config_text = fs::read_to_string(&config_path).ok();
    let config_path_display = config_text
        .as_ref()
        .map(|_| config_path.to_string_lossy().to_string());
    let account_name = config_text.as_deref().and_then(parse_wow_account_name);

    Some(LocalReforgedAccount {
        install_dir: Some(install_dir.to_string_lossy().to_string()),
        is_client_installed: is_valid_reforged_client_dir(install_dir),
        account_name,
        source: config_path_display
            .as_ref()
            .map(|_| "WoW 3.3.5a Config.wtf".to_string()),
        config_path: config_path_display,
        message: None,
    })
}

fn find_reforged_executable(
    install_dir: &Path,
    launch: Option<&ReforgedManifestLaunch>,
) -> Result<PathBuf, String> {
    let executable = launch
        .and_then(|launch| launch.executable.as_deref())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("Wow.exe");
    let executable_path = safe_join(install_dir, executable)?;

    if !executable_path.exists() {
        return Err(format!(
            "Aethro: Reforged is missing {}. Run Install / Repair Setup first.",
            executable
        ));
    }

    Ok(executable_path)
}

fn manifest_requires_wow_exe(manifest: &ReforgedManifest) -> bool {
    reforged_manifest_files(manifest).iter().any(|file| {
        file.path.replace('\\', "/").eq_ignore_ascii_case("Wow.exe") && file.required
    })
}

#[cfg(test)]
fn verify_reforged_launch_ready(
    install_dir: &Path,
    manifest: &ReforgedManifest,
) -> Result<ModpackCheckResult, String> {
    if !manifest_requires_wow_exe(manifest) {
        return Err("The Reforged manifest must declare Wow.exe as a required managed file.".to_string());
    }

    let verification = check_reforged_realm_list(install_dir, manifest, None)?;
    if !verification.ready {
        return Err("Reforged verification failed. Run Install / Repair Setup before launching.".to_string());
    }
    Ok(verification)
}

fn require_verified_and_authorized_launch(verification_ready: bool, authorization_allowed: bool) -> Result<(), String> {
    if !verification_ready {
        return Err("Reforged verification failed. The game was not launched.".to_string());
    }
    if !authorization_allowed {
        return Err("Reforged launch authorization was rejected. The game was not launched.".to_string());
    }
    Ok(())
}

fn parse_reforged_launch_authorization(body: &str) -> Result<ReforgedLaunchAuthorizationResponse, String> {
    serde_json::from_str::<ReforgedLaunchAuthorizationResponse>(body)
        .map_err(|_| "Reforged launch authorization returned an invalid response.".to_string())
}

async fn authorize_reforged_launch(
    access_token: &str,
    device_id: &str,
    manifest_sha256: &str,
    sso_protocol: Option<u32>,
) -> Result<Option<String>, String> {
    if access_token.trim().is_empty() {
        return Err("Reforged launch authorization requires an active Aethro session.".to_string());
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECONDS))
        .build()
        .map_err(|e| format!("Unable to create Reforged authorization client: {e}"))?;
    let mut payload = serde_json::json!({
        "device_id": device_id,
        "manifest_sha256": manifest_sha256,
        "launcher_version": env!("CARGO_PKG_VERSION"),
    });
    if sso_protocol == Some(1) {
        payload["sso_protocol"] = serde_json::json!(1);
    }
    let response = client
        .post(REFORGED_LAUNCH_AUTHORIZATION_URL)
        .bearer_auth(access_token)
        .json(&payload)
        .send()
        .await
        .map_err(|_| "Unable to reach Reforged launch authorization. The game was not launched.".to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "Reforged launch authorization was rejected (HTTP {status}). The game was not launched."
        ));
    }
    let body = response
        .text()
        .await
        .map_err(|_| "Unable to read Reforged launch authorization. The game was not launched.".to_string())?;
    let authorization = parse_reforged_launch_authorization(&body)?;
    require_verified_and_authorized_launch(true, authorization.allowed)?;
    if sso_protocol == Some(1) {
        let credential = authorization.sso
            .ok_or_else(|| "Reforged secure login is unavailable. Try launching again.".to_string())?;
        return credential.handoff().map(Some);
    }
    Ok(None)
}

fn prepare_reforged_install_for_launch(install_dir: &Path) -> Result<(), String> {
    remove_reforged_wowsilicon_files(install_dir)?;
    update_reforged_realm_list(install_dir)?;
    update_reforged_data_realm_list(install_dir)?;
    update_reforged_addon_config(install_dir)?;
    update_reforged_music_volume(install_dir)?;
    remove_obsolete_reforged_addons(install_dir)?;
    enable_required_reforged_addons(install_dir)
}

fn remove_reforged_wowsilicon_files(install_dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let _ = install_dir;
        return Ok(());
    }

    #[cfg(not(target_os = "macos"))]
    {
        for relative_path in REFORGED_MACOS_LOADER_RELATIVE_PATHS {
            let file_path = safe_join(install_dir, relative_path)?;
            if file_path.is_file() {
                fs::remove_file(&file_path).map_err(|error| {
                    format!(
                        "Unable to remove the macOS-only Reforged compatibility file {}: {error}",
                        file_path.display()
                    )
                })?;
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn reforged_wine_prefix(app_handle: &tauri::AppHandle) -> Result<PathBuf, String> {
    let prefix = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| format!("Unable to locate launcher data folder: {e}"))?
        .join("reforged-wineprefix");
    fs::create_dir_all(&prefix)
        .map_err(|e| format!("Unable to create the Reforged Wine prefix: {e}"))?;
    Ok(prefix)
}

#[cfg(target_os = "linux")]
fn launch_reforged_with_wine(
    app_handle: &tauri::AppHandle,
    install_dir: &Path,
    executable_path: &Path,
    launch_args: &[String],
    handoff: Option<&str>,
) -> Result<(), String> {
    let wine_prefix = reforged_wine_prefix(app_handle)?;
    let mut command = Command::new("wine");
    configure_reforged_sso(&mut command, handoff);
    command.env("WINEPREFIX", &wine_prefix)
        .current_dir(install_dir)
        .arg(executable_path)
        .args(launch_args)
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "Wine is required to run Aethro: Reforged on Linux. Install Wine (including its 64-bit support) from your distribution, then restart the launcher.".to_string()
            } else {
                format!(
                    "Unable to start Reforged with Wine. Ensure Wine is installed and try again: {error}"
                )
            }
        })?;
    Ok(())
}

fn collect_regular_files(root: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    if !root.exists() {
        return Ok(());
    }

    for entry in
        fs::read_dir(root).map_err(|e| format!("Unable to read folder {}: {e}", root.display()))?
    {
        let entry = entry.map_err(|e| format!("Unable to read folder entry: {e}"))?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("Unable to inspect {}: {e}", entry.path().display()))?;

        if file_type.is_dir() {
            collect_regular_files(&entry.path(), files)?;
        } else if file_type.is_file() {
            files.push(entry.path());
        }
    }

    Ok(())
}

fn remove_empty_child_dirs(root: &Path) -> Result<(), String> {
    if !root.exists() {
        return Ok(());
    }

    for entry in
        fs::read_dir(root).map_err(|e| format!("Unable to read folder {}: {e}", root.display()))?
    {
        let entry = entry.map_err(|e| format!("Unable to read folder entry: {e}"))?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("Unable to inspect {}: {e}", entry.path().display()))?;

        if file_type.is_dir() {
            remove_empty_child_dirs(&entry.path())?;
            if fs::read_dir(entry.path())
                .map_err(|e| format!("Unable to read folder {}: {e}", entry.path().display()))?
                .next()
                .is_none()
            {
                fs::remove_dir(entry.path())
                    .map_err(|e| format!("Unable to remove empty folder: {e}"))?;
            }
        }
    }

    Ok(())
}

fn manifest_path_from_file(install_dir: &Path, file_path: &Path) -> Result<String, String> {
    let relative = file_path
        .strip_prefix(install_dir)
        .map_err(|e| format!("Unable to resolve installed file path: {e}"))?;
    let mut parts = Vec::new();

    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::CurDir => {}
            _ => {
                return Err(format!(
                    "Installed file path is not allowed: {}",
                    file_path.display()
                ))
            }
        }
    }

    Ok(parts.join("/"))
}

fn cleanup_extra_manifest_files(
    game_name: &str,
    remove_extra_files_under: Option<&[String]>,
    manifest_files: &[ShadowsManifestFile],
    install_dir: &Path,
) -> Result<usize, String> {
    let cleanup_roots = match remove_extra_files_under {
        Some(roots) if !roots.is_empty() => roots,
        _ => return Ok(0),
    };
    let manifest_paths = manifest_files
        .iter()
        .map(|file| file.path.as_str())
        .collect::<HashSet<_>>();
    let mut removed = 0;

    for cleanup_root in cleanup_roots {
        let root_dir = safe_join(install_dir, cleanup_root)?;
        let mut installed_files = Vec::new();
        collect_regular_files(&root_dir, &mut installed_files)?;

        for installed_file in installed_files {
            let manifest_path = manifest_path_from_file(install_dir, &installed_file)?;
            if manifest_paths.contains(manifest_path.as_str()) {
                continue;
            }

            fs::remove_file(&installed_file).map_err(|e| {
                format!(
                    "Unable to remove old {game_name} file {}: {e}",
                    installed_file.display()
                )
            })?;
            removed += 1;
        }

        remove_empty_child_dirs(&root_dir)?;
    }

    Ok(removed)
}

fn validate_manifest_download_url(
    url: &str,
    game_name: &str,
    path_prefix: &str,
) -> Result<reqwest::Url, String> {
    let parsed =
        reqwest::Url::parse(url).map_err(|e| format!("Invalid {game_name} file URL: {e}"))?;
    let host = parsed.host_str().unwrap_or_default();

    if parsed.scheme() != "https" || host != "aethro.net" {
        return Err(format!("{game_name} file URL is not allowed: {url}"));
    }

    if !parsed.path().starts_with(path_prefix) {
        return Err(format!(
            "{game_name} file URL is outside the game folder: {url}"
        ));
    }

    Ok(parsed)
}

fn emit_managed_progress(
    app_handle: &tauri::AppHandle,
    event_name: &str,
    phase: &str,
    message: impl Into<String>,
    current_file: Option<String>,
    current_index: usize,
    total_files: usize,
    downloaded_bytes: u64,
    total_bytes: u64,
) {
    let _ = app_handle.emit(
        event_name,
        ShadowsRepairProgress {
            phase: phase.to_string(),
            message: message.into(),
            current_file,
            current_index,
            total_files,
            downloaded_bytes,
            total_bytes,
        },
    );
}

fn emit_shadows_progress(
    app_handle: &tauri::AppHandle,
    phase: &str,
    message: impl Into<String>,
    current_file: Option<String>,
    current_index: usize,
    total_files: usize,
    downloaded_bytes: u64,
    total_bytes: u64,
) {
    emit_managed_progress(
        app_handle,
        "shadows-repair-progress",
        phase,
        message,
        current_file,
        current_index,
        total_files,
        downloaded_bytes,
        total_bytes,
    );
}

fn emit_reforged_progress(
    app_handle: &tauri::AppHandle,
    phase: &str,
    message: impl Into<String>,
    current_file: Option<String>,
    current_index: usize,
    total_files: usize,
    downloaded_bytes: u64,
    total_bytes: u64,
) {
    emit_managed_progress(
        app_handle,
        "reforged-repair-progress",
        phase,
        message,
        current_file,
        current_index,
        total_files,
        downloaded_bytes,
        total_bytes,
    );
}

struct DownloadProgress<'a> {
    app_handle: &'a tauri::AppHandle,
    event_name: &'a str,
    current_file: String,
    current_index: usize,
    total_files: usize,
    downloaded_before_file: u64,
    total_bytes: u64,
}

async fn download_manifest_file(
    client: &reqwest::Client,
    install_dir: &Path,
    manifest_file: &ShadowsManifestFile,
    game_name: &str,
    path_prefix: &str,
    progress: Option<DownloadProgress<'_>>,
) -> Result<u64, String> {
    if !is_real_sha256(&manifest_file.sha256) {
        return Err(format!(
            "Cannot download {} because its manifest hash is invalid.",
            manifest_file.path
        ));
    }

    let url = manifest_file.url.as_deref().ok_or_else(|| {
        format!(
            "Manifest file is missing a download URL: {}",
            manifest_file.path
        )
    })?;
    let parsed_url = validate_manifest_download_url(url, game_name, path_prefix)?;
    let file_path = safe_join(install_dir, &manifest_file.path)?;

    if let Some(parent) = file_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Unable to create folder for {}: {e}", manifest_file.path))?;
    }

    let file_name = file_path
        .file_name()
        .ok_or_else(|| format!("Manifest path has no file name: {}", manifest_file.path))?
        .to_string_lossy();
    let temp_path = file_path.with_file_name(format!("{file_name}.download"));
    let expected_size = manifest_file.size_bytes;
    let browser_download = progress.as_ref().is_some_and(|p| p.event_name == "reforged-browser-progress");

    for attempt in 1..=DOWNLOAD_MAX_ATTEMPTS {
        if browser_download && browser_pause_requested() { return Err(BROWSER_PAUSED.into()); }
        let mut resume_at = temp_path.metadata().map(|metadata| metadata.len()).unwrap_or(0);

        if let Some(expected_size) = expected_size {
            if resume_at > expected_size {
                let _ = fs::remove_file(&temp_path);
                resume_at = 0;
            } else if resume_at == expected_size {
                let actual_sha256 = sha256_file(&temp_path)?;
                if actual_sha256.eq_ignore_ascii_case(&manifest_file.sha256) {
                    if file_path.exists() {
                        fs::remove_file(&file_path).map_err(|e| {
                            format!(
                                "Unable to replace existing file {}: {e}",
                                manifest_file.path
                            )
                        })?;
                    }

                    fs::rename(&temp_path, &file_path).map_err(|e| {
                        format!("Unable to finish download for {}: {e}", manifest_file.path)
                    })?;
                    return Ok(expected_size);
                }

                let _ = fs::remove_file(&temp_path);
                resume_at = 0;
            }
        }

        let mut request = client
            .get(parsed_url.clone())
            .header(reqwest::header::ACCEPT_ENCODING, "identity");
        if resume_at > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={resume_at}-"));
        }

        let response_result = if browser_download {
            tokio::select! {
                result = request.send() => result,
                _ = wait_for_browser_pause() => return Err(BROWSER_PAUSED.into()),
            }
        } else { request.send().await };
        let mut response = match response_result {
            Ok(response) => response,
            Err(err) => {
                if attempt == DOWNLOAD_MAX_ATTEMPTS {
                    return Err(format!(
                        "Unable to start download for {} after {} attempts: {err}. Your partial download was kept; retry the repair to resume.",
                        manifest_file.path, DOWNLOAD_MAX_ATTEMPTS
                    ));
                }

                sleep(download_retry_delay(attempt)).await;
                continue;
            }
        };

        if response.status().is_server_error()
            || response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS
        {
            if attempt == DOWNLOAD_MAX_ATTEMPTS {
                return Err(format!(
                    "Download failed for {} after {} attempts with HTTP {}. Your partial download was kept; retry the repair to resume.",
                    manifest_file.path,
                    DOWNLOAD_MAX_ATTEMPTS,
                    response.status()
                ));
            }

            sleep(download_retry_delay(attempt)).await;
            continue;
        }

        if resume_at > 0 && response.status() == reqwest::StatusCode::OK {
            let _ = fs::remove_file(&temp_path);
            continue;
        }

        if resume_at > 0 && response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            let _ = fs::remove_file(&temp_path);
            continue;
        }

        if resume_at > 0 && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(format!(
                "Download resume failed for {} with HTTP {}",
                manifest_file.path,
                response.status()
            ));
        }

        if resume_at == 0 && !response.status().is_success() {
            return Err(format!(
                "Download failed for {} with HTTP {}",
                manifest_file.path,
                response.status()
            ));
        }

        let mut temp_file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&temp_path)
            .await
            .map_err(|e| format!("Unable to write download for {}: {e}", manifest_file.path))?;
        let mut downloaded = resume_at;
        let mut last_emit = resume_at;
        let mut stream_error = None;

        loop {
            let chunk_started = Instant::now();
            let result = if browser_download {
                tokio::select! {
                    result = response.chunk() => result,
                    _ = wait_for_browser_pause() => {
                        temp_file.flush().await.map_err(|e| e.to_string())?;
                        return Err(BROWSER_PAUSED.into());
                    }
                }
            } else { response.chunk().await };
            match result {
                Ok(Some(chunk)) => {
                    downloaded += chunk.len() as u64;
                    if let Some(expected_size) = expected_size {
                        if downloaded > expected_size {
                            let _ = fs::remove_file(&temp_path);
                            return Err(format!(
                                "Downloaded size mismatch for {}. Expected {} bytes, received at least {} bytes.",
                                manifest_file.path, expected_size, downloaded
                            ));
                        }
                    }

                    temp_file.write_all(&chunk).await.map_err(|e| {
                        format!("Unable to write download for {}: {e}", manifest_file.path)
                    })?;

                    if browser_download {
                        let rate = BROWSER_RATE.load(std::sync::atomic::Ordering::Relaxed);
                        if rate > 0 {
                            let delay = Duration::from_secs_f64(chunk.len() as f64 / rate as f64)
                                .saturating_sub(chunk_started.elapsed());
                            tokio::select! {
                                _ = sleep(delay) => {},
                                _ = wait_for_browser_pause() => {
                                    temp_file.flush().await.map_err(|e| e.to_string())?;
                                    return Err(BROWSER_PAUSED.into());
                                }
                            }
                        }
                    }
                    if let Some(progress) = progress.as_ref() {
                        if downloaded.saturating_sub(last_emit) >= 8 * 1024 * 1024 {
                            last_emit = downloaded;
                            emit_managed_progress(
                                progress.app_handle,
                                progress.event_name,
                                "installing",
                                format!("Installing {}", progress.current_file),
                                Some(progress.current_file.clone()),
                                progress.current_index,
                                progress.total_files,
                                progress.downloaded_before_file + downloaded,
                                progress.total_bytes,
                            );
                        }
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    stream_error = Some(err);
                    break;
                }
            }
        }

        temp_file
            .flush()
            .await
            .map_err(|e| format!("Unable to finish download for {}: {e}", manifest_file.path))?;
        drop(temp_file);

        if let Some(err) = stream_error {
            if attempt == DOWNLOAD_MAX_ATTEMPTS {
                return Err(format!(
                    "Unable to read download for {} after {} attempts: {err}",
                    manifest_file.path, DOWNLOAD_MAX_ATTEMPTS
                ));
            }

            sleep(download_retry_delay(attempt)).await;
            continue;
        }

        if let Some(expected_size) = expected_size {
            if downloaded != expected_size {
                if attempt == DOWNLOAD_MAX_ATTEMPTS {
                    let _ = fs::remove_file(&temp_path);
                    return Err(format!(
                        "Downloaded size mismatch for {}. Expected {} bytes, received {} bytes.",
                        manifest_file.path, expected_size, downloaded
                    ));
                }

                sleep(download_retry_delay(attempt)).await;
                continue;
            }
        }

        let actual_sha256 = sha256_file(&temp_path)?;
        if !actual_sha256.eq_ignore_ascii_case(&manifest_file.sha256) {
            let _ = fs::remove_file(&temp_path);
            return Err(format!(
                "Downloaded hash mismatch for {}. Expected {}, received {}.",
                manifest_file.path, manifest_file.sha256, actual_sha256
            ));
        }

        if file_path.exists() {
            fs::remove_file(&file_path).map_err(|e| {
                format!(
                    "Unable to replace existing file {}: {e}",
                    manifest_file.path
                )
            })?;
        }

        fs::rename(&temp_path, &file_path)
            .map_err(|e| format!("Unable to finish download for {}: {e}", manifest_file.path))?;

        return Ok(downloaded);
    }

    Err(format!(
        "Unable to download {} after {} attempts.",
        manifest_file.path, DOWNLOAD_MAX_ATTEMPTS
    ))
}

fn download_retry_delay(attempt: usize) -> Duration {
    let multiplier = 1_u64 << attempt.saturating_sub(1).min(4);
    Duration::from_secs(
        DOWNLOAD_RETRY_DELAY_SECONDS
            .saturating_mul(multiplier)
            .min(DOWNLOAD_MAX_RETRY_DELAY_SECONDS),
    )
}

async fn resolve_fabric_loader_version(
    client: &reqwest::Client,
    minecraft_version: &str,
    configured_loader_version: Option<&str>,
) -> Result<String, String> {
    if let Some(loader_version) = configured_loader_version {
        if !loader_version.trim().is_empty() {
            return Ok(loader_version.trim().to_string());
        }
    }

    let url = format!("https://meta.fabricmc.net/v2/versions/loader/{minecraft_version}");
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Unable to load Fabric versions: {e}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "Fabric versions endpoint returned HTTP {}",
            response.status()
        ));
    }

    let versions = response
        .json::<Vec<FabricLoaderEntry>>()
        .await
        .map_err(|e| format!("Unable to parse Fabric versions: {e}"))?;

    versions
        .iter()
        .find(|entry| entry.loader.stable.unwrap_or(false))
        .or_else(|| versions.first())
        .map(|entry| entry.loader.version.clone())
        .ok_or_else(|| format!("Fabric did not return a loader for Minecraft {minecraft_version}."))
}

async fn install_fabric_launcher_profile(
    client: &reqwest::Client,
    manifest: &ShadowsManifest,
    install_dir: &Path,
) -> Result<(), String> {
    let minecraft = manifest
        .minecraft
        .as_ref()
        .ok_or_else(|| "Shadows manifest is missing Minecraft loader settings.".to_string())?;

    if minecraft.loader != "fabric" {
        return Err(format!(
            "Unsupported Shadows loader: {}. Expected fabric.",
            minecraft.loader
        ));
    }

    let loader_version = resolve_fabric_loader_version(
        client,
        &minecraft.version,
        minecraft.loader_version.as_deref(),
    )
    .await?;
    let fabric_profile_url = format!(
        "https://meta.fabricmc.net/v2/versions/loader/{}/{}/profile/json",
        minecraft.version, loader_version
    );
    let response = client
        .get(&fabric_profile_url)
        .send()
        .await
        .map_err(|e| format!("Unable to download Fabric profile: {e}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "Fabric profile endpoint returned HTTP {}",
            response.status()
        ));
    }

    let profile_text = response
        .text()
        .await
        .map_err(|e| format!("Unable to read Fabric profile: {e}"))?;
    let profile_json = serde_json::from_str::<serde_json::Value>(&profile_text)
        .map_err(|e| format!("Unable to parse Fabric profile JSON: {e}"))?;
    let version_id = profile_json
        .get("id")
        .and_then(|value| value.as_str())
        .ok_or_else(|| "Fabric profile JSON did not include a version id.".to_string())?;

    let minecraft_dir = primary_minecraft_launcher_dir()?;
    let version_dir = minecraft_dir.join("versions").join(version_id);
    fs::create_dir_all(&version_dir)
        .map_err(|e| format!("Unable to create Fabric version folder: {e}"))?;
    fs::write(version_dir.join(format!("{version_id}.json")), profile_text)
        .map_err(|e| format!("Unable to write Fabric version profile: {e}"))?;

    let profiles_path = minecraft_dir.join("launcher_profiles.json");
    let mut launcher_profiles = if profiles_path.exists() {
        let text = fs::read_to_string(&profiles_path)
            .map_err(|e| format!("Unable to read Minecraft launcher profiles: {e}"))?;
        serde_json::from_str::<serde_json::Value>(&text)
            .map_err(|e| format!("Unable to parse Minecraft launcher profiles: {e}"))?
    } else {
        serde_json::json!({
            "profiles": {},
            "settings": {},
            "version": 3
        })
    };

    if !launcher_profiles.is_object() {
        launcher_profiles = serde_json::json!({
            "profiles": {},
            "settings": {},
            "version": 3
        });
    }

    if !launcher_profiles
        .get("profiles")
        .map(|profiles| profiles.is_object())
        .unwrap_or(false)
    {
        launcher_profiles["profiles"] = serde_json::json!({});
    }

    let jvm_args = manifest
        .launch
        .as_ref()
        .and_then(|launch| launch.jvm_args.as_ref())
        .map(|args| args.join(" "))
        .unwrap_or_else(|| "-Xmx6G -Xms2G".to_string());
    let game_args = manifest
        .launch
        .as_ref()
        .and_then(|launch| launch.game_args.as_ref())
        .cloned()
        .unwrap_or_default();

    launcher_profiles["profiles"]["play-aethro-shadows"] = serde_json::json!({
        "name": manifest.display_name.clone(),
        "type": "custom",
        "lastVersionId": version_id,
        "gameDir": install_dir.to_string_lossy().to_string(),
        "javaArgs": jvm_args,
        "playAethroJavaMajor": minecraft.java_major,
        "playAethroGameArgs": game_args
    });
    launcher_profiles["selectedProfile"] =
        serde_json::Value::String("play-aethro-shadows".to_string());

    fs::write(
        &profiles_path,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&launcher_profiles)
                .map_err(|e| format!("Unable to serialize Minecraft launcher profiles: {e}"))?
        ),
    )
    .map_err(|e| format!("Unable to write Minecraft launcher profile: {e}"))
}

#[tauri::command]
fn hash_file(path: String) -> Result<HashResult, String> {
    let path_buf = PathBuf::from(&path);

    Ok(HashResult {
        path,
        sha256: sha256_file(&path_buf)?,
    })
}

#[tauri::command]
async fn check_shadows_install(app_handle: tauri::AppHandle) -> Result<ModpackCheckResult, String> {
    let manifest = load_shadows_manifest().await?;
    let install_dir = shadows_install_dir(&app_handle, &manifest)?;
    emit_shadows_progress(
        &app_handle,
        "checking",
        "Checking Shadows files",
        None,
        0,
        manifest.files.len(),
        0,
        manifest
            .files
            .iter()
            .filter_map(|file| file.size_bytes)
            .sum(),
    );
    let result = check_shadows_manifest_files(&manifest, &install_dir, Some(&app_handle))?;
    emit_shadows_progress(
        &app_handle,
        if result.ready { "ready" } else { "needsUpdate" },
        if result.ready {
            "Shadows is ready"
        } else {
            "Shadows needs files"
        },
        None,
        result.ok_files,
        result.total_files,
        result.files.iter().filter_map(|file| file.size_bytes).sum(),
        result.files.iter().filter_map(|file| file.size_bytes).sum(),
    );
    Ok(result)
}

#[tauri::command]
async fn repair_shadows_install(
    app_handle: tauri::AppHandle,
) -> Result<ModpackCheckResult, String> {
    append_install_repair_log(&app_handle, "Shadows", "start", "Install / repair requested");
    let manifest = load_shadows_manifest().await?;
    let install_dir = shadows_install_dir(&app_handle, &manifest)?;
    append_install_repair_log(
        &app_handle,
        "Shadows",
        "setup",
        format!("Install directory: {}", install_dir.display()),
    );

    emit_shadows_progress(
        &app_handle,
        "checking",
        "Checking Shadows files",
        None,
        0,
        manifest.files.len(),
        0,
        manifest
            .files
            .iter()
            .filter_map(|file| file.size_bytes)
            .sum(),
    );

    let current = check_shadows_manifest_files(&manifest, &install_dir, Some(&app_handle))?;
    append_install_repair_log(
        &app_handle,
        "Shadows",
        "check",
        format!(
            "{} files checked; {} missing, {} changed",
            current.total_files, current.missing_files, current.changed_files
        ),
    );

    if current.invalid_manifest_files > 0 {
        emit_shadows_progress(
            &app_handle,
            "failed",
            "Manifest has invalid hashes",
            None,
            0,
            current.total_files,
            0,
            0,
        );
        return Err("Shadows manifest has invalid file hashes and cannot be repaired.".to_string());
    }

    let repair_files = current
        .files
        .iter()
        .filter(|file| file.status == "missing" || file.status == "changed")
        .filter_map(|file_status| {
            manifest
                .files
                .iter()
                .find(|manifest_file| manifest_file.path == file_status.path)
        })
        .collect::<Vec<_>>();
    let total_download_bytes = repair_files
        .iter()
        .filter_map(|file| file.size_bytes)
        .sum::<u64>();
    let total_manifest_bytes = manifest
        .files
        .iter()
        .filter_map(|file| file.size_bytes)
        .sum::<u64>();

    if repair_files.is_empty() {
        emit_shadows_progress(
            &app_handle,
            "setup",
            "Removing old Shadows files",
            None,
            current.ok_files,
            current.total_files,
            total_manifest_bytes,
            total_manifest_bytes,
        );
        let removed_files = cleanup_extra_manifest_files(
            "Shadows",
            manifest.remove_extra_files_under.as_deref(),
            &manifest.files,
            &install_dir,
        )?;
        if removed_files > 0 {
            eprintln!("Removed {removed_files} old Shadows files.");
        }

        emit_shadows_progress(
            &app_handle,
            "setup",
            "Setting up Minecraft Launcher profile",
            None,
            current.ok_files,
            current.total_files,
            total_manifest_bytes,
            total_manifest_bytes,
        );

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(DOWNLOAD_TIMEOUT_SECONDS))
            .build()
            .map_err(|e| format!("Unable to create Shadows download client: {e}"))?;

        install_fabric_launcher_profile(&client, &manifest, &install_dir).await?;
        let final_check = check_shadows_manifest_files(&manifest, &install_dir, Some(&app_handle))?;
        append_install_repair_log(
            &app_handle,
            "Shadows",
            "complete",
            format!("Completed with {} files verified", final_check.ok_files),
        );
        emit_shadows_progress(
            &app_handle,
            if final_check.ready {
                "ready"
            } else {
                "needsUpdate"
            },
            if final_check.ready {
                "Shadows is ready"
            } else {
                "Shadows still needs files"
            },
            None,
            final_check.ok_files,
            final_check.total_files,
            total_manifest_bytes,
            total_manifest_bytes,
        );
        return Ok(final_check);
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(DOWNLOAD_TIMEOUT_SECONDS))
        .build()
        .map_err(|e| format!("Unable to create Shadows download client: {e}"))?;

    let mut downloaded_bytes = 0_u64;
    for (index, manifest_file) in repair_files.iter().enumerate() {
        append_install_repair_log(
            &app_handle,
            "Shadows",
            "file-start",
            format!("Installing {}", manifest_file.path),
        );
        emit_shadows_progress(
            &app_handle,
            "installing",
            format!("Installing {}", manifest_file.path),
            Some(manifest_file.path.clone()),
            index + 1,
            repair_files.len(),
            downloaded_bytes,
            total_download_bytes,
        );

        downloaded_bytes += download_manifest_file(
            &client,
            &install_dir,
            manifest_file,
            "Shadows",
            SHADOWS_DOWNLOAD_PATH_PREFIX,
            Some(DownloadProgress {
                app_handle: &app_handle,
                event_name: "shadows-repair-progress",
                current_file: manifest_file.path.clone(),
                current_index: index + 1,
                total_files: repair_files.len(),
                downloaded_before_file: downloaded_bytes,
                total_bytes: total_download_bytes,
            }),
        )
        .await
        .map_err(|error| {
            append_install_repair_log(
                &app_handle,
                "Shadows",
                "error",
                format!("{}: {}", manifest_file.path, error),
            );
            error
        })?;
        append_install_repair_log(
            &app_handle,
            "Shadows",
            "file-complete",
            format!("Installed {}", manifest_file.path),
        );

        emit_shadows_progress(
            &app_handle,
            "installing",
            format!("Installed {}", manifest_file.path),
            Some(manifest_file.path.clone()),
            index + 1,
            repair_files.len(),
            downloaded_bytes,
            total_download_bytes,
        );
    }

    emit_shadows_progress(
        &app_handle,
        "setup",
        "Removing old Shadows files",
        None,
        repair_files.len(),
        repair_files.len(),
        downloaded_bytes,
        total_download_bytes,
    );
    let removed_files = cleanup_extra_manifest_files(
        "Shadows",
        manifest.remove_extra_files_under.as_deref(),
        &manifest.files,
        &install_dir,
    )?;
    if removed_files > 0 {
        eprintln!("Removed {removed_files} old Shadows files.");
    }

    emit_shadows_progress(
        &app_handle,
        "setup",
        "Setting up Minecraft Launcher profile",
        None,
        repair_files.len(),
        repair_files.len(),
        downloaded_bytes,
        total_download_bytes,
    );

    install_fabric_launcher_profile(&client, &manifest, &install_dir).await?;

    emit_shadows_progress(
        &app_handle,
        "verifying",
        "Verifying Shadows files",
        None,
        repair_files.len(),
        repair_files.len(),
        downloaded_bytes,
        total_download_bytes,
    );

    let final_check = check_shadows_manifest_files(&manifest, &install_dir, Some(&app_handle))?;
    append_install_repair_log(
        &app_handle,
        "Shadows",
        if final_check.ready { "complete" } else { "incomplete" },
        format!("{} files verified", final_check.ok_files),
    );
    emit_shadows_progress(
        &app_handle,
        if final_check.ready {
            "ready"
        } else {
            "needsUpdate"
        },
        if final_check.ready {
            "Shadows is ready"
        } else {
            "Shadows still needs files"
        },
        None,
        final_check.ok_files,
        final_check.total_files,
        downloaded_bytes,
        total_download_bytes,
    );

    Ok(final_check)
}

#[tauri::command]
async fn check_reforged_install(
    app_handle: tauri::AppHandle,
) -> Result<ModpackCheckResult, String> {
    let install_dir = required_reforged_install_dir(&app_handle)?;
    let manifest = load_reforged_manifest().await?;
    let managed_files = active_reforged_manifest_files(&manifest);
    let total_files = 2 + managed_files.len();
    let total_bytes = managed_files
        .iter()
        .filter_map(|file| file.size_bytes)
        .sum::<u64>();
    emit_reforged_progress(
        &app_handle,
        "checking",
        "Checking Reforged client setup",
        None,
        0,
        total_files,
        0,
        total_bytes,
    );
    let result = check_reforged_realm_list(&install_dir, &manifest, Some(&app_handle))?;
    emit_reforged_progress(
        &app_handle,
        if result.ready { "ready" } else { "needsUpdate" },
        if result.ready {
            "Reforged client setup is ready"
        } else {
            "Reforged client setup needs to be updated"
        },
        None,
        result.ok_files,
        result.total_files,
        result.files.iter().filter_map(|file| file.size_bytes).sum(),
        result.files.iter().filter_map(|file| file.size_bytes).sum(),
    );
    if result.ready {
        save_verified_reforged_manifest(&app_handle, &install_dir, result.manifest_sha256.clone())?;
    }

    Ok(result)
}

#[tauri::command]
async fn check_reforged_manifest_update(
    app_handle: tauri::AppHandle,
) -> Result<ReforgedManifestUpdate, String> {
    let manifest = load_reforged_manifest().await?;
    let saved_manifest_sha256 = load_reforged_install_config(&app_handle)?
        .and_then(|config| config.last_verified_manifest_sha256);
    let manifest_sha256 = manifest.source_sha256;
    let update_available = match (&saved_manifest_sha256, &manifest_sha256) {
        (Some(saved), Some(current)) => !saved.eq_ignore_ascii_case(current),
        _ => true,
    };

    Ok(ReforgedManifestUpdate {
        manifest_sha256,
        update_available,
    })
}

#[tauri::command]
async fn repair_reforged_install(
    app_handle: tauri::AppHandle,
) -> Result<ModpackCheckResult, String> {
    if !cfg!(target_os = "windows") { return Err("Use the Reforged browser client on this platform.".into()); }
    let _archive_guard = BROWSER_DOWNLOAD.get_or_init(|| Mutex::new(())).try_lock()
        .map_err(|_| "Pause browser downloads before repairing the Windows client.")?;
    append_install_repair_log(&app_handle, "Reforged", "start", "Install / repair requested");
    let install_dir = required_reforged_install_dir(&app_handle)?;
    let manifest = load_reforged_manifest().await?;
    append_install_repair_log(
        &app_handle,
        "Reforged",
        "setup",
        format!("Install directory: {}", install_dir.display()),
    );
    let managed_files = active_reforged_manifest_files(&manifest);
    let total_files = 3 + managed_files.len();

    emit_reforged_progress(
        &app_handle,
        "checking",
        "Checking Reforged client setup",
        None,
        0,
        total_files,
        0,
        0,
    );

    emit_reforged_progress(
        &app_handle,
        "installing",
        "Setting Reforged realm",
        Some(REFORGED_CONFIG_RELATIVE_PATH.to_string()),
        1,
        total_files,
        0,
        0,
    );
    update_reforged_realm_list(&install_dir)?;
    update_reforged_data_realm_list(&install_dir)?;
    update_reforged_addon_config(&install_dir)?;

    emit_reforged_progress(
        &app_handle,
        "installing",
        "Removing obsolete Reforged addons",
        None,
        2,
        total_files,
        0,
        0,
    );
    remove_obsolete_reforged_addons(&install_dir)?;
    enable_required_reforged_addons(&install_dir)?;

    #[cfg(target_os = "windows")]
    {
        emit_reforged_progress(
            &app_handle,
            "installing",
            "Applying Reforged Windows compatibility",
            Some(REFORGED_D3D9_RELATIVE_PATH.to_string()),
            3,
            total_files,
            0,
            0,
        );
        disable_reforged_d3d9_dll(&install_dir)?;
    }

    let current = check_reforged_realm_list(&install_dir, &manifest, Some(&app_handle))?;
    append_install_repair_log(
        &app_handle,
        "Reforged",
        "check",
        format!(
            "{} files checked; {} missing, {} changed",
            current.total_files, current.missing_files, current.changed_files
        ),
    );
    if current.invalid_manifest_files > 0 {
        emit_reforged_progress(
            &app_handle,
            "failed",
            "Manifest has invalid hashes",
            None,
            0,
            current.total_files,
            0,
            0,
        );
        return Err("Reforged manifest has invalid file hashes and cannot be repaired.".to_string());
    }

    let repair_files = managed_files
        .iter()
        .filter(|manifest_file| {
            current.files.iter().any(|status| {
                status.path == manifest_file.path
                    && (status.status == "missing" || status.status == "changed")
            })
        })
        .collect::<Vec<_>>();
    let total_download_bytes = repair_files
        .iter()
        .filter_map(|file| file.size_bytes)
        .sum::<u64>();

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(DOWNLOAD_CONNECT_TIMEOUT_SECONDS))
        .timeout(Duration::from_secs(REFORGED_DOWNLOAD_TIMEOUT_SECONDS))
        .build()
        .map_err(|e| format!("Unable to create Reforged download client: {e}"))?;

    let mut downloaded_bytes = 0_u64;
    let mut repaired_paths = Vec::with_capacity(repair_files.len());
    for (index, manifest_file) in repair_files.iter().enumerate() {
        let current_index = index + 4;
        append_install_repair_log(
            &app_handle,
            "Reforged",
            "file-start",
            format!("Installing {}", manifest_file.path),
        );
        emit_reforged_progress(
            &app_handle,
            "installing",
            format!("Installing {}", manifest_file.path),
            Some(manifest_file.path.clone()),
            current_index,
            total_files,
            downloaded_bytes,
            total_download_bytes,
        );
        let reused = if manifest_file.path.starts_with("Data/") && manifest_file.path.to_ascii_lowercase().ends_with(".mpq") {
            if let Ok(root) = browser_archive_root(&app_handle, &manifest_file.sha256) {
                let mut reused = false;
                for candidate in browser_archive_files(&manifest).into_iter().filter(|f| f.sha256.eq_ignore_ascii_case(&manifest_file.sha256) && f.size_bytes == manifest_file.size_bytes) {
                    if browser_archive_ready(&root, &candidate).unwrap_or(false) &&
                        reuse_archive(root.clone(), candidate.path, install_dir.clone(), (**manifest_file).clone()).await? {
                        reused = true;
                        break;
                    }
                }
                reused
            } else { false }
        } else { false };
        if reused {
            downloaded_bytes += manifest_file.size_bytes.unwrap_or(0);
        } else {
        downloaded_bytes += download_manifest_file(
            &client,
            &install_dir,
            manifest_file,
            "Reforged",
            REFORGED_DOWNLOAD_PATH_PREFIX,
            Some(DownloadProgress {
                app_handle: &app_handle,
                event_name: "reforged-repair-progress",
                current_file: manifest_file.path.clone(),
                current_index,
                total_files,
                downloaded_before_file: downloaded_bytes,
                total_bytes: total_download_bytes,
            }),
        )
        .await
        .map_err(|error| {
            append_install_repair_log(
                &app_handle,
                "Reforged",
                "error",
                format!("{}: {}", manifest_file.path, error),
            );
            error
        })?;
        }
        append_install_repair_log(
            &app_handle,
            "Reforged",
            "file-complete",
            format!("Installed {}", manifest_file.path),
        );
        repaired_paths.push(manifest_file.path.clone());
    }

    // Existing files were checked against the manifest above; downloaded files were
    // independently size/SHA-256 checked before being atomically installed. Reuse
    // those results instead of hashing every large game archive a second time here.
    let mut final_check = current;
    for file in &mut final_check.files {
        if repaired_paths.iter().any(|path| path == &file.path) {
            if let Some(manifest_file) = managed_files.iter().find(|entry| entry.path == file.path) {
                file.status = "ok".to_string();
                file.expected_sha256 = Some(manifest_file.sha256.clone());
                file.actual_sha256 = Some(manifest_file.sha256.clone());
                file.size_bytes = manifest_file.size_bytes;
            }
        }
    }
    final_check.ok_files = final_check.files.iter().filter(|file| file.status == "ok").count();
    final_check.missing_files = final_check.files.iter().filter(|file| file.status == "missing").count();
    final_check.changed_files = final_check.files.iter().filter(|file| file.status == "changed").count();
    final_check.invalid_manifest_files = final_check.files.iter().filter(|file| file.status == "invalidManifest").count();
    final_check.ready = final_check.missing_files == 0
        && final_check.changed_files == 0
        && final_check.invalid_manifest_files == 0;
    emit_reforged_progress(
        &app_handle,
        if final_check.ready {
            "ready"
        } else {
            "needsUpdate"
        },
        if final_check.ready {
            "Reforged client setup is ready"
        } else {
            "Reforged client setup still needs to be updated"
        },
        None,
        final_check.ok_files,
        final_check.total_files,
        downloaded_bytes,
        total_download_bytes,
    );

    if final_check.ready {
        save_verified_reforged_manifest(&app_handle, &install_dir, final_check.manifest_sha256.clone())?;
    }

    append_install_repair_log(
        &app_handle,
        "Reforged",
        if final_check.ready { "complete" } else { "incomplete" },
        format!("{} files verified", final_check.ok_files),
    );

    Ok(final_check)
}

#[tauri::command]
async fn prepare_reforged_launch(
    app_handle: tauri::AppHandle,
    ready_manifest_sha256: Option<String>,
) -> Result<ReforgedLaunchPreparation, String> {
    if !cfg!(target_os = "windows") { return Err("Use the Reforged browser client on this platform.".into()); }
    let install_dir = required_reforged_install_dir(&app_handle)?;
    let manifest = load_reforged_manifest().await?;

    prepare_reforged_install_for_launch(&install_dir)?;

    let saved_manifest_sha256 = load_reforged_install_config(&app_handle)?
        .and_then(|config| config.last_verified_manifest_sha256);
    let update_available = match (&saved_manifest_sha256, &manifest.source_sha256) {
        (Some(saved), Some(current)) => !saved.eq_ignore_ascii_case(current),
        _ => true,
    };
    let ready_manifest_matches = ready_manifest_sha256
        .as_deref()
        .zip(manifest.source_sha256.as_deref())
        .map(|(ready, current)| ready.eq_ignore_ascii_case(current))
        .unwrap_or(true);

    Ok(ReforgedLaunchPreparation {
        sso_protocol: manifest.launch.as_ref().and_then(|launch| launch.sso_protocol),
        manifest_sha256: manifest.source_sha256,
        ready: !update_available && ready_manifest_matches,
        missing_critical_files: usize::from(update_available || !ready_manifest_matches),
    })
}

#[tauri::command]
fn detect_local_minecraft_profile() -> Result<Option<LocalMinecraftProfile>, String> {
    for dir in minecraft_launcher_dirs() {
        if let Some(profile) = detect_from_launcher_accounts(&dir.join("launcher_accounts.json")) {
            return Ok(Some(profile));
        }

        if let Some(profile) = detect_from_launcher_profiles(&dir.join("launcher_profiles.json")) {
            return Ok(Some(profile));
        }
    }

    Ok(None)
}

#[tauri::command]
async fn detect_local_reforged_account(
    app_handle: tauri::AppHandle,
) -> Result<Option<LocalReforgedAccount>, String> {
    let install_dir = match load_saved_reforged_install_dir(&app_handle)? {
        Some(install_dir) => install_dir,
        None => return Ok(None),
    };

    Ok(detect_reforged_account_in_dir(&install_dir))
}

#[tauri::command]
fn set_reforged_install_dir(
    app_handle: tauri::AppHandle,
    install_dir: String,
) -> Result<LocalReforgedAccount, String> {
    let install_dir = PathBuf::from(install_dir);

    if !install_dir.is_dir() {
        return Err("Choose or create the folder where Aethro: Reforged should be installed."
            .to_string());
    }

    save_reforged_install_dir(&app_handle, &install_dir)?;
    detect_reforged_account_in_dir(&install_dir)
        .ok_or_else(|| "Unable to read the selected Reforged folder.".to_string())
}

#[tauri::command]
async fn open_minecraft_launcher(app_handle: tauri::AppHandle) -> Result<String, String> {
    let manifest = load_shadows_manifest().await?;
    let install_dir = shadows_install_dir(&app_handle, &manifest)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECONDS))
        .build()
        .map_err(|e| format!("Unable to create Minecraft profile setup client: {e}"))?;
    install_fabric_launcher_profile(&client, &manifest, &install_dir).await?;

    #[cfg(target_os = "windows")]
    {
        let mut launcher_paths = Vec::new();

        if let Ok(program_files_x86) = env::var("ProgramFiles(x86)") {
            launcher_paths.push(
                PathBuf::from(program_files_x86)
                    .join("Minecraft Launcher")
                    .join("MinecraftLauncher.exe"),
            );
        }

        if let Ok(program_files) = env::var("ProgramFiles") {
            launcher_paths.push(
                PathBuf::from(&program_files)
                    .join("Minecraft Launcher")
                    .join("MinecraftLauncher.exe"),
            );
            launcher_paths.push(
                PathBuf::from(&program_files)
                    .join("WindowsApps")
                    .join("Microsoft.4297127D64EC6_8wekyb3d8bbwe")
                    .join("Minecraft.exe"),
            );
        }

        if let Ok(local_app_data) = env::var("LOCALAPPDATA") {
            launcher_paths.push(
                PathBuf::from(local_app_data)
                    .join("Programs")
                    .join("Minecraft Launcher")
                    .join("MinecraftLauncher.exe"),
            );
        }

        for launcher_path in launcher_paths {
            if launcher_path.exists() {
                Command::new(&launcher_path)
                    .spawn()
                    .map_err(|e| format!("Unable to open {}: {e}", launcher_path.display()))?;

                return Ok("Minecraft Launcher opened.".to_string());
            }
        }

        Command::new("explorer.exe")
            .arg("shell:AppsFolder\\Microsoft.4297127D64EC6_8wekyb3d8bbwe!Minecraft")
            .spawn()
            .map_err(|e| format!("Unable to open Minecraft Launcher from the Start menu: {e}"))?;

        return Ok("Minecraft Launcher opened.".to_string());
    }

    #[cfg(not(target_os = "windows"))]
    {
        if open::that("minecraft://").is_ok() {
            return Ok("Minecraft Launcher opened.".to_string());
        }

        #[cfg(target_os = "macos")]
        {
            let app_paths = [
                "/Applications/Minecraft.app",
                "/Applications/Minecraft Launcher.app",
            ];

            for app_path in app_paths {
                if Path::new(app_path).exists() {
                    let status = Command::new("/usr/bin/open")
                        .arg(app_path)
                        .status()
                        .map_err(|e| format!("Unable to open {app_path}: {e}"))?;

                    if status.success() {
                        return Ok("Minecraft Launcher opened.".to_string());
                    }
                }
            }

            let status = Command::new("/usr/bin/open")
                .args(["-a", "Minecraft"])
                .status()
                .map_err(|e| format!("Unable to open Minecraft by app name: {e}"))?;

            if status.success() {
                return Ok("Minecraft Launcher opened.".to_string());
            }
        }

        Err("Unable to open Minecraft Launcher. Install it, then open Minecraft Launcher once so your system registers it.".to_string())
    }
}

#[tauri::command]
async fn open_reforged_client(
    app_handle: tauri::AppHandle,
    access_token: String,
    sso_protocol: Option<u32>,
) -> Result<String, String> {
    if !cfg!(target_os = "windows") {
        return Err("Use the Reforged browser client on this platform.".to_string());
    }
    let install_dir = required_reforged_install_dir(&app_handle)?;
    let manifest = load_reforged_manifest().await?;
    prepare_reforged_install_for_launch(&install_dir)?;
    if !manifest_requires_wow_exe(&manifest) {
        return Err("The Reforged manifest must declare Wow.exe as a required managed file.".to_string());
    }
    let manifest_sha256 = manifest.source_sha256
        .as_deref()
        .ok_or_else(|| "Reforged manifest verification did not produce a manifest hash.".to_string())?;
    let saved_manifest_sha256 = load_reforged_install_config(&app_handle)?
        .and_then(|config| config.last_verified_manifest_sha256);
    if !saved_manifest_sha256
        .as_deref()
        .is_some_and(|verified| verified.eq_ignore_ascii_case(manifest_sha256))
    {
        return Err("The Reforged manifest changed since the last successful file check. Run Install / Update before launching.".to_string());
    }
    let executable_path = find_reforged_executable(
        &install_dir,
        manifest.launch.as_ref(),
    )?;
    let launch_args = manifest
        .launch
        .as_ref()
        .and_then(|launch| launch.args.clone())
        .unwrap_or_default();
    let device_id = load_or_create_reforged_device_id(&app_handle)?;
    if sso_protocol.is_some() && (sso_protocol != Some(1)
        || manifest.launch.as_ref().and_then(|launch| launch.sso_protocol) != Some(1))
    {
        return Err("The installed Reforged client does not support this secure login protocol.".to_string());
    }
    let handoff = authorize_reforged_launch(&access_token, &device_id, manifest_sha256, sso_protocol).await?;

    #[cfg(target_os = "windows")]
    {
        disable_reforged_d3d9_dll(&install_dir)?;
        let mut command = Command::new(&executable_path);
        configure_reforged_sso(&mut command, handoff.as_deref());
        let child = command.current_dir(&install_dir)
            .args(launch_args)
            .spawn()
            .map_err(|e| format!("Unable to open {}: {e}", executable_path.display()))?;
        app_handle.state::<discord_presence::PresenceState>().track_reforged(child);

        return Ok("Aethro: Reforged opened.".to_string());
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (executable_path, launch_args, handoff);
        Err("Use the Reforged browser client on this platform.".into())
    }
}

#[tauri::command]
async fn fetch_text(url: String) -> Result<String, String> {
    let allowed = [
        "https://playaethro.online/forums/announcements.rss",
        "https://dominion.playaethro.online/api/health",
    ];

    if !allowed.contains(&url.as_str()) {
        return Err("URL is not allowed by the launcher.".to_string());
    }

    let mut request_url =
        reqwest::Url::parse(&url).map_err(|e| format!("Invalid RSS feed URL: {e}"))?;
    let cache_bust = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_string();
    request_url
        .query_pairs_mut()
        .append_pair("launcher_t", &cache_bust);

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECONDS))
        .build()
        .map_err(|e| format!("Unable to create RSS HTTP client: {e}"))?;

    let response = client
        .get(request_url)
        .header(reqwest::header::CACHE_CONTROL, "no-cache")
        .header(reqwest::header::PRAGMA, "no-cache")
        .send()
        .await
        .map_err(|e| format!("Unable to fetch RSS feed: {e}"))?;

    if !response.status().is_success() {
        return Err(format!("RSS feed returned HTTP {}", response.status()));
    }

    response
        .text()
        .await
        .map_err(|e| format!("Unable to read RSS response: {e}"))
}

#[tauri::command]
async fn api_request_json(
    url: String,
    method: String,
    headers: std::collections::HashMap<String, String>,
    body: Option<String>,
) -> Result<serde_json::Value, String> {
    let parsed = reqwest::Url::parse(&url).map_err(|e| format!("Invalid API URL: {e}"))?;
    let host = parsed.host_str().unwrap_or_default();

    let allowed_hosts = [
        "aethro.net",
        "api.aethro.net",
        "aethro.online",
        "www.aethro.online",
        "playaethro.online",
        "www.playaethro.online",
        "localhost",
        "127.0.0.1",
    ];
    if !allowed_hosts.contains(&host) {
        return Err(format!("API host is not allowed by the launcher: {host}"));
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECONDS))
        .build()
        .map_err(|e| format!("Unable to create API HTTP client: {e}"))?;
    let method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|e| format!("Invalid API method: {e}"))?;

    let mut request = client.request(method, parsed);

    for (name, value) in headers {
        request = request.header(name, value);
    }

    if let Some(body) = body {
        request = request.body(body);
    }

    let response = request
        .send()
        .await
        .map_err(|e| format!("Unable to send API request: {e}"))?;

    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| format!("Unable to read API response: {e}"))?;

    if !status.is_success() {
        let message = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|value| {
                value
                    .get("message")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| text.chars().take(300).collect());
        return Err(format!("API returned HTTP {status}: {message}"));
    }

    if text.trim().is_empty() {
        return Ok(serde_json::Value::Null);
    }

    serde_json::from_str(&text).map_err(|e| format!("Unable to parse API JSON: {e}"))
}

async fn exchange_oauth_token(
    client: &reqwest::Client,
    config: &OAuthLoginRequest,
    form: &HashMap<String, String>,
) -> Result<(reqwest::StatusCode, String, &'static str), String> {
    let mut token_form = form.clone();
    let mut request = client
        .post(&config.token_url)
        .header(reqwest::header::ACCEPT, "application/json");

    let auth_method = match &config.token_auth_method {
        TokenAuthMethod::ClientSecretBasic => {
            if config.client_secret.is_empty() {
                return Err("OAuth client secret is empty for client_secret_basic.".to_string());
            }
            request = request.basic_auth(&config.client_id, Some(&config.client_secret));
            "client_secret_basic"
        }
        TokenAuthMethod::ClientSecretPost => {
            if config.client_secret.is_empty() {
                return Err("OAuth client secret is empty for client_secret_post.".to_string());
            }
            token_form.insert("client_id".to_string(), config.client_id.clone());
            token_form.insert("client_secret".to_string(), config.client_secret.clone());
            "client_secret_post"
        }
        TokenAuthMethod::None => {
            token_form.insert("client_id".to_string(), config.client_id.clone());
            "none"
        }
    };

    let response =
        request.form(&token_form).send().await.map_err(|e| {
            format!("Unable to call Aethro token endpoint using {auth_method}: {e}")
        })?;

    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| format!("Unable to read Aethro token response using {auth_method}: {e}"))?;

    Ok((status, text, auth_method))
}

fn token_expires_at(token: &TokenResponse) -> Option<String> {
    token.expires_at.clone().or_else(|| {
        token.expires_in.map(|seconds| {
            let unix = std::time::SystemTime::now()
                .checked_add(Duration::from_secs(seconds))
                .unwrap_or(std::time::SystemTime::now())
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            format!("unix:{unix}")
        })
    })
}

async fn auth_session_from_token(
    client: &reqwest::Client,
    config: &OAuthLoginRequest,
    token: TokenResponse,
) -> Result<AuthSession, String> {
    let user_response = client
        .get(&config.userinfo_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .bearer_auth(&token.access_token)
        .send()
        .await
        .map_err(|e| format!("Unable to load Aethro user info: {e}"))?;

    let user_status = user_response.status();
    let user_text = user_response
        .text()
        .await
        .map_err(|e| format!("Unable to read Aethro user info response: {e}"))?;

    if !user_status.is_success() {
        return Err(format!(
            "Aethro user info endpoint returned HTTP {user_status}: {}",
            user_text.chars().take(300).collect::<String>()
        ));
    }

    let user_json: serde_json::Value = serde_json::from_str(&user_text)
        .map_err(|e| format!("Unable to parse Aethro user info JSON: {e}. Body: {user_text}"))?;
    let info = extract_user_info(user_json)?;
    let expires_at = token_expires_at(&token);

    Ok(AuthSession {
        access_token: token.access_token,
        refresh_token: token.refresh_token,
        expires_at,
        user: user_profile_from_info(info),
    })
}

#[tauri::command]
async fn oauth_login(config: OAuthLoginRequest) -> Result<AuthSession, String> {
    let (callback_bind_addr, callback_path) =
        callback_listener_from_redirect_uri(&config.redirect_uri)?;
    let listener = TcpListener::bind(&callback_bind_addr).map_err(|e| {
        format!("Unable to start local OAuth callback listener on {callback_bind_addr}: {e}")
    })?;

    let state = random_string(48);
    let verifier = random_string(96);

    let mut authorize_params = vec![
        ("response_type", "code".to_string()),
        ("client_id", config.client_id.clone()),
        ("redirect_uri", config.redirect_uri.clone()),
        ("scope", config.scope.clone()),
        ("state", state.clone()),
    ];

    if config.use_pkce {
        authorize_params.push(("code_challenge", pkce_challenge(&verifier)));
        authorize_params.push(("code_challenge_method", "S256".to_string()));
    }

    let authorize_url = add_query(&config.authorize_url, &authorize_params)?;

    open::that(&authorize_url)
        .map_err(|e| format!("Unable to open Aethro login in browser: {e}"))?;

    let (mut stream, _) = listener
        .accept()
        .map_err(|e| format!("Unable to receive OAuth callback: {e}"))?;

    let request = read_http_request(&mut stream)?;
    let code_result = parse_callback(&request, &state, &callback_path);
    let _ = write_callback_response(&mut stream, code_result.is_ok());
    let code = code_result?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECONDS))
        .build()
        .map_err(|e| format!("Unable to create OAuth HTTP client: {e}"))?;
    let mut form = HashMap::<String, String>::new();
    form.insert("grant_type".to_string(), "authorization_code".to_string());
    form.insert("code".to_string(), code);
    form.insert("redirect_uri".to_string(), config.redirect_uri.clone());
    if config.use_pkce {
        form.insert("code_verifier".to_string(), verifier);
    }

    let (token_status, token_text, auth_method) =
        exchange_oauth_token(&client, &config, &form).await?;

    if !token_status.is_success() {
        return Err(format!(
            "Aethro token endpoint returned HTTP {token_status} using {auth_method}: {}",
            token_text.chars().take(500).collect::<String>()
        ));
    }

    let token_json: serde_json::Value = serde_json::from_str(&token_text)
        .map_err(|e| format!("Unable to parse Aethro token JSON: {e}. Body: {token_text}"))?;
    let token = extract_token_response(token_json)?;

    auth_session_from_token(&client, &config, token).await
}

#[tauri::command]
async fn oauth_refresh(
    config: OAuthLoginRequest,
    refresh_token: String,
) -> Result<AuthSession, String> {
    if refresh_token.trim().is_empty() {
        return Err("Aethro refresh token is missing.".to_string());
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECONDS))
        .build()
        .map_err(|e| format!("Unable to create OAuth HTTP client: {e}"))?;
    let mut form = HashMap::<String, String>::new();
    form.insert("grant_type".to_string(), "refresh_token".to_string());
    form.insert("refresh_token".to_string(), refresh_token);

    let (token_status, token_text, auth_method) =
        exchange_oauth_token(&client, &config, &form).await?;

    if !token_status.is_success() {
        return Err(format!(
            "Aethro refresh endpoint returned HTTP {token_status} using {auth_method}: {}",
            token_text.chars().take(500).collect::<String>()
        ));
    }

    let token_json: serde_json::Value = serde_json::from_str(&token_text)
        .map_err(|e| format!("Unable to parse Aethro refresh JSON: {e}. Body: {token_text}"))?;
    let token = extract_token_response(token_json)?;

    auth_session_from_token(&client, &config, token).await
}

fn validate_mud_host(host: &str) -> Result<String, String> {
    let normalized = host.trim().to_ascii_lowercase();
    let allowed_hosts = [
        "aethro.online",
        "www.aethro.online",
        "127.0.0.1",
        "localhost",
    ];

    if allowed_hosts.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(format!("Kalismor host is not allowed: {host}"))
    }
}

#[tauri::command]
async fn mud_terminal_connect(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, MudTerminalState>,
    request: MudTerminalConnectRequest,
) -> Result<MudTerminalConnectResponse, String> {
    let host = validate_mud_host(&request.host)?;
    if request.port == 0 {
        return Err("Kalismor port is missing.".to_string());
    }
    if request.token.trim().is_empty() {
        return Err("Kalismor login token is missing.".to_string());
    }

    let address = format!("{host}:{}", request.port);
    let stream = TokioTcpStream::connect(&address)
        .await
        .map_err(|e| format!("Unable to connect to Kalismor at {address}: {e}"))?;
    let _ = stream.set_nodelay(true);

    let session_id = random_string(24);
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    {
        let mut sessions = state.sessions.lock().await;
        sessions.insert(session_id.clone(), tx);
    }

    let (mut reader, mut writer) = stream.into_split();
    let sessions_for_reader = state.sessions.clone();
    let read_session_id = session_id.clone();
    let read_app_handle = app_handle.clone();
    tokio::spawn(async move {
        let mut buffer = vec![0_u8; 4096];
        loop {
            match reader.read(&mut buffer).await {
                Ok(0) => {
                    let _ = read_app_handle.emit(
                        "mud-terminal-output",
                        MudTerminalOutput {
                            session_id: read_session_id.clone(),
                            data: "\r\nConnection closed.\r\n".to_string(),
                        },
                    );
                    break;
                }
                Ok(read) => {
                    let data = String::from_utf8_lossy(&buffer[..read]).to_string();
                    let _ = read_app_handle.emit(
                        "mud-terminal-output",
                        MudTerminalOutput {
                            session_id: read_session_id.clone(),
                            data,
                        },
                    );
                }
                Err(error) => {
                    let _ = read_app_handle.emit(
                        "mud-terminal-output",
                        MudTerminalOutput {
                            session_id: read_session_id.clone(),
                            data: format!("\r\nConnection error: {error}\r\n"),
                        },
                    );
                    break;
                }
            }
        }

        sessions_for_reader.lock().await.remove(&read_session_id);
    });

    let write_session_id = session_id.clone();
    let write_app_handle = app_handle.clone();
    let sessions_for_writer = state.sessions.clone();
    let login_line = format!("AUTH_TOKEN {}\r\n", request.token.trim());
    tokio::spawn(async move {
        if let Some(character_name) = request.character_name.as_deref() {
            let _ = write_app_handle.emit(
                "mud-terminal-output",
                MudTerminalOutput {
                    session_id: write_session_id.clone(),
                    data: format!("Connecting as {character_name}...\r\n"),
                },
            );
        }

        if let Err(error) = writer.write_all(login_line.as_bytes()).await {
            let _ = write_app_handle.emit(
                "mud-terminal-output",
                MudTerminalOutput {
                    session_id: write_session_id.clone(),
                    data: format!("Unable to send Kalismor login token: {error}\r\n"),
                },
            );
            sessions_for_writer.lock().await.remove(&write_session_id);
            return;
        }

        while let Some(data) = rx.recv().await {
            if let Err(error) = writer.write_all(data.as_bytes()).await {
                let _ = write_app_handle.emit(
                    "mud-terminal-output",
                    MudTerminalOutput {
                        session_id: write_session_id.clone(),
                        data: format!("\r\nUnable to send terminal input: {error}\r\n"),
                    },
                );
                break;
            }
        }
        sessions_for_writer.lock().await.remove(&write_session_id);
    });

    Ok(MudTerminalConnectResponse { session_id })
}

#[tauri::command]
async fn mud_terminal_send(
    state: tauri::State<'_, MudTerminalState>,
    session_id: String,
    data: String,
) -> Result<(), String> {
    let sessions = state.sessions.lock().await;
    let sender = sessions
        .get(&session_id)
        .ok_or_else(|| "Kalismor terminal session is not connected.".to_string())?;
    sender
        .send(data)
        .map_err(|_| "Kalismor terminal session is closed.".to_string())
}

#[tauri::command]
async fn mud_terminal_disconnect(
    state: tauri::State<'_, MudTerminalState>,
    session_id: String,
) -> Result<(), String> {
    state.sessions.lock().await.remove(&session_id);
    Ok(())
}

#[tauri::command]
async fn check_game_server_status(host: String, port: u16) -> Result<GameServerStatus, String> {
    if host.trim().is_empty() {
        return Err("Server host is missing.".to_string());
    }

    if port == 0 {
        return Err("Server port is missing.".to_string());
    }

    let address = format!("{}:{port}", host.trim());
    let started_at = Instant::now();
    let connected = timeout(
        Duration::from_secs(GAME_SERVER_STATUS_TIMEOUT_SECONDS),
        TokioTcpStream::connect(address),
    )
    .await
    .is_ok_and(|result| result.is_ok());

    Ok(GameServerStatus {
        status: if connected { "online" } else { "offline" }.to_string(),
        ping_ms: connected.then(|| started_at.elapsed().as_millis().max(1)),
    })
}

#[tauri::command]
fn launch_placeholder(game_id: String) -> Result<String, String> {
    Ok(format!("Launch flow placeholder for {game_id}"))
}


// Browser archive cache is intentionally independent of the webview's evictable
// IndexedDB. A complete verified archive is immutable under its manifest hash.
static BROWSER_DOWNLOAD: OnceLock<Mutex<()>> = OnceLock::new();
static BROWSER_PAUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static BROWSER_RATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const BROWSER_PAUSED: &str = "Browser download paused. Partial files are retained.";

fn browser_pause_requested() -> bool {
    BROWSER_PAUSE.load(std::sync::atomic::Ordering::Relaxed)
}

async fn wait_for_browser_pause() {
    while !browser_pause_requested() { sleep(Duration::from_millis(200)).await; }
}

#[tauri::command]
fn reforged_browser_pause() {
    BROWSER_PAUSE.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[tauri::command]
fn reforged_browser_rate(kib_per_second: u64) -> Result<(), String> {
    if kib_per_second > 1024 * 1024 { return Err("Invalid download speed limit.".into()); }
    BROWSER_RATE.store(kib_per_second * 1024, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

fn browser_storage_config(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("reforged-browser-storage.json"))
}

fn default_browser_cache_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_local_data_dir().map_err(|e| e.to_string())?
        .join("reforged-browser").join("archives"))
}

fn browser_cache_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let config = browser_storage_config(app)?;
    match fs::read(&config) {
        Ok(bytes) => {
            let path: PathBuf = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            if !path.is_absolute() || !path.is_dir() {
                return Err("The selected Reforged archive drive is unavailable. Reconnect it or select another location.".into());
            }
            Ok(path)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => default_browser_cache_dir(app),
        Err(e) => Err(e.to_string()),
    }
}

// Copy only launcher-owned version directories; never follow symlinks.
// The previous directory is retained until the player confirms the new location.
fn copy_archive_tree(source: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let target = dest.join(entry.file_name());
        if kind.is_dir() { copy_archive_tree(&entry.path(), &target)?; }
        else if kind.is_file() { fs::copy(entry.path(), target).map_err(|e| e.to_string())?; }
        else { return Err("Archive storage contains an unsupported link or special file.".into()); }
    }
    Ok(())
}

#[tauri::command]
async fn reforged_browser_set_storage(app_handle: tauri::AppHandle, directory: String) -> Result<BrowserStorageInfo, String> {
    let _guard = BROWSER_DOWNLOAD.get_or_init(|| Mutex::new(())).try_lock()
        .map_err(|_| "Finish or pause game downloads first.")?;
    if app_handle.get_webview_window("reforged-browser").is_some() {
        return Err("Close Reforged before changing its archive location.".into());
    }
    let parent = PathBuf::from(directory).canonicalize().map_err(|e| e.to_string())?;
    if !parent.is_dir() { return Err("Choose an existing folder.".into()); }
    let target = parent.join("PAL-Reforged-Archives");
    let old = browser_cache_dir(&app_handle).or_else(|_| default_browser_cache_dir(&app_handle))?;
    let old_absolute = old.canonicalize().unwrap_or_else(|_| old.clone());
    if target == old_absolute { return reforged_browser_storage(app_handle).await; }
    if target.starts_with(&old_absolute) || old_absolute.starts_with(&target) {
        return Err("Choose a location outside the current archive folder.".into());
    }
    if target.exists() {
        return Err("Choose a folder without an existing PAL-Reforged-Archives directory. PAL will not overwrite existing files.".into());
    }
    let stage = parent.join(format!(".pal-archive-move-{}", generate_uuid_v4()));
    let target_copy = target.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        fs::create_dir(&stage).map_err(|e| e.to_string())?;
        let result = (|| {
            if old.is_dir() {
                for entry in fs::read_dir(&old).map_err(|e| e.to_string())? {
                    let entry = entry.map_err(|e| e.to_string())?;
                    if entry.file_type().map_err(|e| e.to_string())?.is_dir() &&
                        is_real_sha256(&entry.file_name().to_string_lossy()) {
                        copy_archive_tree(&entry.path(), &stage.join(entry.file_name()))?;
                    }
                }
            }
            fs::rename(&stage, &target_copy).map_err(|e| e.to_string())?;
            Ok(())
        })();
        if result.is_err() { let _ = fs::remove_dir_all(&stage); }
        result
    }).await.map_err(|e| e.to_string())??;
    let config = browser_storage_config(&app_handle)?;
    fs::create_dir_all(config.parent().ok_or("Invalid storage settings path.")?).map_err(|e| e.to_string())?;
    fs::write(&config, serde_json::to_vec(&target).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    reforged_browser_storage(app_handle).await
}

// Reuse bytes without hard-linking mutable Windows files to the immutable cache.
// The staging copy is verified independently before replacing a destination.
fn copy_verified_archive(source_root: &Path, dest_root: &Path, file: &ShadowsManifestFile) -> Result<bool, String> {
    copy_verified_archive_from(source_root, &file.path, dest_root, file)
}

fn copy_verified_archive_from(source_root: &Path, source_path: &str, dest_root: &Path, file: &ShadowsManifestFile) -> Result<bool, String> {
    if !is_real_sha256(&file.sha256) { return Ok(false); }
    let source = safe_join(source_root, source_path)?;
    let dest = safe_join(dest_root, &file.path)?;
    let source_base = match source_root.canonicalize() { Ok(p) => p, Err(_) => return Ok(false) };
    let source = match source.canonicalize() { Ok(p) if p.starts_with(&source_base) => p, _ => return Ok(false) };
    if !source.metadata().ok().is_some_and(|m| m.is_file() && Some(m.len()) == file.size_bytes) {
        return Ok(false);
    }
    if dest.canonicalize().ok().as_ref() == Some(&source) { return Ok(false); }
    fs::create_dir_all(dest.parent().ok_or("Invalid archive destination.")?).map_err(|e| e.to_string())?;
    let dest_base = dest_root.canonicalize().map_err(|e| e.to_string())?;
    if !dest.parent().ok_or("Invalid archive destination.")?.canonicalize().map_err(|e| e.to_string())?.starts_with(&dest_base) {
        return Err("Archive destination escaped its storage folder.".into());
    }
    let temp = dest.with_file_name(format!(".pal-import-{}", generate_uuid_v4()));
    let result = (|| -> Result<bool, String> {
        let mut input = File::open(&source).map_err(|e| e.to_string())?;
        let mut output = OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|e| e.to_string())?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0_u8; 1024 * 1024];
        let mut size = 0_u64;
        loop {
            let n = input.read(&mut buffer).map_err(|e| e.to_string())?;
            if n == 0 { break; }
            size += n as u64;
            if file.size_bytes.map_or(true, |expected| size > expected) { return Ok(false); }
            output.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
            hasher.update(&buffer[..n]);
        }
        output.sync_all().map_err(|e| e.to_string())?;
        drop(output);
        if Some(size) != file.size_bytes || !format!("{:x}", hasher.finalize()).eq_ignore_ascii_case(&file.sha256) {
            return Ok(false);
        }
        // Do not remove an existing archive before the verified staging file exists.
        if dest.exists() {
            let backup = dest.with_file_name(format!(".pal-replaced-{}", generate_uuid_v4()));
            fs::rename(&dest, &backup).map_err(|e| e.to_string())?;
            if let Err(error) = fs::rename(&temp, &dest) {
                let _ = fs::rename(&backup, &dest);
                return Err(error.to_string());
            }
            let _ = fs::remove_file(backup);
        } else { fs::rename(&temp, &dest).map_err(|e| e.to_string())?; }
        Ok(true)
    })();
    let _ = fs::remove_file(&temp);
    result
}

async fn reuse_archive(source: PathBuf, source_path: String, dest: PathBuf, file: ShadowsManifestFile) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || copy_verified_archive_from(&source, &source_path, &dest, &file))
        .await.map_err(|e| e.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserStorageInfo {
    location: String,
    stored_bytes: u64,
    obsolete_bytes: u64,
}

fn cache_tree_bytes(path: &Path) -> Result<u64, String> {
    let mut bytes = 0_u64;
    for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() { bytes = bytes.saturating_add(cache_tree_bytes(&entry.path())?); }
        else if kind.is_file() { bytes = bytes.saturating_add(entry.metadata().map_err(|e| e.to_string())?.len()); }
    }
    Ok(bytes)
}

fn browser_storage_info(app: &tauri::AppHandle, manifest: &ReforgedManifest, clean: bool) -> Result<BrowserStorageInfo, String> {
    let keep: HashSet<String> = browser_archive_files(manifest).iter().map(|f| f.sha256.to_ascii_lowercase()).collect();
    if keep.is_empty() { return Err("No current archive manifest.".into()); }
    let root = browser_cache_dir(app)?;
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let mut stored_bytes = 0_u64;
    let mut obsolete_bytes = 0_u64;
    for entry in fs::read_dir(&root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() { continue; }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_real_sha256(&name) { continue; }
        let size = cache_tree_bytes(&entry.path())?;
        if !keep.contains(&name.to_ascii_lowercase()) {
            if clean { fs::remove_dir_all(entry.path()).map_err(|e| e.to_string())?; continue; }
            obsolete_bytes += size;
        }
        stored_bytes += size;
    }
    Ok(BrowserStorageInfo { location:root.to_string_lossy().into_owned(), stored_bytes, obsolete_bytes })
}

#[tauri::command]
async fn reforged_browser_storage(app_handle: tauri::AppHandle) -> Result<BrowserStorageInfo, String> {
    let manifest = load_reforged_manifest().await?;
    browser_storage_info(&app_handle, &manifest, false)
}

#[tauri::command]
async fn reforged_browser_cleanup(app_handle: tauri::AppHandle) -> Result<BrowserStorageInfo, String> {
    let _guard = BROWSER_DOWNLOAD.get_or_init(|| Mutex::new(())).try_lock()
        .map_err(|_| "Finish or pause game downloads first.")?;
    if app_handle.get_webview_window("reforged-browser").is_some() {
        return Err("Close Reforged before clearing obsolete archives.".into());
    }
    // Require the live manifest, never clean based on an offline bundled fallback.
    let response = reqwest::Client::builder().timeout(Duration::from_secs(HTTP_TIMEOUT_SECONDS))
        .build().map_err(|e| e.to_string())?.get(REFORGED_MANIFEST_URL).send().await
        .map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?;
    let live = response.text().await.map_err(|e| e.to_string())?;
    let manifest = load_reforged_manifest().await?;
    if manifest.source_sha256.as_deref() != Some(manifest_text_sha256(&live).as_str()) {
        return Err("Game manifest changed. Refresh the launcher before cleaning archives.".into());
    }
    browser_storage_info(&app_handle, &manifest, true)
}


fn browser_archive_files(manifest: &ReforgedManifest) -> Vec<ShadowsManifestFile> {
    manifest.browser_archives.as_deref().unwrap_or_else(|| reforged_manifest_files(manifest)).iter().filter(|file| {
        file.path.starts_with("Data/") && file.path.to_ascii_lowercase().ends_with(".mpq")
    }).cloned().collect()
}

fn browser_archive_root(app: &tauri::AppHandle, hash: &str) -> Result<PathBuf, String> {
    if !is_real_sha256(hash) {
        return Err("Invalid archive version.".into());
    }
    Ok(browser_cache_dir(app)?.join(hash.to_ascii_lowercase()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserArchiveStatus {
    total_files: usize,
    ready_files: usize,
    total_bytes: u64,
    ready_bytes: u64,
}

fn browser_archive_ready(root: &Path, file: &ShadowsManifestFile) -> Result<bool, String> {
    let path = safe_join(root, &file.path)?;
    Ok(path.metadata().ok().is_some_and(|m| m.is_file() && Some(m.len()) == file.size_bytes)
        && fs::read_to_string(root.join("verified.sha256")).ok().as_deref() == Some(file.sha256.as_str()))
}

#[tauri::command]
async fn reforged_browser_status(app_handle: tauri::AppHandle) -> Result<BrowserArchiveStatus, String> {
    let manifest = load_reforged_manifest().await?;
    let files = browser_archive_files(&manifest);
    let mut status = BrowserArchiveStatus { total_files: files.len(), ready_files: 0,
        total_bytes: 0, ready_bytes: 0 };
    for file in files {
        let size = file.size_bytes.ok_or("Missing archive size.")?;
        status.total_bytes += size;
        if browser_archive_ready(&browser_archive_root(&app_handle, &file.sha256)?, &file)? {
            status.ready_files += 1;
            status.ready_bytes += size;
        }
    }
    Ok(status)
}

#[tauri::command]
async fn reforged_browser_download(app_handle: tauri::AppHandle, verify: bool, import_dir: Option<String>) -> Result<BrowserArchiveStatus, String> {
    let _guard = BROWSER_DOWNLOAD.get_or_init(|| Mutex::new(())).try_lock()
        .map_err(|_| "Reforged browser downloads are already running.".to_string())?;
    BROWSER_PAUSE.store(false, std::sync::atomic::Ordering::Relaxed);
    let source = import_dir.map(PathBuf::from).or(load_saved_reforged_install_dir(&app_handle)?);
    let manifest = load_reforged_manifest().await?;
    let files = browser_archive_files(&manifest);
    if files.is_empty() { return Err("The game manifest does not contain browser archives.".into()); }
    let total_bytes = files.iter().filter_map(|f| f.size_bytes).sum::<u64>();
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(DOWNLOAD_CONNECT_TIMEOUT_SECONDS))
        .read_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .build().map_err(|e| e.to_string())?;
    let mut ready_bytes = 0;
    for (index, file) in files.iter().enumerate() {
        if browser_pause_requested() { return Err(BROWSER_PAUSED.into()); }
        let root = browser_archive_root(&app_handle, &file.sha256)?;
        let path = safe_join(&root, &file.path)?;
        let marker = root.join("verified.sha256");
        let size = file.size_bytes.ok_or("Missing archive size.")?;
        let ready = browser_archive_ready(&root, file)?;
        let mut valid = ready && !verify;
        if !valid && path.is_file() && path.metadata().map(|m| m.len()).ok() == Some(size) {
            let check_path = path.clone();
            let expected = file.sha256.clone();
            valid = tauri::async_runtime::spawn_blocking(move || {
                sha256_file(&check_path).map(|hash| hash.eq_ignore_ascii_case(&expected))
            }).await.map_err(|e| e.to_string())??;
        }
        if !valid {
            let _ = fs::remove_file(&marker);
            if let Some(source) = source.as_ref() {
                emit_managed_progress(&app_handle, "reforged-browser-progress", "checking",
                    format!("Checking existing {}", file.path), Some(file.path.clone()), index + 1, files.len(),
                    ready_bytes, total_bytes);
                for candidate in reforged_manifest_files(&manifest).iter().filter(|f| f.path.starts_with("Data/") && f.path.to_ascii_lowercase().ends_with(".mpq") && f.sha256.eq_ignore_ascii_case(&file.sha256) && f.size_bytes == file.size_bytes) {
                    if reuse_archive(source.clone(), candidate.path.clone(), root.clone(), file.clone()).await? {
                        valid = true;
                        break;
                    }
                }
            }
        }
        if !valid {
            for candidate in files.iter().filter(|f| f.path != file.path && f.sha256.eq_ignore_ascii_case(&file.sha256) && f.size_bytes == file.size_bytes) {
                if browser_archive_ready(&root, candidate)? &&
                    reuse_archive(root.clone(), candidate.path.clone(), root.clone(), file.clone()).await? {
                    valid = true;
                    break;
                }
            }
        }
        if browser_pause_requested() { return Err(BROWSER_PAUSED.into()); }
        if !valid {
            let seed_root = root.clone();
            let seed_file = file.clone();
            tauri::async_runtime::spawn_blocking(move || seed_archive_partial(&seed_root, &seed_file))
                .await.map_err(|e| e.to_string())??;
            let download_result = download_manifest_file(&client, &root, file, "Reforged", REFORGED_DOWNLOAD_PATH_PREFIX,
                Some(DownloadProgress {
                    app_handle: &app_handle, event_name: "reforged-browser-progress",
                    current_file: file.path.clone(), current_index: index + 1,
                    total_files: files.len(), downloaded_before_file: ready_bytes, total_bytes,
                })).await;
            if let Err(error) = download_result {
                if error.contains("hash mismatch") { clear_archive_blocks(&root).await; }
                return Err(error);
            }
        }
        fs::write(&marker, &file.sha256).map_err(|e| e.to_string())?;
        clear_archive_blocks(&root).await;
        ready_bytes += size;
        emit_managed_progress(&app_handle, "reforged-browser-progress", "installing",
            format!("Verified {}", file.path), Some(file.path.clone()), index + 1, files.len(),
            ready_bytes, total_bytes);
    }
    Ok(BrowserArchiveStatus { total_files: files.len(), ready_files: files.len(), total_bytes, ready_bytes })
}


// Store complete, individually verified 1 MiB blocks in the same versioned
// directory as the archive. Only hashes from the authenticated game page are
// accepted as expectations; the bytes themselves come from our distribution URL.
const PAL_BLOCK_SIZE: u64 = 1024 * 1024;
static BROWSER_BLOCK_LOCKS: OnceLock<Vec<Mutex<()>>> = OnceLock::new();
static BROWSER_BLOCK_HTTP: OnceLock<reqwest::Client> = OnceLock::new();

fn browser_block_client() -> Result<&'static reqwest::Client, String> {
    if let Some(client) = BROWSER_BLOCK_HTTP.get() { return Ok(client); }
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(7))
        .redirect(reqwest::redirect::Policy::none()).build().map_err(|e| e.to_string())?;
    let _ = BROWSER_BLOCK_HTTP.set(client);
    BROWSER_BLOCK_HTTP.get().ok_or_else(|| "Archive connection unavailable.".into())
}

async fn browser_cached_block(root: &Path, file: &ShadowsManifestFile, offset: u64, count: u32, expected_hash: &str) -> Result<Vec<u8>, String> {
    if !is_real_sha256(expected_hash) { return Err("Invalid block checksum.".into()); }
    let size = file.size_bytes.ok_or("Missing archive size.")?;
    let index = offset / PAL_BLOCK_SIZE;
    let start = index * PAL_BLOCK_SIZE;
    let length = PAL_BLOCK_SIZE.min(size - start);
    let end = offset.checked_add(count as u64).ok_or("Invalid range.")?;
    if end > start + length { return Err("Range spans cache blocks.".into()); }
    let locks = BROWSER_BLOCK_LOCKS.get_or_init(|| (0..64).map(|_| Mutex::new(())).collect());
    let stripe = (index as usize + file.sha256.bytes().map(usize::from).sum::<usize>()) % locks.len();
    let _guard = locks[stripe].lock().await;
    let dir = root.join("blocks");
    let path = dir.join(format!("{}-{}.bin", index, expected_hash.to_ascii_lowercase()));
    let mut bytes = match tokio::fs::read(&path).await {
        Ok(bytes) if bytes.len() as u64 == length && sha256_bytes(&bytes).eq_ignore_ascii_case(expected_hash) => Some(bytes),
        Ok(_) => { let _ = tokio::fs::remove_file(&path).await; None }
        Err(_) => None,
    };
    if bytes.is_none() {
        // A running full download may already have this range on disk. Check
        // its independently published block hash before using partial bytes.
        let archive = safe_join(root, &file.path)?;
        let name = archive.file_name().ok_or("Invalid archive path.")?.to_string_lossy();
        let partial = archive.with_file_name(format!("{name}.download"));
        if let Ok(mut input) = tokio::fs::File::open(&partial).await {
            use tokio::io::AsyncSeekExt;
            let mut block = vec![0_u8; length as usize];
            if input.seek(std::io::SeekFrom::Start(start)).await.is_ok() &&
                input.read_exact(&mut block).await.is_ok() &&
                sha256_bytes(&block).eq_ignore_ascii_case(expected_hash) {
                bytes = Some(block);
            }
        }
    }
    if bytes.is_none() {
        let url = validate_manifest_download_url(file.url.as_deref().ok_or("Missing archive URL.")?, "Reforged", REFORGED_DOWNLOAD_PATH_PREFIX)?;
        let range = format!("bytes={start}-{}", start + length - 1);
        let expected_range = format!("bytes {start}-{}/{size}", start + length - 1);
        let mut response = browser_block_client()?.get(url)
            .header(reqwest::header::RANGE, range)
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .send().await.map_err(|e| e.to_string())?;
        if response.status() != reqwest::StatusCode::PARTIAL_CONTENT ||
            response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|h| h.to_str().ok()) != Some(expected_range.as_str()) {
            return Err("Distribution server did not return the expected archive range.".into());
        }
        let mut block = Vec::with_capacity(length as usize);
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            if block.len() as u64 + chunk.len() as u64 > length { return Err("Archive block exceeds expected size.".into()); }
            block.extend_from_slice(&chunk);
        }
        if block.len() as u64 != length || !sha256_bytes(&block).eq_ignore_ascii_case(expected_hash) {
            return Err("Archive block failed integrity verification.".into());
        }
        // Persist using a unique staging file. If storage is full, return the
        // verified bytes anyway so gameplay is not interrupted.
        if tokio::fs::create_dir_all(&dir).await.is_ok() {
            let temp = dir.join(format!(".pal-block-{}", generate_uuid_v4()));
            if tokio::fs::write(&temp, &block).await.is_ok() {
                let _ = tokio::fs::rename(&temp, &path).await;
            }
            let _ = tokio::fs::remove_file(&temp).await;
        }
        bytes = Some(block);
    }
    let bytes = bytes.ok_or("Archive block unavailable.")?;
    let from = (offset - start) as usize;
    Ok(bytes[from..from + count as usize].to_vec())
}

fn seed_archive_partial(root: &Path, file: &ShadowsManifestFile) -> Result<(), String> {
    let dir = root.join("blocks");
    if !dir.is_dir() { return Ok(()); }
    let size = file.size_bytes.ok_or("Missing archive size.")?;
    let archive = safe_join(root, &file.path)?;
    let name = archive.file_name().ok_or("Invalid archive path.")?.to_string_lossy();
    let partial = archive.with_file_name(format!("{name}.download"));
    let mut at = partial.metadata().map(|m| m.len()).unwrap_or(0);
    if at >= size || at % PAL_BLOCK_SIZE != 0 { return Ok(()); }
    let mut blocks: HashMap<u64, (PathBuf, String)> = HashMap::new();
    for entry in fs::read_dir(&dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_file() { continue; }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some((index, hash)) = name.strip_suffix(".bin").and_then(|s| s.split_once('-')) {
            if let Ok(index) = index.parse::<u64>() {
                if is_real_sha256(hash) { blocks.insert(index, (entry.path(), hash.to_string())); }
            }
        }
    }
    if !blocks.contains_key(&(at / PAL_BLOCK_SIZE)) { return Ok(()); }
    fs::create_dir_all(partial.parent().ok_or("Invalid archive path.")?).map_err(|e| e.to_string())?;
    let mut output = OpenOptions::new().create(true).append(true).open(&partial).map_err(|e| e.to_string())?;
    while at < size {
        if browser_pause_requested() { return Err(BROWSER_PAUSED.into()); }
        let Some((path, hash)) = blocks.get(&(at / PAL_BLOCK_SIZE)) else { break };
        let Ok(bytes) = fs::read(path) else { break };
        if bytes.len() as u64 != PAL_BLOCK_SIZE.min(size-at) || !sha256_bytes(&bytes).eq_ignore_ascii_case(hash) { break; }
        output.write_all(&bytes).map_err(|e| e.to_string())?;
        at += bytes.len() as u64;
    }
    output.flush().map_err(|e| e.to_string())?;
    Ok(())
}

// A completed archive is authoritative; remove redundant progressive cache
// blocks after the full file is verified. In-flight readers may safely retry.
async fn clear_archive_blocks(root: &Path) {
    let _ = tokio::fs::remove_dir_all(root.join("blocks")).await;
}

// The remote game window receives only MPQ bytes from the current manifest.
// It cannot select arbitrary local files, start downloads or access launcher tokens.
#[tauri::command]
async fn reforged_browser_read(app_handle: tauri::AppHandle, path: String, version: String,
    offset: u64, count: u32, block_hash: Option<String>) -> Result<tauri::ipc::Response, String> {
    if count == 0 || count > 1048576 { return Err("Invalid archive range.".into()); }
    let manifest = load_reforged_manifest().await?;
    let file = browser_archive_files(&manifest).into_iter().find(|f| {
        f.path == path && f.sha256.eq_ignore_ascii_case(&version)
    }).ok_or("Archive version unavailable.")?;
    let size = file.size_bytes.ok_or("Missing archive size.")?;
    if offset.checked_add(count as u64).map_or(true, |end| end > size) {
        return Err("Invalid archive range.".into());
    }
    let root = browser_archive_root(&app_handle, &file.sha256)?;
    if !browser_archive_ready(&root, &file)? {
        let hash = block_hash.as_deref().ok_or("Archive is not downloaded.")?;
        return Ok(tauri::ipc::Response::new(browser_cached_block(&root, &file, offset, count, hash).await?));
    }
    let path = safe_join(&root, &file.path)?;
    let mut archive = tokio::fs::File::open(path).await.map_err(|e| e.to_string())?;
    use tokio::io::AsyncSeekExt;
    archive.seek(std::io::SeekFrom::Start(offset)).await.map_err(|e| e.to_string())?;
    let mut bytes = vec![0; count as usize];
    archive.read_exact(&mut bytes).await.map_err(|e| e.to_string())?;
    Ok(tauri::ipc::Response::new(bytes))
}


const ADDON_CATALOG_URL: &str = "https://playaethro.online/api/reforged/addons";
const ADDON_RECEIPT: &str = ".pal-addon.json";
static ADDON_OPERATION: OnceLock<Mutex<()>> = OnceLock::new();

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct AddonFile {
    path: String,
    size_bytes: u64,
    sha256: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct AddonRelease {
    id: u64,
    folder: String,
    name: String,
    author: String,
    description: String,
    version: String,
    category: String,
    windows: bool,
    browser: bool,
    files: Vec<AddonFile>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct AddonCatalog {
    schema_version: u32,
    required_folders: Vec<String>,
    addons: Vec<AddonRelease>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstalledAddon {
    folder: String,
    name: String,
    version: Option<String>,
    release_id: Option<u64>,
    managed: bool,
    required: bool,
}

fn addon_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60)).build().map_err(|e| e.to_string())
}

async fn fetch_addon_catalog(client: &reqwest::Client) -> Result<AddonCatalog, String> {
    let response = client.get(ADDON_CATALOG_URL).send().await.map_err(|e| e.to_string())?
        .error_for_status().map_err(|e| e.to_string())?;
    let catalog = response.json::<AddonCatalog>().await.map_err(|e| e.to_string())?;
    if catalog.schema_version != 1 { return Err("Unsupported addon catalog.".into()); }
    Ok(catalog)
}

fn addon_component_valid(name: &str) -> bool {
    let device = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    !name.is_empty() && name != "." && name != ".." && !name.starts_with([' ', '.'])
        && !name.ends_with([' ', '.']) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_- .()".contains(&b))
        && !matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9" | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9")
}

fn addon_folder_valid(name: &str) -> bool {
    name.len() <= 80 && addon_component_valid(name)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn validate_addon_release(release: &AddonRelease) -> Result<(), String> {
    if !addon_folder_valid(&release.folder) || release.files.is_empty() || release.files.len() > 2000 {
        return Err("Invalid addon package.".into());
    }
    let mut seen = HashSet::new();
    let mut total = 0_u64;
    let mut toc = false;
    for file in &release.files {
        let parts: Vec<&str> = file.path.split('/').collect();
        let ext = file.path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        if file.path.len() > 240 || parts.len() < 2 || parts[0] != release.folder
            || parts.iter().any(|p| !addon_component_valid(p))
            || !matches!(ext.as_str(), "toc"|"lua"|"xml"|"txt"|"md"|"blp"|"tga"|"png"|"jpg"|"jpeg"|"ogg"|"mp3"|"wav"|"ttf"|"otf")
            || file.size_bytes > 8 * 1024 * 1024 || !is_real_sha256(&file.sha256)
            || !seen.insert(file.path.to_ascii_lowercase()) {
            return Err("Unsafe addon file manifest.".into());
        }
        total = total.checked_add(file.size_bytes).ok_or("Addon size overflow.")?;
        toc |= file.path == format!("{0}/{0}.toc", release.folder);
    }
    if !toc || total > 64 * 1024 * 1024 { return Err("Invalid addon package size or missing TOC.".into()); }
    Ok(())
}

fn addon_root(app: &tauri::AppHandle, browser: bool) -> Result<PathBuf, String> {
    let base = if browser {
        app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("reforged-browser")
    } else {
        if !cfg!(target_os = "windows") { return Err("Windows client is not supported on this platform.".into()); }
        required_reforged_install_dir(app)?
    };
    let root = base.join("Interface").join("AddOns");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let canonical = root.canonicalize().map_err(|e| e.to_string())?;
    let base = base.canonicalize().map_err(|e| e.to_string())?;
    if !canonical.starts_with(&base) { return Err("Addon folder points outside the game installation.".into()); }
    Ok(canonical)
}

fn protected_addon_folders(manifest: &ReforgedManifest) -> HashSet<String> {
    let mut protected: HashSet<String> = REQUIRED_REFORGED_ADDONS.iter()
        .map(|name| name.to_ascii_lowercase()).collect();
    protected.insert("playerhousing".into());
    for file in reforged_manifest_files(manifest) {
        let parts: Vec<&str> = file.path.split('/').collect();
        if parts.len() >= 4 && parts[0].eq_ignore_ascii_case("Interface") && parts[1].eq_ignore_ascii_case("AddOns") {
            protected.insert(parts[2].to_ascii_lowercase());
        }
    }
    protected
}

fn addon_receipt(path: &Path) -> Option<InstalledAddon> {
    let bytes = fs::read(path.join(ADDON_RECEIPT)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[tauri::command]
async fn reforged_addon_catalog() -> Result<AddonCatalog, String> {
    fetch_addon_catalog(&addon_http_client()?).await
}

#[tauri::command]
async fn reforged_addon_list(app_handle: tauri::AppHandle, browser: bool) -> Result<Vec<InstalledAddon>, String> {
    let manifest = load_reforged_manifest().await?;
    let protected = protected_addon_folders(&manifest);
    let root = addon_root(&app_handle, browser)?;
    let mut result = Vec::new();
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() { continue; }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !addon_folder_valid(&name) { continue; }
        let required = protected.contains(&name.to_ascii_lowercase()) || name.to_ascii_lowercase().starts_with("blizzard_");
        if let Some(mut receipt) = addon_receipt(&entry.path()) {
            receipt.required = required; result.push(receipt);
        } else if entry.path().join(format!("{name}.toc")).is_file() {
            result.push(InstalledAddon { folder:name.clone(), name, version:None, release_id:None, managed:false, required });
        }
    }
    result.sort_by(|a,b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    Ok(result)
}

#[tauri::command]
async fn reforged_addon_install(app_handle: tauri::AppHandle, browser: bool, release_id: u64) -> Result<(), String> {
    let _guard = ADDON_OPERATION.get_or_init(|| Mutex::new(())).try_lock().map_err(|_| "Another addon operation is running.")?;
    let client = addon_http_client()?;
    let catalog = fetch_addon_catalog(&client).await?;
    let release = catalog.addons.into_iter().find(|r| r.id == release_id).ok_or("Addon release not available.")?;
    validate_addon_release(&release)?;
    if (browser && !release.browser) || (!browser && !release.windows) { return Err("Addon is not approved for this client.".into()); }
    let manifest = load_reforged_manifest().await?;
    let protected = protected_addon_folders(&manifest);
    if protected.contains(&release.folder.to_ascii_lowercase()) || release.folder.to_ascii_lowercase().starts_with("blizzard_") {
        return Err("This addon is maintained by the game updater.".into());
    }
    let root = addon_root(&app_handle, browser)?;
    let target = root.join(&release.folder);
    for entry in fs::read_dir(&root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_name().to_string_lossy().eq_ignore_ascii_case(&release.folder)
            && entry.file_name().to_string_lossy() != release.folder {
            return Err("An addon with a conflicting folder name already exists.".into());
        }
    }
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if !meta.is_dir() || meta.file_type().is_symlink() || !addon_receipt(&target).is_some_and(|r| r.managed && r.folder == release.folder) {
            return Err("An unmanaged addon already uses this folder. Back it up before replacing it.".into());
        }
    }
    let stage = root.join(format!(".pal-stage-{}", generate_uuid_v4()));
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let result: Result<(), String> = async {
        for (index, file) in release.files.iter().enumerate() {
            let url = format!("{ADDON_CATALOG_URL}/{release_id}/files/{index}");
            let mut response = client.get(url).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                if bytes.len() as u64 + chunk.len() as u64 > file.size_bytes { return Err("Addon file exceeded manifest size.".into()); }
                bytes.extend_from_slice(&chunk);
            }
            if bytes.len() as u64 != file.size_bytes || !sha256_bytes(&bytes).eq_ignore_ascii_case(&file.sha256) {
                return Err("Addon file failed integrity verification.".into());
            }
            let relative = file.path.split_once('/').ok_or("Invalid addon path.")?.1;
            let dest = safe_join(&stage, relative)?;
            fs::create_dir_all(dest.parent().ok_or("Invalid addon path.")?).map_err(|e| e.to_string())?;
            fs::write(dest, bytes).map_err(|e| e.to_string())?;
        }
        let receipt = InstalledAddon { folder:release.folder.clone(), name:release.name.clone(), version:Some(release.version.clone()),
            release_id:Some(release.id), managed:true, required:false };
        fs::write(stage.join(ADDON_RECEIPT), serde_json::to_vec(&receipt).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let backup = root.join(format!(".pal-backup-{}", generate_uuid_v4()));
        let had_target = target.exists();
        if had_target { fs::rename(&target, &backup).map_err(|e| e.to_string())?; }
        if let Err(error) = fs::rename(&stage, &target) {
            if had_target { let _ = fs::rename(&backup, &target); }
            return Err(error.to_string());
        }
        if had_target { let _ = fs::remove_dir_all(backup); }
        Ok(())
    }.await;
    if result.is_err() { let _ = fs::remove_dir_all(&stage); }
    result
}

#[tauri::command]
async fn reforged_addon_remove(app_handle: tauri::AppHandle, browser: bool, folder: String) -> Result<(), String> {
    let _guard = ADDON_OPERATION.get_or_init(|| Mutex::new(())).try_lock().map_err(|_| "Another addon operation is running.")?;
    if !addon_folder_valid(&folder) { return Err("Invalid addon folder.".into()); }
    let manifest = load_reforged_manifest().await?;
    if protected_addon_folders(&manifest).contains(&folder.to_ascii_lowercase()) || folder.to_ascii_lowercase().starts_with("blizzard_") {
        return Err("Required game addons cannot be removed.".into());
    }
    let target = addon_root(&app_handle, browser)?.join(&folder);
    let meta = fs::symlink_metadata(&target).map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.file_type().is_symlink() || !addon_receipt(&target).is_some_and(|r| r.managed && r.folder == folder) {
        return Err("Only addons installed by PAL can be removed here.".into());
    }
    fs::remove_dir_all(target).map_err(|e| e.to_string())
}


// Read-only overlay for optional addons installed in PAL's browser storage.
// Account-specific WTF and SavedVariables remain in the existing authenticated
// browser bridge; this command must never expose them to the game webview.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserAddonEntry {
    path: String,
    size_bytes: u64,
    sha256: String,
}

fn browser_addon_relative(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    parts.len() >= 2 && parts.len() <= 10 && path.len() <= 240
        && addon_folder_valid(parts[0]) && parts.iter().all(|p| addon_component_valid(p))
        && matches!(ext.as_str(), "toc"|"lua"|"xml"|"txt"|"md"|"blp"|"tga"|"png"|"jpg"|"jpeg"|"ogg"|"mp3"|"wav"|"ttf"|"otf")
}

fn browser_addon_entries(root: &Path, protected: &HashSet<String>) -> Result<Vec<BrowserAddonEntry>, String> {
    fn walk(root: &Path, dir: &Path, depth: usize, total: &mut u64, output: &mut Vec<BrowserAddonEntry>) -> Result<(), String> {
        if depth > 8 { return Err("Addon folder nesting is too deep.".into()); }
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if entry.file_name().to_string_lossy().starts_with('.') { continue; }
            if kind.is_symlink() { return Err("Addon symlinks are not supported.".into()); }
            let path = entry.path();
            if kind.is_dir() { walk(root, &path, depth+1, total, output)?; continue; }
            if !kind.is_file() { return Err("Unsupported addon file.".into()); }
            let relative = path.strip_prefix(root).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
            if !browser_addon_relative(&relative) { return Err("Unsupported addon path.".into()); }
            let size = entry.metadata().map_err(|e| e.to_string())?.len();
            *total = total.checked_add(size).ok_or("Addon size overflow.")?;
            if size > 8 * 1024 * 1024 || *total > 64 * 1024 * 1024 || output.len() >= 4000 {
                return Err("Browser addon overlay exceeds 64 MiB or 4000 files.".into());
            }
            output.push(BrowserAddonEntry { path: format!("Interface/AddOns/{relative}"), size_bytes:size, sha256:sha256_file(&path)? });
        }
        Ok(())
    }
    let mut result = Vec::new();
    let mut total = 0;
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() || !addon_folder_valid(&name)
            || protected.contains(&name.to_ascii_lowercase()) || name.to_ascii_lowercase().starts_with("blizzard_") { continue; }
        let folder = entry.path();
        if !addon_receipt(&folder).is_some_and(|receipt| receipt.managed && receipt.folder == name)
            || !folder.join(format!("{name}.toc")).is_file() { continue; }
        walk(root, &folder, 0, &mut total, &mut result)?;
    }
    result.sort_by(|a,b| a.path.cmp(&b.path));
    let mut seen = HashSet::new();
    if result.iter().any(|e| !seen.insert(e.path.to_ascii_lowercase())) {
        return Err("Browser addon files have conflicting names.".into());
    }
    Ok(result)
}

#[tauri::command]
async fn reforged_browser_addon_manifest(app_handle: tauri::AppHandle) -> Result<Vec<BrowserAddonEntry>, String> {
    let manifest = load_reforged_manifest().await?;
    let protected = protected_addon_folders(&manifest);
    let root = addon_root(&app_handle, true)?;
    tauri::async_runtime::spawn_blocking(move || browser_addon_entries(&root, &protected))
        .await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn reforged_browser_addon_read(app_handle: tauri::AppHandle, path: String, sha256: String) -> Result<tauri::ipc::Response, String> {
    let relative = path.strip_prefix("Interface/AddOns/").ok_or("Not an addon path.")?;
    if !browser_addon_relative(relative) || !is_real_sha256(&sha256) { return Err("Invalid addon path.".into()); }
    let folder = relative.split('/').next().ok_or("Invalid addon path.")?;
    let manifest = load_reforged_manifest().await?;
    if protected_addon_folders(&manifest).contains(&folder.to_ascii_lowercase()) || folder.to_ascii_lowercase().starts_with("blizzard_") {
        return Err("Game-managed addon.".into());
    }
    let root = addon_root(&app_handle, true)?;
    if !addon_receipt(&root.join(folder)).is_some_and(|r| r.managed && r.folder == folder) {
        return Err("Addon is not managed by PAL.".into());
    }
    let mut file = root.clone();
    for component in relative.split('/') {
        file.push(component);
        let meta = fs::symlink_metadata(&file).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() { return Err("Addon symlinks are not supported.".into()); }
    }
    let file = file.canonicalize().map_err(|e| e.to_string())?;
    if !file.starts_with(&root) { return Err("Addon path escaped storage.".into()); }
    let mut handle = File::open(file).map_err(|e| e.to_string())?;
    if !handle.metadata().map_err(|e| e.to_string())?.is_file() { return Err("Not an addon file.".into()); }
    let mut bytes = Vec::new();
    handle.take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > 8 * 1024 * 1024 || !sha256_bytes(&bytes).eq_ignore_ascii_case(&sha256) {
        return Err("Addon changed while loading. Restart Reforged.".into());
    }
    Ok(tauri::ipc::Response::new(bytes))
}


#[tauri::command]
async fn reforged_addon_import(app_handle: tauri::AppHandle, browser: bool, zip_path: String) -> Result<(), String> {
    let _guard = ADDON_OPERATION.get_or_init(|| Mutex::new(())).try_lock().map_err(|_| "Another addon operation is running.")?;
    let manifest = load_reforged_manifest().await?;
    let protected = protected_addon_folders(&manifest);
    let root = addon_root(&app_handle, browser)?;
    tauri::async_runtime::spawn_blocking(move || {
        let source = File::open(&zip_path).map_err(|e| e.to_string())?;
        if source.metadata().map_err(|e| e.to_string())?.len() > 20 * 1024 * 1024 {
            return Err("ZIP exceeds 20 MiB.".into());
        }
        let mut zip = zip::ZipArchive::new(source).map_err(|e| e.to_string())?;
        if zip.len() == 0 || zip.len() > 2000 { return Err("Invalid ZIP entry count.".into()); }
        let stage = root.join(format!(".pal-stage-{}", generate_uuid_v4()));
        fs::create_dir(&stage).map_err(|e| e.to_string())?;
        let result: Result<(), String> = (|| {
            let mut folder: Option<String> = None;
            let mut seen = HashSet::new();
            let mut total = 0_u64;
            let mut toc = false;
            for i in 0..zip.len() {
                let mut file = zip.by_index(i).map_err(|e| e.to_string())?;
                let name = file.name().trim_end_matches('/').to_string();
                let parts: Vec<&str> = name.split('/').collect();
                if parts.is_empty() || parts.len() > 10 || name.len() > 240 || !addon_folder_valid(parts[0])
                    || parts.iter().any(|p| !addon_component_valid(p)) || file.enclosed_name().is_none() {
                    return Err("Unsafe ZIP path.".into());
                }
                if file.unix_mode().is_some_and(|m| !matches!(m & 0o170000, 0 | 0o100000 | 0o040000)) {
                    return Err("ZIP links or special files are not supported.".into());
                }
                if folder.as_deref().is_some_and(|f| f != parts[0]) {
                    return Err("ZIP must contain exactly one addon folder.".into());
                }
                folder.get_or_insert_with(|| parts[0].to_string());
                if file.is_dir() { continue; }
                if !browser_addon_relative(&name) || !seen.insert(name.to_ascii_lowercase()) {
                    return Err("Unsupported or duplicate ZIP entry.".into());
                }
                let size = file.size();
                total = total.checked_add(size).ok_or("ZIP size overflow.")?;
                if size > 8 * 1024 * 1024 || total > 64 * 1024 * 1024 { return Err("ZIP expanded size limit exceeded.".into()); }
                let dest = safe_join(&stage, name.split_once('/').ok_or("Missing addon folder.")?.1)?;
                fs::create_dir_all(dest.parent().ok_or("Invalid ZIP path.")?).map_err(|e| e.to_string())?;
                let mut bytes = Vec::new();
                (&mut file).take(size + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                if bytes.len() as u64 != size { return Err("ZIP entry size mismatch.".into()); }
                fs::write(dest, bytes).map_err(|e| e.to_string())?;
                toc |= name == format!("{0}/{0}.toc", parts[0]);
            }
            let folder = folder.ok_or("Missing addon folder.")?;
            if !toc { return Err("ZIP must contain a matching addon TOC.".into()); }
            if protected.contains(&folder.to_ascii_lowercase()) || folder.to_ascii_lowercase().starts_with("blizzard_") {
                return Err("Game-managed addon folders cannot be imported.".into());
            }
            for entry in fs::read_dir(&root).map_err(|e| e.to_string())? {
                if entry.map_err(|e| e.to_string())?.file_name().to_string_lossy().eq_ignore_ascii_case(&folder) {
                    return Err("An addon already uses this folder. Remove or back it up before importing.".into());
                }
            }
            let receipt = InstalledAddon { folder:folder.clone(), name:folder.clone(), version:None,
                release_id:None, managed:true, required:false };
            fs::write(stage.join(ADDON_RECEIPT), serde_json::to_vec(&receipt).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            fs::rename(&stage, root.join(folder)).map_err(|e| e.to_string())?;
            Ok(())
        })();
        if result.is_err() { let _ = fs::remove_dir_all(stage); }
        result
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn reforged_addon_update_all(app_handle: tauri::AppHandle, browser: bool) -> Result<usize, String> {
    let catalog = fetch_addon_catalog(&addon_http_client()?).await?;
    let installed = reforged_addon_list(app_handle.clone(), browser).await?;
    let mut updated = 0;
    for item in installed {
        if !item.managed || item.required || item.release_id.is_none() { continue; }
        if let Some(release) = catalog.addons.iter().find(|r| r.folder == item.folder
            && (if browser { r.browser } else { r.windows }) && r.category != "required"
            && Some(r.id) != item.release_id) {
            reforged_addon_install(app_handle.clone(), browser, release.id).await?;
            updated += 1;
        }
    }
    Ok(updated)
}

#[tauri::command]
fn reforged_platform() -> &'static str {
    std::env::consts::OS
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(MudTerminalState::default())
        .manage(discord_presence::PresenceState::default())
        .setup(|app| {
            discord_presence::start(app.handle().clone());
            Ok(())
        })
        .plugin(tauri_plugin_single_instance::init(|_app, _args, _cwd| {}))
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            hash_file,
            check_shadows_install,
            repair_shadows_install,
            reforged_addon_catalog,
            reforged_addon_list,
            reforged_addon_install,
            reforged_addon_remove,
            reforged_browser_addon_manifest,
            reforged_browser_addon_read,
            reforged_addon_import,
            reforged_addon_update_all,
            reforged_platform,
            reforged_browser_pause,
            reforged_browser_rate,
            reforged_browser_set_storage,
            reforged_browser_storage,
            reforged_browser_cleanup,
            reforged_browser_status,
            reforged_browser_download,
            reforged_browser_read,
            check_reforged_install,
            check_reforged_manifest_update,
            repair_reforged_install,
            prepare_reforged_launch,
            detect_local_minecraft_profile,
            detect_local_reforged_account,
            set_reforged_install_dir,
            fetch_text,
            api_request_json,
            oauth_login,
            oauth_refresh,
            mud_terminal_connect,
            mud_terminal_send,
            mud_terminal_disconnect,
            discord_presence::discord_presence_enabled,
            discord_presence::set_discord_presence_enabled,
            discord_presence::set_kalismor_presence,
            discord_presence::reforged_presence_active,
            discord_presence::set_reforged_presence_details,
            check_game_server_status,
            open_minecraft_launcher,
            open_reforged_client,
            launch_placeholder
        ])
        .run(tauri::generate_context!())
        .expect("error while running Play Aethro Launcher");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_manifest_can_define_distinct_versions_and_aliases() {
        let raw = r#"{"files":[{"path":"Data/Patch-Z.MPQ","sha256":"native","sizeBytes":1}],"browserArchives":[{"path":"Data/Patch-Z.MPQ","sha256":"browser","sizeBytes":2},{"path":"Data/Patch-Y.MPQ","sha256":"housing","sizeBytes":3}]}"#;
        let manifest: ReforgedManifest = serde_json::from_str(raw).unwrap();
        assert_eq!(reforged_manifest_files(&manifest)[0].sha256, "native");
        let browser = browser_archive_files(&manifest);
        assert_eq!(browser.len(), 2);
        assert_eq!(browser[0].sha256, "browser");
        assert_eq!(browser[1].path, "Data/Patch-Y.MPQ");
    }

    #[test]
    fn browser_archive_import_checks_content_and_preserves_existing_files() {
        let base = env::temp_dir().join(format!("pal-archive-test-{}", generate_uuid_v4()));
        let source = base.join("source");
        let dest = base.join("destination");
        fs::create_dir_all(source.join("Data")).unwrap();
        fs::create_dir_all(dest.join("Data")).unwrap();
        let path = "Data/test.MPQ";
        let expected = b"verified archive";
        let file = ShadowsManifestFile { path:path.into(), url:None,
            sha256:sha256_bytes(expected), size_bytes:Some(expected.len() as u64), required:true };
        fs::write(source.join(path), expected).unwrap();
        assert!(copy_verified_archive(&source, &dest, &file).unwrap());
        assert_eq!(fs::read(dest.join(path)).unwrap(), expected);
        let mut alias = file.clone();
        alias.path = "Data/alias.MPQ".into();
        assert!(copy_verified_archive_from(&source, path, &dest, &alias).unwrap());
        assert_eq!(fs::read(dest.join(&alias.path)).unwrap(), expected);
        fs::write(source.join(path), b"modified archive").unwrap();
        assert!(!copy_verified_archive(&source, &dest, &file).unwrap());
        assert_eq!(fs::read(dest.join(path)).unwrap(), expected);
        assert!(!copy_verified_archive(&source, &source, &file).unwrap());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn wowsilicon_shortcut_export_requires_bundled_generation_or_newer() {
        assert!(compare_dotted_versions("3.2.2", "3.2.2").is_eq());
        assert!(compare_dotted_versions("3.3.0", "3.2.2").is_gt());
        assert!(compare_dotted_versions("3.0.2", "3.2.2").is_lt());
    }

    fn write_ready_reforged_config(install_dir: &Path) {
        fs::create_dir_all(install_dir.join("WTF")).expect("create WTF directory");
        fs::create_dir_all(install_dir.join("Data/enUS")).expect("create Data directory");
        let realm_list = format!("SET realmList \"{REFORGED_REALMLIST_HOST}\"\n");
        fs::write(install_dir.join(REFORGED_CONFIG_RELATIVE_PATH), &realm_list)
            .expect("write Config.wtf");
        fs::write(
            install_dir.join(REFORGED_DATA_REALMLIST_RELATIVE_PATH),
            realm_list,
        )
        .expect("write realmlist.wtf");
    }

    #[test]
    fn reforged_music_volume_defaults_only_when_missing_or_full_volume() {
        let temp_dir = env::temp_dir().join(format!("aethro-music-volume-test-{}", generate_uuid_v4()));
        write_ready_reforged_config(&temp_dir);
        let config_path = temp_dir.join(REFORGED_CONFIG_RELATIVE_PATH);

        update_reforged_music_volume(&temp_dir).expect("set missing music volume");
        assert!(fs::read_to_string(&config_path)
            .expect("read defaulted config")
            .contains("SET Sound_MusicVolume \"0.30\""));

        fs::write(&config_path, "SET Sound_MusicVolume \"0.50\"\n").expect("write custom volume");
        update_reforged_music_volume(&temp_dir).expect("preserve custom music volume");
        assert_eq!(
            fs::read_to_string(&config_path).expect("read custom config"),
            "SET Sound_MusicVolume \"0.50\"\n"
        );

        fs::remove_dir_all(temp_dir).expect("remove test directory");
    }

    #[test]
    fn reforged_device_id_is_created_once_and_persisted() {
        let temp_dir = env::temp_dir().join(format!("aethro-device-test-{}", generate_uuid_v4()));
        let config_path = temp_dir.join(REFORGED_DEVICE_FILE);

        let first = load_or_create_reforged_device_id_at(&config_path).expect("create device ID");
        let second = load_or_create_reforged_device_id_at(&config_path).expect("reuse device ID");

        assert!(is_uuid_v4(&first));
        assert_eq!(first, second);
        fs::remove_dir_all(temp_dir).expect("remove test directory");
    }

    #[test]
    fn verification_failure_blocks_launch() {
        let temp_dir = env::temp_dir().join(format!("aethro-verification-test-{}", generate_uuid_v4()));
        fs::create_dir_all(&temp_dir).expect("create test directory");
        write_ready_reforged_config(&temp_dir);
        fs::write(temp_dir.join("Wow.exe"), b"modified client").expect("write test executable");
        let manifest = ReforgedManifest {
            game_id: Some("reforged".to_string()),
            channel: Some("stable-client".to_string()),
            display_name: Some("Aethro: Reforged".to_string()),
            launch: Some(ReforgedManifestLaunch { executable: Some("Wow.exe".to_string()), args: None, sso_protocol: None }),
            files: Some(vec![ShadowsManifestFile {
                path: "Wow.exe".to_string(),
                url: None,
                sha256: "0".repeat(64),
                size_bytes: Some(1),
                required: true,
            }]),
            browser_archives: None,
            source_sha256: Some("a".repeat(64)),
        };

        assert!(verify_reforged_launch_ready(&temp_dir, &manifest).is_err());
        assert!(require_verified_and_authorized_launch(false, true).is_err());
        fs::remove_dir_all(temp_dir).expect("remove test directory");
    }

    #[test]
    fn launcher_sso_handoff_requires_valid_protocol_and_fields() {
        let response = parse_reforged_launch_authorization(&format!(
            r#"{{"allowed":true,"sso":{{"protocol":1,"account":"ARTHOS","selector":"@{}","x":"{}"}}}}"#,
            "A".repeat(32), "b".repeat(40)
        )).expect("parse SSO");
        let mut credential = response.sso.expect("SSO credential");
        let handoff = credential.handoff().expect("valid handoff");
        assert!(handoff.starts_with("AETHRO-SSO-1\nARTHOS\n@"));
        assert_eq!(handoff.lines().count(), 5);
        credential.account = "BAD\nACCOUNT".to_string();
        assert!(credential.handoff().is_err());
        credential.account = "ARTHOS".to_string();
        credential.protocol = 2;
        assert!(credential.handoff().is_err());
    }

    #[test]
    fn rejected_authorization_blocks_launch() {
        let allowed = parse_reforged_launch_authorization(r#"{"allowed":false}"#)
            .expect("parse authorization response");
        assert!(!allowed.allowed);
        assert!(require_verified_and_authorized_launch(true, allowed.allowed).is_err());
    }

    #[test]
    fn verified_and_authorized_launch_passes_the_gate() {
        let temp_dir = env::temp_dir().join(format!("aethro-launch-test-{}", generate_uuid_v4()));
        fs::create_dir_all(&temp_dir).expect("create test directory");
        write_ready_reforged_config(&temp_dir);
        let executable = b"approved client";
        fs::write(temp_dir.join("Wow.exe"), executable).expect("write test executable");
        let manifest = ReforgedManifest {
            game_id: Some("reforged".to_string()),
            channel: Some("stable-client".to_string()),
            display_name: Some("Aethro: Reforged".to_string()),
            launch: Some(ReforgedManifestLaunch { executable: Some("Wow.exe".to_string()), args: None, sso_protocol: None }),
            files: Some(vec![ShadowsManifestFile {
                path: "Wow.exe".to_string(),
                url: None,
                sha256: sha256_bytes(executable),
                size_bytes: Some(executable.len() as u64),
                required: true,
            }]),
            browser_archives: None,
            source_sha256: Some("a".repeat(64)),
        };
        let verification = verify_reforged_launch_ready(&temp_dir, &manifest)
            .expect("verify approved client");
        let allowed = parse_reforged_launch_authorization(r#"{"allowed":true}"#)
            .expect("parse authorization response");
        assert!(require_verified_and_authorized_launch(verification.ready, allowed.allowed).is_ok());
        fs::remove_dir_all(temp_dir).expect("remove test directory");
    }
}
