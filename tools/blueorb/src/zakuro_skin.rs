//! BLUEORB_SKIN_V1: the player drawn as a 3D model of his own (`.glb` files he puts in the `skins` folder).
//!
//! The game animates its hero with a palette of bones, read from the GPU uniforms of the hero's draws (see `ghost.rs`). Each bone is
//! recognised by the place of its vertices in the bind pose, the model's joints by their names. Every frame the model takes
//! the hero's rotations with its own bone lengths, is skinned here and drawn with the hero's own material.
//! A `.glb` must be a humanoid facing +Z, Y up, textures as PNG inside the file.
use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

use super::ghost::Vec4;

pub type Bone = [Vec4; 3];
type V3 = [f32; 3];
type M3 = [[f32; 3]; 3];

pub const PELVIS: usize = 0;
pub const SPINE: usize = 1;
pub const CHEST: usize = 2;
pub const HEAD: usize = 3;
/// left limbs at 4.., right limbs at 10..: upper arm, forearm, hand, thigh, calf, foot
pub const LEFT: usize = 4;
pub const RIGHT: usize = 10;
pub const ROLES: usize = 16;
/// without these the hero's pose is not known well enough: the normal hero is drawn
pub const CORE: u32 = 1 << PELVIS | 1 << HEAD | limbs(LEFT) | limbs(RIGHT);
const fn limbs(side: usize) -> u32 {
    1 << side | 1 << (side + 3) | 1 << (side + 4) | 1 << (side + 5)
}

/// the hero's model (bind pose, world units): height, pelvis and the sole under an ankle
const HERO_HEIGHT: f32 = 30.0;
const HERO_HEAD: f32 = 21.5;
const HERO_PELVIS: V3 = [0.0, 11.0, 0.0];
const HERO_FOOT_X: f32 = 1.9;
const HERO_TOE_Z: f32 = 2.6;

const MAX_FILE: usize = 64 << 20;
/// files also come from other players: no more than this is unpacked, whatever they claim
const MAX_JSON: usize = 8 << 20;
const MAX_NODES: usize = 1 << 14;
const MAX_PIXELS: usize = 512 << 20;
/// (the last 64 KB before the textures hold the light ramp)
pub const VERTEX_ROOM: usize = (2 << 20) - 0x1_0000;
pub const TEXTURE_ROOM: usize = 6 << 20;
pub const MAX_PRIMS: usize = 16;

pub struct Vertex {
    pub pos: V3,
    pub normal: V3,
    pub uv: [f32; 2],
    pub joints: [u16; 4],
    pub weights: [f32; 4],
}

pub struct Prim {
    pub vertices: Vec<Vertex>,
    pub count: u32,
    /// u16 little endian, as the GPU reads them
    pub indices: Arc<Vec<u8>>,
    /// 8x8 morton tiles, RGBA8 as the GPU reads it
    pub texture: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub mask: bool,
}

struct Joint {
    parent: Option<usize>,
    role: Option<usize>,
    at: V3,
    /// turns the model's bind pose limb into the hero's (T-pose)
    fix: M3,
}

pub struct Skin {
    pub prims: Vec<Prim>,
    joints: Vec<Joint>,
    order: Vec<usize>,
    pelvis: usize,
    feet: [usize; 2],
    floor: f32,
    toe: f32,
    scale: f32,
}

const ONE: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn mul(k: f32, a: V3) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn turn(m: &M3, v: V3) -> V3 {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}
fn times(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}
fn unit(v: V3) -> Option<V3> {
    let l = dot(v, v).sqrt();
    (l.is_finite() && l > 1e-6).then(|| mul(1.0 / l, v))
}
/// the smallest rotation that takes direction `a` to direction `b`
fn between(a: V3, b: V3) -> M3 {
    let (Some(a), Some(b)) = (unit(a), unit(b)) else { return ONE };
    let c = dot(a, b);
    if c < -0.999 {
        return ONE;
    }
    let v = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let x: M3 = [[0.0, -v[2], v[1]], [v[2], 0.0, -v[0]], [-v[1], v[0], 0.0]];
    let xx = times(&x, &x);
    std::array::from_fn(|r| std::array::from_fn(|k| ONE[r][k] + x[r][k] + xx[r][k] / (1.0 + c)))
}

fn rotation(b: &Bone) -> M3 {
    std::array::from_fn(|r| [b[r][0], b[r][1], b[r][2]])
}
fn place(b: &Bone, p: V3) -> V3 {
    std::array::from_fn(|r| dot([b[r][0], b[r][1], b[r][2]], p) + b[r][3])
}

