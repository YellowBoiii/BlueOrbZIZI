//! BlueOrb Co-op spectating: the players told « Combat complet » (the shared battle of `coop_battle2` already has its two
//! fighters) get a [Regarder] button and see both screens of the battle's host live, over their whole window. Both games
//! keep running; while somebody watches, nothing they press reaches a game (`spectate_input`, and `key()` in lib.rs).
//!
//! Protocol (all `CoopEvent`s, relayed by the room to the one player they are for):
//! - `SpectateRequest { to, start, ack }` sent by the viewer: start / keep-alive / stop, and `ack` =
//!   highest picture number received (the fighter uses it to measure lag and round-trip time);
//! - `SpectateFrame { to, seq, screen, w, h, t, jpeg }` sent by the fighter ONLY to viewers that asked
//!   for it (`w == 0` = the battle is over). `screen` bit 0: 0 = top, 1 = bottom/touch, bits 1.. = shape of the top screen
//!   ([`TOP_WIDTHS`]), `t` = capture time in unix milliseconds (low 32 bits, for latency checks on one machine);
//! - `BattleInfo { active: false }` broadcast when a shared battle ends: the cards that still offer to watch it go away.
//!
//! Streaming rules: 30 fps target, twice the console's resolution when the host's game draws at least that and the
//! viewers keep up; a screen is only re-sent when its picture changed (or once per second). Each viewer has a window of bytes
//! not acknowledged yet: beyond it its pictures are DROPPED, never queued, so that a slow viewer cannot hold up the battle's
//! own messages. Encoding and decoding run on their own threads; nothing is captured when nobody watches.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Align2, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use zakuro_core::memory::Memory;
use zakuro_core::room::{Connection, CoopEvent, Mac};
use zakuro_core::services::hid::{InputState, PadState};

use super::CoopRuntime;
use crate::menus::Action;
use crate::settings::Settings;

/// The GENERAL spectator is DISABLED: no announcement of every battle, no « X est en combat [Regarder] » pop-up (the unit tests keep
/// exercising it). What works is the button of the « Combat complet » card, for the shared battle it is about.
pub(crate) const SPECTATE_ENABLED: bool = cfg!(test);
/// The « Combat complet [Regarder] » card goes away by itself.
const CARD_TTL: Duration = Duration::from_secs(12);
/// A battle is over for the viewers when it has been gone this long (the detection may blink while it loads).
const END_GRACE: Duration = Duration::from_millis(1000);

/// Capture / send period of the top screen (30 fps).
pub(crate) const STREAM_INTERVAL: Duration = Duration::from_millis(30);
/// The touch screen changes less: at most 10 pictures per second.
const BOTTOM_INTERVAL: Duration = Duration::from_millis(95);
/// An unchanged screen is re-sent this often (keeps late joiners and lost state healthy).
const STATIC_RESEND: Duration = Duration::from_secs(1);
const HEARTBEAT: Duration = Duration::from_secs(2);
/// A viewer's acknowledgements are sent at most this often.
const ACK_INTERVAL: Duration = Duration::from_millis(33);
/// A fighter stops streaming to a viewer that has been silent this long.
const STREAMER_TIMEOUT: Duration = Duration::from_secs(15);
/// A viewer closes the view when no frame arrived for this long (a still picture is sent again every second) ...
const VIEWER_TIMEOUT: Duration = Duration::from_secs(6);
/// ... or when the first one never came.
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(12);
/// A pop-up disappears when the fighter stopped announcing the battle.
const OFFER_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_SPECTATORS: usize = 3;
pub(crate) const TOP_SIZE: (u32, u32) = (400, 240);
pub(crate) const BOTTOM_SIZE: (u32, u32) = (320, 240);
const Q_MIN: u8 = 35;
const Q_START: u8 = 70;
const Q_MAX: u8 = 72;
/// Bytes on their way to one viewer: at first, at least, at most. Grows with quick acks, halves with slow ones.
const WINDOW_START: usize = 128 * 1024;
const WINDOW_MIN: usize = 64 * 1024;
const WINDOW_MAX: usize = 512 * 1024;
const RTT_GOOD: f32 = 150.0;
const RTT_BAD: f32 = 400.0;
/// The host's own game comes first: under this many frames a second while it is watched, the pictures get cheaper to read.
const HOST_FPS: f32 = 55.0;
/// Quality under which pictures go back to the console's own size, and above which they are twice that again.
const Q_NATIVE: u8 = 50;
const Q_DOUBLE: u8 = 66;
/// Width of the top screen at a height of 240, by shape (`settings::TopShape`): the picture itself is always 5:3, squeezed.
const TOP_WIDTHS: [f32; 4] = [400.0, 240.0 * 16.0 / 9.0, 560.0, 240.0 * 32.0 / 9.0];
/// Pictures this far ahead make the quality go down.
const SLOW_LAG: u32 = 9;
/// Never send / decode anything bigger than this (the room caps messages at 64 KB).
const MAX_JPEG_BYTES: usize = 58 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattleKind {
    Unknown,
    Wild,
    Trainer,
    /// wild battle started from tall grass (EventBattleCall +0x38 byte 2 == 1 and +0x60 == 2)
    WildGrass,
    /// wild battle started by fishing (+0x38 byte 2 == 0x0C and +0x60 == 4)
    WildWater,
}

impl BattleKind {
    pub fn code(self) -> u8 {
        match self {
            BattleKind::Unknown => 0,
            BattleKind::Wild => 1,
            BattleKind::Trainer => 2,
            BattleKind::WildGrass => 3,
            BattleKind::WildWater => 4,
        }
    }

    pub fn from_code(code: u8) -> Self {
        match code {
            1 => BattleKind::Wild,
            2 => BattleKind::Trainer,
            3 => BattleKind::WildGrass,
            4 => BattleKind::WildWater,
            _ => BattleKind::Unknown,
        }
    }

