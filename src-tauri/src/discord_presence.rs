// Local Discord desktop IPC. Never shares account data or game credentials.
use serde_json::{json, Value};
use std::{
    collections::HashMap, io, process::Child,
    sync::{atomic::{AtomicBool, Ordering}, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const POLL: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const ART_ROOT: &str = "https://raw.githubusercontent.com/kortakai/PAL/3ef502b3319e2e1a9a2222d52484f00ba96c2143/public/images/";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Game { Launcher, Reforged, Dominion, Kalismor }
impl Game {
    fn config(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::Launcher => ("1588615428438229175", "In the Play Aethro Launcher", "aethro-app-icon-source.png", "https://playaethro.online"),
            Self::Reforged => ("1588616249208737926", "Reforged client open", "game-reforged-home.png", "https://playaethro.online/games/aethro-reforged"),
            Self::Dominion => ("1588617654262829169", "Dominion client open", "game-dominion-home.png", "https://dominion.playaethro.online/"),
            Self::Kalismor => ("1588617985256464387", "Connected to Kalismor", "game-kalismor-home.png", "https://aethro.online"),
        }
    }
    fn activity(self, start: u64, artwork: bool) -> Value {
        let (_, details, image, website) = self.config();
        let mut value = json!({
            "type": 0, "details": details,
            "timestamps": {"start": start},
            "buttons": [
                {"label": "Visit website", "url": website},
                {"label": "Join our Discord", "url": "https://dsc.gg/aethro"}
            ],
            "instance": false
        });
        if artwork {
            value["assets"] = json!({"large_image": format!("{ART_ROOT}{image}"), "large_text": details});
        }
        value
    }
}
pub struct PresenceState {
    enabled: AtomicBool,
    reforged: Mutex<Vec<Child>>,
    websocket_session: Mutex<Option<String>>,
}
impl Default for PresenceState {
    fn default() -> Self {
        Self { enabled: AtomicBool::new(true), reforged: Mutex::new(Vec::new()), websocket_session: Mutex::new(None) }
    }
}
impl PresenceState {
    pub fn track_reforged(&self, child: Child) {
        self.reforged.lock().unwrap_or_else(|e| e.into_inner()).push(child);
    }
    fn native_reforged(&self) -> bool {
        let mut children = self.reforged.lock().unwrap_or_else(|e| e.into_inner());
        children.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
        !children.is_empty()
    }
}
fn preference_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    app.path().app_data_dir().map(|p| p.join("discord-presence.json")).map_err(|e| e.to_string())
}
#[tauri::command]
pub fn discord_presence_enabled(state: tauri::State<'_, PresenceState>) -> bool {
    state.enabled.load(Ordering::Relaxed)
}
#[tauri::command]
pub fn set_discord_presence_enabled(app: AppHandle, state: tauri::State<'_, PresenceState>, enabled: bool) -> Result<(), String> {
    let path = preference_path(&app)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, json!({"enabled": enabled}).to_string()).map_err(|e| e.to_string())?;
    state.enabled.store(enabled, Ordering::Relaxed);
    Ok(())
}
#[tauri::command]
pub fn set_kalismor_presence(state: tauri::State<'_, PresenceState>, session_id: String, active: bool) {
    let mut session = state.websocket_session.lock().unwrap_or_else(|e| e.into_inner());
    if active {
        *session = Some(session_id);
    } else if session.as_deref() == Some(session_id.as_str()) {
        *session = None;
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Activity { game: Game, start: u64 }
#[derive(Default)]
struct Sessions {
    active: HashMap<Game, (u64, u64)>,
    sequence: u64,
}
impl Sessions {
    fn choose(&mut self, games: &[Game], now: u64) -> Activity {
        self.active.retain(|game, _| games.contains(game));
        for &game in games {
            if !self.active.contains_key(&game) {
                self.sequence += 1;
                self.active.insert(game, (self.sequence, now));
            }
        }
        let (&game, &(_, start)) = self.active.iter().max_by_key(|(_, (seq, _))| *seq)
            .expect("launcher always present");
        Activity { game, start }
    }
}
async fn desired(app: &AppHandle, sessions: &mut Sessions) -> Option<Activity> {
    let state = app.state::<PresenceState>();
    let mut games = vec![Game::Launcher];
    if state.native_reforged() || app.get_webview_window("reforged-browser").is_some() { games.push(Game::Reforged); }
    if app.get_webview_window("dominion").is_some() { games.push(Game::Dominion); }
    let websocket = state.websocket_session.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    let tcp = !app.state::<super::MudTerminalState>().sessions.lock().await.is_empty();
    if websocket || tcp { games.push(Game::Kalismor); }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let activity = sessions.choose(&games, now);
    state.enabled.load(Ordering::Relaxed).then_some(activity)
}

trait Ipc: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Ipc for T {}
type Socket = Box<dyn Ipc>;
async fn connect() -> io::Result<Socket> {
    #[cfg(windows)]
    {
        for index in 0..10 {
            if let Ok(pipe) = tokio::net::windows::named_pipe::ClientOptions::new()
                .open(format!(r"\\.\pipe\discord-ipc-{index}"))
            { return Ok(Box::new(pipe)); }
        }
    }
    #[cfg(unix)]
    {
        let mut roots: Vec<std::path::PathBuf> = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
            .iter().filter_map(|key| std::env::var_os(key)).map(std::path::PathBuf::from).collect();
        roots.push("/tmp".into());
        for root in roots {
            for suffix in ["", "app/com.discordapp.Discord", "snap.discord"] {
                for index in 0..10 {
                    let path = root.join(suffix).join(format!("discord-ipc-{index}"));
                    if let Ok(Ok(socket)) = tokio::time::timeout(Duration::from_millis(200), tokio::net::UnixStream::connect(path)).await {
                        return Ok(Box::new(socket));
                    }
                }
            }
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, "Discord desktop IPC unavailable"))
}
fn invalid(message: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, message) }
fn frame(op: u32, payload: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(8 + payload.len());
    packet.extend_from_slice(&op.to_le_bytes());
    packet.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    packet.extend_from_slice(payload);
    packet
}
async fn send<W: AsyncWrite + Unpin>(writer: &mut W, op: u32, payload: &[u8]) -> io::Result<()> {
    tokio::time::timeout(IO_TIMEOUT, writer.write_all(&frame(op, payload))).await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Discord IPC write timeout"))?
}
async fn receive<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<(u32, Vec<u8>)> {
    let mut header = [0; 8];
    reader.read_exact(&mut header).await?;
    let op = u32::from_le_bytes(header[..4].try_into().unwrap());
    let length = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
    if length > 1024 * 1024 { return Err(invalid("Discord IPC frame too large")); }
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload).await?;
    Ok((op, payload))
}
fn activity_command(activity: Value, nonce: &str) -> Value {
    json!({"cmd": "SET_ACTIVITY", "args": {"pid": std::process::id(), "activity": activity}, "nonce": nonce})
}
async fn response(socket: &mut Socket, nonce: Option<&str>) -> io::Result<bool> {
    tokio::time::timeout(IO_TIMEOUT, async {
        loop {
            let (op, payload) = receive(socket).await?;
            match op {
                2 => return Err(invalid("Discord IPC closed")),
                3 => send(socket, 4, &payload).await?,
                1 => {
                    let value: Value = serde_json::from_slice(&payload).map_err(|_| invalid("Invalid Discord IPC JSON"))?;
                    if let Some(nonce) = nonce {
                        if value["nonce"].as_str() == Some(nonce) {
                            return Ok(value["evt"].as_str() != Some("ERROR"));
                        }
                    } else if value["evt"].as_str() == Some("READY") {
                        return Ok(true);
                    } else if value["evt"].as_str() == Some("ERROR") {
                        return Ok(false);
                    }
                }
                _ => {}
            }
        }
    }).await.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Discord IPC response timeout"))?
}
async fn publish(socket: &mut Socket, activity: Value) -> io::Result<bool> {
    let nonce = super::random_string(24);
    send(socket, 1, activity_command(activity, &nonce).to_string().as_bytes()).await?;
    response(socket, Some(&nonce)).await
}
async fn run_connection(app: &AppHandle, sessions: &mut Sessions, activity: Activity) -> io::Result<()> {
    let mut socket = connect().await?;
    send(&mut socket, 0, json!({"v": 1, "client_id": activity.game.config().0}).to_string().as_bytes()).await?;
    if !response(&mut socket, None).await? { return Err(invalid("Discord handshake rejected")); }
    if desired(app, sessions).await != Some(activity) { return Ok(()); }
    if !publish(&mut socket, activity.game.activity(activity.start, true)).await? {
        // Fall back to the application icon when Discord rejects external artwork.
        if !publish(&mut socket, activity.game.activity(activity.start, false)).await? {
            return Err(invalid("Discord activity rejected"));
        }
    }
    let (mut reader, mut writer) = tokio::io::split(socket);
    let mut tick = tokio::time::interval(POLL);
    loop {
        // Preserve partial reads while polling game state.
        let packet = receive(&mut reader);
        tokio::pin!(packet);
        let incoming = loop {
            tokio::select! {
                result = &mut packet => break result?,
                _ = tick.tick() => {
                    if desired(app, sessions).await != Some(activity) {
                        let nonce = super::random_string(24);
                        send(&mut writer, 1, activity_command(Value::Null, &nonce).to_string().as_bytes()).await?;
                        return Ok(());
                    }
                }
            }
        };
        match incoming {
            (2, _) => return Err(invalid("Discord IPC disconnected")),
            (3, payload) => send(&mut writer, 4, &payload).await?,
            _ => {}
        }
    }
}
pub fn start(app: AppHandle) {
    let enabled = match preference_path(&app) {
        Ok(path) => match std::fs::read_to_string(path) {
            Ok(content) => serde_json::from_str::<Value>(&content).ok()
                .and_then(|value| value["enabled"].as_bool()).unwrap_or(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(_) => false,
        },
        Err(_) => false,
    };
    app.state::<PresenceState>().enabled.store(enabled, Ordering::Relaxed);
    tauri::async_runtime::spawn(async move {
        let mut sessions = Sessions::default();
        loop {
            if let Some(activity) = desired(&app, &mut sessions).await {
                if run_connection(&app, &mut sessions, activity).await.is_ok() { continue; }
            }
            tokio::time::sleep(RETRY).await;
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switches_and_restores_elapsed_time() {
        let mut sessions = Sessions::default();
        assert_eq!(sessions.choose(&[Game::Launcher], 100).game, Game::Launcher);
        assert_eq!(sessions.choose(&[Game::Launcher, Game::Reforged], 110), Activity { game: Game::Reforged, start: 110 });
        assert_eq!(sessions.choose(&[Game::Launcher, Game::Reforged, Game::Dominion], 120).game, Game::Dominion);
        assert_eq!(sessions.choose(&[Game::Launcher, Game::Reforged], 130).start, 110);
        assert_eq!(sessions.choose(&[Game::Launcher], 140).start, 100);
    }
    #[test]
    fn ipc_frame_is_little_endian() {
        assert_eq!(frame(1, b"{}"), vec![1,0,0,0,2,0,0,0,b'{',b'}']);
    }
    #[test]
    fn distinct_apps_and_payload() {
        let games = [Game::Launcher, Game::Reforged, Game::Dominion, Game::Kalismor];
        let ids: std::collections::HashSet<_> = games.iter().map(|game| game.config().0).collect();
        assert_eq!(ids.len(), 4);
        assert_eq!(Game::Kalismor.activity(123, true)["timestamps"]["start"], json!(123));
        assert!(Game::Kalismor.activity(123, false).get("assets").is_none());
        assert!(activity_command(Value::Null, "test")["args"]["activity"].is_null());
    }
}