/// which part of the hero a bone is, from the centre of the vertices it moves in the bind pose and how near the middle of the
/// body they start (a collar bone starts under the neck, an arm does not); the score is 0 for a perfect match. Fits both heroes
pub fn hero_role(c: V3, inner: f32) -> Option<(usize, f32)> {
    if c[1] > 23.5 && c[0].abs() < 3.0 {
        return Some((HEAD, (c[1] - 27.0).abs() * 0.1 + c[0].abs()));
    }
    let side = if c[0] > 0.0 { LEFT } else { RIGHT };
    let x = c[0].abs();
    if (2.3..5.2).contains(&x) && (18.0..21.5).contains(&c[1]) {
        return (inner > 1.6).then(|| (side, (x - 3.2).abs()));
    }
    let known: [(usize, V3, f32); 8] = [
        (PELVIS, [0.0, 11.0, 0.0], 1.2),
        (SPINE, [0.0, 13.6, 0.9], 1.0),
        (CHEST, [0.0, 19.1, 0.4], 1.5),
        (side + 1, [6.5, 19.5, 0.0], 0.9),
        (side + 2, [10.8, 19.5, 0.2], 0.8),
        (side + 3, [1.8, 9.0, 0.2], 1.3),
        (side + 4, [1.8, 4.7, -0.1], 1.6),
        (side + 5, [1.9, 0.8, 0.0], 0.78),
    ];
    known
        .iter()
        .map(|(role, at, reach)| (*role, dot(sub([x, c[1], c[2]], *at), sub([x, c[1], c[2]], *at)).sqrt(), *reach))
        .filter(|(_, d, reach)| d < reach)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(role, d, _)| (role, d))
}

/// the bones a hero draw uses: (role, place in the draw's palette, score). `layout`: stride, then byte offset and count of the
/// bone indices and weights (count 0 = the whole draw follows bone 0)
pub fn hero_bones(vertices: &[u8], stride: usize, bones_at: usize, weights_at: usize, n: usize, used: impl Iterator<Item = usize>) -> Vec<(usize, usize, f32)> {
    let mut sums = [[0f32; 4]; 32];
    let mut inner = [f32::MAX; 32];
    let mut seen = vec![false; vertices.len() / stride.max(1)];
    for i in used {
        if i >= seen.len() || std::mem::replace(&mut seen[i], true) {
            continue;
        }
        let v = &vertices[i * stride..(i + 1) * stride];
        let f = |o: usize| f32::from_le_bytes([v[o], v[o + 1], v[o + 2], v[o + 3]]);
        let p = [f(0), f(4), f(8)];
        let mut give = |bone: usize, w: f32| {
            if bone < 32 && w > 0.0 {
                for k in 0..3 {
                    sums[bone][k] += p[k] * w;
                }
                sums[bone][3] += w;
                inner[bone] = inner[bone].min(p[0].abs());
            }
        };
        if n == 0 {
            give(0, 1.0);
        }
        for k in 0..n {
            give(v[bones_at + k] as usize, v[weights_at + k] as f32);
        }
    }
    let mut out = Vec::new();
    for (bone, s) in sums.iter().enumerate() {
        if s[3] > 0.0 {
            if let Some((role, score)) = hero_role([s[0] / s[3], s[1] / s[3], s[2] / s[3]], inner[bone]) {
                // a rigid accessory (hat, bracelet) is only right when nothing better is there
                out.push((role, bone, score + if n == 0 { 0.5 } else { 0.0 }));
            }
        }
    }
    out
}

fn role_of(name: &str) -> Option<usize> {
    let low = name.to_lowercase();
    let low = low.rsplit(':').next().unwrap_or(&low);
    let flat: String = low.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let words: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    if flat.contains("twist") || flat.contains("roll") {
        return None;
    }
    let side = if words.contains(&"l") || flat.contains("left") {
        Some(LEFT)
    } else if words.contains(&"r") || flat.contains("right") {
        Some(RIGHT)
    } else {
        None
    };
    let Some(side) = side else {
        return match () {
            _ if flat.ends_with("pelvis") || flat.ends_with("hips") => Some(PELVIS),
            _ if flat.ends_with("head") => Some(HEAD),
            _ if flat.contains("chest") => Some(CHEST),
            _ if flat.contains("spine") => Some(SPINE),
            _ => None,
        };
    };
    let core = words.iter().filter(|w| **w != "l" && **w != "r").copied().collect::<String>();
    let part = match () {
        _ if core.contains("forearm") || core.contains("lowerarm") => 1,
        _ if core.ends_with("arm") => 0,
        _ if core.ends_with("hand") => 2,
        _ if core.contains("thigh") || core.contains("upleg") || core.contains("upperleg") => 3,
        _ if core.contains("calf") || core.contains("shin") || core.ends_with("leg") => 4,
        _ if core.ends_with("foot") => 5,
        _ => return None,
    };
    Some(side + part)
}

fn num(v: &Value) -> Option<usize> {
    v.as_u64().map(|n| n as usize)
}

struct Glb<'a> {
    json: Value,
    bin: &'a [u8],
}