    /// Text shown in the pop-up (honest: only what the battle setup tells us).
    pub fn popup_text(self, nick: &str) -> String {
        match self {
            BattleKind::Wild => format!("{nick} est en combat sauvage"),
            BattleKind::Trainer => format!("{nick} affronte un dresseur"),
            BattleKind::WildGrass => format!("{nick} est en combat dans les hautes herbes"),
            BattleKind::WildWater => format!("{nick} est en combat sauvage (pêche)"),
            BattleKind::Unknown => format!("{nick} est en combat"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpectateAction {
    Watch(Mac),
    Stop,
    Dismiss(Mac),
}

#[derive(Debug, Clone)]
pub(crate) struct Offer {
    nick: String,
    kind: BattleKind,
    last_info: Instant,
    dismissed: bool,
}

// ───────────────────────────── codec & helpers ─────────────────────────────

/// Quality controller: lower the JPEG quality when the viewer lags, raise it slowly when it keeps up.
#[derive(Debug, Clone, Copy)]
pub(crate) struct QualityController {
    pub quality: u8,
}

impl QualityController {
    pub fn new() -> Self {
        Self { quality: Q_START }
    }

    /// `lag` = pictures sent but not acknowledged yet.
    pub fn update(&mut self, lag: u32) {
        if lag >= SLOW_LAG {
            self.quality = self.quality.saturating_sub(4).max(Q_MIN);
        } else if lag <= 1 {
            self.quality = (self.quality + 1).min(Q_MAX);
        }
    }

}

/// One screen as the game shows it: RGBA, width, height.
pub type Picture = (Arc<Vec<u8>>, u32, u32);

/// The shape of the host's top screen, as an index of [`TOP_WIDTHS`].
fn top_shape() -> u8 {
    let width = 400.0 / zakuro_gpu::top_aspect_scale();
    (0..4u8).min_by_key(|&i| (TOP_WIDTHS[i as usize] - width).abs() as u32).unwrap_or(0)
}

/// Shrinks a picture (average of the pixels each new one covers). `None`: it already has that size, or is smaller.
fn shrink(rgba: &[u8], (w, h): (u32, u32), (tw, th): (u32, u32)) -> Option<Vec<u8>> {
    if w <= tw || h <= th || tw == 0 || th == 0 || rgba.len() < (w * h * 4) as usize {
        return None;
    }
    let cuts = |from: u32, to: u32| (0..=to).map(|i| (i * from / to) as usize).collect::<Vec<_>>();
    let (xs, ys) = (cuts(w, tw), cuts(h, th));
    let mut out = Vec::with_capacity((tw * th * 4) as usize);
    for y in ys.windows(2) {
        for x in xs.windows(2) {
            let mut sum = [0u32; 3];
            for row in y[0]..y[1] {
                let at = (row * w as usize + x[0]) * 4;
                for px in rgba[at..at + (x[1] - x[0]) * 4].chunks_exact(4) {
                    for c in 0..3 {
                        sum[c] += u32::from(px[c]);
                    }
                }
            }
            let n = ((y[1] - y[0]) * (x[1] - x[0])) as u32;
            out.extend_from_slice(&[(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 255]);
        }
    }
    Some(out)
}

/// Cheap change detector: hashes 8 bytes out of every 16 (out of more in a bigger picture: about 24000 samples).
pub(crate) fn picture_hash(rgba: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    // (one more word than a power of two would give: the samples move sideways from a row to the next)
    let step = (rgba.len() / 384_000).max(1) * 16;
    for c in rgba.chunks_exact(if step > 16 { step + 8 } else { step }) {
        let v = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
        h = (h ^ v).wrapping_mul(0x100_0000_01b3);
        h ^= h >> 29;
    }
    h
}

fn now_ms() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u32)
        .unwrap_or(0)
}

/// RGBA screen (`w`x`h`) -> JPEG, never bigger than `MAX_JPEG_BYTES` (retries with a lower quality).
pub(crate) fn encode_frame(rgba: &[u8], w: u32, h: u32, quality: u8) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || w > 1024 || h > 1024 || rgba.len() < (w * h * 4) as usize {
        return None;
    }
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in rgba[..(w * h * 4) as usize].chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }
    let mut q = quality.clamp(10, 95);
    for _ in 0..6 {
        let mut jpeg = Vec::with_capacity(24 * 1024);
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, q);
        enc.encode(&rgb, w, h, image::ExtendedColorType::Rgb8).ok()?;
        if jpeg.len() <= MAX_JPEG_BYTES {
            return Some(jpeg);
        }
        q = q.saturating_sub(12).max(10);
    }
    None
}

/// JPEG from the room -> RGBA. Validates everything: the data comes from another machine.
pub(crate) fn decode_frame(w: u16, h: u16, jpeg: &[u8]) -> Option<egui::ColorImage> {
    if w == 0 || h == 0 || w > 1024 || h > 1024 || jpeg.is_empty() || jpeg.len() > MAX_JPEG_BYTES {
        return None;
    }
    let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).ok()?;
    let rgba = img.to_rgba8();
    if rgba.width() != w as u32 || rgba.height() != h as u32 {
        return None;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw()))
}

/// Where the two screens go in a `avail` sized area: stacked like a 3DS (top above bottom) or side
/// by side, whichever gives the bigger picture. Returns (top, bottom) rects relative to (0,0).
pub(crate) fn layout_screens(avail: Vec2, top: Vec2, bottom: Option<Vec2>) -> (egui::Rect, Option<egui::Rect>) {
    let rect = |x: f32, y: f32, s: Vec2, k: f32| egui::Rect::from_min_size(egui::pos2(x, y), s * k);
    let Some(bottom) = bottom else {
        let k = (avail.x / top.x).min(avail.y / top.y).max(0.01);
        let size = top * k;
        return (rect((avail.x - size.x) / 2.0, (avail.y - size.y) / 2.0, top, k), None);
    };
    // stacked
    let sw = top.x.max(bottom.x);
    let sh = top.y + bottom.y;
    let ks = (avail.x / sw).min(avail.y / sh).max(0.01);
    // side by side
    let pw = top.x + bottom.x;
    let ph = top.y.max(bottom.y);
    let kp = (avail.x / pw).min(avail.y / ph).max(0.01);
    if ks >= kp {
        let (w, h) = (sw * ks, sh * ks);
        let (ox, oy) = ((avail.x - w) / 2.0, (avail.y - h) / 2.0);
        let t = rect(ox + (w - top.x * ks) / 2.0, oy, top, ks);
        let b = rect(ox + (w - bottom.x * ks) / 2.0, oy + top.y * ks, bottom, ks);
        (t, Some(b))
    } else {
        let (w, h) = (pw * kp, ph * kp);
        let (ox, oy) = ((avail.x - w) / 2.0, (avail.y - h) / 2.0);
        let t = rect(ox, oy + (h - top.y * kp) / 2.0, top, kp);
        let b = rect(ox + top.x * kp, oy + (h - bottom.y * kp) / 2.0, bottom, kp);
        (t, Some(b))
    }
}

// ── encoder thread (fighter side)

pub(crate) struct EncodeJob {
    screen: u8,
    seq: u32,
    w: u32,
    h: u32,
    quality: u8,
    t: u32,
    /// the picture to send is at most this big
    most: (u32, u32),
    rgba: Arc<Vec<u8>>,
}

pub(crate) struct Encoded {
    screen: u8,
    seq: u32,
    w: u16,
    h: u16,
    t: u32,
    jpeg: Vec<u8>,
}

struct EncoderThread {
    tx: SyncSender<EncodeJob>,
    rx: Receiver<Encoded>,
}

impl EncoderThread {
    fn spawn() -> Self {
        let (tx, jobs) = sync_channel::<EncodeJob>(3);
        let (done, rx) = channel::<Encoded>();
        let _ = std::thread::Builder::new().name("blueorb-spectate-enc".into()).spawn(move || {
            while let Ok(job) = jobs.recv() {
                let small = shrink(&job.rgba, (job.w, job.h), job.most);
                let (w, h) = if small.is_some() { job.most } else { (job.w, job.h) };
                if let Some(jpeg) = encode_frame(small.as_deref().unwrap_or(&job.rgba), w, h, job.quality) {
                    let out = Encoded { screen: job.screen, seq: job.seq, w: w as u16, h: h as u16, t: job.t, jpeg };
                    if done.send(out).is_err() {
                        break;
                    }
                }
            }
        });
        Self { tx, rx }
    }
}

// ── decoder thread (viewer side)

struct RxFrame {
    screen: u8,
    w: u16,
    h: u16,
    t: u32,
    jpeg: Vec<u8>,
}

#[derive(Default)]
struct ViewerShared {
    pending: Mutex<[Option<egui::ColorImage>; 2]>,
    latency_ms: AtomicU32,
    decoded: AtomicU64,
}

struct DecoderThread {
    tx: Sender<RxFrame>,
}

impl DecoderThread {
    fn spawn(shared: Arc<ViewerShared>) -> Self {
        let (tx, rx) = channel::<RxFrame>();
        let _ = std::thread::Builder::new().name("blueorb-spectate-dec".into()).spawn(move || {
            while let Ok(first) = rx.recv() {
                // late pictures are dropped: only the newest one per screen is decoded
                let mut latest: [Option<RxFrame>; 2] = [None, None];
                let mut put = |f: RxFrame| {
                    let i = (f.screen & 1) as usize;
                    latest[i] = Some(f);
                };
                put(first);
                while let Ok(more) = rx.try_recv() {
                    put(more);
                }
                for f in latest.into_iter().flatten() {
                    if let Some(img) = decode_frame(f.w, f.h, &f.jpeg) {
                        shared.latency_ms.store(now_ms().wrapping_sub(f.t).min(60_000), Ordering::Relaxed);
                        shared.decoded.fetch_add(1, Ordering::Relaxed);
                        if let Ok(mut p) = shared.pending.lock() {
                            p[(f.screen & 1) as usize] = Some(img);
                        }
                    }
                }
            }
        });
        Self { tx }
    }
}

