//! BlueOrb co-op: the partners drawn as the real 3D protagonist (runtime side, see `zakuro_ghost.rs` for the GPU side).
//!
//! Each side ships the pose of its own player draw calls (`CoopEvent::GhostPose`, ~20 Hz, to everybody) and re-draws its own
//! player meshes with each partner's pose; a partner with another model (gender, outfit) is drawn with the meshes he sends.
//!
//! BLUEORB_FOUR_V1: up to `ghost::MAX_GHOSTS` (7) partners at once, one GPU slot each. The slots go to the nearest partners of
//! the local zone (`plan_slots`); a quality governor (`Governor`) lowers the number of slots when the measured cost of the ghost
//! draws gets too high (the farthest partners go first: they simply are not drawn, the game never stops).
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use zakuro_core::memory::Memory;
use zakuro_core::room::{Connection, CoopEvent, Mac};

use super::{read_u32, read_u8};
use zakuro_gpu::ghost;

/// vptr of `savedata::MyStatus` (RTTI of the game, verified live by the docs agent); the gender byte is at object+0xD
const MYSTATUS_VPTR: u32 = 0x005E_0AE4;
const MYSTATUS_GENDER_OFFSET: u32 = 0x0D;

/// seconds between two poses sent (about 20 Hz)
const SEND_INTERVAL: Duration = Duration::from_millis(50);
/// the partner's gender is repeated at this pace even when no pose is sent (menus, battles)
const HEARTBEAT: Duration = Duration::from_millis(1000);
/// the ghost draws may cost this much per frame on average (ms) before the governor drops the farthest partner
const GHOST_BUDGET_MS: f64 = 4.0;
/// the governor judges the cost over this many frames
const GOVERNOR_WINDOW: u32 = 120;
/// and tries one more partner again after this long below a third of the budget
const GOVERNOR_RETRY: Duration = Duration::from_secs(20);
/// a peer that said nothing for this long has no ghost
const PEER_TIMEOUT: Duration = Duration::from_millis(3000);
/// the model stays on screen (last pose) this long when the partner stops sending poses (menu, short battle, lag) or we leave the overworld
const HOLD: Duration = Duration::from_millis(3000);

pub const GENDER_MALE: u8 = 0;
pub const GENDER_FEMALE: u8 = 1;
pub const GENDER_UNKNOWN: u8 = 255;

#[derive(Debug, Clone)]
struct PeerInfo {
    gender: u8,
    zone: u16,
    last: Instant,
    /// the mesh signature of the first draw, to tell if both sides draw the same model
    sig: u32,
    has_pose: bool,
    /// the partner's pose as rebuilt from keyframes and deltas
    state: Vec<ghost::DrawPose>,
}

impl PeerInfo {
    /// world position of the partner's model (uniform rows 25..27, translation in .w), None before the first keyframe
    fn position(&self) -> Option<[f32; 3]> {
        let first = self.state.first()?;
        let row = |r: u8| first.regs.iter().find(|(i, _)| *i == r).map(|(_, v)| v[3]);
        Some([row(25)?, row(26)?, row(27)?])
    }
}

/// who gets the ghost slots: the nearest `limit` candidates (given nearest first), a partner that already has a slot keeps it
/// while it stays wanted (no flicker), slots at index `>= limit` are never used (the GPU skips them)
pub fn plan_slots(prev: &[Option<Mac>; ghost::MAX_GHOSTS], candidates: &[Mac], limit: usize) -> [Option<Mac>; ghost::MAX_GHOSTS] {
    let limit = limit.clamp(1, ghost::MAX_GHOSTS);
    let wanted: Vec<Mac> = candidates.iter().take(limit).copied().collect();
    let mut next: [Option<Mac>; ghost::MAX_GHOSTS] = [None; ghost::MAX_GHOSTS];
    for (i, slot) in prev.iter().enumerate().take(limit) {
        if let Some(m) = slot.filter(|m| wanted.contains(m)) {
            next[i] = Some(m);
        }
    }
    for m in wanted {
        if !next.contains(&Some(m)) {
            if let Some(free) = next.iter().take(limit).position(Option::is_none) {
                next[free] = Some(m);
            }
        }
    }
    next
}

/// graceful degradation: watches the measured cost of the ghost draws and lowers / raises how many partners are drawn
pub struct Governor {
    pub limit: usize,
    frames: u32,
    ns: u64,
    pub last_avg_ms: f64,
    last_change: Instant,
    /// measurements: the limit is fixed (the governor does not touch it)
    pub pinned: bool,
}

