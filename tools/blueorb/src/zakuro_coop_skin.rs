//! BLUEORB_SKIN_V1: the `.glb` models of the `skins` folder. BLUEORB_SKIN_SHARE_V1: everybody in the room ends up with
//! everybody's files.
//!
//! Each member tells the others what is in his folder (`SkinList`: hash, size, name). Who misses a file asks for it piece
//! by piece (`SkinGet`) and gets the pieces back (`SkinPart`). The receiver leads: it only takes what it asked for, asks
//! again for what got lost, and slows down as soon as the answers come later than usual, so that the queues of the
//! connection stay short and the game's own packets keep going first. The folder is read, checked and written by
//! background threads. What comes from the network is never trusted: see the limits below and `save`.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};
use zakuro_core::room::{Connection, CoopEvent, Mac};
use zakuro_gpu::ghost;
use zakuro_gpu::skin::Skin;

/// a model file larger than this is neither read nor received
const MAX_FILE: u64 = 64 << 20;
/// the biggest list of files, sent or received, and how many go in one message of the room (64 KB at most)
const MAX_LIST: usize = 400;
const PAGE: usize = 200;
/// what one player may make us download while he is there
const MAX_PLAYER_BYTES: u64 = 1 << 30;
/// nothing more is received once the folder holds this much
const MAX_FOLDER_FILES: usize = 400;
const MAX_FOLDER_BYTES: u64 = 4 << 30;
/// file name without `.glb`, in bytes
const MAX_NAME: usize = 120;

const PIECE: usize = 8 * 1024;
/// pieces asked for and not there yet, at most
const MAX_WINDOW: f32 = 16.0;
/// below one: a pause after each piece. Seven players may be loading at once through the host's connection
const MIN_WINDOW: f32 = 0.1;
/// answers this much later than the best ones mean that a queue builds up somewhere: slow down
const LATE: Duration = Duration::from_millis(100);
/// a piece that did not come is asked for again
const LOST: Duration = Duration::from_secs(4);
/// that many times without any answer: the player is left alone for a while
const MAX_SILENT: u8 = 5;
const REST: Duration = Duration::from_secs(30);
/// slower than `SLOW_BYTES` in this time: another file or another player goes first
const SLOW_AFTER: Duration = Duration::from_secs(30);
const SLOW_BYTES: usize = 64 * 1024;
/// what we send, all players together, in bytes per second; much less while somebody fights
const RATE: f32 = 1024.0 * 1024.0;
const RATE_BUSY: f32 = 128.0 * 1024.0;
/// pieces a player may have asked us for at the same time
const MAX_ASKED: usize = 32;
/// writing failed that many times (disk full, read-only folder): stop receiving
const MAX_DISK_ERRORS: u8 = 3;

/// the choice is repeated for the players who come later
const REPEAT: Duration = Duration::from_secs(3);
const LIST_PAUSE: Duration = Duration::from_secs(2);
/// when only received files are new: the others mostly get them from their owner too
const LIST_LATER: Duration = Duration::from_secs(20);
const LIST_REPEAT: Duration = Duration::from_secs(60);
/// how often the folder may be read again
const RESCAN: Duration = Duration::from_secs(3);
/// the folder is checked in slices of this length, so that the other jobs do not wait
const SLICE: Duration = Duration::from_millis(400);

/// the menu shows the list: the folder is watched meanwhile
pub static MENU_OPEN: AtomicBool = AtomicBool::new(false);

type Hash = [u8; 32];

fn hash_of(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

/// the short form the players tell each other for the model they wear, never 0
fn id_of(hash: &Hash) -> u64 {
    u64::from_le_bytes(std::array::from_fn(|i| hash[i])).max(1)
}

/// `Skin::parse` on a file nobody vouches for
fn readable(bytes: &[u8]) -> Result<Skin, String> {
    std::panic::catch_unwind(|| Skin::parse(bytes)).unwrap_or_else(|_| Err("fichier .glb illisible".to_owned()))
}

pub fn folder() -> Option<PathBuf> {
    crate::storage::active_data_dir().map(|d| d.join("skins"))
}

// ───────────────────────────── names ─────────────────────────────

/// a file name (without extension) that is safe on every system, whatever the other side sent
fn clean_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        let c = match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            // invisible characters and the ones that turn the text around
            '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' => continue,
            c if c.is_control() => continue,
            c => c,
        };
        if out.len() + c.len_utf8() > MAX_NAME {
            break;
        }
        out.push(c);
    }
    let out = out.trim_matches(|c: char| c == '.' || c.is_whitespace());
    // devices of Windows, also with an extension ("con.old")
    let device = out.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let numbered = |d: &str| ["COM", "LPT"].iter().any(|p| d.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c))));
    match () {
        _ if out.is_empty() => "skin".to_owned(),
        _ if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&device.as_str()) || numbered(&device) => format!("_{out}"),
        _ => out.to_owned(),
    }
}

// ───────────────────────────── disk (background threads) ─────────────────────────────

type Stamp = (u64, Option<SystemTime>);

#[derive(Clone)]
struct Entry {
    name: String,
    path: PathBuf,
    stamp: Stamp,
    hash: Hash,
    id: u64,
    /// can the game read it, None when nobody looked yet
    valid: Option<bool>,
}

enum Job {
    Scan { dir: PathBuf, check: bool },
    /// `keep`: a name that must stay free, the player chose it
    Save { dir: PathBuf, hash: Hash, name: String, bytes: Vec<u8>, keep: String },
}

struct Piece {
    to: Mac,
    hash: Hash,
    part: u16,
    path: PathBuf,
    stamp: Stamp,
}

#[derive(Debug, PartialEq)]
enum Refusal {
    /// not the bytes that were announced
    Altered,
    /// the game cannot use this file
    Unusable,
    Disk(String),
}

enum Done {
    List(Vec<Entry>),
    Saved(Hash, Result<PathBuf, Refusal>),
    /// empty when the file is gone or changed
    Piece { to: Mac, hash: Hash, part: u16, data: Vec<u8> },
}

struct Disk {
    jobs: Sender<Job>,
    pieces: Sender<Piece>,
    done: Receiver<Done>,
}