pub(crate) struct Watching {
    mac: Mac,
    nick: String,
    started: Instant,
    last_frame: Option<Instant>,
    last_seq: [u32; 2],
    /// pictures received (both screens)
    frames: u32,
    ack: u32,
    ack_sent: u32,
    last_ack_at: Instant,
    shared: Arc<ViewerShared>,
    decoder: DecoderThread,
    textures: [Mutex<Option<egui::TextureHandle>>; 2],
    last_jpeg: [Vec<u8>; 2],
    /// shape of the host's top screen
    shape: u8,
    /// B was up since the view opened: pressing it leaves
    armed: bool,
    /// (window start, top pictures, bytes) and the last computed rates
    rx_window: (Instant, u32, u64),
    pub fps: f32,
    pub kbps: f32,
}

/// A player watching my battle.
struct Spectator {
    seen: Instant,
    /// pictures sent and not acknowledged yet: number, bytes, when
    inflight: VecDeque<(u32, usize, Instant)>,
    window: usize,
}

impl Spectator {
    fn new() -> Self {
        Self { seen: Instant::now(), inflight: VecDeque::new(), window: WINDOW_START }
    }

    /// Everything up to `ack` arrived. Returns the round-trip time of the newest one.
    fn acked(&mut self, ack: u32) -> Option<f32> {
        let mut rtt = None;
        while self.inflight.front().is_some_and(|&(seq, ..)| ack.wrapping_sub(seq) < u32::MAX / 2) {
            rtt = self.inflight.pop_front().map(|(_, _, at)| at.elapsed().as_secs_f32() * 1000.0);
        }
        match rtt {
            Some(ms) if ms > RTT_BAD => self.window = (self.window / 2).max(WINDOW_MIN),
            Some(ms) if ms < RTT_GOOD => self.window = (self.window + 8 * 1024).min(WINDOW_MAX),
            _ => {}
        }
        rtt
    }

    fn full(&self) -> bool {
        self.inflight.iter().map(|&(_, bytes, _)| bytes).sum::<usize>() >= self.window
    }
}

/// « Combat complet [Regarder] »
pub(crate) struct WatchCard {
    mac: Mac,
    nick: String,
    at: Instant,
}

pub(crate) struct SpectateState {
    offers: HashMap<Mac, Offer>,
    watching: Option<Watching>,
    card: Option<WatchCard>,
    /// after the view closed: nothing reaches the game until everything held was let go
    swallow: bool,
    spectators: HashMap<Mac, Spectator>,
    /// my shared battle is on (or loading) since / was last seen
    live: Option<Instant>,
    /// twice the console's resolution
    double: bool,
    /// 0 = nothing to spare, 1 = the console's own resolution, 2 = and half as many pictures (until the battle is over)
    saving: u8,
    /// frames of my game in the current second, and how many seconds in a row it was slow
    game_frames: (u32, u8),
    /// time the last captures took, average (ms)
    pub capture_ms: f32,
    enc: Option<EncoderThread>,
    quality: QualityController,
    last_capture: Instant,
    last_bottom: Instant,
    last_top_hash: Option<(u64, Instant)>,
    last_bottom_hash: Option<(u64, Instant)>,
    seq: u32,
    announced: Option<BattleKind>,
    last_announce: Instant,
    last_request: Instant,
    pub kind: BattleKind,
    pub frames_sent: u64,
    pub bytes_sent: u64,
    pub frames_dropped: u64,
    pub frames_received: u64,
    pub rtt_ms: f32,
    out_window: (Instant, u64, u64),
    pub out_fps: f32,
    pub out_kbps: f32,
}

impl SpectateState {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            offers: HashMap::new(),
            watching: None,
            card: None,
            swallow: false,
            spectators: HashMap::new(),
            live: None,
            double: true,
            saving: 0,
            game_frames: (0, 0),
            capture_ms: 0.0,
            enc: None,
            quality: QualityController::new(),
            last_capture: now - Duration::from_secs(1),
            last_bottom: now - Duration::from_secs(1),
            last_top_hash: None,
            last_bottom_hash: None,
            seq: 0,
            announced: None,
            last_announce: now - HEARTBEAT,
            last_request: now - HEARTBEAT,
            kind: BattleKind::Unknown,
            frames_sent: 0,
            bytes_sent: 0,
            frames_dropped: 0,
            frames_received: 0,
            rtt_ms: 0.0,
            out_window: (now, 0, 0),
            out_fps: 0.0,
            out_kbps: 0.0,
        }
    }

    pub fn reset_game(&mut self) {
        self.spectators.clear();
        self.announced = None;
        self.live = None;
        self.watching = None;
        self.card = None;
        self.kind = BattleKind::Unknown;
    }

    pub fn is_watching(&self) -> bool {
        self.watching.is_some()
    }

    pub fn spectator_count(&self) -> usize {
        self.spectators.len()
    }

    /// Pictures sent but not yet acknowledged by the slowest viewer (a full window counts as slow).
    fn lag(&self) -> u32 {
        self.spectators.values().map(|s| if s.full() { SLOW_LAG.max(s.inflight.len() as u32) } else { s.inflight.len() as u32 }).max().unwrap_or(0)
    }

    /// The card to show: « Combat complet » and whose battle it is.
    pub(super) fn card(&self) -> Option<(Mac, &str)> {
        self.card.as_ref().filter(|c| c.at.elapsed() < CARD_TTL && self.watching.is_none()).map(|c| (c.mac, c.nick.as_str()))
    }

    /// The next pop-up to show (not dismissed, fresh).
    fn next_offer(&self) -> Option<(Mac, &Offer)> {
        self.offers
            .iter()
            .filter(|(_, o)| !o.dismissed && o.last_info.elapsed() < OFFER_TIMEOUT)
            .min_by_key(|(_, o)| o.nick.clone())
            .map(|(m, o)| (*m, o))
    }
}

impl CoopRuntime {
    /// Wild / trainer for the running local battle, from the `field::EventBattleCall` found by the
    /// shared battle detection (`SampledWorld::battle_event`). The last known kind is kept while the
    /// event is momentarily not found.
    pub(crate) fn spectate_battle_kind(&mut self, mem: &mut Memory, in_battle: bool, ev: Option<u32>) -> BattleKind {
        let s = &mut self.spectate;
        if !in_battle {
            s.kind = BattleKind::Unknown;
            return BattleKind::Unknown;
        }
        if let Some(ev) = ev {
            s.kind = read_battle_kind(mem, ev);
        }
        s.kind
    }
}

/// Trainer or wild, from the `EventBattleCall` object `ev` (same layout as the ally battle code).
/// Trainer = `social::event_is_trainer`. Terrain (wild only): `+0x38` byte 2 and `+0x60` -> grass 1/2
/// (Route 110 and Route 101), fishing 0x0C/4. VERIFIED live: wild grass, wild fishing, Sweet Scent
/// horde (+0x30 = 0x400, the other bits are encounter flags) and Youngster Calvin.
pub(crate) fn read_battle_kind(mem: &mut Memory, ev: u32) -> BattleKind {
    if super::social::event_is_trainer(mem, ev) {
        return BattleKind::Trainer;
    }
    let terrain = super::read_u32(mem, ev + 0x38).map(|v| (v >> 16) as u8);
    match (terrain, super::read_u32(mem, ev + 0x60)) {
        (Some(1), Some(2)) => BattleKind::WildGrass,
        (Some(0x0C), Some(4)) => BattleKind::WildWater,
        _ => BattleKind::Wild,
    }
}

// ───────────────────────────── runtime ─────────────────────────────

