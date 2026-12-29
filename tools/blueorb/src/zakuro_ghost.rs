//! BlueOrb: 3D "ghost" of the co-op partner, GPU side (copied to `crates/zakuro-gpu/src/ghost.rs` of the SDK by enhancer.rs).
//!
//! The overworld player is drawn by a handful of draw calls per frame whose vertex-shader float uniforms hold the pose
//! (bone palette incl. the world translation). Each side records those uniforms of ITS OWN player draws (`on_draw`
//! sees every draw, `frame_boundary` closes a frame), the co-op layer ships them to the peer, and the receiver re-draws
//! each of its own player draws a second time with the remote's pose copied over the pose registers only
//! (camera / projection / lighting registers stay local). Same mesh, same textures, same render pass: depth works.
//!
//! Zero cost when no peer is connected: `enabled()` is one relaxed atomic load.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub type Vec4 = [f32; 4];

/// the uniform registers that carry the pose of a player draw (inclusive range), everything else stays local
/// the uniform registers a player draw gets its pose from (inclusive). Measured in the running game by copying
/// register groups of a remote pose onto the local draw and looking at the picture (docs/internals/ghost3d-functions.md):
/// 25..27 model matrix (rotation + world translation in .w), 28..31 and 62..63 animated bone matrices, 32..55 and 64..71
/// per-part skinning tables (without them the mesh is stretched between both positions). Everything else (camera
/// 3..5 / 84..95, constants) stays local. 76..81 are lighting for some draws and world-space bone matrices (hair, hat) for others: taken from the partner.
pub const POSE_FIRST: usize = 6;
pub const POSE_LAST: usize = 81;
/// rows 76..78 follow the camera / our own light: never taken from the partner (79..81 are his world-space bone matrices for some draws)
const SHADOW_ROWS: std::ops::RangeInclusive<usize> = 76..=78;

/// a remote pose older than this is not drawn
pub const STALE: Duration = Duration::from_millis(3000);

#[derive(Clone, Debug, PartialEq)]
pub struct DrawPose {
    /// identifies the mesh of the draw (vertex count + first texture size), both sides must agree
    pub sig: u32,
    /// (register index, value) of every pose register (a partial list on the wire, see coop_ghost.rs)
    pub regs: Vec<(u8, Vec4)>,
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static DUMP: AtomicU32 = AtomicU32::new(0);
static POS: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
static DRAWN: AtomicU64 = AtomicU64::new(0);
/// BLUEORB_FOUR_V1: up to this many partners are drawn at once (one slot each)
pub const MAX_GHOSTS: usize = 7;
/// a safety valve: ghost draw calls per emulated frame (a partner with a foreign model is ~15)
pub const MAX_GHOST_DRAWS_PER_FRAME: u32 = 128;
const ZERO_MS: AtomicU64 = AtomicU64::new(0);
const ZERO_ROOT: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
/// per slot: when a ghost was last really drawn, and where (world position of its model matrix)
static LAST_DRAW_MS: [AtomicU64; MAX_GHOSTS] = [ZERO_MS; MAX_GHOSTS];
static GHOST_ROOT: [[AtomicU32; 3]; MAX_GHOSTS] = [ZERO_ROOT; MAX_GHOSTS];
/// how many slots may be drawn (the quality governor of coop_ghost.rs lowers it when ghosts cost too much)
static LIMIT: AtomicU32 = AtomicU32::new(MAX_GHOSTS as u32);
/// nanoseconds spent issuing ghost draws since the last `take_cost_ns` (measured by the hook in `Gpu::draw`)
static COST_NS: AtomicU64 = AtomicU64::new(0);
/// ghost draw calls issued in the current frame (reset by `frame_boundary`)
static FRAME_DRAWS: AtomicU32 = AtomicU32::new(0);
static LAST_FRAME_DRAWS: AtomicU32 = AtomicU32::new(0);
static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn now_ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// true when the ghost of `slot` was really drawn during the last `within`
pub fn drawn_within(slot: usize, within: Duration) -> bool {
    let last = LAST_DRAW_MS.get(slot).map_or(0, |a| a.load(Ordering::Relaxed));
    last != 0 && now_ms().saturating_sub(last) < within.as_millis() as u64
}

/// where the ghost of `slot` was drawn last (world position of its model matrix), for anchoring its nickname
pub fn ghost_root(slot: usize) -> [f32; 3] {
    match GHOST_ROOT.get(slot) {
        Some(r) => [0, 1, 2].map(|i| f32::from_bits(r[i].load(Ordering::Relaxed))),
        None => [0.0; 3],
    }
}

/// how many ghost slots may be drawn (1..=MAX_GHOSTS): the graceful degradation knob
pub fn set_limit(n: usize) {
    LIMIT.store(n.clamp(1, MAX_GHOSTS) as u32, Ordering::Relaxed);
}

pub fn limit() -> usize {
    LIMIT.load(Ordering::Relaxed) as usize
}

/// time spent issuing ghost draws since the last call (nanoseconds), see the hook in `Gpu::draw`
pub fn take_cost_ns() -> u64 {
    COST_NS.swap(0, Ordering::Relaxed)
}

pub fn add_cost(d: Duration) {
    COST_NS.fetch_add(d.as_nanos().min(u64::MAX as u128) as u64, Ordering::Relaxed);
}

/// ghost draw calls issued during the last closed frame
pub fn last_frame_draws() -> u32 {
    LAST_FRAME_DRAWS.load(Ordering::Relaxed)
}

/// the camera of the last local player draw: view rows (uniforms 3..5) and projection rows (86..89)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub view: [Vec4; 3],
    pub proj: [Vec4; 4],
}

/// a mesh of the local player: its signature, where its vertices are, the last frame it was drawn
#[derive(Clone, Copy)]
struct Known {
    sig: u32,
    place: u32,
    seen: u64,
}

/// one partner on screen
struct Remote {
    /// the two latest remote poses, for interpolating between them: (arrival, poses)
    prev: Option<(Instant, Vec<DrawPose>)>,
    cur: Option<(Instant, Vec<DrawPose>)>,
    /// how the whole model moved between those two poses (one motion for every draw and every bone)
    motion: Option<Motion>,
    /// the instant (0 = previous pose, 1 = current) every ghost draw of this partner shows in this frame
    frame_t: std::cell::Cell<Option<f32>>,
}

const NO_REMOTE: Remote = Remote { prev: None, cur: None, motion: None, frame_t: std::cell::Cell::new(None) };

struct State {
    camera: Option<Camera>,
    /// the bytes of the local player's draws, by place in the frame
    captured: Vec<Option<MeshDraw>>,
    /// the partner's model when it is not ours
    remote_mesh: Vec<Baked>,
    building: Vec<DrawPose>,
    last: Vec<DrawPose>,
    /// one entry per partner drawn (slot), each with its own two poses, motion and instant
    remotes: [Remote; MAX_GHOSTS],
    /// meshes seen right at the player's position: a draw a bit further away must belong to the same model (see `claim`),
    /// else it is a part of someone standing next to him
    known: Vec<Known>,
    /// a mesh was learnt during this frame (some parts may have been missed before it) and how many such frames were held back
    learning: bool,
    held: u8,
    /// how many player draws of this frame got a ghost draw already
    ordinal: usize,
    local_frame: u64,
    /// uniform rows 11..13 of the draws that use them (a camera dependent matrix, taken from the local draws)
    cam_rows: Option<[Vec4; 3]>,
    /// BLUEORB_SKIN_V1: the model each player is drawn with instead of the hero (0 = the local player, then the ghost slots)
    skins: [Option<Worn>; MAX_GHOSTS + 1],
    /// which bones each hero draw carries, by signature
    classes: Vec<(u32, Arc<Vec<(usize, usize, f32)>>)>,
    /// a rigid hero draw: its material and vertex layout are the ones of the models
    template: Option<Arc<MeshDraw>>,
    /// the hero's bones of this frame with their scores, and the parts the last whole frame had
    seen: [Option<(f32, Bone)>; skin::ROLES],
    wanted: u32,
    skin_drawn: [bool; MAX_GHOSTS + 1],
    /// which models the last frame drew: the hero's own draws can go
    skin_ready: [bool; MAX_GHOSTS + 1],
}

const EMPTY: State = State {
    camera: None,
    captured: Vec::new(),
    remote_mesh: Vec::new(),
    building: Vec::new(),
    last: Vec::new(),
    remotes: [NO_REMOTE; MAX_GHOSTS],
    known: Vec::new(),
    learning: false,
    held: 0,
    ordinal: 0,
    local_frame: 0,
    cam_rows: None,
    skins: [const { None }; MAX_GHOSTS + 1],
    classes: Vec::new(),
    template: None,
    seen: [None; skin::ROLES],
    wanted: 0,
    skin_drawn: [false; MAX_GHOSTS + 1],
    skin_ready: [false; MAX_GHOSTS + 1],
};

static STATE: Mutex<State> = Mutex::new(EMPTY);

#[inline]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    if ENABLED.swap(on, Ordering::Relaxed) != on && !on {
        let mut s = STATE.lock().unwrap();
        s.remotes = [NO_REMOTE; MAX_GHOSTS];
        s.known.clear();
        s.building.clear();
        s.last.clear();
        s.captured.clear();
        s.remote_mesh.clear();
        s.classes.clear();
        s.template = None;
        s.skin_ready = [false; MAX_GHOSTS + 1];
    }
}