impl Default for Governor {
    fn default() -> Self {
        Governor { limit: ghost::MAX_GHOSTS, frames: 0, ns: 0, last_avg_ms: 0.0, last_change: Instant::now(), pinned: false }
    }
}

impl Governor {
    /// one emulated frame with `ns` nanoseconds spent on ghost draws: returns the new limit when it changed
    pub fn tick(&mut self, ns: u64, drawing: bool, now: Instant) -> Option<usize> {
        if !drawing {
            return None;
        }
        self.frames += 1;
        self.ns += ns;
        if self.frames < GOVERNOR_WINDOW {
            return None;
        }
        let avg = self.ns as f64 / self.frames as f64 / 1e6;
        self.last_avg_ms = avg;
        self.frames = 0;
        self.ns = 0;
        if self.pinned {
            return None;
        }
        if avg > GHOST_BUDGET_MS && self.limit > 1 {
            self.limit -= 1;
            self.last_change = now;
            return Some(self.limit);
        }
        if avg < GHOST_BUDGET_MS / 3.0 && self.limit < ghost::MAX_GHOSTS && now.duration_since(self.last_change) > GOVERNOR_RETRY {
            self.limit += 1;
            self.last_change = now;
            return Some(self.limit);
        }
        None
    }
}

#[derive(Default)]
pub struct GhostLink {
    sent_frame: u64,
    last_sent: Option<Instant>,
    last_beat: Option<Instant>,
    /// what the partner has after our last packet (the base of the next delta) and the packets since the keyframe
    sent_base: Option<Vec<ghost::DrawPose>>,
    /// mesh transfer: who we ask for a model, models arriving, chunks waiting to go out, our model as bytes
    want_mesh: HashMap<Mac, u64>,
    asked: HashMap<Mac, (u64, Instant)>,
    mesh_in: HashMap<(Mac, u64), MeshAsm>,
    mesh_out: VecDeque<(Mac, u64, u16, u16, Vec<u8>)>,
    last_chunk: Option<Instant>,
    export: Option<(u64, std::sync::Arc<Vec<u8>>)>,
    /// diagnostics: models installed / chunks sent
    pub meshes_installed: u32,
    pub chunks_sent: u32,
    since_key: u32,
    peers: HashMap<Mac, PeerInfo>,
    /// the partner of each GPU slot (the ones on screen)
    slots: [Option<Mac>; ghost::MAX_GHOSTS],
    pub governor: Governor,
    local_pos: [f32; 3],
    pub local_gender: Option<u8>,
    /// test hook (automation `exp 4`): pretend to be this gender
    pub force_gender: Option<u8>,
    local_sig: u32,
    local_zone: Option<u16>,
    mystatus: Option<u32>,
    last_scan: Option<Instant>,
    was_sending: bool,
    away_long: bool,
    away_since: Option<Instant>,
    pub debug: String,
}

/// a model arriving in chunks
pub struct MeshAsm {
    total: u16,
    parts: Vec<Option<Vec<u8>>>,
    last: Instant,
}

/// bytes per chunk, and the pause between two chunks (about 600 KB/s at most: a whole model is ~130 KB)
const CHUNK: usize = 16 * 1024;
const CHUNK_PAUSE: Duration = Duration::from_millis(25);
/// a model that did not come in full is asked again after this
const MESH_RETRY: Duration = Duration::from_secs(3);

/// `GHOST_DEBUG=1`: one log line per frame / packet on stderr (diagnostics, off by default)
fn debug_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("GHOST_DEBUG").is_some())
}

fn start_ms() -> u128 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis()
}

pub type Wire = Vec<(u32, Vec<(u8, [f32; 4])>)>;

/// the poses as sent: a keyframe has every register, the others only the ones that changed since `previous`
pub fn encode_pose(poses: &[ghost::DrawPose], previous: Option<&[ghost::DrawPose]>) -> Wire {
    poses
        .iter()
        .enumerate()
        .map(|(j, p)| {
            // two draws may have the same mesh: the nth one goes with the nth one, like on the receiver's side
            let nth = poses[..j].iter().filter(|q| q.sig == p.sig).count();
            let before = previous.and_then(|prev| prev.iter().filter(|b| b.sig == p.sig).nth(nth));
            let regs = p
                .regs
                .iter()
                .filter(|(r, v)| {
                    before.is_none_or(|b| {
                        b.regs.iter().find(|(br, _)| br == r).is_none_or(|(_, bv)| bv.map(f32::to_bits) != v.map(f32::to_bits))
                    })
                })
                .cloned()
                .collect();
            (p.sig, regs)
        })
        .collect()
}