impl CoopRuntime {
    /// Handles `BattleInfo` / `SpectateRequest` / `SpectateFrame` received from the room.
    pub(crate) fn spectate_event(&mut self, from: Mac, event: CoopEvent, conn: &Connection) {
        let me = conn.mac();
        match event {
            CoopEvent::BattleInfo { active, kind } => {
                if active && !SPECTATE_ENABLED {
                    // the general pop-up is off
                } else if active {
                    let nick = conn
                        .members()
                        .into_iter()
                        .find(|m| m.mac == from)
                        .map(|m| m.nickname)
                        .unwrap_or_else(|| "Partenaire".to_owned());
                    let kind = BattleKind::from_code(kind);
                    let dismissed = self.spectate.offers.get(&from).is_some_and(|o| o.dismissed);
                    self.spectate
                        .offers
                        .insert(from, Offer { nick, kind, last_info: Instant::now(), dismissed });
                } else {
                    self.spectate.offers.remove(&from);
                    self.spectate.card.take_if(|c| c.mac == from);
                    self.close_watch_if(from, "Le combat est terminé.");
                }
            }
            CoopEvent::SpectateRequest { to, start, ack } if to == me => {
                // (only the battle whose card offers it: `live` is never set for another one)
                if start && self.spectate.live.is_some() {
                    let s = &mut self.spectate;
                    if s.spectators.len() < MAX_SPECTATORS || s.spectators.contains_key(&from) {
                        if !s.spectators.contains_key(&from) {
                            // first pictures right away
                            s.last_top_hash = None;
                            s.last_bottom_hash = None;
                        }
                        let entry = s.spectators.entry(from).or_insert_with(Spectator::new);
                        entry.seen = Instant::now();
                        if let Some(rtt) = entry.acked(ack) {
                            s.rtt_ms = if s.rtt_ms == 0.0 { rtt } else { s.rtt_ms * 0.8 + rtt * 0.2 };
                        }
                    }
                } else if start {
                    conn.send_coop(CoopEvent::SpectateFrame { to: from, seq: 0, screen: 0, w: 0, h: 0, t: 0, jpeg: Vec::new() });
                } else {
                    self.spectate.spectators.remove(&from);
                }
            }
            CoopEvent::SpectateFrame { to, seq, screen, w, h, t, jpeg } if to == me => {
                if w == 0 {
                    self.close_watch_if(from, "Le combat est terminé.");
                    return;
                }
                let Some(watch) = self.spectate.watching.as_mut().filter(|x| x.mac == from) else { return };
                let i = (screen & 1) as usize;
                if watch.last_seq[i] != 0 && seq.wrapping_sub(watch.last_seq[i]) >= u32::MAX / 2 {
                    return; // older than what we already have
                }
                watch.last_seq[i] = seq;
                if seq.wrapping_sub(watch.ack) < u32::MAX / 2 {
                    watch.ack = seq;
                }
                watch.last_frame = Some(Instant::now());
                watch.frames += 1;
                watch.rx_window.2 += jpeg.len() as u64;
                if i == 0 {
                    watch.rx_window.1 += 1;
                }
                if watch.rx_window.0.elapsed() >= Duration::from_secs(1) {
                    let secs = watch.rx_window.0.elapsed().as_secs_f32();
                    watch.fps = watch.rx_window.1 as f32 / secs;
                    watch.kbps = watch.rx_window.2 as f32 / 1024.0 / secs;
                    watch.rx_window = (Instant::now(), 0, 0);
                }
                if i == 0 {
                    watch.shape = (screen >> 1).min(TOP_WIDTHS.len() as u8 - 1);
                }
                watch.last_jpeg[i] = jpeg.clone();
                let _ = watch.decoder.tx.send(RxFrame { screen, w, h, t, jpeg });
                self.spectate.frames_received += 1;
            }
            _ => {}
        }
    }

    fn close_watch_if(&mut self, mac: Mac, why: &str) {
        if self.spectate.watching.as_ref().is_some_and(|w| w.mac == mac) {
            self.spectate.watching = None;
            self.set_banner(why);
        }
    }

    pub fn watching(&self) -> bool {
        self.spectate.is_watching()
    }

    /// The shared battle of `mac` already has its two fighters: offer to watch it.
    pub(super) fn spectate_offer_card(&mut self, mac: Mac, nick: String) {
        self.spectate.card = Some(WatchCard { mac, nick, at: Instant::now() });
    }

    /// Every step of the program, even while the game is stopped by a message: no room, nothing to watch.
    pub(crate) fn spectate_poll(&mut self, room: Option<&Connection>) {
        if room.is_none() {
            self.spectate.watching = None;
            self.spectate.card = None;
        }
    }

    /// The buttons on their way to the game: none while the player watches a battle (B leaves the view), nor what is still held
    /// just after.
    pub fn spectate_input(&mut self, input: InputState, room: Option<&Connection>) -> InputState {
        if let Some(w) = self.spectate.watching.as_mut() {
            self.spectate.swallow = true;
            if !input.buttons.contains(PadState::B) {
                w.armed = true;
            } else if w.armed {
                self.spectate_action(SpectateAction::Stop, room);
            }
            return InputState::default();
        }
        if self.spectate.swallow {
            self.spectate.swallow = !input.buttons.is_empty() || input.touch.is_some();
            return InputState::default();
        }
        input
    }

    /// Applies a click from the pop-up / the spectator window.
    pub(crate) fn spectate_action(&mut self, action: SpectateAction, room: Option<&Connection>) {
        match action {
            SpectateAction::Dismiss(mac) => {
                if let Some(o) = self.spectate.offers.get_mut(&mac) {
                    o.dismissed = true;
                }
            }
            SpectateAction::Watch(mac) => {
                let Some(conn) = room else { return };
                let nick = self
                    .spectate
                    .offers
                    .get(&mac)
                    .map(|o| o.nick.clone())
                    .or_else(|| self.spectate.card.take().filter(|c| c.mac == mac).map(|c| c.nick))
                    .unwrap_or_else(|| "Partenaire".to_owned());
                if let Some(old) = self.spectate.watching.take() {
                    if old.mac != mac {
                        conn.send_coop(CoopEvent::SpectateRequest { to: old.mac, start: false, ack: 0 });
                    }
                }
                conn.send_coop(CoopEvent::SpectateRequest { to: mac, start: true, ack: 0 });
                self.spectate.last_request = Instant::now();
                let shared = Arc::new(ViewerShared::default());
                let now = Instant::now();
                self.spectate.watching = Some(Watching {
                    mac,
                    nick,
                    started: now,
                    last_frame: None,
                    last_seq: [0; 2],
                    frames: 0,
                    ack: 0,
                    ack_sent: 0,
                    last_ack_at: now,
                    decoder: DecoderThread::spawn(shared.clone()),
                    shared,
                    textures: [Mutex::new(None), Mutex::new(None)],
                    last_jpeg: [Vec::new(), Vec::new()],
                    shape: 0,
                    armed: false,
                    rx_window: (now, 0, 0),
                    fps: 0.0,
                    kbps: 0.0,
                });
            }
            SpectateAction::Stop => {
                if let Some(w) = self.spectate.watching.take() {
                    if let Some(conn) = room {
                        conn.send_coop(CoopEvent::SpectateRequest { to: w.mac, start: false, ack: 0 });
                    }
                }
            }
        }
    }