/// debug: print the uniform banks of the next `n` player draws to stderr
pub fn dump_next(n: u32) {
    DUMP.store(n, Ordering::Relaxed);
    FDUMP.store(n, Ordering::Relaxed);
    NEAR.store(n * 6, Ordering::Relaxed);
}

pub fn set_local_pos(p: [f32; 3]) {
    let old = local_pos();
    if enabled() && (0..3).any(|i| (p[i] - old[i]).abs() > WARP) {
        // another place: the models are loaded again, elsewhere in memory
        STATE.lock().unwrap().known.clear();
    }
    for i in 0..3 {
        POS[i].store(p[i].to_bits(), Ordering::Relaxed);
    }
}

fn local_pos() -> [f32; 3] {
    [0, 1, 2].map(|i| f32::from_bits(POS[i].load(Ordering::Relaxed)))
}

/// number of ghost draws issued so far (diagnostics)
pub fn ghost_draws() -> u64 {
    DRAWN.load(Ordering::Relaxed)
}

pub fn is_player_draw(uniforms: &[Vec4], pos: [f32; 3]) -> bool {
    near_player(uniforms, pos, 6.0)
}

/// the position is sampled after the frame, the draw used the one before: a frame of walking (< 6 units) of slack
fn near_player(uniforms: &[Vec4], pos: [f32; 3], horizontal: f32) -> bool {
    uniforms.len() > 63
        && (uniforms[25][3] - pos[0]).abs() < horizontal
        && (uniforms[27][3] - pos[2]).abs() < horizontal
        && (uniforms[26][3] - pos[1]).abs() < 40.0
}

/// parts of the model leaning away from its root while running (up to ~17 units): accepted for the player's own model only, see `claim`
const RUN_SLACK: f32 = 22.0;

fn signature(internal: &[u32]) -> u32 {
    // vertex count + first texture dimensions
    internal[0x0228].wrapping_mul(0x9E37_79B1) ^ internal[0x0082].rotate_left(7)
}

/// closes the frame: the player draws seen since the last call become the local pose
pub fn frame_boundary() {
    if !enabled() {
        return;
    }
    let mut s = STATE.lock().unwrap();
    s.ordinal = 0;
    for r in s.remotes.iter() {
        r.frame_t.set(None);
    }
    LAST_FRAME_DRAWS.store(FRAME_DRAWS.swap(0, Ordering::Relaxed), Ordering::Relaxed);
    if !s.building.is_empty() {
        let done = std::mem::take(&mut s.building);
        let have = s.seen.iter().enumerate().fold(0, |m, (i, b)| m | u32::from(b.is_some()) << i);
        s.wanted = have;
        s.seen = [None; skin::ROLES];
        s.skin_ready = s.skin_drawn;
        s.skin_drawn = [false; MAX_GHOSTS + 1];
        s.local_frame += 1;
        // a frame that taught us a mesh may lack the parts drawn before it: keep the last whole one (never for long)
        if std::mem::take(&mut s.learning) && s.held < 3 {
            s.held += 1;
        } else {
            s.held = 0;
            s.last = done;
        }
    }
}

static DBG_PREV: AtomicU64 = AtomicU64::new(0);
static DBG_LOCAL: AtomicU64 = AtomicU64::new(0);

/// what the ghost did during the last emulated frame (GHOST_DEBUG diagnostics, cheap: one lock)
pub struct FrameDbg {
    pub drawn: u32,
    pub wanted: u32,
    pub cause: &'static str,
    pub pose_age_ms: i64,
    pub local_seen: bool,
}

/// call once per frame after `frame_boundary`: how many ghost draws were issued and, when some are missing, why
pub fn frame_debug() -> FrameDbg {
    let s = STATE.lock().unwrap();
    let total = DRAWN.load(Ordering::Relaxed);
    let drawn = total.saturating_sub(DBG_PREV.swap(total, Ordering::Relaxed)) as u32;
    let local_seen = DBG_LOCAL.swap(s.local_frame, Ordering::Relaxed) != s.local_frame;
    let mut wanted = 0u32;
    let mut cause = "no_remote";
    let mut age_ms = -1i64;
    for r in s.remotes.iter() {
        let Some((t, p)) = r.cur.as_ref() else { continue };
        let age = t.elapsed().as_millis() as i64;
        if age_ms < 0 || age < age_ms {
            age_ms = age;
        }
        let c = if age >= STALE.as_millis() as i64 {
            "stale"
        } else if p.is_empty() {
            "empty"
        } else if !local_seen && s.last.is_empty() {
            "no_local_draws"
        } else if p.iter().any(|d| !s.last.iter().any(|l| l.sig == d.sig) && !s.remote_mesh.iter().any(|m| m.sig == d.sig)) {
            "mesh_missing"
        } else {
            "ok"
        };
        if c != "stale" {
            wanted += p.len() as u32;
        }
        if cause == "no_remote" || (cause == "ok" && c != "ok") {
            cause = c;
        }
    }
    if cause == "ok" && drawn < wanted {
        cause = "local_draw_not_recognised";
    }
    FrameDbg { drawn, wanted, cause, pose_age_ms: age_ms, local_seen }
}

/// the pose of the local player's last frame and a counter that changes with each new frame
pub fn local_pose() -> (u64, Vec<DrawPose>) {
    let s = STATE.lock().unwrap();
    (s.local_frame, s.last.clone())
}

/// the partner of `slot` has a new pose (a slot out of range is ignored)
pub fn set_remote(slot: usize, poses: Vec<DrawPose>) {
    let mut s = STATE.lock().unwrap();
    let Some(r) = s.remotes.get_mut(slot) else { return };
    r.prev = r.cur.take();
    r.motion = r.prev.as_ref().and_then(|(_, prev)| motion_between(prev, &poses));
    r.frame_t.set(None);
    r.cur = Some((Instant::now(), poses));
}

/// the partner of `slot` is not drawn any more
pub fn clear_remote(slot: usize) {
    let mut s = STATE.lock().unwrap();
    if let Some(r) = s.remotes.get_mut(slot) {
        *r = NO_REMOTE;
    }
}

pub fn clear_all_remotes() {
    let mut s = STATE.lock().unwrap();
    s.remotes = [NO_REMOTE; MAX_GHOSTS];
}

/// is there a fresh remote pose to draw in this slot
pub fn remote_fresh(slot: usize) -> bool {
    let s = STATE.lock().unwrap();
    s.remotes.get(slot).and_then(|r| r.cur.as_ref()).is_some_and(|(t, p)| t.elapsed() < STALE && !p.is_empty())
}

/// The pose rows 25..81 are a palette of 3x4 WORLD matrices, one per bone (3 rows each, translation in .w), and every draw has
/// its own palette: its first bone is not the same one from a draw to the next. So a turn of the player must be applied to all
/// the bones of all the draws together: blending rows (or deciding draw by draw) tears the model apart or flattens it.
const BONES: std::ops::Range<usize> = 25..82;
/// a bone is at most this far from the first bone of its draw (measured: 42 units)
const BONE_REACH: f32 = 60.0;
/// the model moved further than this between two poses: a warp, not a walk
const WARP: f32 = 90.0;

type Bone = [Vec4; 3];

fn row(regs: &[(u8, Vec4)], r: usize) -> Option<Vec4> {
    // the rows are sent in order: look at the expected place first
    match regs.get(r.wrapping_sub(POSE_FIRST)) {
        Some(x) if x.0 as usize == r => Some(x.1),
        _ => regs.iter().find(|x| x.0 as usize == r).map(|x| x.1),
    }
}

/// the bone matrix at rows `first..first + 3`, None when those rows are something else (left over constants, light, colours)
fn bone(regs: &[(u8, Vec4)], first: usize) -> Option<Bone> {
    let m = [row(regs, first)?, row(regs, first + 1)?, row(regs, first + 2)?];
    let root = [row(regs, 25)?[3], row(regs, 26)?[3], row(regs, 27)?[3]];
    let fine = |k: usize| {
        let l = m[k][0] * m[k][0] + m[k][1] * m[k][1] + m[k][2] * m[k][2];
        (0.04..25.0).contains(&l) && (m[k][3] - root[k]).abs() < BONE_REACH
    };
    (0..3).all(fine).then_some(m)
}

/// the turn (about the vertical axis) and the move of the whole model from one pose to the next
#[derive(Clone, Copy, Debug, PartialEq)]
struct Motion {
    yaw: f32,
    from: [f32; 3],
    to: [f32; 3],
}

fn motion_between(a: &[DrawPose], b: &[DrawPose]) -> Option<Motion> {
    let (mut sin, mut cos, mut n) = (0.0f32, 0.0f32, 0.0f32);
    let (mut from, mut to) = ([0.0f32; 3], [0.0f32; 3]);
    for (j, cur) in b.iter().enumerate() {
        let Some(k) = find_sig(a, cur.sig, occurrence(b, j)) else { continue };
        let (Some(x), Some(y)) = (bone(&a[k].regs, 25), bone(&cur.regs, 25)) else { continue };
        // the turn that brings x on y best: from y * transpose(x)
        let m = |r: usize, c: usize| (0..3).map(|i| y[r][i] * x[c][i]).sum::<f32>();
        sin += m(0, 2) - m(2, 0);
        cos += m(0, 0) + m(2, 2);
        n += 1.0;
        for i in 0..3 {
            from[i] += x[i][3];
            to[i] += y[i][3];
        }
    }
    if n == 0.0 {
        return None;
    }
    let (from, to) = (from.map(|v| v / n), to.map(|v| v / n));
    let near = (0..3).all(|i| (to[i] - from[i]).abs() < WARP);
    near.then(|| Motion { yaw: sin.atan2(cos), from, to })
}

