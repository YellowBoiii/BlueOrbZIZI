//! BlueOrb Discord : Rich Presence + invitations « Rejoindre » (IPC local, std uniquement).
//!
//! Parle directement au client Discord de bureau (named pipe `\\.\pipe\discord-ipc-N` sous Windows, socket Unix
//! ailleurs) : handshake, SET_ACTIVITY avec `party` + `secrets.join`, abonnements ACTIVITY_JOIN /
//! ACTIVITY_JOIN_REQUEST, réponse SEND_ACTIVITY_JOIN_INVITE. Le secret de join est un `nat::InviteToken`
//! (≤ 128 octets) : l'ami clique « Rejoindre » dans Discord, le jeu reçoit le secret et se connecte seul
//! (UPnP / IPv6 / perçage de NAT, voir `nat.rs`). Aucune redirection de port manuelle.
// BLUEORB_DISCORD_INVITE_V1

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{Color32, RichText};

pub const ALPHA_SAPPHIRE_LOGO_URL: &str = "https://art.gametdb.com/3ds/coverHQ/US/ECLA.jpg";
pub const BLUE_ORB_BADGE_URL: &str =
    "https://raw.githubusercontent.com/PokeAPI/sprites/master/sprites/items/blue-orb.png";
pub const GITHUB_REPO_URL: &str = "https://github.com/Louka2b/BlueOrb";
/// Application ID Discord de BlueOrb (public, pas un secret). Surchargeable par le réglage `discord_client_id`
/// ou par `BLUEORB_DISCORD_CLIENT_ID`.
pub const DEFAULT_DISCORD_CLIENT_ID: &str = "1586369896692846775";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RpcSnapshot {
    pub in_game: bool,
    pub zone_id: Option<u16>,
    pub in_battle: bool,
    pub in_cutscene: bool,
    pub party_count: u8,
    pub coop_members: usize,
    pub is_leader: bool,
}

/// Groupe annoncé à Discord : rend le bouton « Rejoindre » / « Inviter à jouer » disponible.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Party {
    pub id: String,
    pub size: u32,
    pub max: u32,
    pub join_secret: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RpcConnectionState {
    #[default]
    Disabled,
    NeedsClientId,
    Connecting,
    Connected,
    Unavailable,
    /// Discord a refusé l'Application ID
    InvalidClientId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscordEvent {
    Ready { username: String },
    /// l'utilisateur a cliqué « Rejoindre » (ou accepté une invitation) : secret de l'hôte
    Join { secret: String },
    /// quelqu'un demande à rejoindre la partie
    JoinRequest { user_id: String, username: String },
    Closed { code: i64, message: String },
}

// ───────────────────────────── JSON minimal ─────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn parse(text: &str) -> Option<Json> {
        let b = text.as_bytes();
        let mut i = 0;
        let v = Self::value(b, &mut i)?;
        Self::ws(b, &mut i);
        (i == b.len()).then_some(v)
    }

    fn ws(b: &[u8], i: &mut usize) {
        while *i < b.len() && b[*i].is_ascii_whitespace() {
            *i += 1;
        }
    }

    fn value(b: &[u8], i: &mut usize) -> Option<Json> {
        Self::ws(b, i);
        match *b.get(*i)? {
            b'n' if b[*i..].starts_with(b"null") => {
                *i += 4;
                Some(Json::Null)
            }
            b't' if b[*i..].starts_with(b"true") => {
                *i += 4;
                Some(Json::Bool(true))
            }
            b'f' if b[*i..].starts_with(b"false") => {
                *i += 5;
                Some(Json::Bool(false))
            }
            b'"' => Self::string(b, i).map(Json::Str),
            b'[' => {
                *i += 1;
                let mut v = Vec::new();
                loop {
                    Self::ws(b, i);
                    if *b.get(*i)? == b']' {
                        *i += 1;
                        return Some(Json::Arr(v));
                    }
                    if !v.is_empty() {
                        if *b.get(*i)? != b',' {
                            return None;
                        }
                        *i += 1;
                    }
                    v.push(Self::value(b, i)?);
                }
            }
            b'{' => {
                *i += 1;
                let mut v = Vec::new();
                loop {
                    Self::ws(b, i);
                    if *b.get(*i)? == b'}' {
                        *i += 1;
                        return Some(Json::Obj(v));
                    }
                    if !v.is_empty() {
                        if *b.get(*i)? != b',' {
                            return None;
                        }
                        *i += 1;
                        Self::ws(b, i);
                    }
                    let k = Self::string(b, i)?;
                    Self::ws(b, i);
                    if *b.get(*i)? != b':' {
                        return None;
                    }
                    *i += 1;
                    v.push((k, Self::value(b, i)?));
                }
            }
            _ => {
                let s = *i;
                while *i < b.len() && matches!(b[*i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    *i += 1;
                }
                std::str::from_utf8(&b[s..*i]).ok()?.parse().ok().map(Json::Num)
            }
        }
    }

    fn string(b: &[u8], i: &mut usize) -> Option<String> {
        if *b.get(*i)? != b'"' {
            return None;
        }
        *i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = *b.get(*i)?;
            *i += 1;
            match c {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let e = *b.get(*i)?;
                    *i += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let hex = |at: usize| -> Option<u32> { u32::from_str_radix(std::str::from_utf8(b.get(at..at + 4)?).ok()?, 16).ok() };
                            let mut cp = hex(*i)?;
                            *i += 4;
                            if (0xD800..0xDC00).contains(&cp) && b.get(*i) == Some(&b'\\') && b.get(*i + 1) == Some(&b'u') {
                                let lo = hex(*i + 2)?;
                                *i += 6;
                                cp = 0x10000 + ((cp - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF);
                            }
                            let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
                            let mut tmp = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut tmp).as_bytes());
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(v) => v.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn path(&self, keys: &[&str]) -> Option<&Json> {
        keys.iter().try_fold(self, |j, k| j.get(k))
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Num(n) => Some(*n as i64),
            _ => None,
        }
    }
}

// ───────────────────────────── IPC : trames ─────────────────────────────

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
pub const OP_CLOSE: u32 = 2;
pub const OP_PING: u32 = 3;
pub const OP_PONG: u32 = 4;

pub fn encode_ipc_frame(opcode: u32, payload: &str) -> Vec<u8> {
    let body = payload.as_bytes();
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
    out
}

/// Extrait de `buf` toutes les trames complètes (les octets partiels restent pour le prochain appel).
pub fn take_frames(buf: &mut Vec<u8>) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    loop {
        if buf.len() < 8 {
            break;
        }
        let op = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        let len = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
        if len > 1 << 20 {
            buf.clear(); // flux corrompu
            break;
        }
        if buf.len() < 8 + len {
            break;
        }
        let body = String::from_utf8_lossy(&buf[8..8 + len]).to_string();
        buf.drain(..8 + len);
        out.push((op, body));
    }
    out
}

/// Transport brut (pipe/socket) ; les tests en fournissent un en mémoire.
pub trait Ipc {
    fn write_all(&mut self, data: &[u8]) -> std::io::Result<()>;
    /// lit ce qui est disponible sans bloquer (0 = rien) ; Err = connexion perdue
    fn read_avail(&mut self, buf: &mut [u8]) -> std::io::Result<usize>;
}

#[cfg(windows)]
pub struct OsIpc {
    file: std::fs::File,
}
#[cfg(unix)]
pub struct OsIpc {
    stream: std::os::unix::net::UnixStream,
}