    /// Per-frame bookkeeping: announces the local battle, stops streaming when it ends, keeps the
    /// viewer side alive (acks) and expires stale pop-ups. `in_battle`/`kind` describe the LOCAL player.
    pub(crate) fn spectate_tick(&mut self, room: Option<&Connection>, in_battle: bool, kind: BattleKind) {
        let Some(conn) = room else {
            self.spectate.offers.clear();
            self.spectate_poll(None);
            self.spectate.spectators.clear();
            self.spectate.announced = None;
            self.spectate.live = None;
            self.spectate.enc = None;
            return;
        };
        self.spectate.kind = kind;
        if in_battle {
            self.spectate.card = None; // busy with my own battle
        }

        // fighter side
        let now_live = (SPECTATE_ENABLED && in_battle) || self.battle2_shown(conn, in_battle);
        if now_live {
            self.spectate.live = Some(Instant::now());
        }
        if now_live || self.spectate.live.is_some_and(|at| at.elapsed() < END_GRACE) {
            let stale = self.spectate.last_announce.elapsed() >= HEARTBEAT;
            if SPECTATE_ENABLED && (self.spectate.announced != Some(kind) || stale) {
                conn.send_coop(CoopEvent::BattleInfo { active: true, kind: kind.code() });
                self.spectate.last_announce = Instant::now();
            }
            self.spectate.announced = Some(kind);
            self.spectate.spectators.retain(|_, s| s.seen.elapsed() < STREAMER_TIMEOUT);
        } else {
            self.spectate.live = None;
            self.spectate.saving = 0;
            if self.spectate.announced.take().is_some() {
                conn.send_coop(CoopEvent::BattleInfo { active: false, kind: 0 });
            }
            for (mac, _) in self.spectate.spectators.drain() {
                conn.send_coop(CoopEvent::SpectateFrame { to: mac, seq: 0, screen: 0, w: 0, h: 0, t: 0, jpeg: Vec::new() });
            }
            self.spectate.enc = None;
        }
        if self.spectate.spectators.is_empty() {
            self.spectate.enc = None;
        }

        // viewer side: acks (lag measure for the fighter) + keep-alive
        if let Some(w) = self.spectate.watching.as_mut() {
            let mac = w.mac;
            let due_ack = w.ack != w.ack_sent && w.last_ack_at.elapsed() >= ACK_INTERVAL;
            if due_ack || self.spectate.last_request.elapsed() >= HEARTBEAT {
                conn.send_coop(CoopEvent::SpectateRequest { to: mac, start: true, ack: w.ack });
                w.ack_sent = w.ack;
                w.last_ack_at = Instant::now();
                self.spectate.last_request = Instant::now();
            }
            let silent = w.last_frame.map_or(w.started.elapsed() >= FIRST_FRAME_TIMEOUT, |at| at.elapsed() >= VIEWER_TIMEOUT);
            let gone = !conn.members().iter().any(|m| m.mac == mac);
            if gone || silent {
                self.spectate.watching = None;
                self.set_banner("Le combat n'est plus diffusé.");
            }
        }
        self.spectate.card.take_if(|c| c.at.elapsed() >= CARD_TTL || !conn.members().iter().any(|m| m.mac == c.mac));
        self.spectate.offers.retain(|_, o| o.last_info.elapsed() < OFFER_TIMEOUT * 3);
    }

    /// Streams the fighter's screens to the viewers, only when somebody watches and a battle runs.
    /// `screen(0, sharp)` = top, `screen(1, sharp)` = bottom, as big as the game draws them when `sharp`, else as the console
    /// does (cheaper); NOT called when nobody watches.
    /// Shrinking and JPEG encoding run on their own thread.
    pub(crate) fn spectate_capture(&mut self, room: Option<&Connection>, screen: &mut dyn FnMut(u8, bool) -> Picture) {
        let Some(conn) = room else { return };
        let s = &mut self.spectate;

        // 1. ship what the encoder finished
        if let Some(enc) = &s.enc {
            while let Ok(e) = enc.rx.try_recv() {
                let bytes = e.jpeg.len();
                for (to, viewer) in s.spectators.iter_mut() {
                    if viewer.full() {
                        s.frames_dropped += 1; // this one is behind: not queued, a later picture will do
                        continue;
                    }
                    viewer.inflight.push_back((e.seq, bytes, Instant::now()));
                    conn.send_coop(CoopEvent::SpectateFrame { to: *to, seq: e.seq, screen: e.screen, w: e.w, h: e.h, t: e.t, jpeg: e.jpeg.clone() });
                    s.frames_sent += 1;
                    s.bytes_sent += bytes as u64;
                    s.out_window.1 += 1;
                    s.out_window.2 += bytes as u64;
                }
            }
        }
        if s.out_window.0.elapsed() >= Duration::from_secs(1) {
            let secs = s.out_window.0.elapsed().as_secs_f32();
            s.out_fps = s.out_window.1 as f32 / secs;
            s.out_kbps = s.out_window.2 as f32 / 1024.0 / secs;
            s.out_window = (Instant::now(), 0, 0);
            let slow = !s.spectators.is_empty() && (s.game_frames.0 as f32) < HOST_FPS * secs;
            s.game_frames = (0, if slow { s.game_frames.1 + 1 } else { 0 });
            if s.game_frames.1 >= 3 && s.saving < 2 {
                s.saving += 1;
                s.game_frames.1 = 0;
                log::info!("spectate: my game is slowed down, cheaper pictures (level {})", s.saving);
            }
        }
        s.game_frames.0 += 1;

        // 2. capture
        if s.spectators.is_empty() || s.announced.is_none() {
            return;
        }
        // one screen a frame at most: reading one waits for the GPU
        let top = s.last_capture.elapsed() >= STREAM_INTERVAL * if s.saving == 2 { 2 } else { 1 };
        if !top && s.last_bottom.elapsed() < BOTTOM_INTERVAL {
            return;
        }
        let started = Instant::now();
        *if top { &mut s.last_capture } else { &mut s.last_bottom } = started;
        if s.spectators.values().all(Spectator::full) {
            s.quality.update(s.lag());
            s.frames_dropped += 1;
            return;
        }
        if top {
            s.quality.update(s.lag());
        }
        let q = s.quality.quality;
        s.double = s.saving == 0 && q >= if s.double { Q_NATIVE } else { Q_DOUBLE };
        // in halves of the console's resolution: twice for one viewer, one and a half for more (each has its own copy sent)
        let halves = match (s.double, s.spectators.len()) {
            (false, _) => 2,
            (true, 1) => 4,
            _ => 3,
        };
        let (rgba, w, h) = screen(!top as u8, s.double);
        let hash = picture_hash(&rgba);
        // (a bigger picture stands a lower quality, and must not take the fighters' connection)
        let q = q.saturating_sub((halves as u8 - 2) * 7);
        let (size, quality) = if top { (TOP_SIZE, q.max(Q_MIN)) } else { (BOTTOM_SIZE, q.saturating_sub(10).max(Q_MIN)) };
        let last = if top { &mut s.last_top_hash } else { &mut s.last_bottom_hash };
        let mut job = None;
        if last.is_none_or(|(h, at)| h != hash || at.elapsed() >= STATIC_RESEND) {
            *last = Some((hash, started));
            s.seq = s.seq.wrapping_add(1);
            let most = (size.0 * halves / 2, size.1 * halves / 2);
            job = Some(EncodeJob { screen: if top { top_shape() << 1 } else { 1 }, seq: s.seq, w, h, quality, t: now_ms(), most, rgba });
        }
        s.capture_ms = s.capture_ms * 0.9 + started.elapsed().as_secs_f32() * 100.0;
        let enc = s.enc.get_or_insert_with(EncoderThread::spawn);
        let (mut dropped, mut dead) = (0u64, false);
        if let Some(job) = job {
            match enc.tx.try_send(job) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => dropped += 1, // encoder busy: drop, never queue
                Err(TrySendError::Disconnected(_)) => dead = true,
            }
        }
        s.frames_dropped += dropped;
        if dead {
            s.enc = None;
        }
    }

    /// Text status for the automation harness / diagnostics.
    pub fn spectate_status(&self) -> String {
        let s = &self.spectate;
        let (fps, kbps, lat) = s
            .watching
            .as_ref()
            .map(|w| (w.fps, w.kbps, w.shared.latency_ms.load(Ordering::Relaxed)))
            .unwrap_or((0.0, 0.0, 0));
        format!(
            "spec(card={} offers={} watching={} spectators={} sent={} bytes={} dropped={} q={} out={:.1}fps/{:.0}KBs cap={:.1}ms x{} save={} rtt={:.0}ms recv={} in={:.1}fps/{:.0}KBs lat={}ms)",
            s.card().is_some(),
            s.offers.len(),
            s.watching.is_some(),
            s.spectators.len(),
            s.frames_sent,
            s.bytes_sent,
            s.frames_dropped,
            s.quality.quality,
            s.out_fps,
            s.out_kbps,
            s.capture_ms,
            if s.double { 2 } else { 1 },
            s.saving,
            s.rtt_ms,
            s.frames_received,
            fps,
            kbps,
            lat
        )
    }

    /// Harness helper: writes the last received picture of `screen` (the JPEG as it travelled).
    pub fn spectate_dump(&self, path: &str) -> Result<(), String> {
        let w = self.spectate.watching.as_ref().ok_or("not watching")?;
        let (top, bottom) = (&w.last_jpeg[0], &w.last_jpeg[1]);
        if top.is_empty() {
            return Err("no frame yet".into());
        }
        std::fs::write(path, top).map_err(|e| e.to_string())?;
        if !bottom.is_empty() {
            let _ = std::fs::write(format!("{path}.bottom.jpg"), bottom);
        }
        Ok(())
    }

    /// Test / harness helper: the local player asks to watch the first offer.
    pub fn spectate_watch_first_offer(&mut self, room: Option<&Connection>) {
        if let Some((mac, _)) = self.spectate.next_offer().map(|(m, o)| (m, o.clone())) {
            self.spectate_action(SpectateAction::Watch(mac), room);
        }
    }
}