/// turns a bone by `yaw` around `pivot`, then puts the pivot at `at`
fn carry(m: &Bone, yaw: f32, pivot: [f32; 3], at: [f32; 3]) -> Bone {
    let (s, c) = yaw.sin_cos();
    let mut v = *m;
    for i in 0..3 {
        v[i][3] -= pivot[i];
    }
    let mut o = [[0.0; 4], v[1], [0.0; 4]];
    for i in 0..4 {
        o[0][i] = c * v[0][i] + s * v[2][i];
        o[2][i] = c * v[2][i] - s * v[0][i];
    }
    for i in 0..3 {
        o[i][3] += at[i];
    }
    o
}

/// the unit quaternion of a rotation matrix, None when the matrix is not a plain rotation
fn quaternion(m: &Bone) -> Option<[f32; 4]> {
    let dot = |a: usize, b: usize| m[a][0] * m[b][0] + m[a][1] * m[b][1] + m[a][2] * m[b][2];
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let plain = det > 0.9 && (0..3).all(|i| (dot(i, i) - 1.0).abs() < 0.05) && dot(0, 1).abs() < 0.05 && dot(0, 2).abs() < 0.05 && dot(1, 2).abs() < 0.05;
    if !plain {
        return None;
    }
    let (x, y, z) = (m[0][0], m[1][1], m[2][2]);
    // the largest component first, so that the division is safe
    let q = if x + y + z > 0.0 {
        [1.0 + x + y + z, m[2][1] - m[1][2], m[0][2] - m[2][0], m[1][0] - m[0][1]]
    } else if x > y && x > z {
        [m[2][1] - m[1][2], 1.0 + x - y - z, m[0][1] + m[1][0], m[0][2] + m[2][0]]
    } else if y > z {
        [m[0][2] - m[2][0], m[0][1] + m[1][0], 1.0 + y - x - z, m[1][2] + m[2][1]]
    } else {
        [m[1][0] - m[0][1], m[0][2] + m[2][0], m[1][2] + m[2][1], 1.0 + z - x - y]
    };
    let l = q.iter().map(|c| c * c).sum::<f32>().sqrt();
    Some(q.map(|c| c / l))
}

/// between two bones that already face the same way: the rotation stays a rotation
fn blend_bone(a: &Bone, b: &Bone, t: f32) -> Bone {
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    let mut o = [0, 1, 2].map(|r| [0, 1, 2, 3].map(|c| lerp(a[r][c], b[r][c])));
    if let (Some(p), Some(q)) = (quaternion(a), quaternion(b)) {
        let side = if p.iter().zip(&q).map(|(x, y)| x * y).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
        let v = [0, 1, 2, 3].map(|i| lerp(p[i], q[i] * side));
        let l = v.iter().map(|c| c * c).sum::<f32>().sqrt();
        if l > 1e-3 {
            let [w, x, y, z] = v.map(|c| c / l);
            let m = [
                [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
                [2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x)],
                [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y)],
            ];
            for r in 0..3 {
                o[r][..3].copy_from_slice(&m[r]);
            }
        }
    }
    o
}