#[cfg(windows)]
extern "system" {
    fn PeekNamedPipe(h: *mut std::ffi::c_void, buf: *mut std::ffi::c_void, size: u32, read: *mut u32, avail: *mut u32, left: *mut u32) -> i32;
}

#[cfg(windows)]
impl Ipc for OsIpc {
    fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.file.write_all(data)?;
        self.file.flush()
    }
    fn read_avail(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::os::windows::io::AsRawHandle;
        let mut avail = 0u32;
        // un `read` bloquant sur un pipe synchrone empêcherait d'écrire : on regarde d'abord ce qui est là
        let ok = unsafe { PeekNamedPipe(self.file.as_raw_handle() as *mut _, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut avail, std::ptr::null_mut()) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if avail == 0 {
            return Ok(0);
        }
        let n = (avail as usize).min(buf.len());
        self.file.read(&mut buf[..n])
    }
}

#[cfg(unix)]
impl Ipc for OsIpc {
    fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        let _ = self.stream.set_nonblocking(false);
        let r = self.stream.write_all(data);
        let _ = self.stream.set_nonblocking(true);
        r
    }
    fn read_avail(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.stream.read(buf) {
            Ok(0) => Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "discord a fermé le socket")),
            Ok(n) => Ok(n),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(0),
            Err(e) => Err(e),
        }
    }
}

#[cfg(windows)]
pub fn connect_os_ipc() -> Option<OsIpc> {
    let mut paths: Vec<String> = Vec::new();
    // chemin forcé (tests) : exclusif, on ne retombe JAMAIS sur le vrai Discord
    if let Ok(p) = std::env::var("BLUEORB_DISCORD_IPC") {
        paths.push(p);
    } else {
        paths.extend((0..10).map(|i| format!(r"\\.\pipe\discord-ipc-{i}")));
    }
    for p in paths {
        if let Ok(file) = std::fs::OpenOptions::new().read(true).write(true).open(&p) {
            return Some(OsIpc { file });
        }
    }
    None
}

#[cfg(unix)]
pub fn connect_os_ipc() -> Option<OsIpc> {
    let mut dirs: Vec<String> = Vec::new();
    if let Ok(p) = std::env::var("BLUEORB_DISCORD_IPC") {
        // chemin forcé (tests) : exclusif
        return std::os::unix::net::UnixStream::connect(&p).ok().map(|stream| {
            let _ = stream.set_nonblocking(true);
            OsIpc { stream }
        });
    }
    for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Ok(v) = std::env::var(var) {
            if !v.trim().is_empty() {
                dirs.push(v);
            }
        }
    }
    dirs.push("/tmp".to_owned());
    for dir in dirs {
        let base = dir.trim_end_matches('/');
        for sub in ["", "/app/com.discordapp.Discord", "/snap.discord"] {
            for idx in 0..10 {
                let candidate = format!("{base}{sub}/discord-ipc-{idx}");
                if let Ok(stream) = std::os::unix::net::UnixStream::connect(&candidate) {
                    let _ = stream.set_nonblocking(true);
                    return Some(OsIpc { stream });
                }
            }
        }
    }
    None
}

// ───────────────────────────── IPC : session ─────────────────────────────

fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Une conversation avec Discord : handshake → READY → abonnements → commandes.
pub struct Session<T: Ipc> {
    io: T,
    rbuf: Vec<u8>,
    nonce: u32,
    pub ready: bool,
    pub username: Option<String>,
    pub last_error: String,
    pub events: VecDeque<DiscordEvent>,
}

impl<T: Ipc> Session<T> {
    pub fn new(io: T) -> Self {
        Session { io, rbuf: Vec::new(), nonce: 0, ready: false, username: None, last_error: String::new(), events: VecDeque::new() }
    }

    fn send(&mut self, op: u32, payload: &str) -> std::io::Result<()> {
        self.io.write_all(&encode_ipc_frame(op, payload))
    }

    pub fn handshake(&mut self, client_id: &str) -> std::io::Result<()> {
        self.send(OP_HANDSHAKE, &format!("{{\"v\":1,\"client_id\":\"{}\"}}", json_escape(client_id)))
    }

    fn command(&mut self, body: &str) -> std::io::Result<()> {
        self.nonce += 1;
        let payload = format!("{{{body},\"nonce\":\"bo-{}\"}}", self.nonce);
        self.send(OP_FRAME, &payload)
    }

    pub fn set_activity_raw(&mut self, payload_with_nonce_placeholder: &str) -> std::io::Result<()> {
        self.send(OP_FRAME, payload_with_nonce_placeholder)
    }

    pub fn respond_join_request(&mut self, user_id: &str, accept: bool) -> std::io::Result<()> {
        let cmd = if accept { "SEND_ACTIVITY_JOIN_INVITE" } else { "CLOSE_ACTIVITY_JOIN_REQUEST" };
        self.command(&format!("\"cmd\":\"{cmd}\",\"args\":{{\"user_id\":\"{}\"}}", json_escape(user_id)))
    }

    /// Lit et traite tout ce qui est arrivé. Err = connexion perdue ou fermée par Discord.
    pub fn pump(&mut self) -> Result<(), DiscordEvent> {
        let mut tmp = [0u8; 4096];
        loop {
            match self.io.read_avail(&mut tmp) {
                Ok(0) => break,
                Ok(n) => self.rbuf.extend_from_slice(&tmp[..n]),
                Err(e) => return Err(DiscordEvent::Closed { code: -1, message: e.to_string() }),
            }
        }
        for (op, body) in take_frames(&mut self.rbuf) {
            match op {
                OP_PING => {
                    let _ = self.send(OP_PONG, &body);
                }
                OP_CLOSE => {
                    let j = Json::parse(&body);
                    let code = j.as_ref().and_then(|j| j.get("code")).and_then(Json::as_i64).unwrap_or(-1);
                    let message = j.as_ref().and_then(|j| j.get("message")).and_then(Json::as_str).unwrap_or("").to_owned();
                    return Err(DiscordEvent::Closed { code, message });
                }
                OP_FRAME => self.on_frame(&body),
                _ => {}
            }
        }
        Ok(())
    }

    fn on_frame(&mut self, body: &str) {
        let Some(j) = Json::parse(body) else { return };
        let evt = j.get("evt").and_then(Json::as_str).unwrap_or("");
        match evt {
            "READY" => {
                self.ready = true;
                let username = j.path(&["data", "user", "username"]).and_then(Json::as_str).unwrap_or("").to_owned();
                self.username = Some(username.clone());
                self.events.push_back(DiscordEvent::Ready { username });
                for e in ["ACTIVITY_JOIN", "ACTIVITY_JOIN_REQUEST"] {
                    let _ = self.command(&format!("\"cmd\":\"SUBSCRIBE\",\"evt\":\"{e}\""));
                }
            }
            "ACTIVITY_JOIN" => {
                if let Some(secret) = j.path(&["data", "secret"]).and_then(Json::as_str) {
                    self.events.push_back(DiscordEvent::Join { secret: secret.to_owned() });
                }
            }
            "ACTIVITY_JOIN_REQUEST" => {
                let id = j.path(&["data", "user", "id"]).and_then(Json::as_str).unwrap_or("").to_owned();
                let username = j.path(&["data", "user", "username"]).and_then(Json::as_str).unwrap_or("").to_owned();
                if !id.is_empty() {
                    self.events.push_back(DiscordEvent::JoinRequest { user_id: id, username });
                }
            }
            "ERROR" => {
                let cmd = j.get("cmd").and_then(Json::as_str).unwrap_or("?");
                let msg = j.path(&["data", "message"]).and_then(Json::as_str).unwrap_or("");
                let code = j.path(&["data", "code"]).and_then(Json::as_i64).unwrap_or(0);
                self.last_error = format!("{cmd}: {msg} ({code})");
            }
            _ => {
                // réponse à SET_ACTIVITY sans erreur : on efface l'ancienne erreur
                if j.get("cmd").and_then(Json::as_str) == Some("SET_ACTIVITY") {
                    self.last_error.clear();
                }
            }
        }
    }
}