impl Disk {
    fn start() -> Disk {
        let (jobs, todo) = channel::<Job>();
        let (pieces, wanted) = channel::<Piece>();
        let (tell, done) = channel();
        let also = tell.clone();
        std::thread::spawn(move || {
            let mut known = Vec::new();
            for job in todo {
                let done = match job {
                    Job::Scan { dir, check } => {
                        known = scan(&dir, std::mem::take(&mut known), check);
                        Done::List(known.clone())
                    }
                    Job::Save { dir, hash, name, bytes, keep } => Done::Saved(hash, save(&dir, &hash, &name, &bytes, &keep)),
                };
                if tell.send(done).is_err() {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            // the file being sent stays open between two pieces
            let mut open: Option<(PathBuf, Stamp, std::fs::File)> = None;
            loop {
                match wanted.recv_timeout(Duration::from_secs(3)) {
                    Ok(p) => {
                        let data = read_piece(&p, &mut open).unwrap_or_default();
                        if also.send(Done::Piece { to: p.to, hash: p.hash, part: p.part, data }).is_err() {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => open = None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Disk { jobs, pieces, done }
    }
}

fn stamp_of(meta: &std::fs::Metadata) -> Stamp {
    (meta.len(), meta.modified().ok())
}

fn read_piece(p: &Piece, open: &mut Option<(PathBuf, Stamp, std::fs::File)>) -> Option<Vec<u8>> {
    if !open.as_ref().is_some_and(|(path, stamp, _)| *path == p.path && *stamp == p.stamp) {
        *open = Some((p.path.clone(), p.stamp, std::fs::File::open(&p.path).ok()?));
    }
    let file = &mut open.as_mut()?.2;
    if stamp_of(&file.metadata().ok()?) != p.stamp {
        *open = None;
        return None;
    }
    let at = p.part as u64 * PIECE as u64;
    let mut data = vec![0; p.stamp.0.saturating_sub(at).min(PIECE as u64) as usize];
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(&mut data).ok()?;
    Some(data)
}

/// the models of the folder; files that did not change are not read twice
fn scan(dir: &Path, mut old: Vec<Entry>, check: bool) -> Vec<Entry> {
    let _ = std::fs::create_dir_all(dir);
    let mut list = Vec::new();
    for file in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = file.path();
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        let ends = |e: &str| path.extension().is_some_and(|x| x.eq_ignore_ascii_case(e));
        if ends(LEFTOVER) && file.file_name().to_string_lossy().starts_with("blueorb-") {
            // a file of ours whose writing was cut short, long ago
            if meta.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(24 * 3600)) {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        }
        let Some(name) = path.file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|_| ends("glb") && meta.is_file()) else { continue };
        let stamp = stamp_of(&meta);
        if let Some(i) = old.iter().position(|e| e.path == path && e.stamp == stamp) {
            list.push(old.swap_remove(i));
        } else if (1..=MAX_FILE).contains(&meta.len()) {
            if let Ok(bytes) = std::fs::read(&path) {
                let hash = hash_of(&bytes);
                list.push(Entry { name, path, stamp, hash, id: id_of(&hash), valid: None });
            }
        }
    }
    list.sort_by_key(|e| e.name.to_lowercase());
    if check {
        let start = Instant::now();
        for e in list.iter_mut().filter(|e| e.valid.is_none()) {
            e.valid = Some(std::fs::read(&e.path).is_ok_and(|b| hash_of(&b) == e.hash && readable(&b).is_ok()));
            if start.elapsed() > SLICE {
                break;
            }
        }
    }
    list
}

const LEFTOVER: &str = "part";

/// writes a received file once it is proven good. Never replaces a file: another name is taken instead
fn save(dir: &Path, hash: &Hash, name: &str, bytes: &[u8], keep: &str) -> Result<PathBuf, Refusal> {
    if hash_of(bytes) != *hash {
        return Err(Refusal::Altered);
    }
    if bytes.len() as u64 > MAX_FILE || readable(bytes).is_err() {
        return Err(Refusal::Unusable);
    }
    let disk = |e: std::io::Error| Refusal::Disk(e.to_string());
    std::fs::create_dir_all(dir).map_err(disk)?;
    let name = clean_name(name);
    let short: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
    let part = dir.join(format!("blueorb-{short}-{}.{LEFTOVER}", std::process::id()));
    let mut written = false;
    let mut result = Err(Refusal::Disk("trop de fichiers du même nom".to_owned()));
    for n in 1..100 {
        let stem = if n == 1 { name.clone() } else { format!("{name} ({n})") };
        let path = dir.join(format!("{stem}.glb"));
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if meta.is_file() && meta.len() == bytes.len() as u64 && std::fs::read(&path).is_ok_and(|b| hash_of(&b) == *hash) {
                result = Ok(path);
                break;
            }
            continue;
        }
        if stem.to_lowercase() == keep.to_lowercase() {
            continue;
        }
        if !written {
            let write = || {
                let mut file = std::fs::File::create(&part)?;
                file.write_all(bytes)?;
                file.sync_all()
            };
            if let Err(e) = write() {
                result = Err(disk(e));
                break;
            }
            written = true;
        }
        match publish(&part, &path) {
            Ok(()) => {
                result = Ok(path);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                result = Err(disk(e));
                break;
            }
        }
    }
    let _ = std::fs::remove_file(&part);
    result
}

/// gives the finished file its name, `AlreadyExists` if the name got taken meanwhile (`rename` alone would replace that file)
fn publish(part: &Path, path: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(part, path) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            // no hard links here (FAT, exFAT): take the name with an empty file of ours, then replace that one
            std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
            std::fs::rename(part, path).inspect_err(|_| {
                let _ = std::fs::remove_file(path);
            })
        }
        done => done,
    }
}

// ───────────────────────────── transfers ─────────────────────────────

struct Offer {
    hash: Hash,
    size: u32,
    name: String,
}

#[derive(Default)]
struct Peer {
    /// the model he wears, 0 for the game's hero
    worn: u64,
    offers: Vec<Offer>,
    /// when his last piece left, counted in pieces
    turn: u64,
    /// which of our lists he got, and when
    told: Option<(u64, Instant)>,
    /// files begun with him, and their size
    begun: HashSet<Hash>,
    bytes: u64,
    /// 2: this file is not asked from him any more
    strikes: HashMap<Hash, u8>,
    rest: Option<Instant>,
    window: f32,
    slowed: Option<Instant>,
    /// shortest answer time of this half minute and of the one before
    best: [Option<Duration>; 2],
    turned: Option<Instant>,
}

impl Peer {
    fn answered(&mut self, after: Duration, now: Instant) {
        if self.turned.is_none_or(|t| now.duration_since(t) > Duration::from_secs(30)) {
            self.best = [None, self.best[0]];
            self.turned = Some(now);
        }
        self.best[0] = Some(self.best[0].map_or(after, |b| b.min(after)));
        let best = self.best.iter().flatten().min().copied().unwrap_or(after);
        if after > best + LATE {
            if self.slowed.is_none_or(|t| now.duration_since(t) > after) {
                self.window = (self.window / 2.0).max(MIN_WINDOW);
                self.slowed = Some(now);
            }
        } else {
            self.window = (self.window + if self.slowed.is_none() { 1.0 } else { (1.0 / self.window).min(self.window / 2.0) }).min(MAX_WINDOW);
        }
    }
}

struct Download {
    hash: Hash,
    size: usize,
    name: String,
    from: Mac,
    /// everybody who gave a part of it
    sources: BTreeSet<Mac>,
    /// what came so far, without holes: it grows with the pieces, never before them
    data: Vec<u8>,
    ahead: BTreeMap<u16, Vec<u8>>,
    asked: BTreeMap<u16, Instant>,
    lost: BTreeSet<u16>,
    next: u16,
    silent: u8,
    /// no request before this moment
    pause: Option<Instant>,
    since: (Instant, usize),
}

impl Download {
    fn len_of(&self, part: u16) -> usize {
        self.size.saturating_sub(part as usize * PIECE).min(PIECE)
    }
}

/// the exchange of files, without network nor disk
#[derive(Default)]
struct Share {
    on: bool,
    /// everything seen in our folder since the start: a file the player deletes does not come back at once
    seen: HashSet<Hash>,
    folder: (usize, u64),
    /// the files that came from the others
    got: HashSet<Hash>,
    /// what we tell the others
    ours: Vec<([u8; 32], u32, String)>,
    revision: u64,
    /// the last revision the others should know soon
    urgent: u64,
    turn: u64,
    peers: BTreeMap<Mac, Peer>,
    /// files the game cannot use, whoever has them
    refused: HashSet<Hash>,
    disk_errors: u8,
    current: Option<Download>,
    /// the beginning of a file whose owner left, and who gave it
    parked: Option<(Hash, Vec<u8>, BTreeSet<Mac>)>,
    saving: Option<(Hash, BTreeSet<Mac>)>,
    received: usize,
    /// files received and expected, for the menu
    progress: Option<(usize, usize)>,
    counted: Option<Instant>,
    /// pieces the others asked for
    gets: VecDeque<(Mac, Hash, u16)>,
    credit: f32,
    paid: Option<Instant>,
}

impl Share {
    fn set_folder(&mut self, list: &[Entry], chosen: &str) {
        self.seen.extend(list.iter().map(|e| e.hash));
        self.folder = (list.len(), list.iter().map(|e| e.stamp.0).sum());
        let mut told = HashSet::new();
        let mut good: Vec<&Entry> = list.iter().filter(|e| e.valid == Some(true) && told.insert(e.hash)).collect();
        // if there are too many, the player's own files go first
        good.sort_by_key(|e| (e.name != chosen, self.got.contains(&e.hash)));
        let ours: Vec<_> = good.iter().take(MAX_LIST).map(|e| (e.hash, e.stamp.0 as u32, clean_name(&e.name))).collect();
        if ours != self.ours {
            self.revision += 1;
            if ours.iter().any(|f| !self.got.contains(&f.0) && !self.ours.iter().any(|o| o.0 == f.0)) {
                self.urgent = self.revision;
            }
            self.ours = ours;
        }
    }

    fn set_on(&mut self, on: bool) {
        if on != self.on {
            self.on = on;
            self.revision += 1;
            self.urgent = self.revision;
            if !on {
                self.gets.clear();
                self.park();
                self.received = 0;
                self.progress = None;
            }
        }
    }

    /// (somebody's first events may come before he is seen in the list of members; `set_present` drops who is not there)
    fn peer(&mut self, mac: Mac) -> &mut Peer {
        self.peers.entry(mac).or_insert_with(|| Peer { window: 2.0, ..Peer::default() })
    }

    fn set_present(&mut self, present: &[Mac]) {
        self.peers.retain(|m, _| present.contains(m));
        self.gets.retain(|g| present.contains(&g.0));
        for m in present {
            self.peer(*m);
        }
        if self.current.as_ref().is_some_and(|d| !present.contains(&d.from)) {
            self.park();
        }
    }

    /// stops the download, what came is kept for the next try
    fn park(&mut self) {
        if let Some(d) = self.current.take() {
            if !d.data.is_empty() {
                self.parked = Some((d.hash, d.data, d.sources));
            }
        }
    }

    fn on_list(&mut self, from: Mac, page: u8, files: Vec<([u8; 32], u32, String)>) {
        let peer = self.peer(from);
        if page == 0 {
            peer.offers.clear();
        }
        let mut told: HashSet<Hash> = peer.offers.iter().map(|o| o.hash).collect();
        let room = MAX_LIST.saturating_sub(peer.offers.len());
        peer.offers.extend(
            files
                .into_iter()
                .filter(|(hash, size, _)| (1..=MAX_FILE).contains(&(*size as u64)) && told.insert(*hash))
                .take(room)
                .map(|(hash, size, name)| Offer { hash, size, name: clean_name(&name) }),
        );
        self.counted = None;
    }

    fn on_get(&mut self, from: Mac, hash: Hash, part: u16) {
        if self.on && self.gets.iter().filter(|g| g.0 == from).count() < MAX_ASKED && !self.gets.contains(&(from, hash, part)) {
            self.gets.push_back((from, hash, part));
        }
    }

    /// the pieces to read now, the players in turn
    fn serve(&mut self, busy: bool, now: Instant) -> Vec<(Mac, Hash, u16)> {
        let rate = if busy { RATE_BUSY } else { RATE };
        let past = self.paid.replace(now).map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        // never more at once than what fits in a twentieth of a second, or one piece
        self.credit = (self.credit + past * rate).min((rate / 20.0).max(PIECE as f32));
        let mut out: Vec<(Mac, Hash, u16)> = Vec::new();
        while self.credit >= PIECE as f32 {
            let Some(i) = (0..self.gets.len()).min_by_key(|i| self.peers.get(&self.gets[*i].0).map_or(0, |p| p.turn)) else { break };
            let Some(get) = self.gets.remove(i) else { break };
            self.turn += 1;
            self.peer(get.0).turn = self.turn;
            out.push(get);
            self.credit -= PIECE as f32;
        }
        out
    }

    fn wanted(&self, peer: &Peer, o: &Offer, now: Instant) -> bool {
        self.on
            && self.disk_errors < MAX_DISK_ERRORS
            && peer.rest.is_none_or(|t| now >= t)
            && !self.seen.contains(&o.hash)
            && !self.refused.contains(&o.hash)
            && self.saving.as_ref().is_none_or(|s| s.0 != o.hash)
            && peer.strikes.get(&o.hash).is_none_or(|n| *n < 2)
            && (peer.begun.contains(&o.hash) || (peer.begun.len() < MAX_LIST && peer.bytes + o.size as u64 <= MAX_PLAYER_BYTES))
            && self.folder.0 < MAX_FOLDER_FILES
            && self.folder.1 + o.size as u64 <= MAX_FOLDER_BYTES
    }

    fn count(&mut self, now: Instant) {
        self.counted = Some(now);
        let this = &*self;
        let mut left: HashSet<Hash> = this.peers.values().flat_map(|p| p.offers.iter().filter(move |o| this.wanted(p, o, now)).map(|o| o.hash)).collect();
        left.extend(self.current.iter().map(|d| d.hash));
        left.extend(self.saving.iter().map(|s| s.0));
        if left.is_empty() {
            self.received = 0;
            self.progress = None;
        } else {
            self.progress = Some((self.received, self.received + left.len()));
        }
    }

    /// the next file: the models worn right now first, then the small ones
    fn begin(&mut self, now: Instant) {
        let worn: HashSet<u64> = self.peers.values().map(|p| p.worn).collect();
        let this = &*self;
        let best = this
            .peers
            .iter()
            .flat_map(|(m, p)| p.offers.iter().filter(move |o| this.wanted(p, o, now)).map(move |o| (*m, o)))
            .min_by_key(|(_, o)| (!worn.contains(&id_of(&o.hash)), o.size))
            .map(|(m, o)| (m, o.hash, o.size, o.name.clone()));
        let Some((from, hash, size, name)) = best else { return };
        let (data, mut sources) = match self.parked.take_if(|p| p.0 == hash && p.1.len() < size as usize) {
            Some((_, data, sources)) => (data, sources),
            None => Default::default(),
        };
        sources.insert(from);
        if let Some(peer) = self.peers.get_mut(&from) {
            if peer.begun.insert(hash) {
                peer.bytes += size as u64;
            }
        }
        let (next, had) = ((data.len() / PIECE) as u16, data.len());
        self.current = Some(Download { hash, size: size as usize, name, from, sources, data, ahead: BTreeMap::new(), asked: BTreeMap::new(), lost: BTreeSet::new(), next, silent: 0, pause: None, since: (now, had) });
    }

    /// the requests to send now
    fn ask(&mut self, busy: bool, now: Instant) -> Vec<CoopEvent> {
        if self.on && self.current.is_none() && self.saving.is_none() && self.counted.is_none_or(|t| now.duration_since(t) > Duration::from_millis(250)) {
            self.begin(now);
        }
        if self.counted.is_none_or(|t| now.duration_since(t) > Duration::from_millis(250)) {
            self.count(now);
        }
        let mut out = Vec::new();
        let Some(d) = self.current.as_mut() else { return out };
        let Some(peer) = self.peers.get_mut(&d.from) else { return out };
        let late: Vec<u16> = d.asked.iter().filter(|(_, t)| now.duration_since(**t) > LOST).map(|(p, _)| *p).collect();
        if !late.is_empty() {
            for part in late {
                d.asked.remove(&part);
                d.lost.insert(part);
            }
            d.silent += 1;
            peer.window = 1.0;
            peer.slowed = Some(now);
        }
        let mut tired = d.silent >= MAX_SILENT;
        if now.duration_since(d.since.0) > SLOW_AFTER {
            tired |= !busy && d.data.len() < d.since.1 + SLOW_BYTES;
            d.since = (now, d.data.len());
        }
        if tired {
            peer.rest = Some(now + REST);
            self.park();
            self.counted = None;
            return out;
        }
        if d.pause.is_some_and(|t| now < t) {
            return out;
        }
        let window = if busy { 1 } else { peer.window.max(1.0) as usize };
        while d.asked.len() < window {
            let part = match d.lost.pop_first() {
                Some(p) => p,
                None if d.len_of(d.next) > 0 => {
                    d.next += 1;
                    d.next - 1
                }
                None => break,
            };
            d.asked.insert(part, now);
            out.push(CoopEvent::SkinGet { to: d.from, hash: d.hash, part });
        }
        out
    }

    /// a piece came; the whole file when it was the last one
    fn on_part(&mut self, from: Mac, hash: Hash, part: u16, data: Vec<u8>, now: Instant) -> Option<(Hash, String, Vec<u8>)> {
        let d = self.current.as_mut().filter(|d| d.from == from && d.hash == hash)?;
        let peer = self.peers.get_mut(&from)?;
        if !d.asked.contains_key(&part) {
            return None;
        }
        if data.len() != d.len_of(part) {
            // empty: he has it no more. Another length: nonsense
            peer.strikes.insert(hash, 2);
            self.park();
            self.counted = None;
            return None;
        }
        let after = now.duration_since(d.asked.remove(&part)?);
        peer.answered(after, now);
        d.pause = (peer.window < 1.0).then(|| now + after.mul_f32(1.0 / peer.window - 1.0).min(Duration::from_secs(2)));
        d.silent = 0;
        d.ahead.insert(part, data);
        while let Some(piece) = d.ahead.remove(&((d.data.len() / PIECE) as u16)) {
            d.data.extend(piece);
            if d.data.len() >= d.size {
                let d = self.current.take()?;
                self.saving = Some((hash, d.sources));
                return Some((hash, d.name, d.data));
            }
        }
        None
    }

    fn on_saved(&mut self, hash: Hash, size: u64, result: &Result<PathBuf, Refusal>) {
        let sources = self.saving.take().map(|s| s.1).unwrap_or_default();
        self.counted = None;
        match result {
            Ok(_) => {
                self.received += 1;
                self.seen.insert(hash);
                self.got.insert(hash);
                self.folder.0 += 1;
                self.folder.1 += size;
                self.disk_errors = 0;
            }
            Err(Refusal::Altered) => {
                // with one source we know who it was, with several each gets another chance, from the start
                let strike = if sources.len() == 1 { 2 } else { 1 };
                for m in &sources {
                    if let Some(p) = self.peers.get_mut(m) {
                        *p.strikes.entry(hash).or_default() += strike;
                    }
                }
            }
            Err(Refusal::Unusable) => {
                self.refused.insert(hash);
            }
            Err(Refusal::Disk(_)) => {
                self.refused.insert(hash);
                self.disk_errors += 1;
            }
        }
    }

    /// our list, for those who do not have the last one
    fn tell(&mut self, now: Instant) -> Vec<CoopEvent> {
        let files = if self.on { &self.ours[..] } else { &[] };
        let pages = files.len().div_ceil(PAGE).max(1);
        let mut out = Vec::new();
        for (to, peer) in &mut self.peers {
            let due = match peer.told {
                None => !files.is_empty(),
                Some((r, at)) => now.duration_since(at) >= if r < self.urgent { LIST_PAUSE } else if r < self.revision { LIST_LATER } else { LIST_REPEAT },
            };
            if due {
                peer.told = Some((self.revision, now));
                out.extend((0..pages).map(|p| CoopEvent::SkinList { to: *to, page: p as u8, files: files.iter().skip(p * PAGE).take(PAGE).cloned().collect() }));
            }
        }
        out
    }
}

// ───────────────────────────── the module's face ─────────────────────────────

enum Load {
    Busy(Receiver<Result<Skin, String>>),
    Ready(Arc<Skin>),
    Bad(String),
}

#[derive(Default)]
pub struct Skins {
    /// the folder of the tests, None for the player's
    dir: Option<PathBuf>,
    disk: Option<Disk>,
    list: Vec<Entry>,
    /// when the folder was read for the last time, and whether it is being read
    scanned: Option<Instant>,
    scanning: bool,
    listed: bool,
    loads: HashMap<u64, Load>,
    share: Share,
    sent: Option<(u64, Instant)>,
    incoming: HashMap<Hash, u64>,
}

impl Skins {
    #[cfg(test)]
    fn in_folder(dir: PathBuf) -> Skins {
        Skins { dir: Some(dir), ..Skins::default() }
    }

    fn dir(&self) -> Option<PathBuf> {
        self.dir.clone().or_else(folder)
    }

    fn disk(&mut self) -> &Disk {
        self.disk.get_or_insert_with(Disk::start)
    }

    /// has the folder read again (at most every few seconds), in the background
    pub fn refresh(&mut self) {
        let unchecked = self.share.on && !self.share.peers.is_empty() && self.list.iter().any(|e| e.valid.is_none());
        if self.scanning || (!unchecked && self.scanned.is_some_and(|t| t.elapsed() < RESCAN)) {
            return;
        }
        let Some(dir) = self.dir() else { return };
        self.scanned = Some(Instant::now());
        let check = self.share.on && !self.share.peers.is_empty();
        self.scanning = self.disk().jobs.send(Job::Scan { dir, check }).is_ok();
    }

    pub fn names(&self) -> Vec<String> {
        self.list.iter().map(|e| e.name.clone()).collect()
    }

    /// files received and expected, None when nothing is on its way
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.share.progress
    }

    fn id_of(&self, name: &str) -> Option<u64> {
        self.list.iter().find(|e| e.name == name).map(|e| e.id)
    }

    /// what is wrong with the chosen model, for the menu
    pub fn problem(&self, name: &str) -> Option<String> {
        if name.is_empty() || !self.listed {
            return None;
        }
        match self.id_of(name) {
            None => Some("fichier introuvable dans le dossier skins".to_owned()),
            Some(id) => match self.loads.get(&id) {
                Some(Load::Bad(why)) => Some(why.clone()),
                _ => None,
            },
        }
    }

    /// the model with this fingerprint once it is loaded (read in the background), None when we do not have the file
    fn model(&mut self, id: u64) -> Option<Arc<Skin>> {
        if !self.loads.contains_key(&id) {
            let path = self.list.iter().find(|e| e.id == id)?.path.clone();
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let read = std::fs::read(&path).map_err(|e| e.to_string());
                let _ = tx.send(read.and_then(|bytes| if id_of(&hash_of(&bytes)) == id { readable(&bytes) } else { Err("fichier modifié".to_owned()) }));
            });
            self.loads.insert(id, Load::Busy(rx));
        }
        let load = self.loads.get_mut(&id)?;
        if let Load::Busy(rx) = load {
            match rx.try_recv() {
                Ok(Ok(skin)) => *load = Load::Ready(Arc::new(skin)),
                Ok(Err(why)) => *load = Load::Bad(why),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => *load = Load::Bad("fichier .glb illisible".to_owned()),
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        match load {
            Load::Ready(skin) => Some(skin.clone()),
            _ => None,
        }
    }

    /// `Skin*` events of the room, already known to be for us
    pub fn on_event(&mut self, from: Mac, event: CoopEvent, chosen: &str) {
        match event {
            CoopEvent::Skin { id } => self.share.peer(from).worn = id,
            CoopEvent::SkinList { page, files, .. } => self.share.on_list(from, page, files),
            CoopEvent::SkinGet { hash, part, .. } => self.share.on_get(from, hash, part),
            CoopEvent::SkinPart { hash, part, data, .. } => {
                if let Some((hash, name, bytes)) = self.share.on_part(from, hash, part, data, Instant::now()) {
                    self.incoming.insert(hash, bytes.len() as u64);
                    let job = self.dir().map(|dir| Job::Save { dir, hash, name, bytes, keep: chosen.to_owned() });
                    if !job.is_some_and(|job| self.disk().jobs.send(job).is_ok()) {
                        self.share.on_saved(hash, 0, &Err(Refusal::Disk("pas de dossier".to_owned())));
                    }
                }
            }
            _ => {}
        }
    }

    /// the files and the lists that go between us and `present` (without us). Returns what to send
    fn exchange(&mut self, chosen: &str, share: bool, busy: bool, present: &[Mac]) -> Vec<CoopEvent> {
        let now = Instant::now();
        let mut out = Vec::new();
        self.share.set_on(share);
        self.share.set_present(present);
        if !present.is_empty() {
            self.refresh();
        }
        let done: Vec<Done> = self.disk.iter().flat_map(|d| d.done.try_iter()).collect();
        for done in done {
            match done {
                Done::List(list) => {
                    self.scanning = false;
                    self.listed = true;
                    self.list = list;
                    self.share.set_folder(&self.list, chosen);
                }
                Done::Saved(hash, result) => {
                    match &result {
                        Ok(path) => log::info!("skins: received {}", path.display()),
                        Err(why) => log::warn!("skins: a received file was refused: {why:?}"),
                    }
                    let size = self.incoming.remove(&hash).unwrap_or(0);
                    self.share.on_saved(hash, size, &result);
                    self.scanned = None;
                }
                Done::Piece { to, hash, part, data } => out.push(CoopEvent::SkinPart { to, hash, part, data }),
            }
        }
        if present.is_empty() {
            return out;
        }
        out.extend(self.share.tell(now));
        for (to, hash, part) in self.share.serve(busy, now) {
            // only what the others were told about
            let entry = self.list.iter().find(|e| e.hash == hash && e.valid == Some(true) && part as u64 * (PIECE as u64) < e.stamp.0);
            match entry.map(|e| Piece { to, hash, part, path: e.path.clone(), stamp: e.stamp }) {
                Some(piece) => {
                    let _ = self.disk().pieces.send(piece);
                }
                None => out.push(CoopEvent::SkinPart { to, hash, part, data: Vec::new() }),
            }
        }
        out.extend(self.share.ask(busy, now));
        out
    }

    /// once per emulated frame, before the ghosts. `slots`: the partner of each ghost slot; `share`: the box of the menu;
    /// `busy`: we are in a battle or a trade
    pub fn frame(&mut self, chosen: &str, share: bool, busy: bool, slots: &[Option<Mac>], room: Option<&Connection>) {
        if MENU_OPEN.swap(false, Ordering::Relaxed) || (!chosen.is_empty() && self.id_of(chosen).is_none()) {
            self.refresh();
        }
        let id = if chosen.is_empty() { None } else { self.id_of(chosen) };
        let mine = id.and_then(|id| self.model(id));
        let shown = mine.is_some();
        ghost::set_skin(0, mine);
        let present: Vec<Mac> = room.map(|c| c.members().into_iter().map(|m| m.mac).filter(|m| *m != c.mac()).collect()).unwrap_or_default();
        let busy = busy || room.is_some_and(|c| c.remote_players().iter().any(|p| p.presence.in_battle));
        for event in self.exchange(chosen, share, busy, &present) {
            if let Some(conn) = room {
                conn.send_coop(event);
            }
        }
        match room {
            Some(conn) => {
                let told = id.filter(|_| shown).unwrap_or(0);
                let due = match self.sent {
                    Some((last, at)) => last != told || (told != 0 && at.elapsed() >= REPEAT),
                    None => told != 0,
                };
                if due && !present.is_empty() {
                    self.sent = Some((told, Instant::now()));
                    conn.send_coop(CoopEvent::Skin { id: told });
                }
            }
            None => self.sent = None,
        }
        for (i, slot) in slots.iter().enumerate() {
            let worn = slot.and_then(|m| self.share.peers.get(&m)).map_or(0, |p| p.worn);
            let model = if worn == 0 { None } else { self.model(worn) };
            ghost::set_skin(i + 1, model);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zakuro_core::room::Server;

    const A: Mac = [2, 0, 0, 0, 0, 1];
    const B: Mac = [2, 0, 0, 0, 0, 2];
    const C: Mac = [2, 0, 0, 0, 0, 3];

    /// a small humanoid the game accepts; `seed` and `extra` bytes after the end make each file unique
    fn figure(seed: u8, extra: usize) -> Vec<u8> {
        let mut joints: Vec<(String, usize, [f32; 3])> = [("Pelvis", 0, 4.0), ("Spine", 0, 5.0), ("Head", 1, 8.0)].map(|(n, p, y)| (n.to_owned(), p, [0.0, y, 0.0])).into();
        for (s, n) in [(1.0f32, "L"), (-1.0, "R")] {
            let b = joints.len();
            for (name, parent, x, y) in [("UpperArm", 1, 1.0, 7.0), ("Forearm", b, 2.0, 6.0), ("Hand", b + 1, 3.0, 5.0), ("Thigh", 0, 0.5, 4.0), ("Calf", b + 3, 0.5, 2.0), ("Foot", b + 4, 0.5, 0.5)] {
                joints.push((format!("{n}_{name}"), parent, [s * x, y, 0.0]));
            }
        }
        let n = joints.len();
        let floats = |v: Vec<f32>| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let parts = [
            floats(joints.iter().flat_map(|j| j.2).collect()),
            floats(joints.iter().flat_map(|_| [0.0, 0.0, 1.0]).collect()),
            (0..n).flat_map(|i| [i as u8, 0, 0, 0]).collect(),
            floats(joints.iter().flat_map(|_| [1.0, 0.0, 0.0, 0.0]).collect()),
            floats(joints.iter().flat_map(|j| [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -j.2[0], -j.2[1], -j.2[2], 1.0]).collect()),
        ];
        let mut at = 0;
        let views: Vec<String> = parts
            .iter()
            .map(|p| {
                at += p.len();
                format!(r#"{{"byteOffset":{},"byteLength":{}}}"#, at - p.len(), p.len())
            })
            .collect();
        let accessors: Vec<String> = [(5126, "VEC3"), (5126, "VEC3"), (5121, "VEC4"), (5126, "VEC4"), (5126, "MAT4")]
            .iter()
            .enumerate()
            .map(|(i, (kind, shape))| format!(r#"{{"bufferView":{i},"componentType":{kind},"count":{n},"type":"{shape}"}}"#))
            .collect();
        let nodes: Vec<String> = (0..n)
            .map(|i| {
                let kids: Vec<String> = (1..n).filter(|k| joints[*k].1 == i).map(|k| k.to_string()).collect();
                format!(r#"{{"name":"{}","children":[{}]}}"#, joints[i].0, kids.join(","))
            })
            .collect();
        let ids: Vec<String> = (0..n).map(|i| i.to_string()).collect();
        let json = format!(
            r#"{{"nodes":[{},{{"mesh":0,"skin":0}}],"skins":[{{"joints":[{}],"inverseBindMatrices":4}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1,"JOINTS_0":2,"WEIGHTS_0":3}}}}]}}],"accessors":[{}],"bufferViews":[{}]}}"#,
            nodes.join(","),
            ids.join(","),
            accessors.join(","),
            views.join(",")
        );
        let bin = parts.concat();
        let mut out = b"glTF".to_vec();
        for w in [2, 0, json.len() as u32] {
            out.extend(w.to_le_bytes());
        }
        out.extend(b"JSON");
        out.extend(json.as_bytes());
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(b"BIN\0");
        out.extend(bin);
        let mut x = seed as u32 + 1;
        out.extend((0..extra + 1).map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        }));
        out.push(seed);
        out
    }

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("blueorb_skins_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }
        fn put(&self, name: &str, bytes: &[u8]) {
            std::fs::write(self.0.join(name), bytes).unwrap();
        }
        fn files(&self) -> BTreeMap<String, Hash> {
            std::fs::read_dir(&self.0).unwrap().flatten().filter_map(|f| Some((f.file_name().to_string_lossy().into_owned(), hash_of(&std::fs::read(f.path()).ok()?)))).collect()
        }
        fn hashes(&self) -> BTreeSet<Hash> {
            self.files().into_values().collect()
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// a receiver that knows of one file `bytes` at each of `from`
    fn receiver(bytes: &[u8], from: &[Mac]) -> (Share, Hash) {
        let mut s = Share::default();
        s.set_on(true);
        s.set_present(from);
        for m in from {
            s.on_list(*m, 0, vec![(hash_of(bytes), bytes.len() as u32, "x".to_owned())]);
        }
        (s, hash_of(bytes))
    }

    fn piece(bytes: &[u8], part: u16) -> Vec<u8> {
        bytes.chunks(PIECE).nth(part as usize).unwrap().to_vec()
    }

    fn asked(events: Vec<CoopEvent>) -> Vec<(Mac, u16)> {
        events.into_iter().map(|e| if let CoopEvent::SkinGet { to, part, .. } = e { (to, part) } else { panic!("{e:?}") }).collect()
    }

    #[test]
    fn a_file_survives_lost_doubled_and_disordered_pieces() {
        let bytes = figure(1, 300_000);
        let (mut s, hash) = receiver(&bytes, &[A]);
        let (mut now, mut n, mut wire, mut whole) = (Instant::now(), 0u32, Vec::new(), None);
        for _ in 0..2000 {
            now += Duration::from_millis(100);
            wire.extend(asked(s.ask(false, now)));
            assert!(s.current.as_ref().is_none_or(|d| d.asked.len() <= MAX_WINDOW as usize && d.data.capacity() <= 2 * bytes.len()));
            // the last request is answered first, one in five never, one in three twice
            for (_, part) in std::mem::take(&mut wire).into_iter().rev() {
                n += 1;
                for _ in 0..if n % 5 == 0 { 0 } else if n % 3 == 0 { 2 } else { 1 } {
                    whole = s.on_part(A, hash, part, piece(&bytes, part), now).or(whole);
                }
            }
            if whole.is_some() {
                break;
            }
        }
        assert_eq!(whole.unwrap().2, bytes);
        assert!(s.current.is_none());
    }

    #[test]
    fn a_download_goes_on_with_somebody_else() {
        let bytes = figure(2, 200_000);
        let (mut s, hash) = receiver(&bytes, &[A, B]);
        let now = Instant::now();
        let mut got = BTreeSet::new();
        for i in 0..3 {
            for (to, part) in asked(s.ask(false, now + Duration::from_millis(i))) {
                assert_eq!(to, A);
                got.insert(part);
                assert!(s.on_part(A, hash, part, piece(&bytes, part), now).is_none());
            }
        }
        s.set_present(&[B]);
        let now = now + Duration::from_secs(1);
        let mut whole = None;
        for i in 0..200 {
            for (to, part) in asked(s.ask(false, now + Duration::from_millis(i))) {
                assert_eq!(to, B);
                assert!(got.insert(part), "piece {part} was already there");
                whole = s.on_part(B, hash, part, piece(&bytes, part), now).or(whole);
            }
        }
        assert_eq!(whole.unwrap().2, bytes);
    }

    #[test]
    fn a_silent_player_is_left_alone_for_a_while() {
        let (mut s, _) = receiver(&figure(3, 50_000), &[A]);
        let start = Instant::now();
        let sent = (0..600).map(|i| s.ask(false, start + Duration::from_millis(i * 100)).len()).sum::<usize>();
        assert!((3..20).contains(&sent), "{sent} requests in a minute");
    }

    #[test]
    fn only_what_was_asked_for_is_taken() {
        let bytes = figure(4, 100_000);
        let (mut s, hash) = receiver(&bytes, &[A, B]);
        let now = Instant::now();
        // before any request
        assert!(s.on_part(A, hash, 0, piece(&bytes, 0), now).is_none() && s.current.is_none());
        let first = asked(s.ask(false, now))[0].1;
        s.on_part(B, hash, first, piece(&bytes, first), now);
        s.on_part(A, [9; 32], first, piece(&bytes, first), now);
        s.on_part(A, hash, 5000, vec![0; PIECE], now);
        assert_eq!(s.current.as_ref().unwrap().data.len(), 0);
        // a piece of another length: this file is not asked from him any more, the other one is
        s.on_part(A, hash, first, vec![0; PIECE - 1], now);
        assert_eq!(asked(s.ask(false, now + Duration::from_secs(1)))[0].0, B);
    }

    #[test]
    fn a_refused_file_is_not_asked_for_again() {
        for (why, others) in [(Refusal::Unusable, false), (Refusal::Altered, true), (Refusal::Disk(String::new()), false)] {
            let bytes = figure(5, 10);
            let (mut s, hash) = receiver(&bytes, &[A, B]);
            let now = Instant::now();
            let part = asked(s.ask(false, now))[0].1;
            assert!(s.on_part(A, hash, part, piece(&bytes, part), now).is_some());
            s.on_saved(hash, 0, &Err(why));
            // announced again: no difference
            s.on_list(A, 0, vec![(hash, bytes.len() as u32, "y".to_owned())]);
            let again = asked(s.ask(false, now + Duration::from_secs(1)));
            assert_eq!(again.first().map(|a| a.0), others.then_some(B));
        }
    }

    #[test]
    fn lists_are_bounded() {
        let mut s = Share::default();
        s.set_on(true);
        s.set_present(&[A]);
        let hash = |i: u32| hash_of(&i.to_le_bytes());
        s.on_list(A, 0, (0..5000).map(|i| (hash(i), 1000, "n".repeat(5000))).collect());
        assert_eq!(s.peers[&A].offers.len(), MAX_LIST);
        assert!(s.peers[&A].offers.iter().all(|o| o.name.len() <= MAX_NAME));
        s.on_list(A, 0, vec![(hash(1), 0, String::new()), (hash(2), MAX_FILE as u32 + 1, String::new()), (hash(3), 5, String::new()), (hash(3), 6, String::new())]);
        assert_eq!(s.peers[&A].offers.len(), 1);
        // in several messages: the same total
        for page in 0..9 {
            s.on_list(A, page, (0..PAGE as u32).map(|i| (hash(page as u32 * 1000 + i), 1000, String::new())).collect());
        }
        assert_eq!(s.peers[&A].offers.len(), MAX_LIST);
        // the total of one player
        s.on_list(A, 0, (0..100).map(|i| (hash(i), MAX_FILE as u32, String::new())).collect());
        let now = Instant::now();
        let mut begun = 0;
        for i in 0..100u64 {
            let now = now + Duration::from_secs(i);
            s.ask(false, now);
            let Some(d) = s.current.take() else { break };
            assert_eq!(d.data.capacity(), 0, "nothing is reserved on the word of the sender");
            s.refused.insert(d.hash);
            begun += 1;
        }
        assert_eq!(begun, MAX_PLAYER_BYTES / MAX_FILE);
        // a full folder
        let (mut s, _) = receiver(&figure(6, 0), &[A]);
        s.folder = (MAX_FOLDER_FILES, 0);
        assert!(s.ask(false, now).is_empty());
        s.folder = (1, MAX_FOLDER_BYTES);
        assert!(s.ask(false, now + Duration::from_secs(1)).is_empty());
    }

    #[test]
    fn the_longest_list_fits_in_a_message_of_the_room() {
        let server = Server::start(0, "list", "", 4).unwrap();
        let address = format!("127.0.0.1:{}", server.port());
        let (a, b) = (Connection::join(&address, "a", "").unwrap(), Connection::join(&address, "b", "").unwrap());
        let files = vec![([255u8; 32], u32::MAX, "n".repeat(MAX_NAME + 1)); PAGE];
        a.send_coop(CoopEvent::SkinList { to: b.mac(), page: 0, files: files.clone() });
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some((from, event)) = b.drain_coop().pop() {
                assert_eq!((from, event), (a.mac(), CoopEvent::SkinList { to: b.mac(), page: 0, files }));
                break;
            }
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn requests_are_served_in_turn_and_slower_during_a_battle() {
        let mut s = Share::default();
        s.on_get(A, [1; 32], 0);
        assert!(s.gets.is_empty(), "sharing is off");
        s.set_on(true);
        s.set_present(&[A, B, C]);
        for m in [A, B, C] {
            for part in 0..200 {
                s.on_get(m, [1; 32], part);
            }
        }
        assert_eq!(s.gets.len(), 3 * MAX_ASKED);
        let mut now = Instant::now();
        let mut seconds = |s: &mut Share, busy: bool| {
            let mut sent = Vec::new();
            for _ in 0..60 {
                now += Duration::from_micros(16_667);
                sent.extend(s.serve(busy, now));
                for part in 0..200 {
                    s.on_get(A, [1; 32], part);
                    s.on_get(B, [1; 32], part);
                }
            }
            sent
        };
        // everybody gets his turn
        let first: BTreeSet<Mac> = (0..6).flat_map(|i| s.serve(false, Instant::now() + Duration::from_millis(i * 8))).take(3).map(|g| g.0).collect();
        assert_eq!(first.len(), 3);
        let slow = seconds(&mut s, true);
        assert!((10..=17).contains(&slow.len()), "{}", slow.len());
        let fast = seconds(&mut s, false);
        assert!((100..=135).contains(&fast.len()), "{}", fast.len());
        let of = |m: Mac| fast.iter().filter(|g| g.0 == m).count();
        assert!(of(A) > 25 && of(B) > 25, "{} {}", of(A), of(B));
    }

    #[test]
    fn late_answers_shrink_the_window() {
        let mut p = Peer { window: 2.0, ..Peer::default() };
        let mut now = Instant::now();
        for _ in 0..40 {
            now += Duration::from_millis(20);
            p.answered(Duration::from_millis(40), now);
        }
        assert_eq!(p.window, MAX_WINDOW);
        for _ in 0..40 {
            now += Duration::from_millis(100);
            p.answered(Duration::from_millis(400), now);
        }
        assert_eq!(p.window, MIN_WINDOW);
        for _ in 0..200 {
            now += Duration::from_millis(40);
            p.answered(Duration::from_millis(40), now);
        }
        assert!(p.window > 10.0, "{}", p.window);
    }

    #[test]
    fn names_from_outside_are_harmless() {
        for (from, to) in [
            ("Hero", "Hero"),
            ("Épée d'été 2", "Épée d'été 2"),
            ("../../evil", "_.._evil"),
            ("..\\..\\evil", "_.._evil"),
            ("C:\\Windows\\x", "C__Windows_x"),
            ("/etc/passwd", "_etc_passwd"),
            ("a:stream", "a_stream"),
            ("a\0b\nc", "abc"),
            ("con", "_con"),
            ("NUL.txt", "_NUL.txt"),
            ("Com1", "_Com1"),
            ("lpt²", "_lpt²"),
            ("COM10", "COM10"),
            ("console", "console"),
            ("  .. ", "skin"),
            ("", "skin"),
            ("name. . ", "name"),
            ("abc\u{202E}blg.exe", "abcblg.exe"),
        ] {
            assert_eq!(clean_name(from), to, "{from:?}");
        }
        let long = clean_name(&"é".repeat(500));
        assert!(long.len() <= MAX_NAME && long.chars().all(|c| c == 'é'));
    }

    #[test]
    fn saving_never_replaces_a_file_and_refuses_bad_ones() {
        let f = Folder::new("save");
        let (mine, other) = (figure(1, 5), figure(2, 5));
        f.put("Hero.glb", &mine);
        let store = |bytes: &[u8], name: &str| save(&f.0, &hash_of(bytes), name, bytes, "Chosen").map(|p| p.file_name().unwrap().to_string_lossy().into_owned());
        assert_eq!(store(&mine, "Hero").unwrap(), "Hero.glb");
        assert_eq!(store(&other, "Hero").unwrap(), "Hero (2).glb");
        assert_eq!(store(&other, "Hero").unwrap(), "Hero (2).glb");
        assert_eq!(store(&figure(3, 5), "Hero").unwrap(), "Hero (3).glb");
        // the player chose a file he does not have: it is not given to him by somebody else
        assert_eq!(store(&other, "chosen").unwrap(), "chosen (2).glb");
        assert_eq!(store(&other, "../out").unwrap(), "_out.glb");
        assert_eq!(f.files()["Hero.glb"], hash_of(&mine));
        let before = f.files();
        assert_eq!(store(b"MZ not a model", "bad"), Err(Refusal::Unusable));
        assert_eq!(store(&mine[..mine.len() / 2], "cut"), Err(Refusal::Unusable));
        assert_eq!(save(&f.0, &hash_of(&mine), "x", &other, ""), Err(Refusal::Altered));
        assert_eq!(f.files(), before, "nothing is left behind");
        // the name got taken between the check and the writing
        f.put("p.part", b"new");
        assert_eq!(publish(&f.0.join("p.part"), &f.0.join("Hero.glb")).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(f.files()["Hero.glb"], hash_of(&mine));
    }

    #[test]
    fn an_unknown_model_is_not_loaded_and_is_explained() {
        let mut s = Skins::default();
        assert!(s.model(5).is_none());
        assert!(s.problem("").is_none());
        s.listed = true;
        assert!(s.problem("rien").is_some());
        s.on_event(A, CoopEvent::Skin { id: 5 }, "");
        assert_eq!(s.share.peers[&A].worn, 5);
    }

    struct Player {
        conn: Connection,
        skins: Skins,
        folder: Folder,
        chosen: &'static str,
        on: bool,
    }

    impl Player {
        /// what one frame of the game does
        fn frame(&mut self) {
            let me = self.conn.mac();
            for (from, event) in self.conn.drain_coop() {
                match &event {
                    CoopEvent::SkinList { to, .. } | CoopEvent::SkinGet { to, .. } | CoopEvent::SkinPart { to, .. } => assert_eq!(*to, me, "sent to the wrong player"),
                    _ => {}
                }
                self.skins.on_event(from, event, self.chosen);
            }
            let present: Vec<Mac> = self.conn.members().into_iter().map(|m| m.mac).filter(|m| *m != me).collect();
            for event in self.skins.exchange(self.chosen, self.on, false, &present) {
                self.conn.send_coop(event);
            }
        }
    }

    fn player(address: &str, room: &str, name: &str, files: &[(&str, Vec<u8>)]) -> Player {
        let folder = Folder::new(&format!("{room}_{name}"));
        for (file, bytes) in files {
            folder.put(file, bytes);
        }
        Player { conn: Connection::join(address, name, "").unwrap(), skins: Skins::in_folder(folder.0.clone()), folder, chosen: "", on: true }
    }

    fn play(players: &mut [Player], seconds: u64, until: impl Fn(&[Player]) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < end {
            players.iter_mut().for_each(Player::frame);
            if until(players) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        false
    }

    #[test]
    fn everybody_in_a_real_room_ends_up_with_every_file() {
        let server = Server::start(0, "skins", "", 4).unwrap();
        let address = format!("127.0.0.1:{}", server.port());
        let same = figure(50, 1000);
        let mut p = vec![
            player(&address, "all", "host", &[("Hero.glb", figure(10, 900_000)), ("Host only.glb", figure(11, 3)), ("same.glb", same.clone()), ("broken.glb", b"glTF nothing".to_vec())]),
            player(&address, "all", "second", &[("Hero.glb", figure(20, 400_000)), ("same under another name.glb", same.clone())]),
        ];
        p[1].chosen = "Hero";
        let mine = p[1].folder.files();
        assert!(play(&mut p, 60, |p| p[0].folder.hashes().len() == 5 && p[1].folder.hashes().len() == 4), "{:?}", p.iter().map(|p| p.folder.files()).collect::<Vec<_>>());
        // a third one comes later with his own, and a file is added while they play
        p.push(player(&address, "all", "third", &[("Third.glb", figure(30, 100_000)), ("notes.txt", b"private".to_vec())]));
        p[0].folder.put("Added.glb", &figure(12, 20_000));
        let good: BTreeSet<Hash> = [figure(10, 900_000), figure(11, 3), same, figure(20, 400_000), figure(30, 100_000), figure(12, 20_000)].iter().map(|b| hash_of(b)).collect();
        let mut shown = false;
        assert!(
            play(&mut p, 90, |p| p.iter().all(|p| good.is_subset(&p.folder.hashes()) && p.skins.progress().is_none())),
            "{:?}",
            p.iter().map(|p| p.folder.files()).collect::<Vec<_>>()
        );
        play(&mut p, 1, |_| false);
        for player in &p {
            shown |= !player.skins.names().is_empty();
            // no doubles, nothing half written, and what was there did not move
            assert!(player.folder.files().keys().all(|n| !n.ends_with(".part")));
        }
        assert!(shown);
        assert_eq!((p[0].folder.files().len(), p[1].folder.files().len(), p[2].folder.files().len()), (7, 6, 7));
        for (name, hash) in mine {
            assert_eq!(p[1].folder.files()[&name], hash);
        }
        assert!(p[2].folder.files().contains_key("Hero (2).glb"));
        assert!(!p[0].folder.files().contains_key("notes.txt"));
        // a file the player deletes does not come back
        std::fs::remove_file(p[1].folder.0.join("Host only.glb")).unwrap();
        play(&mut p, 5, |_| false);
        assert!(!p[1].folder.files().contains_key("Host only.glb"));
    }

    #[test]
    fn a_full_room_of_eight_shares_everything() {
        let server = Server::start(0, "eight", "", 8).unwrap();
        let address = format!("127.0.0.1:{}", server.port());
        let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let files = |i: usize| [("Hero.glb", figure(i as u8, 60_000 * i)), (["1.glb", "2.glb", "3.glb", "4.glb", "5.glb", "6.glb", "7.glb", "8.glb"][i], figure(100 + i as u8, 10_000))];
        // half are there, the others join one by one while the files are on their way
        let mut p: Vec<Player> = (0..4).map(|i| player(&address, "eight", names[i], &files(i))).collect();
        for i in 4..8 {
            play(&mut p, 1, |_| false);
            p.push(player(&address, "eight", names[i], &files(i)));
        }
        let all: BTreeSet<Hash> = (0..8).flat_map(files).map(|f| hash_of(&f.1)).collect();
        assert_eq!(all.len(), 16);
        assert!(play(&mut p, 120, |p| p.iter().all(|p| p.folder.files().len() >= 16 && p.skins.progress().is_none())), "{:?}", p.iter().map(|p| p.folder.files().len()).collect::<Vec<_>>());
        for (i, player) in p.iter().enumerate() {
            assert_eq!(player.folder.files().len(), 16);
            assert_eq!(player.folder.hashes(), all);
            assert_eq!(player.folder.files()["Hero.glb"], hash_of(&files(i)[0].1));
        }
    }

    #[test]
    fn who_does_not_share_neither_gives_nor_receives() {
        let server = Server::start(0, "off", "", 4).unwrap();
        let address = format!("127.0.0.1:{}", server.port());
        let mut p = vec![
            player(&address, "off", "one", &[("one.glb", figure(1, 100))]),
            player(&address, "off", "two", &[("two.glb", figure(2, 100))]),
            player(&address, "off", "three", &[("three.glb", figure(3, 100))]),
        ];
        p[2].on = false;
        assert!(play(&mut p, 30, |p| p[0].folder.files().len() == 2 && p[1].folder.files().len() == 2));
        play(&mut p, 2, |_| false);
        assert_eq!(p.iter().map(|p| p.folder.files().len()).collect::<Vec<_>>(), [2, 2, 1]);
        // the box is ticked while they play
        p[2].on = true;
        assert!(play(&mut p, 30, |p| p.iter().all(|p| p.folder.files().len() == 3)));
    }

    #[test]
    fn a_member_who_lies_gives_nothing() {
        let server = Server::start(0, "liar", "", 4).unwrap();
        let address = format!("127.0.0.1:{}", server.port());
        let mut p = vec![player(&address, "liar", "honest", &[("mine.glb", figure(1, 100))])];
        let liar = Connection::join(&address, "liar", "").unwrap();
        let (good, junk) = (figure(9, 20_000), vec![7u8; 20_000]);
        let files = vec![(hash_of(&good), good.len() as u32, "swapped".to_owned()), (hash_of(&junk), junk.len() as u32, "../../junk".to_owned())];
        let (mut asked, end) = (Vec::new(), Instant::now() + Duration::from_secs(8));
        let mut told = Instant::now() - Duration::from_secs(9);
        while Instant::now() < end {
            p[0].frame();
            if told.elapsed() > Duration::from_millis(500) {
                told = Instant::now();
                liar.send_coop(CoopEvent::SkinList { to: p[0].conn.mac(), page: 0, files: files.clone() });
            }
            for (from, event) in liar.drain_coop() {
                if let CoopEvent::SkinGet { hash, part, .. } = event {
                    // both announced files are answered with junk of the right length
                    asked.push((hash, part));
                    let size = files.iter().find(|f| f.0 == hash).unwrap().1 as usize;
                    let len = (size - part as usize * PIECE).min(PIECE);
                    liar.send_coop(CoopEvent::SkinPart { to: from, hash, part, data: vec![7; len] });
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(p[0].folder.files().len(), 1, "{:?}", p[0].folder.files());
        assert_eq!(asked.len(), 6, "each piece of the two files is asked for once: {asked:?}");
    }
}