/// one draw at the instant `t` of the model's motion from pose `a` to pose `b` (t up to 1.5: only the walk goes on past `b`).
/// `a` is None for a draw the previous pose did not have: it still follows the motion of the others
fn pose_between(a: Option<&DrawPose>, b: &DrawPose, motion: &Motion, t: f32) -> DrawPose {
    let turning = motion.yaw.abs() > 0.28;
    let turn = t.min(1.0);
    let slide = if turning { turn } else { t };
    let at = [0, 1, 2].map(|i| motion.from[i] + (motion.to[i] - motion.from[i]) * slide);
    let mut out = b.clone();
    // rows that are no bones are never mixed: the ones of the nearer pose
    if let (Some(a), true) = (a, turn < 0.5) {
        for (r, v) in out.regs.iter_mut() {
            if let Some(x) = row(&a.regs, *r as usize) {
                *v = x;
            }
        }
    }
    for first in BONES.step_by(3) {
        let Some(y) = bone(&b.regs, first) else { continue };
        let y = carry(&y, motion.yaw * (turn - 1.0), motion.to, at);
        let m = match a.and_then(|a| bone(&a.regs, first)) {
            Some(x) => blend_bone(&carry(&x, motion.yaw * turn, motion.from, at), &y, turn),
            None => y,
        };
        for (r, v) in out.regs.iter_mut() {
            if let Some(k) = (*r as usize).checked_sub(first).filter(|k| *k < 3) {
                *v = m[k];
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// mesh transfer: draws the partner with HIS model when ours is a different one (other gender, bike, outfit ...)
// ---------------------------------------------------------------------------------------------------------------------
use crate::raster::ghost_mesh::{self, Piece};
use crate::GpuMemory;
use std::sync::Arc;

use crate::skin::{self, Skin};
use crate::shader::{ShaderUnit, DESCRIPTOR_SIZE, PROGRAM_SIZE};

/// the vertex shader a player draw ran with (the two models of a pair of players do not always use the same one)
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderBits {
    pub program: Vec<u32>,
    pub descriptors: Vec<u32>,
    pub entry: u32,
    pub ints: [[u8; 4]; 4],
    pub bools: u16,
}

impl ShaderBits {
    fn of(unit: &ShaderUnit) -> ShaderBits {
        let trim = |words: &[u32]| words[..words.iter().rposition(|w| *w != 0).map_or(0, |i| i + 1)].to_vec();
        ShaderBits { program: trim(&unit.program[..]), descriptors: trim(&unit.descriptors[..]), entry: unit.entry_point, ints: unit.int_uniforms, bools: unit.bool_uniforms }
    }

    fn apply(&self, unit: &mut ShaderUnit) {
        unit.program_write_offset = 0;
        for i in 0..PROGRAM_SIZE {
            unit.upload_program(self.program.get(i).copied().unwrap_or(0));
        }
        unit.descriptor_write_offset = 0;
        for i in 0..DESCRIPTOR_SIZE {
            unit.upload_descriptor(self.descriptors.get(i).copied().unwrap_or(0));
        }
        unit.entry_point = self.entry;
        unit.int_uniforms = self.ints;
        unit.bool_uniforms = self.bools;
    }
}

thread_local! {
    static GHOST_UNIT: std::cell::RefCell<Option<Box<ShaderUnit>>> = const { std::cell::RefCell::new(None) };
}

/// runs `f` with a shader unit holding the partner's vertex shader and the given uniforms (a unit of our own: the game's one is untouched)
pub fn with_shader<R>(bits: &ShaderBits, bank: &[Vec4], f: impl FnOnce(&ShaderUnit) -> R) -> R {
    let mut unit = GHOST_UNIT.with(|u| u.borrow_mut().take()).unwrap_or_else(|| Box::new(ShaderUnit::new()));
    bits.apply(&mut unit);
    let n = bank.len().min(unit.float_uniforms.len());
    unit.float_uniforms[..n].copy_from_slice(&bank[..n]);
    unit.prepare();
    let r = f(&unit);
    GHOST_UNIT.with(|u| *u.borrow_mut() = Some(unit));
    r
}

/// what one player draw needs to be replayed elsewhere
#[derive(Clone, Debug, PartialEq)]
pub struct MeshDraw {
    pub sig: u32,
    /// the registers taken from the draw (see ghost_mesh::REMOTE_RANGES)
    pub regs: Vec<(u16, u32)>,
    /// fixed vertex attributes (vertex colours of the draw)
    pub fixed: Vec<Vec4>,
    /// the whole uniform bank at capture time (materials, colour tables ...), pose registers come live
    pub bank: Vec<Vec4>,
    pub pieces: Vec<Piece>,
    pub shader: ShaderBits,
}

/// copies the partner's pose rows; rows 11..13 (camera dependent for the draws that use them) stay ours when `keep_camera_rows`.
/// Rows 76..78 are a bone for some of his draws (the boy's body) and light for the others: taken only when they are a bone
fn apply_pose(bank: &mut [Vec4], regs: &[(u8, Vec4)], keep_camera_rows: bool) {
    let bone_76 = bone(regs, *SHADOW_ROWS.start()).is_some();
    for (i, v) in regs {
        let i = *i as usize;
        if (keep_camera_rows && (11..=13).contains(&i)) || (SHADOW_ROWS.contains(&i) && !bone_76) || i >= bank.len() {
            continue;
        }
        bank[i] = *v;
    }
}

/// uniform registers that are never taken from the remote bank: identity rows, camera, projection, lighting
fn local_uniform(r: usize) -> bool {
    r <= 5 || SHADOW_ROWS.contains(&r) || r >= 82
}

pub fn mesh_id_of(sigs: &[u32]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for s in sigs {
        for b in s.to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

pub fn encode_mesh(draws: &[MeshDraw]) -> Vec<u8> {
    let mut o = Vec::new();
    put_u32(&mut o, 0x4D53_4831);
    put_u32(&mut o, draws.len() as u32);
    for d in draws {
        put_u32(&mut o, d.sig);
        put_u32(&mut o, d.regs.len() as u32);
        for (r, v) in &d.regs {
            put_u32(&mut o, *r as u32);
            put_u32(&mut o, *v);
        }
        for list in [&d.fixed, &d.bank] {
            put_u32(&mut o, list.len() as u32);
            for v in list.iter() {
                for c in v {
                    put_u32(&mut o, c.to_bits());
                }
            }
        }
        put_u32(&mut o, d.pieces.len() as u32);
        for p in &d.pieces {
            put_u32(&mut o, p.kind as u32 | (p.idx as u32) << 8);
            put_u32(&mut o, p.bytes.len() as u32);
            o.extend_from_slice(&p.bytes);
        }
        put_u32(&mut o, d.shader.program.len() as u32);
        for w in &d.shader.program {
            put_u32(&mut o, *w);
        }
        put_u32(&mut o, d.shader.descriptors.len() as u32);
        for w in &d.shader.descriptors {
            put_u32(&mut o, *w);
        }
        put_u32(&mut o, d.shader.entry);
        for i in d.shader.ints {
            put_u32(&mut o, u32::from_le_bytes(i));
        }
        put_u32(&mut o, d.shader.bools as u32);
    }
    o
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn u32(&mut self) -> Option<u32> {
        let (h, t) = self.0.split_first_chunk::<4>()?;
        self.0 = t;
        Some(u32::from_le_bytes(*h))
    }
    fn bytes(&mut self, n: usize) -> Option<&[u8]> {
        if n > self.0.len() {
            return None;
        }
        let (h, t) = self.0.split_at(n);
        self.0 = t;
        Some(h)
    }
}

/// untrusted input (it comes from the network): every size is bounded
pub fn decode_mesh(bytes: &[u8]) -> Option<Vec<MeshDraw>> {
    let mut r = Reader(bytes);
    if r.u32()? != 0x4D53_4831 {
        return None;
    }
    let n = r.u32()? as usize;
    if n == 0 || n > ghost_mesh::MAX_DRAWS {
        return None;
    }
    let mut draws = Vec::new();
    for _ in 0..n {
        let sig = r.u32()?;
        let nregs = r.u32()? as usize;
        if nregs > 0x400 {
            return None;
        }
        let mut regs = Vec::new();
        for _ in 0..nregs {
            let reg = r.u32()?;
            let val = r.u32()?;
            if reg >= 0x300 {
                return None;
            }
            regs.push((reg as u16, val));
        }
        let mut lists = Vec::new();
        for want in [16usize, 96] {
            let len = r.u32()? as usize;
            if len != want {
                return None;
            }
            let mut v = Vec::new();
            for _ in 0..len {
                v.push([0, 1, 2, 3].map(|_| f32::from_bits(r.u32().unwrap_or(0))));
            }
            lists.push(v);
        }
        let bank = lists.pop()?;
        let fixed = lists.pop()?;
        let np = r.u32()? as usize;
        if np > 32 {
            return None;
        }
        let mut pieces = Vec::new();
        for _ in 0..np {
            let head = r.u32()?;
            let len = r.u32()? as usize;
            if len > 0x8_0000 {
                return None;
            }
            pieces.push(Piece { kind: (head & 0xFF) as u8, idx: ((head >> 8) & 0xFF) as u8, bytes: r.bytes(len)?.to_vec() });
        }
        let np = r.u32()? as usize;
        if np > PROGRAM_SIZE {
            return None;
        }
        let program = (0..np).map(|_| r.u32()).collect::<Option<Vec<u32>>>()?;
        let nd = r.u32()? as usize;
        if nd > DESCRIPTOR_SIZE {
            return None;
        }
        let descriptors = (0..nd).map(|_| r.u32()).collect::<Option<Vec<u32>>>()?;
        let entry = r.u32()?;
        let mut ints = [[0u8; 4]; 4];
        for i in ints.iter_mut() {
            *i = r.u32()?.to_le_bytes();
        }
        let bools = r.u32()? as u16;
        draws.push(MeshDraw { sig, regs, fixed, bank, pieces, shader: ShaderBits { program, descriptors, entry, ints, bools } });
    }
    Some(draws)
}

/// one draw of the partner's model, ready to be replayed: registers rewritten for fake addresses, bytes at those addresses
struct Baked {
    sig: u32,
    slot: usize,
    draw: BakedDraw,
    blocks: Arc<Vec<(u32, Arc<Vec<u8>>, u64)>>,
}

struct BakedDraw {
    shader: Arc<ShaderBits>,
    regs: Vec<(usize, u32)>,
    fixed: [Vec4; 16],
    bank: Vec<Vec4>,
}

static NEAR: AtomicU32 = AtomicU32::new(0);
static FDUMP: AtomicU32 = AtomicU32::new(0);
static EPOCH: AtomicU64 = AtomicU64::new(0);
static FORCE_FOREIGN: AtomicBool = AtomicBool::new(false);

/// debug (automation): replay the partner through the mesh path even when the meshes are the same
pub fn force_foreign(on: bool) {
    FORCE_FOREIGN.store(on, Ordering::Relaxed);
}

/// installs one draw of the partner's model (bytes from `encode_mesh` of a single draw, `id` is its signature), true when usable
pub fn install_remote_mesh(id: u64, bytes: &[u8]) -> bool {
    let Some(mut draws) = decode_mesh(bytes) else { return false };
    if draws.len() != 1 || draws[0].sig as u64 != id {
        return false;
    }
    let d = draws.pop().unwrap();
    let mut s = STATE.lock().unwrap();
    let slot = match s.remote_mesh.iter().find(|m| m.sig == d.sig) {
        Some(m) => m.slot,
        None if s.remote_mesh.len() < ghost_mesh::MAX_DRAWS => s.remote_mesh.len(),
        None => {
            // full (several different foreign models): reuse the block of a draw no partner on screen needs any more
            let unused = s.remote_mesh.iter().position(|m| !s.remotes.iter().any(|r| r.cur.as_ref().is_some_and(|(_, c)| c.iter().any(|p| p.sig == m.sig))));
            match unused {
                Some(i) => {
                    let slot = s.remote_mesh[i].slot;
                    s.remote_mesh.remove(i);
                    slot
                }
                None => return false,
            }
        }
    };
    let epoch = EPOCH.fetch_add(1, Ordering::Relaxed) + 1;
    let (regs, placed) = ghost_mesh::relocate(&d.regs, &d.pieces, slot);
    let blocks: Vec<(u32, Arc<Vec<u8>>, u64)> = placed.into_iter().map(|(addr, b)| (addr, Arc::new(b), epoch)).collect();
    let mut fixed = [[0.0, 0.0, 0.0, 1.0]; 16];
    for (i, f) in d.fixed.iter().enumerate().take(16) {
        fixed[i] = *f;
    }
    let baked = Baked { sig: d.sig, slot, draw: BakedDraw { shader: Arc::new(d.shader.clone()), regs, fixed, bank: d.bank.clone() }, blocks: Arc::new(blocks) };
    match s.remote_mesh.iter_mut().find(|m| m.sig == d.sig) {
        Some(m) => *m = baked,
        None => s.remote_mesh.push(baked),
    }
    learn_bones(&mut s, &d);
    true
}

pub fn has_remote_mesh(id: u64) -> bool {
    STATE.lock().unwrap().remote_mesh.iter().any(|m| m.sig as u64 == id)
}

/// the first draw of the partner (by signature) that we can neither draw with our own bytes nor with bytes he sent
pub fn missing_mesh(sigs: &[u32]) -> Option<u64> {
    let s = STATE.lock().unwrap();
    sigs.iter().find_map(|sig| {
        let ours = s.last.iter().any(|p| p.sig == *sig);
        let sent = s.remote_mesh.iter().any(|m| m.sig == *sig);
        (!ours && !sent).then_some(*sig as u64)
    })
}

/// the bytes of one of the local player's draws, by signature (the answer to a partner's request)
pub fn local_mesh_export(sig: u64) -> Option<Vec<u8>> {
    let s = STATE.lock().unwrap();
    let c = s.captured.iter().flatten().find(|c| c.sig as u64 == sig)?;
    Some(encode_mesh(std::slice::from_ref(c)))
}

/// one draw of the partner's model to issue (see Gpu::draw)
pub struct ForeignDraw {
    pub shader: Arc<ShaderBits>,
    pub regs: Vec<(usize, u32)>,
    pub bank: Box<[Vec4]>,
    pub fixed: [Vec4; 16],
    pub blocks: Arc<Vec<(u32, Arc<Vec<u8>>, u64)>>,
}

/// what to draw for the partner after a local player draw: his pose with our mesh (`classic`, the same draw again)
/// and/or draws with his own meshes
pub struct Replay {
    classic: Vec<Box<[Vec4]>>,
    foreign: Vec<ForeignDraw>,
}

impl Replay {
    fn none() -> Replay {
        Replay { classic: Vec::new(), foreign: Vec::new() }
    }
    pub fn split(self) -> (Vec<Box<[Vec4]>>, Vec<ForeignDraw>) {
        (self.classic, self.foreign)
    }
}

/// index of the `nth` draw with this signature (the draw order of a frame is not stable: draws are found by signature)
fn find_sig(list: &[DrawPose], sig: u32, nth: usize) -> Option<usize> {
    list.iter().enumerate().filter(|(_, p)| p.sig == sig).map(|(i, _)| i).nth(nth)
}

/// how many draws of `list` before index `j` share its signature
fn occurrence(list: &[DrawPose], j: usize) -> usize {
    list[..j].iter().filter(|p| p.sig == list[j].sig).count()
}

/// the partner's draw `j` at the instant this frame shows: the same one for all his draws
fn pose_at(s: &Remote, j: usize) -> DrawPose {
    let Some((cur_t, cur)) = s.cur.as_ref() else { return DrawPose { sig: 0, regs: Vec::new() } };
    let (want, Some((prev_t, prev)), Some(motion)) = (&cur[j], s.prev.as_ref(), s.motion.as_ref()) else { return cur[j].clone() };
    if cur_t <= prev_t {
        return want.clone();
    }
    // render one packet behind: from prev to cur over the time between their arrivals; when the next packet is late keep
    // walking the same way for half a packet (then hold the last pose: the model never vanishes)
    let span = cur_t.duration_since(*prev_t).as_secs_f32().clamp(0.02, 0.2);
    let t = s.frame_t.get().unwrap_or_else(|| (cur_t.elapsed().as_secs_f32() / span).clamp(0.0, 1.5));
    s.frame_t.set(Some(t));
    let before = find_sig(prev, want.sig, occurrence(cur, j)).map(|k| &prev[k]);
    pose_between(before, want, motion, t)
}

/// the vertices of one character's model lie together in memory (measured: 52 KB for the boy, 57 KB for the girl, the next
/// character more than 1 MB away)
const MODEL_SPAN: u32 = 0x2_0000;
/// a mesh not drawn for this many frames is forgotten (its memory may hold another character by now)
const FORGET: u64 = 90;

/// is this draw a part of the local player? `strict`: it is right at his position. Else it may be a part whose first bone is
/// away from his root (always so for the boy's body, 15 units) or someone on the next tile (18 units): the distance cannot
/// tell, the place of its vertices does. It must lie between the ones of the meshes seen at his position (at least 3: the round
/// shadow under every character is a single mesh they all share), and be the first of its kind in this frame
fn claim(s: &mut State, sig: u32, place: u32, strict: bool) -> bool {
    let now = s.local_frame;
    s.known.retain(|k| now.saturating_sub(k.seen) < FORGET);
    let known = s.known.iter_mut().find(|k| k.sig == sig && k.place == place);
    if strict {
        match known {
            Some(k) => k.seen = now,
            None => {
                s.learning = true;
                if s.known.len() < 64 {
                    s.known.push(Known { sig, place, seen: now });
                }
            }
        }
        return true;
    }
    let near = |k: &&Known| k.place.abs_diff(place) < MODEL_SPAN;
    let below = s.known.iter().filter(near).any(|k| k.place <= place);
    let above = s.known.iter().filter(near).any(|k| k.place >= place);
    let ours = below && above && s.known.iter().filter(near).count() >= 3 && !s.building.iter().any(|p| p.sig == sig);
    if ours {
        if let Some(k) = s.known.iter_mut().find(|k| k.sig == sig && k.place == place) {
            k.seen = now;
        }
    }
    ours
}

/// BLUEORB_SKIN_V1: the vertex shader switches of the hero's draws (his shadow and the scenery around him have others)
const HERO_BOOLS: u16 = 0xA482;

/// the boy's body moves with four bones per vertex and says so with one more switch
fn hero_shader(bools: u16) -> bool {
    bools & !0x0100 == HERO_BOOLS
}

/// a player's own model with the places of its parts in the fake memory
struct Worn {
    skin: Arc<Skin>,
    /// one per part: vertices, indices, texture
    at: Vec<[u32; 3]>,
    epoch: u64,
}

/// the model a player is drawn with (slot 0 = the local player, 1.. = the ghost slots), None for the game's hero
pub fn set_skin(slot: usize, skin: Option<Arc<Skin>>) {
    let mut s = STATE.lock().unwrap();
    let same = match (&s.skins[slot], &skin) {
        (Some(a), Some(b)) => Arc::ptr_eq(&a.skin, b),
        (None, None) => true,
        _ => false,
    };
    if same {
        return;
    }
    s.skin_ready[slot] &= skin.is_some();
    s.skins[slot] = skin.map(|skin| {
        let block = ghost_mesh::SKIN_BASE + slot as u32 * ghost_mesh::SKIN_BLOCK;
        let (mut low, mut high) = (block, block + skin::VERTEX_ROOM as u32 + 0x1_0000);
        let mut take = |cursor: &mut u32, len: usize| {
            let at = *cursor;
            *cursor = (at + len as u32).next_multiple_of(0x100);
            at
        };
        let at = skin.prims.iter().map(|p| [take(&mut low, p.vertices.len() * 32), take(&mut low, p.indices.len()), take(&mut high, p.texture.len())]).collect();
        Worn { skin, at, epoch: EPOCH.fetch_add(1, Ordering::Relaxed) + 1 }
    });
}

pub fn wears_skin() -> bool {
    STATE.lock().unwrap().skins[0].is_some()
}

/// is the local player drawn with a model of his own at this moment (diagnostics)
pub fn skin_shown() -> bool {
    STATE.lock().unwrap().skin_ready[0]
}

fn learn_bones(s: &mut State, d: &MeshDraw) {
    if !hero_shader(d.shader.bools) || s.classes.iter().any(|(sig, _)| *sig == d.sig) {
        return;
    }
    let Some((bytes, stride, bones, weights, n)) = ghost_mesh::hero_layout(&d.regs, &d.pieces) else {
        s.classes.push((d.sig, Arc::new(Vec::new())));
        return;
    };
    let found = skin::hero_bones(bytes, stride, bones, weights, n, ghost_mesh::used_vertices(&d.regs, &d.pieces).into_iter());
    if s.classes.len() >= 256 {
        s.classes.clear();
    }
    s.classes.push((d.sig, Arc::new(found)));
    if n == 0 && stride == 32 && s.template.is_none() && d.pieces.iter().any(|p| p.kind == 2 && p.idx == 1) {
        s.template = Some(Arc::new(d.clone()));
    }
}

/// adds the bones of a hero draw to the ones known, the best match of each part wins
fn gather(seen: &mut [Option<(f32, Bone)>; skin::ROLES], class: &[(usize, usize, f32)], row: impl Fn(usize) -> Option<Vec4>) {
    for (role, bone, score) in class {
        let first = 25 + 3 * bone;
        if let (Some(a), Some(b), Some(c)) = (row(first), row(first + 1), row(first + 2)) {
            if seen[*role].is_none_or(|(s, _)| *score < s) {
                seen[*role] = Some((*score, [a, b, c]));
            }
        }
    }
}

/// the draws of a player's own model for the hero's bones given
fn skin_draws(worn: &Worn, template: &MeshDraw, seen: &[Option<(f32, Bone)>; skin::ROLES], uniforms: &[Vec4], cam_rows: Option<[Vec4; 3]>) -> Vec<ForeignDraw> {
    let bones = seen.map(|b| b.map(|(_, b)| b));
    let Some((origin, parts)) = worn.skin.skinned(&bones) else { return Vec::new() };
    let mut bank: Box<[Vec4]> = uniforms.to_vec().into_boxed_slice();
    for (r, v) in template.bank.iter().enumerate().take(bank.len()) {
        if !local_uniform(r) {
            bank[r] = *v;
        }
    }
    for r in 0..3 {
        bank[25 + r] = std::array::from_fn(|c| if c == 3 { origin[r] } else { f32::from(c == r) });
    }
    if let Some(rows) = cam_rows.filter(|_| bank[11][3] != 0.0 || bank[12][3] != 0.0) {
        bank[11..14].copy_from_slice(&rows);
    }
    let shader = Arc::new(template.shader.clone());
    let mut fixed = [[0.0, 0.0, 0.0, 1.0]; 16];
    for (i, f) in template.fixed.iter().enumerate().take(16) {
        fixed[i] = *f;
    }
    let ramp = template.pieces.iter().find(|p| p.kind == 2 && p.idx == 0);
    let epoch = EPOCH.fetch_add(1, Ordering::Relaxed) + 1;
    let first = worn.at[0][0];
    let ramp_at = first + skin::VERTEX_ROOM as u32;
    let mut draws = Vec::new();
    for ((prim, vertices), at) in worn.skin.prims.iter().zip(parts).zip(&worn.at) {
        let mut regs: Vec<(usize, u32)> = template.regs.iter().map(|(r, v)| (*r as usize, *v)).collect();
        let mut set = |reg: usize, f: &dyn Fn(u32) -> u32| match regs.iter_mut().find(|(r, _)| *r == reg) {
            Some(e) => e.1 = f(e.1),
            None => regs.push((reg, f(0))),
        };
        set(0x200, &|old| (old & 0xF000_0000) | (first >> 3));
        set(0x203, &|old| (old & 0xF000_0000) | (at[0] - first));
        set(0x227, &|_| 0x8000_0000 | (at[1] - first));
        set(0x228, &|_| prim.count);
        set(0x22A, &|_| 0);
        // seen from both sides: models do not all wind their triangles the same way
        set(0x040, &|_| 0);
        set(0x092, &|_| prim.width << 16 | prim.height);
        // repeated in both directions, smooth, with its smaller sizes
        set(0x093, &|_| 0x0100_2206);
        set(0x094, &|_| (skin::levels(prim.width, prim.height) - 1) << 16);
        set(0x095, &|old| (old & 0xF000_0000) | (at[2] >> 3));
        set(0x096, &|_| 0);
        if prim.mask {
            set(0x104, &|_| 0x8061);
        }
        let mut blocks = vec![(at[0], Arc::new(vertices), epoch), (at[1], prim.indices.clone(), worn.epoch), (at[2], prim.texture.clone(), worn.epoch)];
        if let Some(ramp) = ramp {
            set(0x085, &|old| (old & 0xF000_0000) | (ramp_at >> 3));
            blocks.push((ramp_at, Arc::new(ramp.bytes.clone()), worn.epoch));
        }
        draws.push(ForeignDraw { shader: shader.clone(), regs, bank: bank.clone(), fixed, blocks: Arc::new(blocks) });
    }
    draws
}

/// must this draw of the game be left out (a part of the hero while his player wears a model of his own)?
pub fn hides<M: GpuMemory>(internal: &[u32], vs: &ShaderUnit, memory: &mut M, indexed: bool) -> bool {
    if !hero_shader(vs.bool_uniforms) || !near_player(&vs.float_uniforms[..], local_pos(), RUN_SLACK) {
        return false;
    }
    let mut s = STATE.lock().unwrap();
    if !s.skin_ready[0] || s.skins[0].is_none() {
        return false;
    }
    let sig = signature(internal) ^ ghost_mesh::vertex_hash(internal, memory, indexed);
    let place = (internal[0x0200] << 3).wrapping_add(internal[0x0203] & 0x0FFF_FFFF);
    let strict = is_player_draw(&vs.float_uniforms[..], local_pos());
    let learning = s.learning;
    let ours = claim(&mut s, sig, place, strict);
    s.learning = learning;
    ours
}

/// called for every real draw of the GPU. Records the local player's draws (and, once per model, the bytes they read)
/// and says what to draw for the partner after it
pub fn on_draw<M: GpuMemory>(internal: &[u32], vs: &ShaderUnit, fixed: &[Vec4; 16], memory: &mut M, indexed: bool) -> Replay {
    let uniforms = &vs.float_uniforms[..];
    let pos = local_pos();
    let strict = is_player_draw(uniforms, pos);
    if !strict && !near_player(uniforms, pos, RUN_SLACK) {
        let n = NEAR.load(Ordering::Relaxed);
        if n > 0 && uniforms.len() > 63 {
            let (dx, dy, dz) = (uniforms[25][3] - pos[0], uniforms[26][3] - pos[1], uniforms[27][3] - pos[2]);
            if dx.abs() < 80.0 && dz.abs() < 80.0 {
                NEAR.store(n - 1, Ordering::Relaxed);
                eprintln!("GHOSTNEAR d=({dx:.1},{dy:.1},{dz:.1}) verts {} tex {:08x}", internal[0x0228], internal[0x0082]);
            }
        }
        return Replay::none();
    }
    let sig = signature(internal) ^ ghost_mesh::vertex_hash(internal, memory, indexed);
    // where its vertices are (attribute base and first array)
    let place = (internal[0x0200] << 3).wrapping_add(internal[0x0203] & 0x0FFF_FFFF);
    let mut s = STATE.lock().unwrap();
    if !claim(&mut s, sig, place, strict) {
        return Replay::none();
    }
    let n = DUMP.load(Ordering::Relaxed);
    if n > 0 {
        DUMP.store(n - 1, Ordering::Relaxed);
        let mut line = format!("GHOSTBANK draw sig {sig:08x} verts {} tex {:08x} ord {}\n", internal[0x0228], internal[0x0082], s.ordinal);
        for r in (0x80..0xA0).chain(0x100..0x200).chain(0x200..0x240) {
            if internal[r] != 0 {
                line += &format!("  REG {r:04x} = {:08x}\n", internal[r]);
            }
        }
        for (r, v) in uniforms.iter().enumerate().take(96) {
            line += &format!("  UNI {r:02} = {:.3} {:.3} {:.3} {:.3}\n", v[0], v[1], v[2], v[3]);
        }
        eprintln!("{line}");
    }
    let mut regs = Vec::new();
    for i in POSE_FIRST..=POSE_LAST {
        regs.push((i as u8, uniforms[i]));
    }
    if uniforms.len() > 89 {
        s.camera = Some(Camera { view: [uniforms[3], uniforms[4], uniforms[5]], proj: [uniforms[86], uniforms[87], uniforms[88], uniforms[89]] });
    }
    if uniforms.len() > 13 && (uniforms[11][3] != 0.0 || uniforms[12][3] != 0.0) {
        s.cam_rows = Some([uniforms[11], uniforms[12], uniforms[13]]);
    }
    s.building.push(DrawPose { sig, regs });
    let ord = s.ordinal;
    s.ordinal += 1;

    // the bytes of this model, read once (again only when the model changes)
    if s.captured.len() <= ord {
        s.captured.resize(ord + 1, None);
    }
    if s.captured[ord].as_ref().is_none_or(|c| c.sig != sig) {
        let got = ghost_mesh::capture(internal, memory, indexed);
        if got.is_none() {
            eprintln!("GHOSTCAPTURE failed: sig {sig:08x} ord {ord} verts {} indexed {indexed}", internal[0x0228]);
        }
        s.captured[ord] = got.map(|pieces| {
            let mut regs = Vec::new();
            for (a, b) in ghost_mesh::REMOTE_RANGES {
                for r in a..b {
                    regs.push((r as u16, internal[r]));
                }
            }
            MeshDraw { sig, regs, fixed: fixed.to_vec(), bank: uniforms.to_vec(), pieces, shader: ShaderBits::of(vs) }
        });
    }

    let forced = FORCE_FOREIGN.load(Ordering::Relaxed);
    let mut out = Replay::none();
    // BLUEORB_SKIN_V1: the local player's own model, once all the parts of the hero this frame has are known
    let hero = hero_shader(vs.bool_uniforms);
    let s = &mut *s;
    if hero && s.skins.iter().any(Option::is_some) {
        if let Some(d) = s.captured[ord].take_if(|_| !s.classes.iter().any(|(x, _)| *x == sig)) {
            learn_bones(s, &d);
            s.captured[ord] = Some(d);
        }
        if s.skins[0].is_some() && !s.skin_drawn[0] {
            if let Some((_, class)) = s.classes.iter().find(|(x, _)| *x == sig) {
                gather(&mut s.seen, &class.clone(), |r| uniforms.get(r).copied());
            }
            let have = s.seen.iter().enumerate().fold(0, |m, (i, b)| m | u32::from(b.is_some()) << i);
            if have & s.wanted == s.wanted && have & skin::CORE == skin::CORE {
                if let (Some(worn), Some(template)) = (&s.skins[0], &s.template) {
                    let draws = skin_draws(worn, template, &s.seen, uniforms, s.cam_rows);
                    s.skin_drawn[0] = !draws.is_empty();
                    out.foreign.extend(draws);
                }
            }
        }
    }
    let last_ord = s.last.len().max(1) - 1;
    // BLUEORB_FOUR_V1: every partner on screen gets the same treatment, nearest slot first (the link orders its slots)
    for slot in 0..MAX_GHOSTS.min(limit()) {
        let r = &s.remotes[slot];
        let Some((cur_t, cur)) = r.cur.as_ref() else { continue };
        if cur_t.elapsed() >= STALE || cur.is_empty() {
            continue;
        }
        if FRAME_DRAWS.load(Ordering::Relaxed) >= MAX_GHOST_DRAWS_PER_FRAME {
            break;
        }
        let mut issued = 0u32;
        let mut root: Option<[f32; 3]> = None;
        // BLUEORB_SKIN_V1: this partner wears a model of his own: all his bones are in the pose, drawn once per frame
        if let (Some(worn), Some(template)) = (&s.skins[slot + 1], &s.template) {
            if s.skin_drawn[slot + 1] && hero {
                continue;
            }
            if hero {
                let mut seen = [None; skin::ROLES];
                let mut at = None;
                for (j, want) in cur.iter().enumerate() {
                    if let Some((_, class)) = s.classes.iter().find(|(x, _)| *x == want.sig) {
                        let pose = pose_at(r, j);
                        gather(&mut seen, class, |i| row(&pose.regs, i));
                        at = at.or_else(|| Some([row(&pose.regs, 25)?[3], row(&pose.regs, 26)?[3], row(&pose.regs, 27)?[3]]));
                    }
                }
                let have = seen.iter().enumerate().fold(0, |m, (i, b)| m | u32::from(b.is_some()) << i);
                let draws = if have & skin::CORE == skin::CORE { skin_draws(worn, template, &seen, uniforms, s.cam_rows) } else { Vec::new() };
                if !draws.is_empty() {
                    s.skin_drawn[slot + 1] = true;
                    DRAWN.fetch_add(draws.len() as u64, Ordering::Relaxed);
                    FRAME_DRAWS.fetch_add(draws.len() as u32, Ordering::Relaxed);
                    LAST_DRAW_MS[slot].store(now_ms(), Ordering::Relaxed);
                    for (i, x) in at.unwrap_or_default().iter().enumerate() {
                        GHOST_ROOT[slot][i].store(x.to_bits(), Ordering::Relaxed);
                    }
                    out.foreign.extend(draws);
                    continue;
                }
            }
        }
        let worn = s.skin_drawn[slot + 1] || s.skin_ready[slot + 1];
        // the same mesh at the same place in the frame: this very draw again with his pose
        if !forced {
            let nth = s.building[..s.building.len() - 1].iter().filter(|p| p.sig == sig).count();
            if let Some(j) = find_sig(cur, sig, nth) {
                let pose = pose_at(r, j);
                let mut bank: Box<[Vec4]> = uniforms.to_vec().into_boxed_slice();
                apply_pose(&mut bank, &pose.regs, true);
                root = Some([bank[25][3], bank[26][3], bank[27][3]]);
                out.classic.push(bank);
                issued += 1;
            }
        }
        // while his model is still on its way (first transfer): his draw at this place whose mesh nobody has yet is drawn with our
        // nearest mesh (this very draw) rather than nothing
        if issued == 0 && !forced {
            if let Some(want) = cur.get(ord) {
                let have = s.last.iter().any(|p| p.sig == want.sig) || s.remote_mesh.iter().any(|m| m.sig == want.sig);
                if !have && !s.building[..s.building.len() - 1].iter().any(|p| p.sig == sig) {
                    let pose = pose_at(r, ord);
                    let mut bank: Box<[Vec4]> = uniforms.to_vec().into_boxed_slice();
                    apply_pose(&mut bank, &pose.regs, true);
                    root = Some([bank[25][3], bank[26][3], bank[27][3]]);
                    out.classic.push(bank);
                    issued += 1;
                }
            }
        }
        // his draws we cannot make with our meshes, with the bytes he sent
        // (draw j goes out after our draw min(j, last) so it is made with a shader program of the same kind as his)
        for (j, want) in cur.iter().enumerate() {
            if j.min(last_ord) != ord || (worn && s.classes.iter().any(|(x, _)| *x == want.sig)) {
                continue;
            }
            let ours = s.last.iter().any(|p| p.sig == want.sig);
            if ours && !forced {
                continue;
            }
            let Some(baked) = s.remote_mesh.iter().find(|m| m.sig == want.sig) else { continue };
            let pose = pose_at(r, j);
            let mut bank: Box<[Vec4]> = uniforms.to_vec().into_boxed_slice();
            for (ri, v) in baked.draw.bank.iter().enumerate().take(bank.len()) {
                if !local_uniform(ri) {
                    bank[ri] = *v;
                }
            }
            apply_pose(&mut bank, &pose.regs, false);
            // rows 11..13 follow the camera for the draws that use them (his live rows are not identity): ours then
            if let Some(rows) = s.cam_rows {
                if bank[11][3] != 0.0 || bank[12][3] != 0.0 {
                    bank[11..14].copy_from_slice(&rows);
                }
            }
            if j == 0 {
                root = Some([bank[25][3], bank[26][3], bank[27][3]]);
            }
            let n = FDUMP.load(Ordering::Relaxed);
            if n > 0 {
                FDUMP.store(n - 1, Ordering::Relaxed);
                let mut line = format!("GHOSTFBANK slot {slot} draw {j} sig {:08x}\n", want.sig);
                for (ri, v) in bank.iter().enumerate().take(96) {
                    line += &format!("  UNI {ri:02} = {:.3} {:.3} {:.3} {:.3}\n", v[0], v[1], v[2], v[3]);
                }
                eprintln!("{line}");
            }
            out.foreign.push(ForeignDraw { shader: baked.draw.shader.clone(), regs: baked.draw.regs.clone(), bank, fixed: baked.draw.fixed, blocks: baked.blocks.clone() });
            issued += 1;
        }
        if issued > 0 {
            DRAWN.fetch_add(issued as u64, Ordering::Relaxed);
            FRAME_DRAWS.fetch_add(issued, Ordering::Relaxed);
            LAST_DRAW_MS[slot].store(now_ms(), Ordering::Relaxed);
        }
        if let Some(root) = root {
            for i in 0..3 {
                GHOST_ROOT[slot][i].store(root[i].to_bits(), Ordering::Relaxed);
            }
        }
    }
    out
}

/// projects a world point with the camera the game itself draws with (read from the GPU uniforms, so it is exact
/// whatever the game camera does). Returns (ndc right, ndc up, distance) of the top screen before any aspect scaling.
pub fn project(world: [f32; 3]) -> Option<(f32, f32, f32)> {
    let cam = STATE.lock().unwrap().camera?;
    project_with(&cam, world)
}

pub fn project_with(cam: &Camera, world: [f32; 3]) -> Option<(f32, f32, f32)> {
    let dot = |r: Vec4, p: [f32; 4]| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3] * p[3];
    let p = [world[0], world[1], world[2], 1.0];
    let c = [dot(cam.view[0], p), dot(cam.view[1], p), dot(cam.view[2], p), 1.0];
    let clip = [dot(cam.proj[0], c), dot(cam.proj[1], c), dot(cam.proj[2], c), dot(cam.proj[3], c)];
    if clip[3] <= 1e-3 {
        return None;
    }
    // the 3DS draws its screens rotated: clip.x is the vertical axis of the picture (up), clip.y the horizontal one (left)
    Some((-clip[1] / clip[3], clip[0] / clip[3], clip[3]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_matches_a_measured_frame() {
        // uniforms of the player draw at (343.285, 20, 579.857): the player is centred horizontally, a bit below the middle
        let cam = Camera {
            view: [[1.0, 0.0, 0.0, -343.2852], [0.0, 0.6771, -0.7359, 397.3023], [0.0, 0.7359, 0.6771, -712.2977]],
            proj: [[0.0, 3.732, 0.0, 0.0], [-2.2392, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0028, 32.0891], [0.0, 0.0, -1.0, 0.0]],
        };
        let (x, y, _) = project_with(&cam, [343.2852, 20.0, 579.8569]).unwrap();
        assert!(x.abs() < 0.01, "{x}");
        assert!((y + 0.193).abs() < 0.01, "{y}");
        // someone one tile to the left of the player appears on the left of the screen
        let (lx, _, _) = project_with(&cam, [325.0, 20.0, 579.8569]).unwrap();
        assert!(lx < -0.05);
    }


    /// a draw with three bones: `yaw` of the whole model around `at`, `swing` = pitch of the last bone
    fn body(sig: u32, offset: f32, yaw: f32, swing: f32, at: [f32; 3]) -> DrawPose {
        let joints = [[offset, 0.0, 0.0], [offset + 6.0, 20.0, 2.0], [offset - 8.0, 12.0, -3.0]];
        let mut regs: Vec<(u8, Vec4)> = (POSE_FIRST..=POSE_LAST).map(|r| (r as u8, [900.0, 0.0, 0.0, 1.0])).collect();
        for (k, p) in joints.iter().enumerate() {
            let (s, c) = if k == 2 { swing.sin_cos() } else { (0.0, 1.0) };
            let m = [[1.0, 0.0, 0.0, p[0]], [0.0, c, -s, p[1]], [0.0, s, c, p[2]]];
            for (r, v) in carry(&m, yaw, [0.0; 3], at).into_iter().enumerate() {
                regs[25 + 3 * k + r - POSE_FIRST].1 = v;
            }
        }
        DrawPose { sig, regs }
    }

    fn det(m: &Bone) -> f32 {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }

    fn joint(p: &DrawPose, k: usize) -> [f32; 3] {
        bone(&p.regs, 25 + 3 * k).unwrap().map(|r| r[3])
    }

    fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
        (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
    }

    #[test]
    fn a_turning_model_keeps_its_shape_across_draws() {
        use std::f32::consts::{FRAC_PI_2, PI};
        for yaw in [0.2, 0.6, FRAC_PI_2, 3.0, PI, -FRAC_PI_2, -2.5] {
            let (from, to) = ([100.0, 20.0, 50.0], [104.0, 20.0, 47.0]);
            let a = [body(1, 0.0, 0.7, 0.0, from), body(2, 15.0, 0.7, 0.0, from)];
            let b = [body(1, 0.0, 0.7 + yaw, 0.0, to), body(2, 15.0, 0.7 + yaw, 0.0, to)];
            let m = motion_between(&a, &b).unwrap();
            assert!((m.yaw - yaw).sin().abs() < 1e-3, "{} for {yaw}", m.yaw);
            for i in 0..=15 {
                let t = i as f32 / 10.0;
                let p = [0, 1].map(|d| pose_between(Some(&a[d]), &b[d], &m, t));
                for d in 0..2 {
                    for k in 0..3 {
                        assert!((det(&bone(&p[d].regs, 25 + 3 * k).unwrap()) - 1.0).abs() < 1e-3, "flattened: yaw {yaw} t {t}");
                        // the distance to a bone of the OTHER draw stays the real one
                        let (now, real) = (apart(joint(&p[d], k), joint(&p[0], 0)), apart(joint(&a[d], k), joint(&a[0], 0)));
                        assert!((now - real).abs() < 0.01, "torn apart: yaw {yaw} t {t} {now} {real}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_ends_of_a_blend_are_the_two_poses() {
        let (a, b) = ([body(1, 0.0, 0.0, 0.5, [0.0; 3])], [body(1, 0.0, 1.5, -0.6, [5.0, 0.0, 2.0])]);
        let m = motion_between(&a, &b).unwrap();
        for (t, want) in [(0.0, &a[0]), (1.0, &b[0])] {
            let p = pose_between(Some(&a[0]), &b[0], &m, t);
            for (x, y) in p.regs.iter().zip(&want.regs) {
                assert!((0..4).all(|i| (x.1[i] - y.1[i]).abs() < 1e-3), "t {t} row {} {:?} {:?}", x.0, x.1, y.1);
            }
        }
    }

    #[test]
    fn a_draw_the_last_pose_lacked_follows_the_others() {
        let (from, to) = ([0.0, 0.0, 0.0], [10.0, 0.0, 0.0]);
        let a = [body(1, 0.0, 0.0, 0.0, from)];
        let b = [body(1, 0.0, 1.5, 0.0, to), body(2, 15.0, 1.5, 0.0, to)];
        let m = motion_between(&a, &b).unwrap();
        let p = [pose_between(Some(&a[0]), &b[0], &m, 0.3), pose_between(None, &b[1], &m, 0.3)];
        assert!((apart(joint(&p[1], 0), joint(&p[0], 0)) - 15.0).abs() < 0.01);
    }

    #[test]
    fn walking_straight_goes_on_a_little_and_a_warp_is_not_blended() {
        let (a, b) = ([body(1, 0.0, 0.0, 0.0, [10.0, 0.0, 0.0])], [body(1, 0.0, 0.0, 0.0, [20.0, 0.0, 0.0])]);
        let m = motion_between(&a, &b).unwrap();
        assert!((joint(&pose_between(Some(&a[0]), &b[0], &m, 0.5), 0)[0] - 15.0).abs() < 1e-3);
        assert!((joint(&pose_between(Some(&a[0]), &b[0], &m, 1.5), 0)[0] - 25.0).abs() < 1e-3);
        assert!(motion_between(&a, &[body(1, 0.0, 0.0, 0.0, [500.0, 0.0, 0.0])]).is_none());
    }

    #[test]
    fn rows_76_to_78_are_his_only_when_they_are_a_bone() {
        let mut p = body(1, 0.0, 0.0, 0.0, [100.0, 20.0, 50.0]);
        let mut bank = vec![[7.0f32; 4]; 96];
        apply_pose(&mut bank, &p.regs, true);
        assert_eq!(bank[76], [7.0; 4]);
        for (r, w) in [(76, 102.0), (77, 30.0), (78, 45.0)] {
            let mut v = [0.0, 0.0, 0.0, w];
            v[r - 76] = 1.0;
            p.regs[r - POSE_FIRST].1 = v;
        }
        apply_pose(&mut bank, &p.regs, true);
        assert_eq!(bank[76], [1.0, 0.0, 0.0, 102.0]);
    }

    #[test]
    fn a_neighbour_is_not_a_part_of_the_player() {
        let mut s = State {
            camera: None, captured: Vec::new(), remote_mesh: Vec::new(), building: Vec::new(), last: Vec::new(), remotes: [NO_REMOTE; MAX_GHOSTS], known: Vec::new(), learning: false, held: 0, ordinal: 0, local_frame: 0, cam_rows: None,
            ..EMPTY
        };
        // the addresses and meshes measured in Slateport: the boy next to a woman
        let boy = [(0x12d0, 0x2124_c800), (0x9a4c, 0x2124_c800), (0x7b63, 0x2125_4fa0), (0xa2ea, 0x2125_9600)];
        let shadow = (0x095e, 0x201e_4b00);
        for (sig, place) in boy.into_iter().chain([shadow]) {
            assert!(claim(&mut s, sig, place, true));
        }
        s.building.push(DrawPose { sig: shadow.0, regs: Vec::new() });
        assert!(claim(&mut s, 0x5308, 0x2124_c800, false), "his body: its first bone is never at his position");
        assert!(claim(&mut s, 0x39ed, 0x2125_8a20, false), "a part with vertices of its own");
        assert!(claim(&mut s, 0x9a4c, 0x2124_c800, false), "a part leaning away");
        for (sig, place) in [(0xff6d, 0x213a_3580), (0x0bcb, 0x213a_a560)] {
            assert!(!claim(&mut s, sig, place, false), "the woman");
        }
        s.building.clear();
        assert!(!claim(&mut s, shadow.0, shadow.1, false), "her shadow, even drawn before his");
        s.local_frame += FORGET;
        assert!(!claim(&mut s, 0x5308, 0x2124_c800, false), "his model is gone from there");
    }

    #[test]
    fn player_draw_needs_the_position() {
        let mut u = vec![[0.0f32; 4]; 96];
        u[25][3] = 100.0;
        u[26][3] = 5.0;
        u[27][3] = -50.0;
        assert!(is_player_draw(&u, [100.0, 5.0, -50.0]));
        assert!(is_player_draw(&u, [103.0, 5.0, -50.0]));
        assert!(!is_player_draw(&u, [107.0, 5.0, -50.0]));
    }

    struct Flat(Vec<u8>);

    impl GpuMemory for Flat {
        fn read(&mut self, addr: u32, out: &mut [u8]) {
            let a = addr as usize;
            out.copy_from_slice(&self.0[a..a + out.len()]);
        }
        fn write(&mut self, addr: u32, data: &[u8]) {
            let a = addr as usize;
            self.0[a..a + data.len()].copy_from_slice(data);
        }
    }

    fn sample_draw(sig: u32) -> MeshDraw {
        MeshDraw {
            sig,
            regs: vec![(0x200, 0x0300_0000), (0x202, 0x5000_0000), (0x228, 12), (0x227, 0x8000_0000), (0x085, 0x0300_0000)],
            fixed: vec![[0.0, 0.0, 0.0, 1.0]; 16],
            bank: (0..96).map(|i| [i as f32, 1.0, 2.0, 3.0]).collect(),
            pieces: vec![
                Piece { kind: 0, idx: 0, bytes: vec![1; 300] },
                Piece { kind: 1, idx: 0, bytes: vec![2; 24] },
                Piece { kind: 2, idx: 0, bytes: vec![3; 64] },
            ],
            shader: ShaderBits { program: vec![1, 2, 3], descriptors: vec![7], entry: 4, ints: [[1, 2, 3, 4]; 4], bools: 5 },
        }
    }

    #[test]
    fn a_mesh_survives_the_wire() {
        let d = sample_draw(0xABCD);
        let back = decode_mesh(&encode_mesh(std::slice::from_ref(&d))).expect("decodes");
        assert_eq!(back, vec![d]);
    }

    #[test]
    fn network_garbage_is_not_a_mesh() {
        let bytes = encode_mesh(&[sample_draw(1)]);
        assert!(decode_mesh(&[]).is_none());
        assert!(decode_mesh(&bytes[..bytes.len() - 5]).is_none());
        let mut wrong_magic = bytes.clone();
        wrong_magic[0] ^= 0xFF;
        assert!(decode_mesh(&wrong_magic).is_none());
        let mut huge = bytes.clone();
        huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_mesh(&huge).is_none());
    }

    #[test]
    fn relocation_points_the_registers_at_the_fake_block() {
        let d = sample_draw(9);
        let (regs, placed) = ghost_mesh::relocate(&d.regs, &d.pieces, 2);
        let block = ghost_mesh::FAKE_BASE + 2 * ghost_mesh::DRAW_BLOCK;
        let get = |r: usize| regs.iter().find(|(x, _)| *x == r).map(|(_, v)| *v);
        assert_eq!(get(0x200).unwrap() & 0x0FFF_FFFF, block >> 3);
        assert_eq!(get(0x085).unwrap() & 0x0FFF_FFFF, placed[2].0 >> 3);
        // pieces are inside the block, aligned and apart
        for w in placed.windows(2) {
            assert!(w[1].0 >= w[0].0 + w[0].1.len() as u32);
        }
        assert!(placed.iter().all(|(a, b)| *a >= block && *a + b.len() as u32 <= block + ghost_mesh::DRAW_BLOCK && a % 0x100 == 0));
    }

    #[test]
    fn the_overlay_serves_fake_addresses_and_leaves_the_rest() {
        let mut inner = Flat((0..64).collect());
        let blocks = Arc::new(vec![(ghost_mesh::FAKE_BASE + 0x100, Arc::new(vec![9u8, 8, 7, 6]), 5u64)]);
        let mut over = ghost_mesh::Overlay { inner: &mut inner, blocks };
        let mut out = [0u8; 4];
        over.read(ghost_mesh::FAKE_BASE + 0x100, &mut out);
        assert_eq!(out, [9, 8, 7, 6]);
        over.read(8, &mut out);
        assert_eq!(out, [8, 9, 10, 11]);
        assert_eq!(over.translate(ghost_mesh::FAKE_BASE + 4), ghost_mesh::FAKE_BASE + 4);
        assert_eq!(over.watch(ghost_mesh::FAKE_BASE + 0x101, 2), Some(5));
        assert!(over.unchanged(ghost_mesh::FAKE_BASE + 0x100, 4, 5));
        assert!(!over.unchanged(ghost_mesh::FAKE_BASE + 0x100, 4, 6));
        // the game's memory is never written through the fake range
        over.write(ghost_mesh::FAKE_BASE + 0x100, &[1, 1]);
        over.write(0, &[42]);
        assert_eq!(inner.0[0], 42);
    }

    #[test]
    fn an_installed_draw_is_found_by_signature() {
        let sig = 0x5EED_0001;
        assert!(!has_remote_mesh(sig as u64));
        assert!(!install_remote_mesh(sig as u64 + 1, &encode_mesh(&[sample_draw(sig)])), "id must match the draw");
        assert!(install_remote_mesh(sig as u64, &encode_mesh(&[sample_draw(sig)])));
        assert!(has_remote_mesh(sig as u64));
        // still wanted: another signature, unknown locally
        assert_eq!(missing_mesh(&[sig, 0x5EED_0002]).filter(|m| *m == 0x5EED_0002), Some(0x5EED_0002));
        set_enabled(true);
        set_enabled(false);
        assert!(!has_remote_mesh(sig as u64), "disabling forgets the partner's meshes");
    }
}