// ───────────────────────────── enregistrement du lancement ─────────────────────────────

/// Fait lancer BlueOrb par Discord quand on clique « Rejoindre » alors que le jeu est fermé
/// (protocole `discord-<id>://`, comme le SDK Discord officiel). N'écrit rien dans la config de Discord :
/// seulement une clé de protocole propre à BlueOrb (HKCU sous Windows, un .desktop sous Linux).
pub fn register_launch_command(client_id: &str, exe: &std::path::Path) -> Result<String, String> {
    if client_id.is_empty() || !client_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Application ID invalide".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let base = format!("HKCU\\Software\\Classes\\discord-{client_id}");
        let exe_s = exe.display().to_string();
        let reg = |args: &[&str]| -> Result<(), String> {
            let out = std::process::Command::new("reg").args(args).creation_flags(0x0800_0000).output().map_err(|e| e.to_string())?;
            if out.status.success() {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&out.stderr).to_string())
            }
        };
        reg(&["add", &base, "/ve", "/d", &format!("URL:Run game {client_id} protocol"), "/f"])?;
        reg(&["add", &base, "/v", "URL Protocol", "/d", "", "/f"])?;
        reg(&["add", &format!("{base}\\DefaultIcon"), "/ve", "/d", &format!("\"{exe_s}\",0"), "/f"])?;
        reg(&["add", &format!("{base}\\shell\\open\\command"), "/ve", "/d", &format!("\"{exe_s}\""), "/f"])?;
        Ok(format!("discord-{client_id}:// → {exe_s}"))
    }
    #[cfg(target_os = "linux")]
    {
        let home = std::env::var("HOME").map_err(|e| e.to_string())?;
        let dir = format!("{home}/.local/share/applications");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = format!("{dir}/discord-{client_id}.desktop");
        let body = format!("[Desktop Entry]\nName=BlueOrb (Discord invite)\nExec=\"{}\" %u\nType=Application\nNoDisplay=true\nMimeType=x-scheme-handler/discord-{client_id};\n", exe.display());
        std::fs::write(&file, body).map_err(|e| e.to_string())?;
        let _ = std::process::Command::new("xdg-mime").args(["default", &format!("discord-{client_id}.desktop"), &format!("x-scheme-handler/discord-{client_id}")]).output();
        Ok(file)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = exe;
        Err("macOS : Discord ne peut relancer BlueOrb que si le jeu est déjà ouvert (Rejoindre fonctionne alors normalement)".into())
    }
}

#[cfg(windows)]
pub fn unregister_launch_command(client_id: &str) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("reg").args(["delete", &format!("HKCU\\Software\\Classes\\discord-{client_id}"), "/f"]).creation_flags(0x0800_0000).output();
}

// ───────────────────────────── runtime (thread) ─────────────────────────────

enum RpcMsg {
    Config { enabled: bool, client_id: String },
    Snapshot(RpcSnapshot),
    Party(Option<Party>),
    Respond { user_id: String, accept: bool },
    Stop,
}

#[derive(Default)]
struct Shared {
    events: VecDeque<DiscordEvent>,
    username: Option<String>,
    error: String,
}

pub struct DiscordRpcRuntime {
    tx: Sender<RpcMsg>,
    state: Arc<Mutex<RpcConnectionState>>,
    shared: Arc<Mutex<Shared>>,
    last_enabled: Option<bool>,
    last_client_id: String,
    last_snapshot: Option<RpcSnapshot>,
    last_party: Option<Option<Party>>,
    last_sent: Instant,
}

impl DiscordRpcRuntime {
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(RpcConnectionState::Disabled));
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (ws, wsh) = (state.clone(), shared.clone());
        let (tx, rx) = channel::<RpcMsg>();
        std::thread::Builder::new().name("blueorb-discord-rpc".into()).spawn(move || rpc_worker_loop(rx, ws, wsh)).ok();
        let now = Instant::now();
        Self { tx, state, shared, last_enabled: None, last_client_id: String::new(), last_snapshot: None, last_party: None, last_sent: now - Duration::from_secs(10) }
    }

    pub fn state(&self) -> RpcConnectionState {
        self.state.lock().map(|s| *s).unwrap_or(RpcConnectionState::Unavailable)
    }

    pub fn username(&self) -> Option<String> {
        self.shared.lock().ok().and_then(|s| s.username.clone())
    }

    pub fn last_error(&self) -> String {
        self.shared.lock().map(|s| s.error.clone()).unwrap_or_default()
    }

    pub fn client_id(&self) -> &str {
        &self.last_client_id
    }

    pub fn take_events(&self) -> Vec<DiscordEvent> {
        self.shared.lock().map(|mut s| s.events.drain(..).collect()).unwrap_or_default()
    }

    pub fn respond(&self, user_id: &str, accept: bool) {
        let _ = self.tx.send(RpcMsg::Respond { user_id: user_id.to_owned(), accept });
    }

    pub fn set_party(&mut self, party: Option<Party>) {
        if self.last_party.as_ref() != Some(&party) {
            self.last_party = Some(party.clone());
            let _ = self.tx.send(RpcMsg::Party(party));
        }
    }

    pub fn update(&mut self, enabled: bool, client_id: &str, snap: RpcSnapshot) {
        let effective_id = resolved_client_id(client_id);
        let cfg_changed = self.last_enabled != Some(enabled) || self.last_client_id != effective_id;
        if cfg_changed {
            self.last_enabled = Some(enabled);
            self.last_client_id = effective_id.clone();
            let _ = self.tx.send(RpcMsg::Config { enabled, client_id: effective_id });
        }
        if self.last_snapshot.as_ref() != Some(&snap) && self.last_sent.elapsed() >= Duration::from_secs(4) {
            self.last_snapshot = Some(snap.clone());
            self.last_sent = Instant::now();
            let _ = self.tx.send(RpcMsg::Snapshot(snap));
        }
    }
}

impl Drop for DiscordRpcRuntime {
    fn drop(&mut self) {
        let _ = self.tx.send(RpcMsg::Stop);
    }
}

fn builtin_client_id() -> &'static str {
    let compile_time = option_env!("BLUEORB_DISCORD_CLIENT_ID").unwrap_or("").trim();
    if !compile_time.is_empty() {
        return compile_time;
    }
    DEFAULT_DISCORD_CLIENT_ID.trim()
}

pub fn resolved_client_id(configured: &str) -> String {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        return trimmed.to_owned();
    }
    if let Ok(runtime_env) = std::env::var("BLUEORB_DISCORD_CLIENT_ID") {
        let rt = runtime_env.trim();
        if !rt.is_empty() {
            return rt.to_owned();
        }
    }
    builtin_client_id().to_owned()
}