impl Glb<'_> {
    fn view(&self, i: usize) -> Option<(&[u8], Option<usize>)> {
        let v = self.json["bufferViews"].get(i)?;
        let at = num(&v["byteOffset"]).unwrap_or(0);
        let bytes = self.bin.get(at..at.checked_add(num(&v["byteLength"])?)?)?;
        Some((bytes, num(&v["byteStride"])))
    }
    /// an accessor as numbers (normalized integers become 0..1)
    fn numbers(&self, i: usize, width: usize) -> Option<Vec<f32>> {
        let a = self.json["accessors"].get(i)?;
        if a.get("sparse").is_some() {
            return None;
        }
        let (kind, count) = (num(&a["componentType"])?, num(&a["count"])?);
        let have = match a["type"].as_str()? {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            _ => return None,
        };
        let size = match kind {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return None,
        };
        if have != width || count > 1 << 20 {
            return None;
        }
        let normalized = a["normalized"].as_bool().unwrap_or(false);
        let (bytes, stride) = self.view(num(&a["bufferView"])?)?;
        let (stride, start) = (stride.unwrap_or(have * size), num(&a["byteOffset"]).unwrap_or(0));
        let mut out = Vec::with_capacity(count * width);
        for i in 0..count {
            for k in 0..width {
                let at = start.checked_add(i.checked_mul(stride)?)?.checked_add(k * size)?;
                let b = bytes.get(at..at + size)?;
                let n = match kind {
                    5120 => b[0] as i8 as f32 / if normalized { 127.0 } else { 1.0 },
                    5121 => b[0] as f32 / if normalized { 255.0 } else { 1.0 },
                    5122 => i16::from_le_bytes([b[0], b[1]]) as f32 / if normalized { 32767.0 } else { 1.0 },
                    5123 => u16::from_le_bytes([b[0], b[1]]) as f32 / if normalized { 65535.0 } else { 1.0 },
                    5125 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
                    _ => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                };
                out.push(if n.is_finite() { n } else { return None });
            }
        }
        Some(out)
    }
}

struct Picture {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

fn decode_png(bytes: &[u8]) -> Option<Picture> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let size = reader.output_buffer_size().filter(|s| *s <= 256 << 20)?;
    let mut raw = vec![0; size];
    let info = reader.next_frame(&mut raw).ok()?;
    let raw = &raw[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::GrayscaleAlpha => raw.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        _ => return None,
    };
    Some(Picture { width: info.width as usize, height: info.height as usize, rgba })
}

/// the picture at a size the GPU takes (powers of two, at most `limit`), averaged, in the GPU's tile order
/// followed by its smaller sizes (down to 8 pixels), so that small details do not flicker from afar
fn tiles(p: &Picture, limit: usize) -> (Vec<u8>, u32, u32) {
    let fit = |n: usize| n.next_power_of_two().clamp(8, limit);
    let (w, h) = (fit(p.width), fit(p.height));
    let mut out = Vec::new();
    for level in 0..levels(w as u32, h as u32) {
        out.extend(tiled(p, w >> level, h >> level));
    }
    (out, w as u32, h as u32)
}

/// how many sizes a texture has
pub fn levels(w: u32, h: u32) -> u32 {
    w.trailing_zeros().min(h.trailing_zeros()) - 2
}

fn tiled(p: &Picture, w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let (x0, y0) = (x * p.width / w, y * p.height / h);
            let (x1, y1) = (((x + 1) * p.width / w).max(x0 + 1), ((y + 1) * p.height / h).max(y0 + 1));
            let mut sum = [0u64; 4];
            let mut plain = [0u64; 3];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let c = &p.rgba[(sy * p.width + sx) * 4..][..4];
                    for k in 0..3 {
                        sum[k] += c[k] as u64 * c[3] as u64;
                        plain[k] += c[k] as u64;
                    }
                    sum[3] += c[3] as u64;
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as u64;
            // the colour hidden under transparent pixels does not count
            let color = |k: usize| if k == 3 { sum[3] / n } else if sum[3] > 0 { sum[k] / sum[3] } else { plain[k] / n };
            let morton = (0..3).fold(0, |m, b| m | ((x >> b & 1) << (2 * b)) | ((y >> b & 1) << (2 * b + 1)));
            let at = (((y / 8) * (w / 8) + x / 8) * 64 + morton) * 4;
            for k in 0..4 {
                out[at + 3 - k] = color(k) as u8;
            }
        }
    }
    out
}