/// applies a packet on the receiver's state: `None` when a delta cannot be applied (a mesh changed or the state is empty)
pub fn merge_pose(state: &mut Vec<ghost::DrawPose>, draws: Wire, key: bool) -> bool {
    if key {
        *state = decode_pose(draws);
        return true;
    }
    // the draw order of a frame is not stable: draws are matched by signature (same set of meshes, any order)
    if state.len() != draws.len() {
        return false;
    }
    let mut old: Vec<Option<ghost::DrawPose>> = std::mem::take(state).into_iter().map(Some).collect();
    let mut merged = Vec::with_capacity(draws.len());
    for (sig, regs) in draws {
        let Some(mut base) = old.iter_mut().find(|o| o.as_ref().is_some_and(|p| p.sig == sig)).and_then(Option::take) else {
            // a mesh we have no base for: wait for the next keyframe, keep what we had
            *state = old.into_iter().flatten().chain(merged).collect();
            return false;
        };
        for (r, v) in regs {
            match base.regs.iter_mut().find(|(sr, _)| *sr == r) {
                Some(slot) => slot.1 = v,
                None => base.regs.push((r, v)),
            }
        }
        merged.push(base);
    }
    *state = merged;
    true
}

pub fn decode_pose(draws: Wire) -> Vec<ghost::DrawPose> {
    draws.into_iter().map(|(sig, regs)| ghost::DrawPose { sig, regs }).collect()
}

impl GhostLink {
    /// a pose arrived from `from`
    pub fn on_event(&mut self, from: Mac, zone: u16, gender: u8, key: bool, draws: Wire) {
        let has_pose = !draws.is_empty();
        if debug_on() {
            eprintln!("GE t={} from_zone={zone} key={key} draws={} sigs={:?}", start_ms(), draws.len(), draws.iter().map(|d| d.0 & 0xFFFF).collect::<Vec<_>>());
        }
        let info = self.peers.entry(from).or_insert(PeerInfo { gender, zone, last: Instant::now(), sig: 0, has_pose, state: Vec::new() });
        info.gender = gender;
        info.zone = zone;
        info.last = Instant::now();
        info.has_pose = has_pose;
        if !has_pose {
            // "I have nothing to show right now" (battle, cutscene, menu): the last pose stays on screen (the GPU side lets it
            // go after STALE), it is not replaced by anything
            return;
        }
        if !merge_pose(&mut info.state, draws, key) {
            // a delta that does not fit (we joined mid-stream, a mesh changed): keep the last pose until the next keyframe
            info.has_pose = false;
            return;
        }
        info.sig = info.state.first().map_or(0, |p| p.sig);
        let slot = self.slot_of(&from);
        if slot.is_none() && self.local_zone == Some(zone) {
            // a partner without a slot yet (new, or one that came back into the zone): the nearest ones get them now
            self.replan();
            return;
        }
        let Some(slot) = slot else { return };
        let poses = self.peers.get(&from).map(|p| p.state.clone()).unwrap_or_default();
        self.show(from, slot, zone, poses);
    }

    /// gives the pose of `from` to the GPU slot `slot` (drawn with our mesh when it is the same one, with his own when it is not)
    fn show(&mut self, from: Mac, slot: usize, zone: u16, poses: Vec<ghost::DrawPose>) {
        if self.local_zone != Some(zone) || poses.is_empty() {
            return;
        }
        let theirs: Vec<u32> = poses.iter().map(|p| p.sig).collect();
        if let Some(id) = ghost::missing_mesh(&theirs) {
            if self.asked.get(&from).is_none_or(|(i, _)| *i != id) {
                eprintln!("GHOSTWANT sig {id:08x} (of {} draws)", theirs.len());
            }
            self.want_mesh.insert(from, id);
        }
        ghost::set_remote(slot, poses);
    }

    pub fn slot_macs(&self) -> [Option<Mac>; ghost::MAX_GHOSTS] {
        self.slots
    }
    pub fn slot_of(&self, mac: &Mac) -> Option<usize> {
        self.slots.iter().position(|m| m.as_ref() == Some(mac))
    }