/// Mapping des IDs de zones Hoenn vers leurs noms
fn zone_name(zone_id: u16) -> &'static str {
    match zone_id {
        0 => "Unknown",
        1 => "Littleroot Town",
        2 => "Oldale Town",
        3 => "Dewford Town",
        4 => "Mauville City",
        5 => "Rustboro City",
        6 => "Fortree City",
        7 => "Lavaridge Town",
        8 => "Fallarbor Town",
        9 => "Verdanturf Town",
        10 => "Petalburg City",
        11 => "Slateport City",
        12 => "Lilycove City",
        13 => "Mossdeep City",
        14 => "Ever Grande City",
        15 => "Sootopolis City",
        16 => "Route 101",
        17 => "Route 102",
        18 => "Route 103",
        19 => "Route 104",
        20 => "Route 105",
        21 => "Route 106",
        22 => "Route 107",
        23 => "Route 108",
        24 => "Route 109",
        25 => "Route 110",
        26 => "Route 111",
        27 => "Route 112",
        28 => "Route 113",
        29 => "Route 114",
        30 => "Route 115",
        31 => "Route 116",
        32 => "Route 117",
        33 => "Route 118",
        34 => "Route 119",
        35 => "Route 120",
        36 => "Route 121",
        37 => "Route 122",
        38 => "Route 123",
        39 => "Route 124",
        40 => "Route 125",
        41 => "Route 126",
        42 => "Route 127",
        43 => "Route 128",
        44 => "Route 129",
        45 => "Route 130",
        46 => "Route 131",
        47 => "Route 132",
        48 => "Route 133",
        49 => "Route 134",
        50 => "Route 135",
        51 => "Route 136",
        52 => "Route 137",
        53 => "Route 138",
        54 => "Route 139",
        55 => "Route 140",
        56 => "Route 141",
        57 => "Route 142",
        58 => "Route 143",
        100 => "Petburg Woods",
        101 => "Granite Cave",
        102 => "Cave of Origin",
        103 => "Mt. Chimney",
        104 => "Fiery Path",
        105 => "Jagged Pass",
        106 => "Meteor Falls",
        107 => "Shoal Cave",
        108 => "Island Cave",
        109 => "Atop of Volcano",
        110 => "Sky Pillar",
        111 => "Seafloor Cavern",
        112 => "Sealed Chamber",
        113 => "Altering Cave",
        114 => "Marine Cave",
        115 => "New Mauville",
        116 => "Artifact Chamber",
        117 => "Cave of Woe",
        118 => "Team Magma Base",
        119 => "Team Aqua Base",
        120 => "Magma Hideout",
        121 => "Aqua Hideout",
        122 => "Mossdeep Space Center",
        123 => "Meteorite Site",
        124 => "Southern Island",
        125 => "Trainer Tower",
        126 => "Battle Tower",
        127 => "Battle Dome",
        128 => "Seafloor Trench",
        129 => "Underwater",
        130 => "Deep Sea",
        131 => "Distortion World",
        _ => "Hoenn",
    }
}

pub fn build_activity_payload(pid: u32, start_epoch: u64, snap: &RpcSnapshot, party: Option<&Party>) -> String {
    let details = if !snap.in_game {
        "In BlueOrb Launcher".to_owned()
    } else if snap.in_battle {
        "In Battle — Pokémon Alpha Sapphire".to_owned()
    } else if snap.in_cutscene {
        "Story Cutscene — Hoenn".to_owned()
    } else if let Some(z) = snap.zone_id {
        let name = zone_name(z);
        if name == "Hoenn" || name == "Unknown" {
            format!("Exploring Hoenn (Zone {z})")
        } else {
            format!("Exploring {name}")
        }
    } else {
        "Playing Pokémon Alpha Sapphire".to_owned()
    };

    let state = if snap.coop_members >= 2 {
        let role = if snap.is_leader { "Chef" } else { "Co-op" };
        if snap.party_count > 0 {
            format!("{role} · {} Party Pokémon", snap.party_count)
        } else {
            format!("{role} · {} Players", snap.coop_members)
        }
    } else if snap.in_game && snap.party_count > 0 {
        format!("Solo Adventure · {} Party Pokémon", snap.party_count)
    } else {
        "Native AOT Recompilation".to_owned()
    };

    let mut extra = String::new();
    let joinable = party.is_some_and(|p| !p.join_secret.is_empty());
    if let Some(p) = party {
        extra.push_str(&format!(",\"party\":{{\"id\":\"{}\",\"size\":[{},{}]}}", json_escape(&p.id), p.size.max(1), p.max.max(p.size).max(2)));
        if !p.join_secret.is_empty() {
            extra.push_str(&format!(",\"secrets\":{{\"join\":\"{}\"}},\"instance\":true", json_escape(&p.join_secret)));
        }
    }
    // Discord n'affiche pas « Rejoindre » avec des boutons d'activité : un seul des deux
    let buttons = if joinable { String::new() } else { format!(",\"buttons\":[{{\"label\":\"BlueOrb on GitHub\",\"url\":\"{}\"}}]", json_escape(GITHUB_REPO_URL)) };

    format!(
        "{{\"cmd\":\"SET_ACTIVITY\",\"args\":{{\"pid\":{pid},\"activity\":{{\"details\":\"{det}\",\"state\":\"{st}\",\"timestamps\":{{\"start\":{start_epoch}}},\"assets\":{{\"large_image\":\"{logo}\",\"large_text\":\"Pokémon Alpha Sapphire — BlueOrb\",\"small_image\":\"{badge}\",\"small_text\":\"BlueOrb Native AOT\"}}{buttons}{extra}}}}},\"nonce\":\"{pid}-{start_epoch}-{n}\"}}",
        det = json_escape(&details),
        st = json_escape(&state),
        logo = json_escape(ALPHA_SAPPHIRE_LOGO_URL),
        badge = json_escape(BLUE_ORB_BADGE_URL),
        n = rand_nonce(),
    )
}

fn rand_nonce() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn clear_activity_payload(pid: u32) -> String {
    format!("{{\"cmd\":\"SET_ACTIVITY\",\"args\":{{\"pid\":{pid}}},\"nonce\":\"clear-{}\"}}", rand_nonce())
}

fn set_state(state: &Mutex<RpcConnectionState>, v: RpcConnectionState) {
    if let Ok(mut s) = state.lock() {
        *s = v;
    }
}