// ───────────────────────────── UI ─────────────────────────────

fn paint_screens(painter: &egui::Painter, area: egui::Rect, w: &Watching) {
    let tex = |i: usize| w.textures[i].lock().ok().and_then(|t| t.as_ref().map(|t| t.id()));
    let (top, bottom) = (tex(0), tex(1));
    let Some(tid) = top else { return };
    // the shapes of the screens, whatever the size of the pictures
    let top_size = Vec2::new(TOP_WIDTHS[w.shape as usize], TOP_SIZE.1 as f32);
    let (tr, br) = layout_screens(area.size(), top_size, bottom.map(|_| Vec2::new(BOTTOM_SIZE.0 as f32, BOTTOM_SIZE.1 as f32)));
    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    painter.image(tid, tr.translate(area.min.to_vec2()), uv, Color32::WHITE);
    if let (Some(br), Some(bid)) = (br, bottom) {
        painter.image(bid, br.translate(area.min.to_vec2()), uv, Color32::WHITE);
    }
}

/// The battle being watched, over the whole window (an overlay: the player's own game keeps running underneath), and the
/// general pop-up (off).
pub(crate) fn draw_spectate(ctx: &egui::Context, settings: &Settings, coop: &CoopRuntime) -> Vec<Action> {
    let mut actions = Vec::new();
    let s = &coop.spectate;
    if let Some(w) = &s.watching {
        let imgs = w.shared.pending.lock().map(|mut p| [p[0].take(), p[1].take()]).unwrap_or([None, None]);
        for (i, img) in imgs.into_iter().enumerate() {
            if let (Some(img), Ok(mut tex)) = (img, w.textures[i].lock()) {
                match tex.as_mut() {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => *tex = Some(ctx.load_texture(format!("blueorb_spectate_{i}"), img, egui::TextureOptions::LINEAR)),
                }
            }
        }
        const BAR: f32 = 30.0;
        let screen = ctx.content_rect();
        let area = egui::Area::new(egui::Id::new("blueorb_spectate_view")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            // it takes the clicks: none goes through to the game
            let (_, painter) = ui.allocate_painter(screen.size(), egui::Sense::click_and_drag());
            painter.rect_filled(screen, CornerRadius::ZERO, Color32::BLACK);
            let mut view = screen;
            view.min.y += BAR;
            paint_screens(&painter, view, w);
            if w.frames == 0 {
                let grey = Color32::from_rgb(170, 190, 220);
                painter.text(view.center(), Align2::CENTER_CENTER, "Connexion au combat…", egui::FontId::proportional(14.0), grey);
            }
            let bar = egui::Rect::from_min_size(screen.min, Vec2::new(screen.width(), BAR)).shrink2(Vec2::new(8.0, 3.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
                ui.spacing_mut().button_padding = Vec2::new(8.0, 2.0);
                ui.spacing_mut().interact_size.y = 20.0;
                if ui.button(RichText::new("Quitter (Échap ou B)").size(12.0).strong()).clicked() {
                    actions.push(Action::Coop(super::CoopAction::Spectate(SpectateAction::Stop)));
                }
                if ui.button(RichText::new("Plein écran").size(12.0)).clicked() {
                    actions.push(Action::Fullscreen);
                }
                let still = w.last_frame.is_some_and(|t| t.elapsed() > Duration::from_millis(2500));
                let text = if still { format!("Combat de {} · image figée…", w.nick) } else { format!("Combat de {} · en direct", w.nick) };
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(text).size(12.5).color(Color32::from_rgb(214, 226, 244))).truncate());
                });
            });
        });
        ctx.move_to_top(area.response.layer_id);
        ctx.request_repaint_after(Duration::from_millis(16));
        return actions;
    }
    if !SPECTATE_ENABLED {
        return actions;
    }

    // ── pop-up: queued while the local player is fighting or in a cutscene
    let busy = coop.last_sample.as_ref().is_some_and(|w| w.presence.in_battle) || coop.local_in_cutscene;
    if settings.coop_spectate_popup && !busy {
        if let Some((mac, offer)) = s.next_offer() {
            egui::Area::new(egui::Id::new("blueorb_spectate_popup"))
                .order(egui::Order::Foreground)
                .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 16.0))
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(Color32::from_rgba_unmultiplied(12, 20, 36, 240))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(255, 170, 84)))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_max_width((ctx.content_rect().width() - 60.0).clamp(160.0, 560.0));
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("⚔").size(18.0).color(Color32::from_rgb(255, 170, 84)));
                                ui.label(
                                    RichText::new(offer.kind.popup_text(&offer.nick))
                                        .size(13.5)
                                        .strong()
                                        .color(Color32::WHITE),
                                );
                                if ui
                                    .add(egui::Button::new(RichText::new("Regarder").strong()).fill(Color32::from_rgb(28, 120, 78)))
                                    .clicked()
                                {
                                    actions.push(Action::Coop(super::CoopAction::Spectate(SpectateAction::Watch(mac))));
                                }
                                if ui.button("Ignorer").clicked() {
                                    actions.push(Action::Coop(super::CoopAction::Spectate(SpectateAction::Dismiss(mac))));
                                }
                            });
                        });
                });
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32, shift: u32) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&[((x + shift) * 255 / w) as u8, (y * 255 / h) as u8, (((x + shift) ^ y) & 0xFF) as u8, 255]);
            }
        }
        v
    }

    fn top(shift: u32) -> Picture {
        (Arc::new(gradient(400, 240, shift)), 400, 240)
    }
    fn bottom(shift: u32) -> Picture {
        (Arc::new(gradient(320, 240, shift)), 320, 240)
    }

    #[test]
    fn big_pictures_are_shrunk_to_twice_the_console() {
        let big = gradient(2000, 1200, 0);
        let small = shrink(&big, (2000, 1200), (800, 480)).unwrap();
        assert_eq!(small.len(), 800 * 480 * 4);
        let (a, b) = (&big[(600 * 2000 + 1000) * 4..], &small[(240 * 800 + 400) * 4..]);
        assert!((a[0] as i32 - b[0] as i32).abs() < 3 && (a[1] as i32 - b[1] as i32).abs() < 3);
        assert!(shrink(&gradient(400, 240, 0), (400, 240), (800, 480)).is_none(), "never blown up");
        let mut other = big.clone();
        other[1200 * 2000 * 2..][..2000 * 4 * 40].fill(0);
        assert_ne!(picture_hash(&big), picture_hash(&other));
    }

    #[test]
    fn a_slow_viewer_has_a_small_window() {
        let mut v = Spectator::new();
        let old = Instant::now() - Duration::from_millis(900);
        for seq in 1..=4 {
            v.inflight.push_back((seq, 40 * 1024, old));
        }
        assert!(v.full());
        assert!(v.acked(2).is_some_and(|ms| ms > RTT_BAD));
        assert_eq!((v.inflight.len(), v.window), (2, WINDOW_START / 2));
        assert!(v.full());
        v.acked(4);
        assert!(v.inflight.is_empty() && !v.full() && v.window == WINDOW_MIN);
        assert!(v.acked(4).is_none());
        // quick acks give it back
        v.inflight.push_back((5, 1000, Instant::now()));
        v.acked(5);
        assert!(v.window > WINDOW_MIN);
    }

    #[test]
    fn nothing_pressed_reaches_the_game_while_watching() {
        let (_server, _alice, bob_conn) = pair("spectate4");
        let mut bob = CoopRuntime::new();
        let press = |b: PadState| InputState { buttons: b, touch: Some((3, 4)), ..Default::default() };
        assert_eq!(bob.spectate_input(press(PadState::A), None).buttons, PadState::A);
        bob.spectate_action(SpectateAction::Watch(_alice.mac()), Some(&bob_conn));
        // B still held from before does not leave
        for b in [PadState::B, PadState::A, PadState::START | PadState::UP] {
            let out = bob.spectate_input(press(b), Some(&bob_conn));
            assert!(out.buttons.is_empty() && out.touch.is_none() && bob.spectate.is_watching());
        }
        assert!(bob.spectate_input(press(PadState::B), Some(&bob_conn)).buttons.is_empty());
        assert!(!bob.spectate.is_watching(), "B leaves");
        assert!(bob.spectate_input(press(PadState::B), None).buttons.is_empty(), "and is not given to the game");
        bob.spectate_input(InputState::default(), None);
        assert_eq!(bob.spectate_input(press(PadState::A), None).buttons, PadState::A);
    }

    #[test]
    fn the_card_goes_with_the_battle_or_the_room() {
        let (_server, alice_conn, bob_conn) = pair("spectate5");
        let mut bob = CoopRuntime::new();
        bob.spectate_offer_card(alice_conn.mac(), "Alice".into());
        bob.spectate_tick(Some(&bob_conn), false, BattleKind::Unknown);
        assert_eq!(bob.spectate.card().map(|c| c.1), Some("Alice"));
        bob.spectate_event(alice_conn.mac(), CoopEvent::BattleInfo { active: false, kind: 0 }, &bob_conn);
        assert!(bob.spectate.card().is_none());
        bob.spectate_offer_card(alice_conn.mac(), "Alice".into());
        bob.spectate_poll(None);
        assert!(bob.spectate.card().is_none());
    }

    #[test]
    fn battle_kind_codes_and_texts() {
        for k in [BattleKind::Unknown, BattleKind::Wild, BattleKind::Trainer, BattleKind::WildGrass, BattleKind::WildWater] {
            assert_eq!(BattleKind::from_code(k.code()), k);
        }
        assert_eq!(BattleKind::from_code(200), BattleKind::Unknown);
        assert_eq!(BattleKind::Wild.popup_text("Alice"), "Alice est en combat sauvage");
        assert_eq!(BattleKind::Trainer.popup_text("Alice"), "Alice affronte un dresseur");
        assert_eq!(BattleKind::Unknown.popup_text("Alice"), "Alice est en combat");
        assert_eq!(BattleKind::WildGrass.popup_text("Alice"), "Alice est en combat dans les hautes herbes");
    }

    #[test]
    fn full_resolution_frames_roundtrip_under_the_room_limit() {
        let top = gradient(400, 240, 0);
        for q in [Q_MIN, Q_START, Q_MAX] {
            let jpeg = encode_frame(&top, 400, 240, q).unwrap();
            assert!(jpeg.len() <= MAX_JPEG_BYTES, "q{q}: {}", jpeg.len());
            let img = decode_frame(400, 240, &jpeg).unwrap();
            assert_eq!(img.size, [400, 240]);
            let px = img.pixels[120 * 400 + 200];
            let s = (120 * 400 + 200) * 4;
            assert!((px.r() as i32 - top[s] as i32).abs() < 30 && (px.g() as i32 - top[s + 1] as i32).abs() < 30);
        }
        let bottom = gradient(320, 240, 0);
        let jpeg = encode_frame(&bottom, 320, 240, Q_START).unwrap();
        assert_eq!(decode_frame(320, 240, &jpeg).unwrap().size, [320, 240]);
    }

    #[test]
    fn noisy_frames_are_recompressed_to_fit() {
        // white noise is the worst case for JPEG
        let mut seed = 1u32;
        let noise: Vec<u8> = (0..400 * 240 * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 24) as u8
            })
            .collect();
        // either it fits after recompression, or it is refused (dropped), never oversized
        if let Some(jpeg) = encode_frame(&noise, 400, 240, 95) {
            assert!(jpeg.len() <= MAX_JPEG_BYTES);
        }
    }

    #[test]
    fn decode_rejects_garbage_and_wrong_sizes() {
        assert!(decode_frame(400, 240, &[]).is_none());
        assert!(decode_frame(0, 0, &[1, 2, 3]).is_none());
        assert!(decode_frame(400, 240, &[0xFF, 0xD8, 1, 2, 3]).is_none());
        assert!(decode_frame(400, 240, &vec![0u8; MAX_JPEG_BYTES + 1]).is_none());
        let jpeg = encode_frame(&gradient(400, 240, 0), 400, 240, Q_START).unwrap();
        assert!(decode_frame(401, 240, &jpeg).is_none());
        assert!(decode_frame(4000, 4000, &jpeg).is_none());
    }

    #[test]
    fn encode_rejects_short_buffers() {
        assert!(encode_frame(&[0u8; 100], 400, 240, 70).is_none());
        assert!(encode_frame(&[], 0, 0, 70).is_none());
    }

    #[test]
    fn picture_hash_sees_changes() {
        let a = gradient(400, 240, 0);
        let mut b = a.clone();
        assert_eq!(picture_hash(&a), picture_hash(&b));
        b[16 * 1000 + 3] ^= 0x40; // inside a sampled word
        assert_ne!(picture_hash(&a), picture_hash(&b));
        assert_ne!(picture_hash(&a), picture_hash(&gradient(400, 240, 5)));
    }

    #[test]
    fn quality_adapts_to_lag_and_stays_in_bounds() {
        let mut q = QualityController::new();
        for _ in 0..100 {
            q.update(0);
        }
        assert_eq!(q.quality, Q_MAX);
        q.update(SLOW_LAG);
        assert!(q.quality < Q_MAX);
        for _ in 0..100 {
            q.update(SLOW_LAG + 3);
        }
        assert_eq!(q.quality, Q_MIN);
        let before = q.quality;
        q.update(2); // in between: unchanged
        assert_eq!(q.quality, before);
    }

    #[test]
    fn layout_picks_stacked_or_side_by_side_and_stays_inside() {
        let top = Vec2::new(400.0, 240.0);
        let bottom = Some(Vec2::new(320.0, 240.0));
        // tall window: stacked, top above bottom
        let (t, b) = layout_screens(Vec2::new(400.0, 480.0), top, bottom);
        let b = b.unwrap();
        assert!((t.width() - 400.0).abs() < 0.5 && t.bottom() <= b.top() + 0.5);
        // very wide window: side by side
        let (t, b) = layout_screens(Vec2::new(1440.0, 480.0), top, bottom);
        let b = b.unwrap();
        assert!(t.right() <= b.left() + 0.5);
        assert!((t.width() - 800.0).abs() < 1.0, "{}", t.width());
        // never outside the area, never overlapping
        for (w, h) in [(300.0, 300.0), (1920.0, 1080.0), (640.0, 900.0), (2000.0, 200.0)] {
            let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(w, h)).expand(0.6);
            let (t, b) = layout_screens(Vec2::new(w, h), top, bottom);
            let b = b.unwrap();
            assert!(area.contains_rect(t) && area.contains_rect(b));
            assert!(!t.shrink(0.6).intersects(b.shrink(0.6)));
        }
        // no touch screen yet: top only, centred
        let (t, b) = layout_screens(Vec2::new(800.0, 480.0), top, None);
        assert!(b.is_none() && (t.width() - 800.0).abs() < 0.5);
    }

    // ── protocol over a real room

    fn pump_until(mut f: impl FnMut() -> bool) -> bool {
        for _ in 0..600 {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn pair(name: &str) -> (zakuro_core::room::Server, Connection, Connection) {
        use zakuro_core::room::Server;
        let server = Server::start(0, name, "", 4).unwrap();
        let address = format!("127.0.0.1:{}", server.port());
        let a = Connection::join(&address, "Alice", "").unwrap();
        let b = Connection::join(&address, "Bob", "").unwrap();
        assert!(pump_until(|| a.members().len() == 2 && b.members().len() == 2));
        (server, a, b)
    }

    fn pump(rt: &mut CoopRuntime, conn: &Connection) {
        for (from, ev) in conn.drain_coop() {
            rt.spectate_event(from, ev, conn);
        }
    }

    #[test]
    fn viewer_and_fighter_exchange_both_screens_over_a_room() {
        let (_server, alice_conn, bob_conn) = pair("spectate");
        let mut alice = CoopRuntime::new();
        let mut bob = CoopRuntime::new();
        alice.last_sample = Some(fake_world(true));
        bob.last_sample = Some(fake_world(false));

        alice.spectate_tick(Some(&alice_conn), true, BattleKind::WildGrass);
        assert!(pump_until(|| {
            pump(&mut bob, &bob_conn);
            bob.spectate.next_offer().is_some()
        }));
        let (mac, offer) = bob.spectate.next_offer().map(|(m, o)| (m, o.clone())).unwrap();
        assert_eq!(mac, alice_conn.mac());
        assert_eq!(offer.kind.popup_text(&offer.nick), "Alice est en combat dans les hautes herbes");

        // nobody watches: the screens must not even be read
        let reads = std::cell::Cell::new(0);
        let mut source = |s: u8, _: bool| {
            reads.set(reads.get() + 1);
            if s == 0 { top(0) } else { bottom(3) }
        };
        alice.spectate_capture(Some(&alice_conn), &mut source);
        assert_eq!(reads.get(), 0);

        bob.spectate_action(SpectateAction::Watch(mac), Some(&bob_conn));
        assert!(pump_until(|| {
            pump(&mut alice, &alice_conn);
            alice.spectate.spectator_count() == 1
        }));
        // run the fighter a while (a moving picture) and the viewer's tick for acks
        let start = Instant::now();
        let mut shift = 0;
        while start.elapsed() < Duration::from_millis(900) {
            shift += 1;
            alice.spectate_capture(Some(&alice_conn), &mut |s, _| {
                if s == 0 { top(shift) } else { bottom(3) }
            });
            pump(&mut alice, &alice_conn);
            pump(&mut bob, &bob_conn);
            bob.spectate_tick(Some(&bob_conn), false, BattleKind::Unknown);
            std::thread::sleep(Duration::from_millis(4));
        }
        let w = bob.spectate.watching.as_ref().unwrap();
        assert!(w.frames >= 10, "frames: {}", w.frames);
        assert!(pump_until(|| w.shared.decoded.load(Ordering::Relaxed) >= 5));
        assert!(!w.last_jpeg[0].is_empty() && !w.last_jpeg[1].is_empty(), "both screens travelled");
        let pend = w.shared.pending.lock().unwrap();
        assert!(pend[0].is_some() || w.textures[0].lock().unwrap().is_some());
        drop(pend);
        // the fighter saw acks: rtt measured, lag small
        assert!(alice.spectate.rtt_ms >= 0.0 && alice.spectate.lag() < SLOW_LAG);
        assert!(alice.spectate.frames_sent >= 10);

        // Alice leaves the battle: Bob's view closes by itself
        alice.last_sample = Some(fake_world(false));
        alice.spectate_tick(Some(&alice_conn), false, BattleKind::Unknown);
        assert!(!alice.spectate.spectators.is_empty(), "a blink of the detection is not the end");
        std::thread::sleep(END_GRACE);
        alice.spectate_tick(Some(&alice_conn), false, BattleKind::Unknown);
        assert!(alice.spectate.spectators.is_empty());
        assert!(pump_until(|| {
            pump(&mut bob, &bob_conn);
            !bob.spectate.is_watching()
        }));
        assert!(bob.spectate.next_offer().is_none());
    }

    #[test]
    fn a_static_picture_is_not_resent_and_a_lagging_viewer_gets_dropped_frames() {
        let (_server, alice_conn, bob_conn) = pair("spectate3");
        let mut alice = CoopRuntime::new();
        alice.last_sample = Some(fake_world(true));
        alice.spectate_tick(Some(&alice_conn), true, BattleKind::Wild);
        alice.spectate.spectators.insert(bob_conn.mac(), Spectator::new());
        let mut still = |s: u8, _: bool| if s == 0 { top(0) } else { bottom(0) };
        let run = |rt: &mut CoopRuntime, ms: u64, src: &mut dyn FnMut(u8, bool) -> Picture| {
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(ms) {
                rt.spectate_capture(Some(&alice_conn), src);
                std::thread::sleep(Duration::from_millis(3));
            }
        };
        run(&mut alice, 600, &mut still);
        // top + bottom once (acks never come: lag 2), maybe the 1 s refresh not reached
        assert!(alice.spectate.frames_sent <= 4, "sent {}", alice.spectate.frames_sent);
        assert!(alice.spectate.frames_sent >= 2);

        // a moving picture with a viewer that never acks: once its window is full nothing more is sent
        let mut n = 0;
        let mut moving = |s: u8, _: bool| {
            n += 1;
            if s == 0 { top(n) } else { bottom(0) }
        };
        run(&mut alice, 1200, &mut moving);
        assert!(alice.spectate.frames_dropped > 0);
        let v = &alice.spectate.spectators[&bob_conn.mac()];
        assert!(v.full() && v.inflight.iter().map(|x| x.1).sum::<usize>() < v.window + MAX_JPEG_BYTES);
    }

    #[test]
    fn a_request_when_not_fighting_is_answered_with_an_end_marker() {
        let (_server, alice_conn, bob_conn) = pair("spectate2");
        let mut alice = CoopRuntime::new();
        let mut bob = CoopRuntime::new();
        alice.last_sample = Some(fake_world(false));
        bob.spectate.offers.insert(
            alice_conn.mac(),
            Offer { nick: "Alice".into(), kind: BattleKind::Wild, last_info: Instant::now(), dismissed: false },
        );
        bob.spectate_action(SpectateAction::Watch(alice_conn.mac()), Some(&bob_conn));
        assert!(bob.spectate.is_watching());
        assert!(pump_until(|| {
            pump(&mut alice, &alice_conn);
            pump(&mut bob, &bob_conn);
            !bob.spectate.is_watching()
        }));
        assert!(alice.spectate.spectators.is_empty());
    }

    #[test]
    fn dismissed_offers_stay_hidden_until_the_battle_ends() {
        let mut bob = CoopRuntime::new();
        let mac = [2, 0, 0, 0, 0, 9];
        bob.spectate.offers.insert(
            mac,
            Offer { nick: "A".into(), kind: BattleKind::Trainer, last_info: Instant::now(), dismissed: false },
        );
        assert!(bob.spectate.next_offer().is_some());
        bob.spectate_action(SpectateAction::Dismiss(mac), None);
        assert!(bob.spectate.next_offer().is_none());
    }

    fn fake_world(in_battle: bool) -> super::super::SampledWorld {
        super::super::SampledWorld {
            presence: zakuro_core::room::PlayerPresence {
                zone_id: 14,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                yaw: 0.0,
                speed: 0.0,
                avatar_style: 0,
                in_battle,
            },
            in_overworld: !in_battle,
            in_cutscene: false,
            party_count: 1,
            party_mons: Vec::new(),
            map_mgr: 0,
            player_slot: None,
            team_ptr: None,
            camera: None,
            active_npcs: Vec::new(),
            battle_event: None,
        }
    }
}