    /// measurements (automation): draw at most `n` partners and keep it so
    pub fn pin_limit(&mut self, n: usize) {
        self.governor.limit = n.clamp(1, ghost::MAX_GHOSTS);
        self.governor.pinned = true;
        ghost::set_limit(self.governor.limit);
        self.replan();
    }

    /// who is on screen: (partner, slot, drawn during the last second)
    pub fn on_screen(&self) -> Vec<(Mac, usize, bool)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, m)| m.map(|m| (m, i, ghost::drawn_within(i, Duration::from_millis(1000)))))
            .collect()
    }

    /// distributes the slots again (the nearest partners of this zone with a live pose), applies the changes to the GPU
    fn replan(&mut self) {
        let zone = self.local_zone;
        let me = self.local_pos;
        let mut cands: Vec<(Mac, f32)> = self
            .peers
            .iter()
            .filter(|(_, p)| Some(p.zone) == zone && p.last.elapsed() <= PEER_TIMEOUT && !p.state.is_empty())
            .map(|(m, p)| {
                let d = p.position().map_or(0.0, |q| (q[0] - me[0]).powi(2) + (q[2] - me[2]).powi(2));
                (*m, d)
            })
            .collect();
        // nearest first; the Mac breaks ties so the order is stable
        cands.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
        let order: Vec<Mac> = cands.into_iter().map(|c| c.0).collect();
        let hidden = self.away_long;
        let next = plan_slots(&self.slots, if hidden { &[] } else { &order }, self.governor.limit);
        for i in 0..ghost::MAX_GHOSTS {
            if next[i] != self.slots[i] {
                ghost::clear_remote(i);
                self.slots[i] = next[i];
                if let Some(m) = next[i] {
                    let (zone, poses) = self.peers.get(&m).map(|p| (p.zone, p.state.clone())).unwrap_or((0, Vec::new()));
                    self.show(m, i, zone, poses);
                }
            }
        }
    }

    /// once per emulated frame, after the game ran it
    /// `world`: (zone, x, y, z, in_overworld, in_battle, in_cutscene) of the local player when it is known
    pub fn frame(
        &mut self,
        mem: &mut Memory,
        room: Option<&Connection>,
        world: Option<(u16, [f32; 3], bool, bool, bool)>,
        enabled: bool,
    ) {
        let connected_with_peer = enabled && room.is_some_and(|c| c.members().len() > 1);
        // BLUEORB_SKIN_V1: alone with a model of his own, only the local player's bones are followed
        if !connected_with_peer && ghost::wears_skin() {
            if !self.peers.is_empty() || self.slots.iter().any(Option::is_some) {
                self.peers.clear();
                self.slots = [None; ghost::MAX_GHOSTS];
                self.want_mesh.clear();
                ghost::clear_all_remotes();
            }
            ghost::set_enabled(true);
            if let Some((_, pos, ..)) = world {
                ghost::set_local_pos(pos);
            }
            ghost::frame_boundary();
            return;
        }
        if !connected_with_peer {
            if ghost::enabled() {
                ghost::set_enabled(false);
                ghost::clear_all_remotes();
            }
            self.peers.clear();
            self.slots = [None; ghost::MAX_GHOSTS];
            self.want_mesh.clear();
            return;
        }
        if !ghost::enabled() {
            ghost::set_enabled(true);
        }
        let Some(conn) = room else { return };
        // a member that left the room is gone at once (no ghost left standing for the 3 s of the silence timeout)
        let present: Vec<Mac> = conn.members().into_iter().map(|m| m.mac).collect();
        let before = self.peers.len();
        self.peers.retain(|m, _| present.contains(m));
        if self.peers.len() != before {
            self.asked.retain(|m, _| present.contains(m));
            self.want_mesh.retain(|m, _| present.contains(m));
            self.mesh_out.retain(|c| present.contains(&c.0));
            self.mesh_in.retain(|(m, _), _| present.contains(m));
            self.replan();
        }
        self.refresh_gender(mem);
        self.mesh_traffic(conn);
        let Some((zone, pos, in_overworld, in_battle, in_cutscene)) = world else {
            ghost::frame_boundary();
            if debug_on() {
                self.debug_line(None);
            }
            return;
        };
        self.local_zone = Some(zone);
        self.local_pos = pos;
        ghost::set_local_pos(pos);
        ghost::frame_boundary();
        // graceful degradation: too costly ghost draws -> the farthest partner is not drawn any more
        let drawing = self.slots.iter().any(Option::is_some);
        if let Some(limit) = self.governor.tick(ghost::take_cost_ns(), drawing, Instant::now()) {
            eprintln!("GHOSTGOV limit -> {limit} (avg {:.2} ms/frame)", self.governor.last_avg_ms);
            ghost::set_limit(limit);
        }
        let (frame_no, poses) = ghost::local_pose();
        if let Some(first) = poses.first() {
            self.local_sig = first.sig;
        }
        let gender = self.local_gender.unwrap_or(GENDER_UNKNOWN);

        // the partner is hidden when it left this zone, is in a battle / cutscene, or went silent
        // (leaving the overworld ourselves hides it only after HOLD: the field is still drawn behind short menus and dialogues)
        let away = !in_overworld || in_battle;
        if !away {
            self.away_since = None;
        } else if self.away_since.is_none() {
            self.away_since = Some(Instant::now());
        }
        self.away_long = self.away_since.is_some_and(|t| t.elapsed() > HOLD);
        self.replan();
        let hide = self.slots.iter().all(Option::is_none);

        let due = self.last_sent.is_none_or(|t| t.elapsed() >= SEND_INTERVAL);
        let can_send = in_overworld && !in_battle && !in_cutscene && !poses.is_empty();
        if due && can_send && frame_no != self.sent_frame {
            self.sent_frame = frame_no;
            self.last_sent = Some(Instant::now());
            self.last_beat = Some(Instant::now());
            // a keyframe every second so a partner that joined mid-stream catches up
            // (a keyframe too when the set of meshes changed: walking -> running swaps draws)
            let same_meshes = self.sent_base.as_ref().is_some_and(|b| {
                let sigs = |l: &[ghost::DrawPose]| {
                    let mut v: Vec<u32> = l.iter().map(|p| p.sig).collect();
                    v.sort_unstable();
                    v
                };
                sigs(b) == sigs(&poses)
            });
            let key = self.sent_base.is_none() || self.since_key >= 20 || !same_meshes;
            self.since_key = if key { 0 } else { self.since_key + 1 };
            let draws = encode_pose(&poses, if key { None } else { self.sent_base.as_deref() });
            self.sent_base = Some(poses.clone());
            conn.send_coop(CoopEvent::GhostPose { zone, gender, key, draws });
        } else if (self.was_sending && !can_send) || self.last_beat.is_none_or(|t| t.elapsed() >= HEARTBEAT) {
            self.last_beat = Some(Instant::now());
            self.sent_base = None;
            conn.send_coop(CoopEvent::GhostPose { zone, gender, key: true, draws: Vec::new() });
        }
        self.was_sending = can_send;
        self.peers.retain(|_, p| p.last.elapsed() < Duration::from_secs(10));
        if debug_on() {
            self.debug_line(Some((zone, in_overworld, in_battle, in_cutscene, can_send, hide)));
        }
    }

    fn debug_line(&self, local: Option<(u16, bool, bool, bool, bool, bool)>) {
        let d = ghost::frame_debug();
        let peer = self.slots.iter().flatten().next().and_then(|m| self.peers.get(m)).or_else(|| self.peers.values().next());
        let Some(p) = peer else { return };
        let (zone, ow, b, c, send, hide) = local.unwrap_or((0, false, false, false, false, false));
        eprintln!(
            "GF t={} pk={} hp={} pz={} lz={zone} ow={} b={} c={} send={} hide={} on_screen={} drawn={}/{} cause={} age={} lseen={}",
            start_ms(),
            p.last.elapsed().as_millis(),
            p.has_pose as u8,
            p.zone,
            ow as u8,
            b as u8,
            c as u8,
            send as u8,
            hide as u8,
            self.slots.iter().flatten().count(),
            d.drawn,
            d.wanted,
            d.cause,
            d.pose_age_ms,
            d.local_seen as u8
        );
    }

    /// the partner asks for our model: queued in chunks, sent at a capped pace by `frame`
    pub fn on_mesh_req(&mut self, from: Mac, to: Mac, id: u64, me: Mac) {
        if to != me {
            return;
        }
        if self.export.as_ref().is_none_or(|(i, _)| *i != id) {
            self.export = ghost::local_mesh_export(id).map(|b| (id, std::sync::Arc::new(b)));
        }
        let Some((_, bytes)) = &self.export else { return };
        // a new request replaces what was still queued for that peer
        self.mesh_out.retain(|c| c.0 != from);
        let total = bytes.len().div_ceil(CHUNK).max(1) as u16;
        for (i, part) in bytes.chunks(CHUNK).enumerate() {
            self.mesh_out.push_back((from, id, i as u16, total, part.to_vec()));
        }
    }

    pub fn on_mesh_chunk(&mut self, from: Mac, to: Mac, id: u64, index: u16, total: u16, data: Vec<u8>, me: Mac) {
        if to != me || total == 0 || total > 64 || index >= total || data.len() > CHUNK {
            return;
        }
        let asm = self.mesh_in.entry((from, id)).or_insert_with(|| MeshAsm { total, parts: vec![None; total as usize], last: Instant::now() });
        if asm.total != total {
            return;
        }
        asm.last = Instant::now();
        asm.parts[index as usize] = Some(data);
        if asm.parts.iter().all(Option::is_some) {
            let bytes: Vec<u8> = asm.parts.iter().flatten().flatten().copied().collect();
            self.mesh_in.remove(&(from, id));
            if ghost::install_remote_mesh(id, &bytes) {
                self.meshes_installed += 1;
            }
        }
    }

    /// asks for the partner's model when we need it, retries a lost one, sends queued chunks (paced)
    fn mesh_traffic(&mut self, conn: &Connection) {
        for (peer, id) in std::mem::take(&mut self.want_mesh) {
            let due = self.asked.get(&peer).is_none_or(|(i, t)| *i != id || t.elapsed() > MESH_RETRY);
            if due && !ghost::has_remote_mesh(id) {
                self.asked.insert(peer, (id, Instant::now()));
                conn.send_coop(CoopEvent::GhostMeshReq { to: peer, id });
            }
        }
        // an incomplete model is dropped after a while: the next pose asks for it again
        self.mesh_in.retain(|_, a| a.last.elapsed() < MESH_RETRY);
        if self.last_chunk.is_none_or(|t| t.elapsed() >= CHUNK_PAUSE) {
            if let Some((to, id, index, total, data)) = self.mesh_out.pop_front() {
                self.last_chunk = Some(Instant::now());
                self.chunks_sent += 1;
                conn.send_coop(CoopEvent::GhostMeshChunk { to, id, index, total, data });
            }
        }
    }

    /// reads the local gender from the game's `MyStatus` object (found by its vptr in the application heap, then cached)
    fn refresh_gender(&mut self, mem: &mut Memory) {
        if let Some(g) = self.force_gender {
            self.local_gender = Some(g);
            return;
        }
        if let Some(addr) = self.mystatus {
            if read_u32(mem, addr) != Some(MYSTATUS_VPTR) {
                self.mystatus = None;
            }
        }
        if self.mystatus.is_none() && self.last_scan.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            self.last_scan = Some(Instant::now());
            self.mystatus = find_mystatus(mem);
        }
        if let Some(addr) = self.mystatus {
            if let Some(g) = read_u8(mem, addr + MYSTATUS_GENDER_OFFSET) {
                if g <= 1 {
                    self.local_gender = Some(g);
                }
            }
        }
    }

    /// gender announced by a peer, for the overlay avatar look
    pub fn peer_gender(&self, mac: &Mac) -> u8 {
        self.peers.get(mac).map_or(GENDER_UNKNOWN, |p| p.gender)
    }

    /// does this peer send 3D poses (seen recently): its flat overlay avatar must never be drawn
    pub fn peer_capable(&self, mac: &Mac) -> bool {
        self.peers.get(mac).is_some_and(|p| p.last.elapsed() < Duration::from_secs(10))
    }

    /// is the real 3D model of this peer on screen right now (then the overlay avatar must not be drawn)
    pub fn peer_is_3d(&self, mac: &Mac) -> bool {
        self.slot_of(mac).is_some_and(|slot| ghost::drawn_within(slot, Duration::from_millis(1500)))
            && self.peers.get(mac).is_some_and(|p| p.last.elapsed() < PEER_TIMEOUT)
    }

    /// where the 3D model of this peer is drawn on the top screen: (feet, head) as (ndc right, ndc up) of the game's own
    /// camera (read from the GPU uniforms), so the label follows the model exactly
    pub fn peer_screen(&self, mac: &Mac, head_height: f32) -> Option<([f32; 2], [f32; 2])> {
        if !self.peer_is_3d(mac) {
            return None;
        }
        let root = ghost::ghost_root(self.slot_of(mac)?);
        let (fx, fy, _) = ghost::project(root)?;
        let (hx, hy, _) = ghost::project([root[0], root[1] + head_height, root[2]])?;
        Some(([fx, fy], [hx, hy]))
    }
}