fn rpc_worker_loop(rx: std::sync::mpsc::Receiver<RpcMsg>, state: Arc<Mutex<RpcConnectionState>>, shared: Arc<Mutex<Shared>>) {
    let pid = std::process::id();
    let start_epoch = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);

    let mut enabled = false;
    let mut client_id = String::new();
    let mut latest_snap = RpcSnapshot::default();
    let mut party: Option<Party> = None;
    let mut sess: Option<Session<OsIpc>> = None;
    let mut dirty = false;
    let mut responses: Vec<(String, bool)> = Vec::new();
    let mut last_set = Instant::now() - Duration::from_secs(10);
    let mut next_connect = Instant::now();

    'main: loop {
        let mut msgs = Vec::new();
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(m) => msgs.push(m),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(m) = rx.try_recv() {
            msgs.push(m);
        }
        for m in msgs {
            match m {
                RpcMsg::Config { enabled: en, client_id: id } => {
                    if enabled != en || client_id != id {
                        sess = None;
                        next_connect = Instant::now();
                    }
                    enabled = en;
                    client_id = id;
                    dirty = true;
                }
                RpcMsg::Snapshot(s) => {
                    latest_snap = s;
                    dirty = true;
                }
                RpcMsg::Party(p) => {
                    party = p;
                    dirty = true;
                }
                RpcMsg::Respond { user_id, accept } => responses.push((user_id, accept)),
                RpcMsg::Stop => {
                    if let Some(s) = &mut sess {
                        let _ = s.set_activity_raw_op(&clear_activity_payload(pid));
                    }
                    break 'main;
                }
            }
        }

        if !enabled {
            sess = None;
            set_state(&state, RpcConnectionState::Disabled);
            continue;
        }
        if client_id.is_empty() {
            sess = None;
            set_state(&state, RpcConnectionState::NeedsClientId);
            continue;
        }

        if sess.is_none() && Instant::now() >= next_connect {
            set_state(&state, RpcConnectionState::Connecting);
            match connect_os_ipc() {
                None => {
                    set_state(&state, RpcConnectionState::Unavailable);
                    next_connect = Instant::now() + Duration::from_secs(3);
                }
                Some(io) => {
                    let mut s = Session::new(io);
                    let mut outcome: Result<(), DiscordEvent> = Err(DiscordEvent::Closed { code: -1, message: "pas de réponse de Discord".into() });
                    if s.handshake(&client_id).is_ok() {
                        let deadline = Instant::now() + Duration::from_secs(4);
                        while Instant::now() < deadline {
                            match s.pump() {
                                Err(e) => {
                                    outcome = Err(e);
                                    break;
                                }
                                Ok(()) if s.ready => {
                                    outcome = Ok(());
                                    break;
                                }
                                Ok(()) => std::thread::sleep(Duration::from_millis(40)),
                            }
                        }
                    }
                    match outcome {
                        Ok(()) => {
                            if let Ok(mut sh) = shared.lock() {
                                sh.username = s.username.clone();
                                sh.events.extend(s.events.drain(..));
                            }
                            sess = Some(s);
                            dirty = true;
                            last_set = Instant::now() - Duration::from_secs(10);
                            set_state(&state, RpcConnectionState::Connected);
                        }
                        Err(DiscordEvent::Closed { code, message }) => {
                            if let Ok(mut sh) = shared.lock() {
                                sh.error = format!("Discord: {message} ({code})");
                            }
                            if code == 4000 {
                                set_state(&state, RpcConnectionState::InvalidClientId);
                                next_connect = Instant::now() + Duration::from_secs(30);
                            } else {
                                set_state(&state, RpcConnectionState::Unavailable);
                                next_connect = Instant::now() + Duration::from_secs(5);
                            }
                        }
                        Err(_) => next_connect = Instant::now() + Duration::from_secs(5),
                    }
                }
            }
        }

        let mut lost = false;
        if let Some(s) = &mut sess {
            match s.pump() {
                Err(_) => lost = true,
                Ok(()) => {
                    if let Ok(mut sh) = shared.lock() {
                        sh.events.extend(s.events.drain(..));
                        sh.error = s.last_error.clone();
                    }
                    for (uid, accept) in responses.drain(..) {
                        if s.respond_join_request(&uid, accept).is_err() {
                            lost = true;
                        }
                    }
                    if dirty && last_set.elapsed() >= Duration::from_secs(4) {
                        let payload = build_activity_payload(pid, start_epoch, &latest_snap, party.as_ref());
                        if s.set_activity_raw_op(&payload).is_ok() {
                            dirty = false;
                            last_set = Instant::now();
                        } else {
                            lost = true;
                        }
                    }
                }
            }
        } else {
            responses.clear();
        }
        if lost {
            sess = None;
            if let Ok(mut sh) = shared.lock() {
                sh.username = None;
            }
            set_state(&state, RpcConnectionState::Unavailable);
            next_connect = Instant::now() + Duration::from_secs(3);
        }
    }
}

impl<T: Ipc> Session<T> {
    pub fn set_activity_raw_op(&mut self, payload: &str) -> std::io::Result<()> {
        self.set_activity_raw(payload)
    }
}

// ───────────────────────────── colle avec le salon (F4) ─────────────────────────────

use crate::nat;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum F4Cmd {
    Invite,
    JoinToken(String),
}

#[derive(Debug, Clone)]
pub struct F4State {
    pub rpc: RpcConnectionState,
    pub username: Option<String>,
    pub error: String,
    pub hosting: bool,
    pub token: Option<String>,
    pub nat_phase: String,
    pub nat_lines: Vec<String>,
    pub joining: Option<String>,
    pub cmds: Vec<F4Cmd>,
    pub copy_when_ready: bool,
    pub paste: String,
    pub registered: String,
}

impl F4State {
    const fn new() -> F4State {
        F4State {
            rpc: RpcConnectionState::Disabled,
            username: None,
            error: String::new(),
            hosting: false,
            token: None,
            nat_phase: String::new(),
            nat_lines: Vec::new(),
            joining: None,
            cmds: Vec::new(),
            copy_when_ready: false,
            paste: String::new(),
            registered: String::new(),
        }
    }
}

static F4: Mutex<F4State> = Mutex::new(F4State::new());

/// Envoie une commande à la logique Discord (utilisé par la fenêtre F4 et par les tests d'automatisation).
pub fn f4_push(cmd: F4Cmd) {
    if let Ok(mut f) = F4.lock() {
        f.cmds.push(cmd);
    }
}

pub fn f4_state() -> F4State {
    F4.lock().map(|s| s.clone()).unwrap_or(F4State::new())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    HostRoom,
    LeaveRoom,
    JoinAddress { address: String, password: String },
    Toast(String),
    Message(String),
}

pub struct TickIn<'a> {
    pub hosting_port: Option<u16>,
    pub members: usize,
    pub password: &'a str,
    pub in_room: bool,
}

#[derive(Default)]
pub struct DiscordCoop {
    nat_host: Option<(u16, nat::HostSession)>,
    join: Option<nat::JoinTask>,
    registered_for: String,
}