impl Skin {
    pub fn parse(file: &[u8]) -> Result<Skin, String> {
        let word = |at: usize| file.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
        let bad = || "fichier .glb illisible".to_owned();
        if file.len() > MAX_FILE || file.get(..4) != Some(b"glTF") || word(4) != Some(2) {
            return Err(bad());
        }
        let n = word(12).filter(|n| *n <= MAX_JSON).ok_or_else(bad)?;
        let json = file.get(20..20usize.checked_add(n).ok_or_else(bad)?).ok_or_else(bad)?;
        let bin_len = word(20 + n).ok_or_else(bad)?;
        let bin = file.get(28 + n..(28 + n).checked_add(bin_len).ok_or_else(bad)?).ok_or_else(bad)?;
        let glb = Glb { json: serde_json::from_slice(json).map_err(|_| bad())?, bin };
        let j = &glb.json;

        // the skeleton
        let nodes = j["nodes"].as_array().filter(|n| n.len() <= MAX_NODES).ok_or_else(bad)?;
        let owner = nodes.iter().find(|n| n.get("skin").is_some() && n.get("mesh").is_some()).ok_or("ce modèle n'a pas de squelette")?;
        let skin = j["skins"].get(num(&owner["skin"]).ok_or_else(bad)?).ok_or_else(bad)?;
        let ids: Vec<usize> = skin["joints"].as_array().ok_or_else(bad)?.iter().filter_map(num).collect();
        let inverse = num(&skin["inverseBindMatrices"]).and_then(|i| glb.numbers(i, 16)).ok_or_else(bad)?;
        if ids.is_empty() || ids.len() > 512 || inverse.len() != ids.len() * 16 {
            return Err(bad());
        }
        let mut above = vec![None; nodes.len()];
        for (i, n) in nodes.iter().enumerate() {
            for c in n["children"].as_array().into_iter().flatten().filter_map(num) {
                if c < above.len() {
                    above[c] = Some(i);
                }
            }
        }
        let mut joints = Vec::new();
        let mut spine = false;
        for (i, id) in ids.iter().enumerate() {
            let m = &inverse[i * 16..(i + 1) * 16];
            // p = -A^-1 t, by Cramer's rule (columns of A)
            let (a, b, c, t) = ([m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]], [-m[12], -m[13], -m[14]]);
            let cross = |a: V3, b: V3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
            let det = dot(a, cross(b, c));
            if det.abs() < 1e-12 {
                return Err(bad());
            }
            let at = [dot(t, cross(b, c)) / det, dot(a, cross(t, c)) / det, dot(a, cross(b, t)) / det];
            let mut role = nodes.get(*id).and_then(|n| n["name"].as_str()).and_then(role_of);
            if role == Some(SPINE) && std::mem::replace(&mut spine, true) {
                role = Some(CHEST);
            }
            let mut up = above.get(*id).copied().flatten();
            let mut parent = None;
            for _ in 0..nodes.len() {
                let Some(u) = up else { break };
                parent = ids.iter().position(|x| *x == u);
                if parent.is_some() {
                    break;
                }
                up = above[u];
            }
            joints.push(Joint { parent, role, at, fix: ONE });
        }
        let find = |joints: &[Joint], role: usize| joints.iter().position(|j| j.role == Some(role));
        for role in 0..ROLES {
            if CORE >> role & 1 == 1 && find(&joints, role).is_none() {
                return Err("squelette non reconnu (il faut un personnage humanoïde aux os nommés)".to_owned());
            }
        }
        let pelvis = find(&joints, PELVIS).unwrap();
        for side in [LEFT, RIGHT] {
            let out = if side == LEFT { [1.0, 0.0, 0.0] } else { [-1.0, 0.0, 0.0] };
            let down = [0.0, -1.0, 0.0];
            for (role, to) in [(side, out), (side + 1, out), (side + 3, down), (side + 4, down)] {
                if let (Some(a), Some(b)) = (find(&joints, role), find(&joints, role + 1)) {
                    joints[a].fix = between(sub(joints[b].at, joints[a].at), to);
                }
            }
            if let (Some(arm), Some(hand)) = (find(&joints, side + 1), find(&joints, side + 2)) {
                joints[hand].fix = joints[arm].fix;
            }
            // some rigs hang the legs on the spine
            let thigh = find(&joints, side + 3).unwrap();
            joints[thigh].parent = Some(pelvis);
        }
        let depth = |mut i: usize| {
            let mut d = 0;
            while let Some(p) = joints[i].parent {
                (i, d) = (p, d + 1);
                if d > joints.len() {
                    return None;
                }
            }
            Some(d)
        };
        let depths: Vec<usize> = (0..joints.len()).map(depth).collect::<Option<_>>().ok_or_else(bad)?;
        let mut order: Vec<usize> = (0..joints.len()).collect();
        order.sort_by_key(|i| depths[*i]);