/// scans the application heap for the vptr of `MyStatus`
fn find_mystatus(mem: &mut Memory) -> Option<u32> {
    let mut buf = vec![0u8; 0x10000];
    let mut a = 0x0800_0000u32;
    while a < 0x08E0_0000 {
        if mem.is_readable(a, 0x10000) {
            mem.read_bytes(a, &mut buf);
            for (i, w) in buf.chunks_exact(4).enumerate() {
                if u32::from_le_bytes([w[0], w[1], w[2], w[3]]) == MYSTATUS_VPTR {
                    return Some(a + (i as u32) * 4);
                }
            }
        }
        a += 0x10000;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pose_roundtrips_through_the_wire_form() {
        let poses = vec![ghost::DrawPose { sig: 7, regs: vec![(25, [1.0, 2.0, 3.0, 4.0])] }];
        assert_eq!(decode_pose(encode_pose(&poses, None)), poses);
    }

    #[test]
    fn deltas_rebuild_the_full_pose() {
        let a = vec![ghost::DrawPose { sig: 7, regs: vec![(25, [1.0, 0.0, 0.0, 5.0]), (32, [9.0; 4])] }];
        let b = vec![ghost::DrawPose { sig: 7, regs: vec![(25, [1.0, 0.0, 0.0, 6.0]), (32, [9.0; 4])] }];
        let key = encode_pose(&a, None);
        let delta = encode_pose(&b, Some(&a));
        // only the translation moved
        assert_eq!(delta[0].1.len(), 1);
        let mut state = Vec::new();
        assert!(merge_pose(&mut state, key, true));
        assert!(merge_pose(&mut state, delta, false));
        assert_eq!(state, b);
    }

    #[test]
    fn a_delta_without_keyframe_is_refused() {
        let b = vec![ghost::DrawPose { sig: 7, regs: vec![(25, [1.0; 4])] }];
        let mut state = Vec::new();
        assert!(!merge_pose(&mut state, encode_pose(&b, Some(&b)), false));
    }

    #[test]
    fn deltas_survive_a_reordered_frame() {
        let mk = |x: f32, y: f32| {
            vec![
                ghost::DrawPose { sig: 1, regs: vec![(25, [1.0, 0.0, 0.0, x])] },
                ghost::DrawPose { sig: 2, regs: vec![(25, [1.0, 0.0, 0.0, y])] },
            ]
        };
        let a = mk(5.0, 7.0);
        let mut b = mk(6.0, 8.0);
        b.reverse(); // the game drew them in another order this frame
        let mut state = Vec::new();
        assert!(merge_pose(&mut state, encode_pose(&a, None), true));
        assert!(merge_pose(&mut state, encode_pose(&b, Some(&a)), false));
        assert_eq!(state, b);
    }

    #[test]
    fn a_delta_for_an_unknown_mesh_keeps_the_last_pose() {
        let a = vec![ghost::DrawPose { sig: 1, regs: vec![(25, [1.0; 4])] }];
        let b = vec![ghost::DrawPose { sig: 9, regs: vec![(25, [2.0; 4])] }];
        let mut state = a.clone();
        assert!(!merge_pose(&mut state, encode_pose(&b, Some(&a)), false));
        assert_eq!(state, a);
    }

    fn mac(n: u8) -> Mac {
        [2, 0x5A, 0x4B, 0, 0, n]
    }

    #[test]
    fn three_partners_get_three_slots_nearest_first() {
        let none = [None; ghost::MAX_GHOSTS];
        let plan = plan_slots(&none, &[mac(3), mac(1), mac(2)], 3);
        assert_eq!(plan[..3], [Some(mac(3)), Some(mac(1)), Some(mac(2))]);
        assert_eq!(plan[3..].iter().flatten().count(), 0);
        // one more than the limit is not drawn
        let plan = plan_slots(&none, &[mac(1), mac(2), mac(3), mac(4)], 3);
        assert_eq!(plan.iter().flatten().count(), 3);
        assert!(!plan.contains(&Some(mac(4))));
    }

    #[test]
    fn a_partner_keeps_its_slot_while_it_stays_wanted() {
        let mut prev = [None; ghost::MAX_GHOSTS];
        prev[..2].copy_from_slice(&[Some(mac(2)), Some(mac(3))]);
        // mac(1) became the nearest: it takes the free slot, nobody is moved
        let plan = plan_slots(&prev, &[mac(1), mac(2), mac(3)], 3);
        assert_eq!(plan[..3], [Some(mac(2)), Some(mac(3)), Some(mac(1))]);
        // a partner that left frees its slot for the next one
        let plan = plan_slots(&plan, &[mac(1), mac(3)], 3);
        assert_eq!(plan[..3], [None, Some(mac(3)), Some(mac(1))]);
    }

    #[test]
    fn a_full_room_of_eight_shows_seven_partners() {
        let all: Vec<Mac> = (1..=7).map(mac).collect();
        let plan = plan_slots(&[None; ghost::MAX_GHOSTS], &all, ghost::MAX_GHOSTS);
        assert!(all.iter().all(|m| plan.contains(&Some(*m))));
    }

    #[test]
    fn a_lower_limit_drops_the_farthest_partners_and_only_uses_low_slots() {
        let mut prev = [None; ghost::MAX_GHOSTS];
        prev[..3].copy_from_slice(&[Some(mac(1)), Some(mac(2)), Some(mac(3))]);
        let plan = plan_slots(&prev, &[mac(3), mac(1), mac(2)], 2);
        assert_eq!(plan[2], None, "the GPU skips slots at or above the limit");
        assert_eq!(plan.iter().flatten().count(), 2);
        assert!(plan.contains(&Some(mac(3))) && plan.contains(&Some(mac(1))));
        // limit 1: only the nearest one
        let plan = plan_slots(&prev, &[mac(2), mac(1), mac(3)], 1);
        assert_eq!(plan.iter().flatten().count(), 1);
        assert!(plan.contains(&Some(mac(2))));
        // nobody wanted (hidden): nothing drawn
        assert_eq!(plan_slots(&prev, &[], 3), [None; ghost::MAX_GHOSTS]);
    }

    #[test]
    fn the_governor_drops_a_partner_when_ghosts_cost_too_much_and_brings_it_back() {
        let mut g = Governor { limit: 3, ..Governor::default() };
        let t0 = Instant::now();
        // 4.5 ms per frame for a window: over the 4 ms budget
        let mut changed = None;
        for _ in 0..GOVERNOR_WINDOW {
            changed = g.tick(4_500_000, true, t0).or(changed);
        }
        assert_eq!(changed, Some(2));
        for _ in 0..GOVERNOR_WINDOW {
            changed = g.tick(4_500_000, true, t0).or(changed);
        }
        assert_eq!(g.limit, 1);
        // never below one partner
        for _ in 0..GOVERNOR_WINDOW * 3 {
            g.tick(9_000_000, true, t0);
        }
        assert_eq!(g.limit, 1);
        // cheap again but not long enough: stays
        for _ in 0..GOVERNOR_WINDOW {
            g.tick(100_000, true, t0 + Duration::from_secs(5));
        }
        assert_eq!(g.limit, 1);
        // cheap for a long time: one more partner comes back
        let mut back = None;
        for _ in 0..GOVERNOR_WINDOW {
            back = g.tick(100_000, true, t0 + Duration::from_secs(60)).or(back);
        }
        assert_eq!(back, Some(2));
        // nothing drawn: nothing judged
        assert_eq!(g.tick(99_000_000, false, t0), None);
    }

    #[test]
    fn a_partner_position_comes_from_the_pose_rows() {
        let info = PeerInfo {
            gender: 0,
            zone: 14,
            last: Instant::now(),
            sig: 0,
            has_pose: true,
            state: vec![ghost::DrawPose { sig: 1, regs: vec![(25, [1.0, 0.0, 0.0, 10.0]), (26, [0.0, 1.0, 0.0, 20.0]), (27, [0.0, 0.0, 1.0, 30.0])] }],
        };
        assert_eq!(info.position(), Some([10.0, 20.0, 30.0]));
        let empty = PeerInfo { state: Vec::new(), ..info };
        assert_eq!(empty.position(), None);
    }

    #[test]
    fn a_new_mesh_forces_a_full_draw() {
        let a = vec![ghost::DrawPose { sig: 7, regs: vec![(25, [1.0; 4])] }];
        let b = vec![ghost::DrawPose { sig: 8, regs: vec![(25, [1.0; 4])] }];
        // different mesh: nothing is considered unchanged
        assert_eq!(encode_pose(&b, Some(&a))[0].1.len(), 1);
    }

}