impl DiscordCoop {
    pub fn tick(&mut self, rpc: &mut DiscordRpcRuntime, input: TickIn<'_>) -> Vec<Outcome> {
        let mut out = Vec::new();
        // 1. protocole de lancement (une fois par Application ID)
        let id = rpc.client_id().to_owned();
        if !id.is_empty() && self.registered_for != id {
            self.registered_for = id.clone();
            let msg = match std::env::current_exe() {
                Ok(exe) => match register_launch_command(&id, &exe) {
                    Ok(m) => m,
                    Err(e) => format!("enregistrement du lancement impossible : {e}"),
                },
                Err(e) => e.to_string(),
            };
            if let Ok(mut f) = F4.lock() {
                f.registered = msg;
            }
        }
        // 2. accès réseau de l'hôte
        match (input.hosting_port, self.nat_host.is_some()) {
            (Some(p), had) => {
                if self.nat_host.as_ref().is_none_or(|(old, _)| *old != p) {
                    let _ = had;
                    self.nat_host = Some((p, nat::HostSession::start(p, input.password, nat::NatOptions::default())));
                }
            }
            (None, true) => self.nat_host = None,
            _ => {}
        }
        let host_status = self.nat_host.as_ref().map(|(_, h)| h.status());
        let token = host_status.as_ref().and_then(|s| s.token.clone());
        // 3. groupe Discord (bouton Rejoindre)
        let party = match (&host_status, &token) {
            (Some(_), Some(t)) if t.len() <= nat::DISCORD_SECRET_MAX => {
                let id = nat::InviteToken::decode(t).map(|t| t.topic()).unwrap_or_else(|| "blueorb".into());
                Some(Party { id, size: input.members.max(1) as u32, max: 16, join_secret: t.clone() })
            }
            _ => None,
        };
        rpc.set_party(party);
        // 4. événements Discord
        let own_topic = token.as_deref().and_then(nat::InviteToken::decode).map(|t| t.topic());
        for ev in rpc.take_events() {
            match ev {
                DiscordEvent::Ready { username } => out.push(Outcome::Toast(format!("Discord connecté ({username})"))),
                DiscordEvent::JoinRequest { user_id, username } => {
                    if input.hosting_port.is_some() {
                        rpc.respond(&user_id, true);
                        out.push(Outcome::Toast(format!("Discord : {username} veut te rejoindre — invitation envoyée")));
                    } else {
                        rpc.respond(&user_id, false);
                    }
                }
                DiscordEvent::Join { secret } => self.start_join(&secret, own_topic.as_deref(), input.in_room, &mut out),
                DiscordEvent::Closed { .. } => {}
            }
        }
        // 5. commandes de la fenêtre F4
        let cmds = F4.lock().map(|mut f| std::mem::take(&mut f.cmds)).unwrap_or_default();
        for c in cmds {
            match c {
                F4Cmd::Invite => {
                    if input.hosting_port.is_none() {
                        out.push(Outcome::HostRoom);
                    }
                }
                F4Cmd::JoinToken(t) => self.start_join(&t, own_topic.as_deref(), input.in_room, &mut out),
            }
        }
        // 6. progression d'une connexion en cours
        let mut joining = None;
        if let Some(job) = &self.join {
            match job.state() {
                nat::JoinState::Working(m) => joining = Some(m),
                nat::JoinState::Ready { address, password, path } => {
                    out.push(Outcome::JoinAddress { address, password });
                    out.push(Outcome::Toast(format!("Invitation Discord : connexion ({path})")));
                    self.join = None;
                }
                nat::JoinState::Failed(e) => {
                    out.push(Outcome::Message(format!("Impossible de rejoindre via l'invitation : {e}")));
                    self.join = None;
                }
            }
        }
        // 7. état pour la fenêtre F4
        if let Ok(mut f) = F4.lock() {
            f.rpc = rpc.state();
            f.username = rpc.username();
            f.error = rpc.last_error();
            f.hosting = input.hosting_port.is_some();
            f.token = token;
            f.nat_phase = host_status.as_ref().map(|s| s.phase.clone()).unwrap_or_default();
            f.nat_lines = host_status.map(|s| s.log).unwrap_or_default();
            f.joining = joining;
        }
        out
    }

    fn start_join(&mut self, secret: &str, own_topic: Option<&str>, in_room: bool, out: &mut Vec<Outcome>) {
        let Some(tok) = nat::InviteToken::decode(secret) else {
            out.push(Outcome::Message("Invitation illisible (jeton BlueOrb invalide ou d'une autre version).".into()));
            return;
        };
        if own_topic == Some(tok.topic().as_str()) {
            return; // sa propre invitation
        }
        if in_room {
            out.push(Outcome::LeaveRoom);
        }
        self.join = Some(nat::JoinTask::start(tok, nat::NatOptions::default()));
        out.push(Outcome::Toast("Invitation Discord reçue : connexion au salon…".into()));
    }
}

/// Carte « Discord » en tête de la fenêtre F4 : gros bouton d'invitation, état, jeton, ID d'application.
pub fn draw_f4_card(ui: &mut egui::Ui, client_id: &mut String, rpc_enabled: &mut bool) {
    let st = f4_state();
    let ctx = ui.ctx().clone();
    // copie différée : le jeton n'était pas encore prêt quand on a cliqué
    if st.copy_when_ready {
        if let Some(t) = &st.token {
            ctx.copy_text(t.clone());
            if let Ok(mut f) = F4.lock() {
                f.copy_when_ready = false;
            }
        }
    }
    egui::Frame::NONE
        .fill(Color32::from_rgb(28, 31, 52))
        .stroke(egui::Stroke::new(1.0, Color32::from_rgb(88, 101, 242)))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            let (txt, col) = match st.rpc {
                RpcConnectionState::Connected => (
                    format!("Discord connecté{}", st.username.as_deref().filter(|u| !u.is_empty()).map(|u| format!(" ({u})")).unwrap_or_default()),
                    Color32::from_rgb(122, 238, 174),
                ),
                RpcConnectionState::Connecting => ("Connexion à Discord…".to_owned(), Color32::from_rgb(154, 206, 255)),
                RpcConnectionState::Unavailable => ("Discord non trouvé — lance l'application Discord".to_owned(), Color32::from_rgb(252, 206, 108)),
                RpcConnectionState::NeedsClientId => ("ID d'application Discord requis (voir ci-dessous)".to_owned(), Color32::from_rgb(255, 214, 102)),
                RpcConnectionState::InvalidClientId => ("ID d'application refusé par Discord".to_owned(), Color32::from_rgb(255, 128, 128)),
                RpcConnectionState::Disabled => ("Discord désactivé".to_owned(), Color32::from_rgb(176, 188, 210)),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("Discord").size(14.5).strong().color(Color32::WHITE));
                ui.label(RichText::new(txt).size(11.5).color(col));
            });
            ui.add_space(6.0);
            let button = egui::Button::new(RichText::new("Inviter un ami sur Discord").size(16.0).strong().color(Color32::WHITE))
                .fill(Color32::from_rgb(88, 101, 242))
                .min_size(egui::vec2(ui.available_width(), 40.0));
            if ui.add(button).clicked() {
                if let Ok(mut f) = F4.lock() {
                    f.cmds.push(F4Cmd::Invite);
                    match &f.token {
                        Some(t) => ctx.copy_text(t.clone()),
                        None => f.copy_when_ready = true,
                    }
                }
            }
            ui.add_space(4.0);
            if st.hosting {
                if st.token.is_some() {
                    ui.label(RichText::new("Invitation prête. Dans Discord : ouvre la discussion avec ton ami › « + » › « Inviter à jouer » (ou il clique « Rejoindre » sur ton profil). Il arrive directement dans le salon, sans rien configurer.").size(11.5).color(Color32::from_rgb(204, 214, 228)));
                } else {
                    ui.label(RichText::new(format!("Préparation de la connexion ({})…", if st.nat_phase.is_empty() { "…" } else { &st.nat_phase })).size(11.5).color(Color32::from_rgb(252, 206, 108)));
                }
            } else {
                ui.label(RichText::new("Un clic ouvre ton salon et prépare l'invitation Discord (le jeton est aussi copié dans le presse-papiers).").size(11.0).color(Color32::from_rgb(166, 178, 198)));
            }
            if let Some(j) = &st.joining {
                ui.label(RichText::new(format!("Connexion à l'invitation : {j}")).size(11.5).strong().color(Color32::from_rgb(154, 206, 255)));
            }
            if !st.error.is_empty() {
                ui.label(RichText::new(&st.error).size(10.5).color(Color32::from_rgb(255, 150, 150)));
            }
            ui.add_space(4.0);
            ui.collapsing("Jeton d'invitation / rejoindre sans Discord", |ui| {
                if let Some(t) = &st.token {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(t).monospace().size(10.5).color(Color32::from_rgb(132, 212, 255)));
                        if ui.small_button("Copier").clicked() {
                            ctx.copy_text(t.clone());
                        }
                    });
                }
                let mut paste = st.paste.clone();
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut paste).hint_text("Colle ici un jeton BO1-…").desired_width(260.0));
                    if ui.add_enabled(paste.contains(nat::TOKEN_PREFIX), egui::Button::new("Rejoindre")).clicked() {
                        if let Ok(mut f) = F4.lock() {
                            f.cmds.push(F4Cmd::JoinToken(paste.clone()));
                        }
                    }
                });
                if paste != st.paste {
                    if let Ok(mut f) = F4.lock() {
                        f.paste = paste;
                    }
                }
                if !st.nat_lines.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Détails réseau").size(11.0).strong());
                    for l in st.nat_lines.iter().rev().take(8).rev() {
                        ui.label(RichText::new(l).size(10.0).monospace().color(Color32::from_rgb(142, 162, 192)));
                    }
                }
            });
            ui.collapsing("Réglages Discord", |ui| {
                ui.checkbox(rpc_enabled, "Afficher mon activité sur Discord");
                ui.horizontal(|ui| {
                    ui.label("ID d'application");
                    ui.add(egui::TextEdit::singleline(client_id).desired_width(190.0).hint_text(DEFAULT_DISCORD_CLIENT_ID));
                    if ui.small_button("Portail").clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab("https://discord.com/developers/applications"));
                    }
                });
                if !st.registered.is_empty() {
                    ui.label(RichText::new(format!("Lancement par Discord : {}", st.registered)).size(10.0).color(Color32::from_rgb(142, 152, 170)));
                }
            });
        });
}