        // the mesh
        let mesh = j["meshes"].get(num(&owner["mesh"]).ok_or_else(bad)?).ok_or_else(bad)?;
        let mut prims = Vec::new();
        let mut pictures = Vec::new();
        // several parts often share a picture: it is unpacked once
        let mut unpacked: HashMap<usize, Arc<Picture>> = HashMap::new();
        let parts = mesh["primitives"].as_array().ok_or_else(bad)?;
        if parts.len() > MAX_PRIMS {
            return Err("modèle trop lourd".to_owned());
        }
        for p in parts {
            if p.get("mode").and_then(Value::as_u64).unwrap_or(4) != 4 {
                return Err(bad());
            }
            let get = |name: &str, width| num(&p["attributes"][name]).and_then(|i| glb.numbers(i, width));
            let pos = get("POSITION", 3).ok_or_else(bad)?;
            let count = pos.len() / 3;
            let (Some(js), Some(ws)) = (get("JOINTS_0", 4), get("WEIGHTS_0", 4)) else { return Err("une partie du modèle n'est pas liée au squelette".to_owned()) };
            let normal = get("NORMAL", 3).ok_or("modèle sans normales")?;
            let uv = get("TEXCOORD_0", 2).unwrap_or_else(|| vec![0.0; count * 2]);
            let index = match num(&p["indices"]) {
                Some(i) => glb.numbers(i, 1).ok_or_else(bad)?,
                None => (0..count).map(|i| i as f32).collect(),
            };
            if js.len() != count * 4 || ws.len() != count * 4 || normal.len() != count * 3 || uv.len() != count * 2 {
                return Err(bad());
            }
            if count == 0 || count > 0xFFFF || index.is_empty() || index.len() > 0xFFFF || index.iter().any(|i| *i as usize >= count) {
                return Err("modèle trop lourd (65 535 sommets au plus par partie)".to_owned());
            }
            let mut vertices = Vec::with_capacity(count);
            for i in 0..count {
                let w = &ws[i * 4..i * 4 + 4];
                let sum: f32 = w.iter().sum();
                let joint: [u16; 4] = std::array::from_fn(|k| js[i * 4 + k] as u16);
                if sum <= 0.0 || (0..4).any(|k| w[k] > 0.0 && joint[k] as usize >= joints.len()) {
                    return Err(bad());
                }
                vertices.push(Vertex {
                    pos: [pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2]],
                    normal: [normal[i * 3], normal[i * 3 + 1], normal[i * 3 + 2]],
                    uv: [uv[i * 2], 1.0 - uv[i * 2 + 1]],
                    joints: joint,
                    weights: std::array::from_fn(|k| w[k] / sum),
                });
            }
            let material = num(&p["material"]).and_then(|m| j["materials"].get(m)).cloned().unwrap_or_default();
            let base = &material["pbrMetallicRoughness"];
            let picture = match num(&base["baseColorTexture"]["index"]) {
                Some(t) => {
                    let i = num(&j["textures"][t]["source"]).ok_or_else(bad)?;
                    let image = j["images"].get(i).ok_or_else(bad)?;
                    if let Some(same) = unpacked.get(&i) {
                        same.clone()
                    } else {
                        let bytes = num(&image["bufferView"]).and_then(|v| glb.view(v)).ok_or("texture absente du fichier .glb")?.0;
                        let picture = Arc::new(decode_png(bytes).ok_or("texture illisible (PNG seulement)")?);
                        unpacked.insert(i, picture.clone());
                        if unpacked.values().map(|p| p.rgba.len()).sum::<usize>() > MAX_PIXELS {
                            return Err("modèle trop lourd".to_owned());
                        }
                        picture
                    }
                }
                None => {
                    let c: [u8; 4] = std::array::from_fn(|k| (base["baseColorFactor"][k].as_f64().unwrap_or(1.0).clamp(0.0, 1.0).powf(if k < 3 { 1.0 / 2.2 } else { 1.0 }) * 255.0) as u8);
                    Arc::new(Picture { width: 8, height: 8, rgba: c.repeat(64) })
                }
            };
            pictures.push(picture);
            prims.push(Prim {
                count: index.len() as u32,
                indices: Arc::new(index.iter().flat_map(|i| (*i as u16).to_le_bytes()).collect()),
                vertices,
                texture: Arc::new(Vec::new()),
                width: 0,
                height: 0,
                mask: material["alphaMode"].as_str() == Some("MASK"),
            });
        }
        let room: usize = prims.iter().map(|p| p.vertices.len() * 32 + p.indices.len() + 0x200).sum();
        if prims.is_empty() || prims.len() > MAX_PRIMS || room > VERTEX_ROOM {
            return Err("modèle trop lourd".to_owned());
        }
        for limit in [1024, 512, 256] {
            for (prim, picture) in prims.iter_mut().zip(&pictures) {
                let (bytes, w, h) = tiles(picture, limit);
                (prim.texture, prim.width, prim.height) = (Arc::new(bytes), w, h);
            }
            if prims.iter().map(|p| p.texture.len()).sum::<usize>() <= TEXTURE_ROOM {
                break;
            }
        }
        let all = || prims.iter().flat_map(|p| p.vertices.iter());
        let low = all().map(|v| v.pos[1]).fold(f32::MAX, f32::min);
        let high = all().map(|v| v.pos[1]).fold(f32::MIN, f32::max);
        if high - low < 1e-6 {
            return Err(bad());
        }
        let feet = [find(&joints, LEFT + 5).unwrap(), find(&joints, RIGHT + 5).unwrap()];
        // hair or ears make a model tall: its head joint counts as much as its top
        let head = joints[find(&joints, HEAD).unwrap()].at[1] - low;
        let whole = HERO_HEIGHT / (high - low);
        let scale = if head > 0.0 { (whole * HERO_HEAD / head).sqrt().clamp(whole * 0.9, whole * 1.2) } else { whole };
        Ok(Skin { prims, order, pelvis, floor: low, toe: HERO_TOE_Z / scale, scale, feet, joints })
    }

    /// the rotation and the place of every joint for the hero's bones of this frame
    fn pose(&self, bones: &[Option<Bone>; ROLES]) -> Option<Vec<(M3, V3)>> {
        let hips = bones[PELVIS]?;
        let mut out = vec![(ONE, [0.0; 3]); self.joints.len()];
        let root = (rotation(&hips), place(&hips, HERO_PELVIS));
        out[self.pelvis] = root;
        for &i in &self.order {
            if i == self.pelvis {
                continue;
            }
            let j = &self.joints[i];
            let mut from = self.pelvis;
            // joints above the pelvis (the rig's root) follow it
            let mut up = j.parent;
            while let Some(p) = up {
                if p == self.pelvis {
                    from = j.parent.unwrap();
                    break;
                }
                up = self.joints[p].parent;
            }
            let (r, at) = out[from];
            let here = add(at, mul(self.scale, turn(&r, sub(j.at, self.joints[from].at))));
            let mine = match j.role.and_then(|role| bones[role]) {
                Some(b) => times(&rotation(&b), &j.fix),
                None => r,
            };
            out[i] = (mine, here);
        }
        // legs of another length: the soles go where the hero's are
        let mut hero = f32::MAX;
        let mut ours = f32::MAX;
        for (side, foot) in [(LEFT, self.feet[0]), (RIGHT, self.feet[1])] {
            let b = bones[side + 5]?;
            let x = if side == LEFT { HERO_FOOT_X } else { -HERO_FOOT_X };
            let (r, at) = out[foot];
            let ankle = self.joints[foot].at;
            for toe in [0.0, 1.0] {
                hero = hero.min(place(&b, [x, 0.0, toe * HERO_TOE_Z])[1]);
                ours = ours.min(at[1] + self.scale * turn(&r, [0.0, self.floor - ankle[1], toe * self.toe])[1]);
            }
        }
        for (_, at) in &mut out {
            at[1] += hero - ours;
        }
        Some(out)
    }

    /// the vertices of every part (position, normal, uv as f32) around the returned origin
    pub fn skinned(&self, bones: &[Option<Bone>; ROLES]) -> Option<(V3, Vec<Vec<u8>>)> {
        let pose = self.pose(bones)?;
        let origin = pose[self.pelvis].1;
        if !origin.iter().all(|x| x.is_finite()) {
            return None;
        }
        let parts = self.prims.iter().map(|prim| {
            let lift = if prim.mask { 0.04 } else { 0.0 };
            let mut out = Vec::with_capacity(prim.vertices.len() * 32);
            for v in &prim.vertices {
                let (mut p, mut n) = ([0f32; 3], [0f32; 3]);
                for k in 0..4 {
                    let w = v.weights[k];
                    if w > 0.0 {
                        let (r, at) = &pose[v.joints[k] as usize];
                        let off = sub(v.pos, self.joints[v.joints[k] as usize].at);
                        p = add(p, mul(w, add(sub(*at, origin), mul(self.scale, turn(r, off)))));
                        n = add(n, mul(w, turn(r, v.normal)));
                    }
                }
                let n = unit(n).unwrap_or([0.0, 1.0, 0.0]);
                let p = add(p, mul(lift, n));
                for x in p.into_iter().chain(n).chain(v.uv) {
                    out.extend_from_slice(&x.to_le_bytes());
                }
            }
            out
        });
        Some((origin, parts.collect()))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// a stick figure in A-pose, 10 units tall, built as a real `.glb`
    pub fn figure() -> Vec<u8> {
        let mut joints: Vec<(String, Option<usize>, V3)> = vec![
            ("Root".into(), None, [0.0, 0.0, 0.0]),
            ("Bip01_Pelvis".into(), Some(0), [0.0, 4.0, 0.0]),
            ("Bip01_Spine".into(), Some(1), [0.0, 5.0, 0.0]),
            ("Bip01_Spine1".into(), Some(2), [0.0, 6.0, 0.0]),
            ("Bip01_Head".into(), Some(3), [0.0, 8.0, 0.0]),
        ];
        for (s, n) in [(1.0, "L"), (-1.0, "R")] {
            let b = joints.len();
            for (name, parent, at) in [
                ("UpperArm", 3, [s, 7.0, 0.0]),
                ("Forearm", b, [s * 2.0, 6.0, 0.0]),
                ("Hand", b + 1, [s * 3.0, 5.0, 0.0]),
                ("Thigh", 2, [s * 0.5, 4.0, 0.0]),
                ("Calf", b + 3, [s * 0.5, 2.0, 0.0]),
                ("Foot", b + 4, [s * 0.5, 0.5, 0.0]),
            ] {
                joints.push((format!("Bip01_{n}_{name}"), Some(parent), at));
            }
        }
        let mut points: Vec<(V3, u8)> = joints.iter().enumerate().skip(1).map(|(i, j)| (j.2, i as u8)).collect();
        points.extend([([0.5, 0.0, 0.0], 10), ([0.0, 10.0, 0.0], 4)]);
        let mut bin = Vec::new();
        let mut views = Vec::new();
        let mut push = |bytes: Vec<u8>| {
            views.push(format!(r#"{{"buffer":0,"byteOffset":{},"byteLength":{}}}"#, bin.len(), bytes.len()));
            bin.extend(bytes);
        };
        let floats = |v: Vec<f32>| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let n = points.len();
        push(floats(points.iter().flat_map(|p| p.0).collect()));
        push(floats(points.iter().flat_map(|_| [0.0, 0.0, 1.0]).collect()));
        push(points.iter().flat_map(|p| [p.1, 0, 0, 0]).collect());
        push(floats(points.iter().flat_map(|_| [1.0, 0.0, 0.0, 0.0]).collect()));
        push(floats(joints.iter().flat_map(|j| [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -j.2[0], -j.2[1], -j.2[2], 1.0]).collect()));
        let nodes: Vec<String> = (0..joints.len())
            .map(|i| {
                let kids: Vec<String> = (0..joints.len()).filter(|k| joints[*k].1 == Some(i)).map(|k| k.to_string()).collect();
                let kids = if kids.is_empty() { String::new() } else { format!(r#","children":[{}]"#, kids.join(",")) };
                format!(r#"{{"name":"{}"{kids}}}"#, joints[i].0)
            })
            .chain([r#"{"mesh":0,"skin":0}"#.to_owned()])
            .collect();
        let ids: Vec<String> = (0..joints.len()).map(|i| i.to_string()).collect();
        let mut json = format!(
            r#"{{"asset":{{"version":"2.0"}},"nodes":[{}],"skins":[{{"joints":[{}],"inverseBindMatrices":4}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1,"JOINTS_0":2,"WEIGHTS_0":3}}}}]}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":{n},"type":"VEC3"}},{{"bufferView":1,"componentType":5126,"count":{n},"type":"VEC3"}},{{"bufferView":2,"componentType":5121,"count":{n},"type":"VEC4"}},{{"bufferView":3,"componentType":5126,"count":{n},"type":"VEC4"}},{{"bufferView":4,"componentType":5126,"count":{},"type":"MAT4"}}],"bufferViews":[{}]}}"#,
            nodes.join(","),
            ids.join(","),
            joints.len(),
            views.join(",")
        )
        .into_bytes();
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let mut out = b"glTF".to_vec();
        for w in [2, (28 + json.len() + bin.len()) as u32, json.len() as u32] {
            out.extend(w.to_le_bytes());
        }
        out.extend(b"JSON");
        out.extend(&json);
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(b"BIN\0");
        out.extend(&bin);
        out
    }

    fn standing(at: V3) -> [Option<Bone>; ROLES] {
        [Some([[1.0, 0.0, 0.0, at[0]], [0.0, 1.0, 0.0, at[1]], [0.0, 0.0, 1.0, at[2]]]); ROLES]
    }

    fn point(bytes: &[u8], i: usize) -> V3 {
        std::array::from_fn(|k| f32::from_le_bytes(bytes[i * 32 + k * 4..i * 32 + k * 4 + 4].try_into().unwrap()))
    }

    #[test]
    fn a_figure_takes_the_hero_s_pose_and_stands_on_the_ground() {
        let skin = Skin::parse(&figure()).unwrap();
        let (origin, parts) = skin.skinned(&standing([100.0, 7.0, -50.0])).unwrap();
        // the pelvis 4 of the 10 units above the ground
        assert!((origin[0] - 100.0).abs() < 1e-3 && (origin[1] - 7.0 - 4.0 * skin.scale).abs() < 1e-3 && (2.7..3.6).contains(&skin.scale) && (origin[2] + 50.0).abs() < 1e-3, "{origin:?}");
        // the arms of the A-pose are level in the hero's T-pose
        let (shoulder, hand) = (point(&parts[0], 4), point(&parts[0], 6));
        assert!((shoulder[1] - hand[1]).abs() < 1e-3 && hand[0] - shoulder[0] > 8.0, "{shoulder:?} {hand:?}");
    }

    #[test]
    fn hidden_colours_stay_out_of_the_smaller_sizes() {
        // red dots on transparent black
        let rgba = (0..256).flat_map(|i| if i % 2 == 0 { [255, 0, 0, 255] } else { [0, 0, 0, 0] }).collect();
        let (bytes, w, h) = tiles(&Picture { width: 16, height: 16, rgba }, 512);
        assert_eq!((w, h, levels(w, h), bytes.len()), (16, 16, 2, (256 + 64) * 4));
        assert!(bytes[1024..].chunks(4).all(|p| p == [127, 0, 0, 255]), "{:?}", &bytes[1024..1032]);
    }

    #[test]
    fn an_incomplete_pose_draws_nothing() {
        let skin = Skin::parse(&figure()).unwrap();
        let mut bones = standing([0.0; 3]);
        bones[LEFT + 5] = None;
        assert!(skin.skinned(&bones).is_none());
    }

    #[test]
    fn broken_files_are_refused() {
        let good = figure();
        assert!(Skin::parse(&[]).is_err());
        for cut in (0..good.len()).step_by(7) {
            assert!(Skin::parse(&good[..cut]).is_err());
        }
        // damaged anywhere: refused or read, never a crash
        for at in (12..good.len()).step_by(3) {
            let mut b = good.clone();
            b[at] ^= 0x55;
            if let Ok(s) = Skin::parse(&b) {
                let _ = s.skinned(&standing([0.0; 3]));
            }
        }
    }

    #[test]
    fn a_file_that_claims_too_much_is_refused_early() {
        let glb = |json: String| {
            let mut out = b"glTF".to_vec();
            for w in [2, 0, json.len() as u32] {
                out.extend(w.to_le_bytes());
            }
            out.extend(b"JSON");
            out.extend(json.as_bytes());
            out.extend([0, 0, 0, 0]);
            out.extend(b"BIN\0");
            out
        };
        let start = std::time::Instant::now();
        assert!(Skin::parse(&glb(format!(r#"{{"nodes":[{}0]}}"#, "0,".repeat(20 << 20)))).is_err());
        assert!(Skin::parse(&glb(format!(r#"{{"nodes":[{}{{"mesh":0,"skin":0}}]}}"#, "{},".repeat(MAX_NODES)))).is_err());
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        // more parts than can be drawn: known before any picture is unpacked
        let good = figure();
        let n = u32::from_le_bytes(good[12..16].try_into().unwrap()) as usize;
        let json = String::from_utf8(good[20..20 + n].to_vec()).unwrap();
        let part = r#"{"attributes":{"POSITION":0,"NORMAL":1,"JOINTS_0":2,"WEIGHTS_0":3}}"#;
        let many = json.replace(part, &vec![part; MAX_PRIMS + 1].join(","));
        assert_ne!(many, json);
        let mut out = good[..12].to_vec();
        out.extend((many.len() as u32).to_le_bytes());
        out.extend(b"JSON");
        out.extend(many.as_bytes());
        out.extend(&good[20 + n..]);
        assert_eq!(Skin::parse(&out).err().as_deref(), Some("modèle trop lourd"));
    }

    #[test]
    fn joint_names_of_the_usual_rigs() {
        for (name, role) in [
            ("Bip01_L_UpperArm", Some(LEFT)),
            ("Bip01_R_Forearm", Some(RIGHT + 1)),
            ("mixamorig:LeftArm", Some(LEFT)),
            ("mixamorig:LeftForeArm", Some(LEFT + 1)),
            ("mixamorig:RightUpLeg", Some(RIGHT + 3)),
            ("mixamorig:RightLeg", Some(RIGHT + 4)),
            ("mixamorig:LeftHandThumb1", None),
            ("mixamorig:LeftShoulder", None),
            ("thigh.L", Some(LEFT + 3)),
            ("Hips", Some(PELVIS)),
            ("Bone_jaw", None),
        ] {
            assert_eq!(role_of(name), role, "{name}");
        }
    }

    #[test]
    fn the_hero_s_bones_are_told_apart() {
        for (c, role) in [
            ([-2.4, 19.9, -0.1], None),
            ([3.8, 19.8, -0.1], Some(LEFT)),
            ([-1.7, 8.0, 0.3], Some(RIGHT + 3)),
            ([2.0, 1.0, 0.7], Some(LEFT + 5)),
            ([1.8, 1.6, -0.2], None),
            ([0.0, 10.7, 0.2], Some(PELVIS)),
            ([0.0, 19.1, 0.4], Some(CHEST)),
            ([0.1, 27.2, 0.8], Some(HEAD)),
            ([-2.6, 19.7, 0.0], Some(RIGHT)),
            ([1.9, 20.0, 0.0], None),
            ([6.4, 19.4, -0.1], Some(LEFT + 1)),
            ([-10.8, 19.5, 0.2], Some(RIGHT + 2)),
            ([1.8, 4.7, -0.1], Some(LEFT + 4)),
            ([1.9, 0.7, 2.3], None),
            ([0.2, 13.3, -3.1], None),
        ] {
            assert_eq!(hero_role(c, if c[0].abs() < 2.5 { 0.9 } else { 2.1 }).map(|r| r.0), role, "{c:?}");
        }
    }
}