/// Renders the Discord Rich Presence configuration card inside `Esc -> System & Cheats`.
pub fn draw_discord_rpc_section(ui: &mut egui::Ui, enabled: &mut bool, client_id: &mut String, state: RpcConnectionState) {
    let has_builtin = !builtin_client_id().is_empty();
    let cw = ui.available_width();
    let (status_txt, status_col) = match state {
        RpcConnectionState::Connected => ("Connected", Color32::from_rgb(122, 238, 174)),
        RpcConnectionState::Connecting => ("Connecting...", crate::controller_ui::ACCENT_CYAN),
        RpcConnectionState::NeedsClientId => ("App ID required", Color32::from_rgb(255, 214, 102)),
        RpcConnectionState::InvalidClientId => ("App ID refused by Discord", Color32::from_rgb(255, 128, 128)),
        RpcConnectionState::Unavailable => ("Discord not running", crate::controller_ui::TEXT_SECONDARY),
        RpcConnectionState::Disabled => ("Disabled", crate::controller_ui::TEXT_MUTED),
    };

    ui.horizontal(|ui| {
        ui.label(RichText::new("Discord Rich Presence").size(14.5).strong().color(crate::controller_ui::TEXT_PRIMARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(status_txt).size(11.5).color(status_col));
        });
    });
    ui.add_space(6.0);
    crate::controller_ui::toggle_row(ui, cw, "Show Activity on Discord", "Displays Alpha Sapphire cover art, Hoenn status, and Discord invites (F4).", enabled);
    ui.add_space(4.0);
    ui.collapsing("Advanced: Custom Discord App ID", |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Custom App ID").size(11.5).color(crate::controller_ui::TEXT_SECONDARY));
            ui.add(
                egui::TextEdit::singleline(client_id)
                    .desired_width(190.0)
                    .hint_text(if has_builtin { "Leave empty for BlueOrb default" } else { "Paste Application ID" }),
            );
            if crate::controller_ui::secondary_button(ui, 96.0, 26.0, "Open Portal", true) {
                ui.ctx().open_url(egui::OpenUrl::new_tab("https://discord.com/developers/applications"));
            }
        });
    });
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Discord simulé : ce que le client écrit est capturé, ce que « Discord » envoie est servi à la lecture.
    #[derive(Default, Clone)]
    struct Mock {
        written: Arc<Mutex<Vec<u8>>>,
        incoming: Arc<Mutex<Vec<u8>>>,
        chunk: usize,
    }
    impl Ipc for Mock {
        fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
            self.written.lock().unwrap().extend_from_slice(data);
            Ok(())
        }
        fn read_avail(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let mut inc = self.incoming.lock().unwrap();
            let n = inc.len().min(buf.len()).min(if self.chunk > 0 { self.chunk } else { usize::MAX });
            buf[..n].copy_from_slice(&inc[..n]);
            inc.drain(..n);
            Ok(n)
        }
    }

    fn feed(m: &Mock, op: u32, json: &str) {
        m.incoming.lock().unwrap().extend_from_slice(&encode_ipc_frame(op, json));
    }
    fn sent(m: &Mock) -> Vec<(u32, String)> {
        let mut b = m.written.lock().unwrap().clone();
        take_frames(&mut b)
    }

    #[test]
    fn ipc_frame_encodes_opcode_length_and_payload() {
        let frame = encode_ipc_frame(1, r#"{"ok":true}"#);
        assert_eq!(&frame[0..4], &1u32.to_le_bytes());
        assert_eq!(&frame[4..8], &(11u32).to_le_bytes());
        assert_eq!(&frame[8..], br#"{"ok":true}"#);
    }

    #[test]
    fn frame_parser_handles_partial_and_multiple_frames() {
        let mut stream = encode_ipc_frame(1, "{\"a\":1}");
        stream.extend(encode_ipc_frame(3, "ping"));
        let mut buf = Vec::new();
        buf.extend_from_slice(&stream[..5]);
        assert!(take_frames(&mut buf).is_empty());
        buf.extend_from_slice(&stream[5..20]);
        let got = take_frames(&mut buf);
        assert_eq!(got, vec![(1, "{\"a\":1}".to_owned())]);
        buf.extend_from_slice(&stream[20..]);
        assert_eq!(take_frames(&mut buf), vec![(3, "ping".to_owned())]);
        assert!(buf.is_empty());
        let mut junk = encode_ipc_frame(1, "x");
        junk[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(take_frames(&mut junk).is_empty() && junk.is_empty());
    }

    #[test]
    fn json_parser_reads_discord_payloads() {
        let j = Json::parse(r#"{"cmd":"DISPATCH","data":{"user":{"id":"123","username":"Zo\u00e9 \"x\"","n":[1,2.5,-3e2,null,true]}},"evt":"READY"}"#).unwrap();
        assert_eq!(j.path(&["data", "user", "username"]).unwrap().as_str().unwrap(), "Zoé \"x\"");
        assert_eq!(j.get("evt").unwrap().as_str(), Some("READY"));
        assert!(Json::parse("{\"a\":").is_none());
        assert!(Json::parse("{\"a\":1} x").is_none());
        assert_eq!(Json::parse(r#""😀 \ud83d\ude00""#).unwrap().as_str().unwrap(), "😀 😀");
    }

    #[test]
    fn session_handshake_ready_subscribes_and_dispatches_join_events() {
        let m = Mock { chunk: 7, ..Default::default() };
        let mut s = Session::new(m.clone());
        s.handshake("1586369896692846775").unwrap();
        let out = sent(&m);
        assert_eq!(out[0].0, OP_HANDSHAKE);
        assert_eq!(out[0].1, r#"{"v":1,"client_id":"1586369896692846775"}"#);
        feed(&m, OP_FRAME, r#"{"cmd":"DISPATCH","data":{"v":1,"user":{"id":"42","username":"alice"}},"evt":"READY","nonce":null}"#);
        for _ in 0..40 {
            s.pump().unwrap();
        }
        assert!(s.ready);
        assert_eq!(s.username.as_deref(), Some("alice"));
        let frames = sent(&m);
        let subs: Vec<&String> = frames.iter().filter(|f| f.1.contains("SUBSCRIBE")).map(|f| &f.1).collect();
        assert_eq!(subs.len(), 2);
        assert!(subs[0].contains("ACTIVITY_JOIN\"") && subs[1].contains("ACTIVITY_JOIN_REQUEST"));
        // « Rejoindre » côté ami
        feed(&m, OP_FRAME, r#"{"cmd":"DISPATCH","data":{"secret":"BO1-AAAA"},"evt":"ACTIVITY_JOIN"}"#);
        feed(&m, OP_FRAME, r#"{"cmd":"DISPATCH","data":{"user":{"id":"77","username":"bob"}},"evt":"ACTIVITY_JOIN_REQUEST"}"#);
        feed(&m, OP_PING, "{}");
        for _ in 0..80 {
            s.pump().unwrap();
        }
        let evs: Vec<DiscordEvent> = s.events.drain(..).collect();
        assert!(evs.contains(&DiscordEvent::Join { secret: "BO1-AAAA".into() }));
        assert!(evs.contains(&DiscordEvent::JoinRequest { user_id: "77".into(), username: "bob".into() }));
        assert!(sent(&m).iter().any(|f| f.0 == OP_PONG));
        s.respond_join_request("77", true).unwrap();
        s.respond_join_request("78", false).unwrap();
        let tail = sent(&m);
        assert!(tail.iter().any(|f| f.1.contains("SEND_ACTIVITY_JOIN_INVITE") && f.1.contains("\"user_id\":\"77\"")));
        assert!(tail.iter().any(|f| f.1.contains("CLOSE_ACTIVITY_JOIN_REQUEST") && f.1.contains("\"user_id\":\"78\"")));
    }

    #[test]
    fn session_reports_close_and_command_errors() {
        let m = Mock::default();
        let mut s = Session::new(m.clone());
        feed(&m, OP_FRAME, r#"{"cmd":"SET_ACTIVITY","evt":"ERROR","data":{"code":4000,"message":"bad activity"},"nonce":"x"}"#);
        s.pump().unwrap();
        assert!(s.last_error.contains("bad activity"));
        feed(&m, OP_CLOSE, r#"{"code":4000,"message":"Invalid Client ID"}"#);
        match s.pump() {
            Err(DiscordEvent::Closed { code, message }) => {
                assert_eq!(code, 4000);
                assert_eq!(message, "Invalid Client ID");
            }
            other => panic!("{other:?}"),
        }
    }

    fn sample_party() -> Party {
        let tok = nat::InviteToken { room_id: [1; 8], tcp_port: 24873, udp_lan_port: 5555, lan4: Some("192.168.1.2".parse().unwrap()), pub4: Some(("81.2.3.4".parse().unwrap(), 6000)), tcp_open: Some(24873), signaling: true, ..Default::default() };
        Party { id: tok.topic(), size: 2, max: 16, join_secret: tok.encode() }
    }

    #[test]
    fn activity_payload_has_party_and_join_secret_and_parses_back() {
        let snap = RpcSnapshot { in_game: true, zone_id: Some(102), in_battle: false, in_cutscene: false, party_count: 3, coop_members: 2, is_leader: true };
        let party = sample_party();
        let payload = build_activity_payload(4242, 1_700_000_000, &snap, Some(&party));
        let j = Json::parse(&payload).expect("JSON valide");
        let act = j.path(&["args", "activity"]).unwrap();
        assert_eq!(act.path(&["secrets", "join"]).unwrap().as_str().unwrap(), party.join_secret);
        assert!(party.join_secret.len() <= 128);
        assert_eq!(act.path(&["party", "id"]).unwrap().as_str().unwrap(), party.id);
        match act.path(&["party", "size"]).unwrap() {
            Json::Arr(v) => assert_eq!((v[0].as_i64(), v[1].as_i64()), (Some(2), Some(16))),
            _ => panic!(),
        }
        assert!(act.get("buttons").is_none(), "pas de boutons avec un secret de join");
        assert!(payload.contains("Exploring Cave of Origin") && payload.contains("Chef · 3 Party Pokémon"));
        // sans groupe : bouton GitHub, pas de secret
        let solo = build_activity_payload(1, 2, &snap, None);
        assert!(solo.contains("BlueOrb on GitHub") && !solo.contains("secrets"));
        assert!(Json::parse(&solo).is_some());
    }

    #[test]
    fn default_client_id_is_the_blueorb_application() {
        assert_eq!(resolved_client_id(""), "1586369896692846775");
        assert_eq!(resolved_client_id(" 123 "), "123");
    }

    #[test]
    fn join_secret_roundtrip_through_discord_event() {
        let party = sample_party();
        let tok = nat::InviteToken::decode(&party.join_secret).unwrap();
        assert_eq!(tok.tcp_port, 24873);
        assert!(nat::InviteToken::decode("garbage").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn launch_protocol_registration_writes_and_removes_the_key() {
        let id = "999000111222333";
        let exe = std::path::Path::new(r"C:\Program Files\BlueOrb\blueorb test.exe");
        let msg = register_launch_command(id, exe).unwrap();
        assert!(msg.contains("discord-999000111222333://"));
        let q = std::process::Command::new("reg").args(["query", &format!("HKCU\\Software\\Classes\\discord-{id}\\shell\\open\\command"), "/ve"]).output().unwrap();
        let text = String::from_utf8_lossy(&q.stdout).to_string();
        assert!(text.contains(r#""C:\Program Files\BlueOrb\blueorb test.exe""#), "{text}");
        unregister_launch_command(id);
        let q = std::process::Command::new("reg").args(["query", &format!("HKCU\\Software\\Classes\\discord-{id}")]).output().unwrap();
        assert!(!q.status.success());
        assert!(register_launch_command("abc", exe).is_err());
    }

    /// Manuel : `BLUEORB_REAL_DISCORD=1 cargo test real_discord -- --ignored --nocapture`.
    /// Parle au vrai Discord de l'utilisateur : handshake avec l'ID de BlueOrb, SET_ACTIVITY (party + secrets.join),
    /// lit les réponses, puis efface l'activité. N'envoie aucune invitation ni aucun message.
    #[test]
    #[ignore]
    fn real_discord_set_activity_roundtrip() {
        let io = connect_os_ipc().expect("Discord n'est pas lancé");
        let mut s = Session::new(io);
        s.handshake(DEFAULT_DISCORD_CLIENT_ID).unwrap();
        let t0 = Instant::now();
        while !s.ready && t0.elapsed() < Duration::from_secs(5) {
            if let Err(e) = s.pump() {
                panic!("fermé par Discord : {e:?}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(s.ready, "pas de READY");
        println!("READY user = {:?}", s.username);
        let snap = RpcSnapshot { in_game: true, zone_id: Some(14), coop_members: 1, party_count: 2, ..Default::default() };
        let payload = build_activity_payload(std::process::id(), 1_700_000_000, &snap, Some(&sample_party()));
        s.set_activity_raw(&payload).unwrap();
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(3) {
            s.pump().unwrap();
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("last_error = {:?}", s.last_error);
        assert!(s.last_error.is_empty(), "Discord a refusé l'activité : {}", s.last_error);
        std::thread::sleep(Duration::from_secs(8));
        s.set_activity_raw(&clear_activity_payload(std::process::id())).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        s.pump().unwrap();
    }
}
