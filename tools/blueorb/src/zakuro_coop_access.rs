//! Co-op teleport guard (WARPGUARD): may the LOCAL player be sent to a zone at this point of their own story?
//!
//! Single entry point, for every feature that moves the player to another map:
//!
//! ```ignore
//! // CoopRuntime method, in game, on the machine of the player who would be moved
//! match self.can_warp_to(system, zone, [x, y, z]) {
//!     Ok(()) => { /* go */ }
//!     Err(raison) => self.set_banner(raison.to_string()), // short French sentence
//! }
//! ```
//!
//! What it looks at (addresses and formats: docs/internals/warpguard-functions.md):
//!  * the game's own arrival flags in `field::EventWork` (the exe sets one on every map change, table 0x005862E0) and the badges;
//!  * a small history of the zones walked through, kept by the mod per trainer id, for the zones that have no flag;
//!  * the player's own ROM (zone headers, warps, HM obstacles, tiles): the arrival tile must be dry land with a way out.
//!
//! Anything unknown is refused.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::PathBuf;

use zakuro_core::System;

use super::warp::{is_heap, rd32, GM_SLOT};

/// why a teleport is refused; `to_string()` is the French sentence for the banner
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Raison {
    /// no information about this zone (not in the game yet, unknown id)
    Inconnue,
    /// save, ROM or position could not be read: refused by caution
    Illisible,
    /// the place (name in the game) has never been reached on foot
    JamaisVisitee(String),
    /// this building / floor / section has never been entered, although the place around it is known
    PasEncoreEntre(String),
    /// the badge of this number (1..=8) is needed
    Badge(u8),
    /// never allowed, whatever the progress
    Interdite(Lieu),
    /// the teammate is on water
    SurEau,
    /// no exit on foot from there (HM obstacle, water, closed area)
    SansSortie,
    /// the local player is somewhere that must not be left by teleport
    Depart(Lieu),
    /// the local player is surfing
    DepartSurEau,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lieu {
    Scene,
    SousEau,
    Ligue,
    Legendaire,
    Mirage,
    BaseSecrete,
    MaisonCombat,
    Repaire,
    Bateau,
}

impl fmt::Display for Lieu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Lieu::Scene => "lieu réservé à l'histoire",
            Lieu::SousEau => "zone sous-marine",
            Lieu::Ligue => "salles de la Ligue",
            Lieu::Legendaire => "lieu d'un Pokémon légendaire",
            Lieu::Mirage => "lieu temporaire",
            Lieu::BaseSecrete => "base secrète",
            Lieu::MaisonCombat => "Maison de Combat",
            Lieu::Repaire => "repaire ennemi",
            Lieu::Bateau => "bateau",
        })
    }
}

impl fmt::Display for Raison {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Raison::Inconnue => write!(f, "Téléportation refusée : zone inconnue."),
            Raison::Illisible => write!(f, "Téléportation refusée : vérification impossible pour le moment."),
            Raison::JamaisVisitee(l) => write!(f, "Zone pas encore accessible : il te faut d'abord atteindre {l} à pied."),
            Raison::PasEncoreEntre(l) => write!(f, "Zone pas encore accessible : il te faut d'abord y entrer toi-même ({l})."),
            Raison::Badge(n) => write!(f, "Zone pas encore accessible : il te faut d'abord le badge n° {n}."),
            Raison::Interdite(l) => write!(f, "Téléportation impossible ici : {l}."),
            Raison::SurEau => write!(f, "Téléportation impossible : ton coéquipier est sur l'eau."),
            Raison::SansSortie => write!(f, "Téléportation refusée : tu serais coincé à l'arrivée."),
            Raison::Depart(l) => write!(f, "Quitte d'abord cet endroit à pied : {l}."),
            Raison::DepartSurEau => write!(f, "Reviens d'abord sur la terre ferme."),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// rules
// ---------------------------------------------------------------------------------------------------------------------

/// zone -> flag the game itself sets when the player arrives: exe table 0x005862E0 (entries with bit 1 of `kind`), or
/// 0x005865EC for Mauville (15 is only reached through 445) and the Battle Resort, whose entry there lacks that bit.
/// 31 (Route 108) also lacks it: in practice it opens with the 8 badges.
const ARRIVAL_FLAGS: &[(u16, u16)] = &[
    (6, 0xAC6), (7, 0xAC7), (8, 0xAC8), (9, 0xAC9), (10, 0xACA), (11, 0xACB), (12, 0xACC), (13, 0xACD), (14, 0xACE),
    (15, 0xB1A), (16, 0xAD0), (17, 0xAD1), (18, 0xAD2), (19, 0xAD3), (20, 0xAD4), (21, 0xAD5), (22, 0xB51),
    (23, 0xAD6), (24, 0xAD7), (25, 0xAD8), (27, 0xAD9), (28, 0xADA), (29, 0xADB), (30, 0xADC), (31, 0xADD), (32, 0xADE),
    (33, 0xADF), (37, 0xAE0), (39, 0xAE1), (40, 0xAE2), (41, 0xAE3), (42, 0xAE4), (43, 0xAE5), (44, 0xAE6), (45, 0xAE7),
    (47, 0xAE8), (48, 0xAE9), (50, 0xAEA), (51, 0xAEB), (52, 0xAEC), (53, 0xAED), (54, 0xAEE), (55, 0xAEF), (56, 0xAF0),
    (57, 0xAF1), (58, 0xAF2), (59, 0xAF3), (60, 0xAF4), (61, 0xAF5), (62, 0xAF6), (63, 0xAF7), (71, 0xAF8), (75, 0xAF9),
    (78, 0xAFC), (82, 0xAFD), (83, 0xAFE), (84, 0xAFF), (85, 0xB00), (86, 0xB01), (99, 0xB03), (123, 0xB05),
    (128, 0xB06), (139, 0xB07), (145, 0xB08), (210, 0xBCB), (395, 0xB52), (445, 0xB1A),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    Never(Lieu),
    /// the game's own arrival flag; `late`: also reachable by anyone with the 8 badges (surface routes and towns)
    Flag { flag: u16, late: bool },
    /// part of a route without flag: proven by the flag of the place behind it (and a number of badges)
    Section { behind: u16, badges: u8 },
    /// gym rooms: only once its badge is won (nothing left to trigger there)
    Gym { town: u16, badge: u8 },
    /// building or cave floor of `root`: Pokémon Center / shop, else already entered, else 8 badges
    Inner { root: u16 },
    Unknown,
}

fn never(zone: u16) -> Option<Lieu> {
    Some(match zone {
        0..=5 | 110 | 111 | 127 | 134..=138 | 140..=144 | 168 | 209 | 213 | 351 | 352 | 371..=381 | 398 | 399 | 454..=459 | 473
        | 474 | 477 | 529..=535 => Lieu::Scene,
        64..=70 | 76 | 160 | 161 => Lieu::SousEau,
        92..=97 | 169..=174 => Lieu::Repaire,
        77 | 112..=122 | 158 | 159 | 162 | 163 | 175..=181 | 214 | 215 | 452 => Lieu::Legendaire,
        146..=157 | 216..=218 | 478 => Lieu::Bateau,
        182..=208 | 460..=472 | 475 | 508..=515 | 526..=528 => Lieu::Mirage,
        354..=363 | 365 => Lieu::Ligue,
        400..=427 | 479..=502 => Lieu::BaseSecrete,
        516 | 517 => Lieu::MaisonCombat,
        _ => return None,
    })
}

/// places that must not be left by teleport (a run or a scene is in progress there)
fn no_departure(zone: u16) -> Option<Lieu> {
    match never(zone) {
        Some(l @ (Lieu::Ligue | Lieu::MaisonCombat | Lieu::BaseSecrete | Lieu::SousEau | Lieu::Scene)) => Some(l),
        _ => None,
    }
}

fn rule(zone: u16, parent: u16) -> Rule {
    if let Some(l) = never(zone) {
        return Rule::Never(l);
    }
    if let Some(&(_, flag)) = ARRIVAL_FLAGS.iter().find(|e| e.0 == zone) {
        // Ever Grande, the League, caves and special places always need their flag
        return Rule::Flag { flag, late: matches!(zone, 6..=20 | 23..=63) };
    }
    match zone {
        26 => Rule::Section { behind: 16, badges: 0 }, // Route 104 north of the woods -> Rustboro
        35 => Rule::Section { behind: 37, badges: 5 }, // desert (goggles)
        36 => Rule::Section { behind: 40, badges: 0 }, // Route 111 north -> Route 113
        38 => Rule::Section { behind: 85, badges: 0 }, // Route 112 north -> Fiery Path
        46 => Rule::Section { behind: 17, badges: 0 }, // Route 119 north -> Fortree
        49 => Rule::Section { behind: 50, badges: 0 }, // Route 120 south -> Route 121
        441 => Rule::Gym { town: 16, badge: 1 },
        428 => Rule::Gym { town: 8, badge: 2 },
        440 => Rule::Gym { town: 15, badge: 3 },
        429 | 430 => Rule::Gym { town: 9, badge: 4 },
        431..=439 => Rule::Gym { town: 13, badge: 5 },
        442 => Rule::Gym { town: 17, badge: 6 },
        443 => Rule::Gym { town: 19, badge: 7 },
        444 => Rule::Gym { town: 20, badge: 8 },
        34 => Rule::Inner { root: 33 }, // cycling road above Route 110
        446 | 447 => Rule::Inner { root: 445 },
        219..=222 => Rule::Inner { root: 395 },
        98 | 100..=109 => Rule::Inner { root: 99 },
        _ if parent != zone && (6..536).contains(&zone) => Rule::Inner { root: parent },
        _ => Rule::Unknown,
    }
}

/// where the local player is in the story
#[derive(Clone, Debug, Default)]
pub struct Progress {
    /// `EventWork` flag bits (flag n = byte n/8, bit n%8)
    pub flags: Vec<u8>,
    /// bit 0 = badge 1
    pub badges: u8,
    /// zones walked through, kept by the mod
    pub walked: BTreeSet<u16>,
}

impl Progress {
    fn flag(&self, n: u16) -> bool {
        self.flags.get(n as usize / 8).is_some_and(|b| b >> (n % 8) & 1 != 0)
    }
    fn all_badges(&self) -> bool {
        self.badges == 0xFF
    }
}

/// zone data the decision needs
pub trait Geo {
    /// outside zone this one belongs to (itself for an outside zone)
    fn parent(&mut self, zone: u16) -> Option<u16>;
    fn name(&mut self, zone: u16) -> String;
    /// Pokémon Center or shop
    fn is_service(&mut self, zone: u16) -> bool;
}

/// the story part of the decision (no position): pure, see the tests
pub fn story_allows(p: &Progress, geo: &mut dyn Geo, zone: u16) -> Result<(), Raison> {
    story(p, geo, zone, 0)
}

fn story(p: &Progress, geo: &mut dyn Geo, zone: u16, depth: u8) -> Result<(), Raison> {
    let Some(parent) = geo.parent(zone).filter(|_| depth < 5) else { return Err(Raison::Inconnue) };
    match rule(zone, parent) {
        Rule::Never(l) => Err(Raison::Interdite(l)),
        Rule::Unknown => Err(Raison::Inconnue),
        Rule::Flag { flag, late } => {
            if p.flag(flag) || (late && p.all_badges()) { Ok(()) } else { Err(Raison::JamaisVisitee(geo.name(zone))) }
        }
        Rule::Section { behind, badges } => {
            if p.badges.count_ones() < badges as u32 && !p.walked.contains(&zone) {
                return Err(Raison::Badge(badges));
            }
            if p.walked.contains(&zone) { Ok(()) } else { story(p, geo, behind, depth + 1) }
        }
        Rule::Gym { town, badge } => {
            story(p, geo, town, depth + 1)?;
            if p.badges >> (badge - 1) & 1 != 0 { Ok(()) } else { Err(Raison::Badge(badge)) }
        }
        Rule::Inner { root } => {
            story(p, geo, root, depth + 1)?;
            // 277: the open market of Slateport, part of the town
            if zone == 277 || p.walked.contains(&zone) || p.all_badges() || geo.is_service(zone) {
                Ok(())
            } else {
                Err(Raison::PasEncoreEntre(geo.name(zone)))
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// the ROM's zone data
// ---------------------------------------------------------------------------------------------------------------------

const ZONE_GARC: &str = "a/0/1/3";
const MATRIX_GARC: &str = "a/0/4/0";
const GROUND_GARC: &str = "a/0/3/9";
const TEXT_GARC_FR: &str = "a/0/7/4";
const TEXT_PLACES: usize = 90;
const HEADER: usize = 0x38;
const CHUNK: i32 = 40;
/// scripts of the obstacles: rock to smash, tree to cut, boulder to push
const HM_SCRIPTS: [u16; 3] = [10050, 10052, 10054];
/// Pokémon Center counter, shop counters
const SERVICE_SCRIPTS: [u16; 3] = [10400, 10095, 10117];

/// `(file, offset, max length) -> bytes` of the RomFS
pub type Reader<'a> = dyn Fn(&str, u64, usize) -> Option<Vec<u8>> + 'a;

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?))
}
fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

/// first sub-file of entry `index` of a GARC, at most `max` bytes; `None` index = entry count only
fn garc_entry(read: &Reader, path: &str, index: usize, max: usize) -> Option<Vec<u8>> {
    let head = read(path, 0, 0x1C)?;
    if head.get(..4)? != b"CRAG" {
        return None;
    }
    let (fato, data) = (u32_at(&head, 4)? as u64, u32_at(&head, 0x10)? as u64);
    let h = read(path, fato, 12)?;
    let (fato_len, count) = (u32_at(&h, 4)? as u64, u16_at(&h, 8)? as usize);
    if index >= count {
        return None;
    }
    let rel = u32_at(&read(path, fato + 12 + index as u64 * 4, 4)?, 0)? as u64;
    let e = read(path, fato + fato_len + 12 + rel, 16)?;
    if u32_at(&e, 0)? & 1 == 0 {
        return None;
    }
    let (start, end) = (u32_at(&e, 4)? as u64, u32_at(&e, 8)? as u64);
    read(path, data + start, (end.checked_sub(start)? as usize).min(max))
}

/// LZ11, stops once `max` bytes are out; data without the 0x11 mark is returned as is
fn unpack(d: &[u8], max: usize) -> Option<Vec<u8>> {
    if d.first() != Some(&0x11) {
        return Some(d[..d.len().min(max)].to_vec());
    }
    let size = ((u32_at(d, 0)? >> 8) as usize).min(max);
    let mut out = Vec::with_capacity(size);
    let mut p = 4;
    while out.len() < size {
        let flags = *d.get(p)?;
        p += 1;
        for bit in (0..8).rev() {
            if out.len() >= size {
                break;
            }
            if flags >> bit & 1 == 0 {
                out.push(*d.get(p)?);
                p += 1;
                continue;
            }
            let b = |i: usize| d.get(p + i).map(|&v| v as usize);
            let (len, dist, used) = match b(0)? >> 4 {
                0 => (((b(0)? & 15) << 4 | b(1)? >> 4) + 0x11, (b(1)? & 15) << 8 | b(2)?, 3),
                1 => (((b(0)? & 15) << 12 | b(1)? << 4 | b(2)? >> 4) + 0x111, (b(2)? & 15) << 8 | b(3)?, 4),
                n => (n + 1, (b(0)? & 15) << 8 | b(1)?, 2),
            };
            p += used;
            for _ in 0..len {
                out.push(*out.get(out.len().checked_sub(dist + 1)?)?);
            }
        }
    }
    out.truncate(size);
    Some(out)
}

/// section `i` of a "ZO" / "MM" / "GR" container
fn section(d: &[u8], i: usize) -> Option<&[u8]> {
    let (a, b) = (u32_at(d, 4 + i * 4)? as usize, u32_at(d, 8 + i * 4)? as usize);
    d.get(a..b.min(d.len()))
}

#[derive(Clone, Copy, Debug)]
struct Door {
    to: u16,
    to_index: u16,
    x: i32,
    z: i32,
    w: i32,
    h: i32,
}

impl Door {
    /// world point on the door, or within one tile of it
    fn near(&self, x: i32, z: i32) -> bool {
        (x - self.x).abs() <= self.w.max(1) * 9 + 18 && (z - self.z).abs() <= self.h.max(1) * 9 + 18
    }
}

#[derive(Default, Debug)]
struct Entities {
    doors: Vec<Door>,
    /// tiles of the HM obstacles
    blocks: Vec<(i32, i32)>,
    service: bool,
}

struct Grid {
    w: i32,
    h: i32,
    chunks: Vec<u16>,
    /// zones drawn on this grid
    zones: Vec<u16>,
}

/// zone data of the player's own ROM, read once and cached
pub struct World {
    headers: Vec<u8>,
    names: Vec<String>,
    entities: HashMap<u16, Entities>,
    grids: HashMap<u16, Grid>,
    ground: HashMap<u16, Vec<u32>>,
}

const DRY: u8 = 0;
const WATER: u8 = 1;
const WALL: u8 = 2;

/// tile attribute word: bit 0 = cannot be entered, bit 1 = water (surf, waterfall)
fn tile_kind(t: u32) -> u8 {
    if t & 1 != 0 {
        WALL
    } else if t & 2 != 0 {
        WATER
    } else {
        DRY
    }
}

impl World {
    pub fn load(read: &Reader) -> Option<World> {
        // the zone headers are the entry after the last zone
        let zones = (500..600).find_map(|i| {
            garc_entry(read, ZONE_GARC, i, usize::MAX).filter(|d| d.len() == i * HEADER && d.first() != Some(&0x11))
        })?;
        let names = garc_entry(read, TEXT_GARC_FR, TEXT_PLACES, usize::MAX).and_then(|d| texts(&d)).unwrap_or_default();
        Some(World { headers: zones, names, entities: HashMap::new(), grids: HashMap::new(), ground: HashMap::new() })
    }

    fn count(&self) -> u16 {
        (self.headers.len() / HEADER) as u16
    }

    fn field(&self, zone: u16, at: usize) -> Option<u16> {
        if zone >= self.count() {
            return None;
        }
        u16_at(&self.headers, zone as usize * HEADER + at)
    }

    fn load_entities(&mut self, read: &Reader, zone: u16) -> Option<()> {
        if self.entities.contains_key(&zone) {
            return Some(());
        }
        let raw = unpack(&garc_entry(read, ZONE_GARC, zone as usize, usize::MAX)?, usize::MAX)?;
        let e = section(&raw, 1)?;
        let (furniture, people, doors) = (*e.get(4)? as usize, *e.get(5)? as usize, *e.get(6)? as usize);
        let mut out = Entities::default();
        let mut o = 12 + furniture * 0x14;
        for _ in 0..people {
            let script = u16_at(e, o + 10)?;
            if HM_SCRIPTS.contains(&script) {
                out.blocks.push((u16_at(e, o + 0x28)? as i32, u16_at(e, o + 0x2A)? as i32));
            }
            out.service |= SERVICE_SCRIPTS.contains(&script);
            o += 0x30;
        }
        for _ in 0..doors {
            let s = |k: usize| u16_at(e, o + k).map(|v| v as i16 as i32);
            out.doors.push(Door { to: u16_at(e, o)?, to_index: u16_at(e, o + 2)?, x: s(8)?, z: s(12)?, w: s(14)?, h: s(16)? });
            o += 0x18;
        }
        self.entities.insert(zone, out);
        Some(())
    }

    fn load_grid(&mut self, read: &Reader, zone: u16) -> Option<u16> {
        let id = self.field(zone, 4)?;
        if !self.grids.contains_key(&id) {
            let raw = unpack(&garc_entry(read, MATRIX_GARC, id as usize, usize::MAX)?, usize::MAX)?;
            let m = section(&raw, 0)?;
            let (w, h) = (u16_at(m, 4)?, u16_at(m, 6)?);
            if w == 0 || h == 0 || w > 64 || h > 64 {
                return None;
            }
            let chunks = (0..w as usize * h as usize).map(|i| u16_at(m, 8 + i * 2)).collect::<Option<Vec<_>>>()?;
            let zones = (0..self.count()).filter(|&z| self.field(z, 4) == Some(id)).collect();
            self.grids.insert(id, Grid { w: w as i32, h: h as i32, chunks, zones });
        }
        let grid = &self.grids[&id];
        for z in grid.zones.clone() {
            self.load_entities(read, z)?;
        }
        for c in self.grids[&id].chunks.clone() {
            if c != 0xFFFF && !self.ground.contains_key(&c) {
                // the tiles are the first section, only that part is read (stored data) or unpacked
                let need = 0x100 + (CHUNK * CHUNK * 4) as usize;
                let raw = unpack(&garc_entry(read, GROUND_GARC, c as usize, 0x8000)?, need)?;
                let at = u32_at(&raw, 4)? as usize;
                if u16_at(&raw, at)? as i32 != CHUNK || u16_at(&raw, at + 2)? as i32 != CHUNK {
                    return None;
                }
                let tiles = (0..(CHUNK * CHUNK) as usize).map(|i| u32_at(&raw, at + 4 + i * 4)).collect::<Option<Vec<_>>>()?;
                self.ground.insert(c, tiles);
            }
        }
        Some(id)
    }

    fn tile(&self, grid: &Grid, x: i32, z: i32) -> u8 {
        if x < 0 || z < 0 || x >= grid.w * CHUNK || z >= grid.h * CHUNK {
            return WALL;
        }
        let chunk = grid.chunks[(z / CHUNK * grid.w + x / CHUNK) as usize];
        match self.ground.get(&chunk) {
            Some(t) => tile_kind(t[(z % CHUNK * CHUNK + x % CHUNK) as usize]),
            None => WALL,
        }
    }

    fn door_at(&self, grid: &Grid, x: i32, z: i32) -> bool {
        grid.zones.iter().any(|q| self.entities[q].doors.iter().any(|d| d.near(x, z)))
    }

    /// surface under a world position (`None`: unreadable)
    fn surface(&mut self, read: &Reader, zone: u16, x: f32, z: f32) -> Option<u8> {
        let id = self.load_grid(read, zone)?;
        Some(self.tile(&self.grids[&id], (x / 18.0).floor() as i32, (z / 18.0).floor() as i32))
    }

    /// everything reachable on foot from a world position: the tiles and the doors
    fn walk(&mut self, read: &Reader, zone: u16, x: f32, z: f32) -> Option<(u16, HashSet<(i32, i32)>, Vec<Door>)> {
        let id = self.load_grid(read, zone)?;
        let grid = &self.grids[&id];
        let blocks: HashSet<(i32, i32)> = grid.zones.iter().flat_map(|q| self.entities[q].blocks.iter().copied()).collect();
        let (tx, tz) = ((x / 18.0).floor() as i32, (z / 18.0).floor() as i32);
        let free = |t: (i32, i32)| self.tile(grid, t.0, t.1) == DRY && !blocks.contains(&t);
        let mut seen = HashSet::new();
        let mut todo = VecDeque::new();
        // a door tile is often marked as a wall: start from the free tiles around it
        for t in std::iter::once((tx, tz)).chain((-2..=2).flat_map(|a| (-2..=2).map(move |b| (tx + a, tz + b)))) {
            if free(t) && seen.insert(t) {
                todo.push_back(t);
            }
            if t == (tx, tz) && !todo.is_empty() {
                break;
            }
        }
        while let Some((a, b)) = todo.pop_front() {
            for t in [(a + 1, b), (a - 1, b), (a, b + 1), (a, b - 1)] {
                if free(t) && seen.insert(t) {
                    todo.push_back(t);
                }
            }
        }
        let doors = grid
            .zones
            .iter()
            .flat_map(|q| self.entities[q].doors.iter().copied())
            .filter(|d| {
                let (cx, cz) = (d.x.div_euclid(18), d.z.div_euclid(18));
                let (rw, rh) = (d.w.max(1) / 2 + 1, d.h.max(1) / 2 + 1);
                (cx - rw..=cx + rw).any(|a| (cz - rh..=cz + rh).any(|b| seen.contains(&(a, b))))
            })
            .collect();
        Some((id, seen, doors))
    }
}

/// decoded lines of a text file
fn texts(d: &[u8]) -> Option<Vec<String>> {
    let lines = u16_at(d, 2)? as usize;
    let base = u32_at(d, 12)? as usize;
    let mut key = 0x7C89u16;
    (0..lines)
        .map(|i| {
            let at = base + u32_at(d, base + 4 + i * 8)? as usize;
            let len = u16_at(d, base + 8 + i * 8)? as usize;
            let mut k = key;
            key = key.wrapping_add(0x2983);
            let mut s = Vec::new();
            for j in 0..len {
                let c = u16_at(d, at + j * 2)? ^ k;
                k = k.rotate_left(3);
                if c == 0 {
                    break;
                }
                s.push(c);
            }
            Some(String::from_utf16_lossy(&s))
        })
        .collect()
}

struct View<'a, 'b> {
    world: &'a mut World,
    read: &'a Reader<'b>,
}

impl Geo for View<'_, '_> {
    fn parent(&mut self, zone: u16) -> Option<u16> {
        self.world.field(zone, 0x1A).filter(|&p| p < self.world.count())
    }
    fn name(&mut self, zone: u16) -> String {
        let i = self.world.field(zone, 0x1C).unwrap_or(0) as usize & 0x1FF;
        self.world.names.get(i).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| "cet endroit".to_owned())
    }
    fn is_service(&mut self, zone: u16) -> bool {
        self.world.load_entities(self.read, zone).is_some() && self.world.entities[&zone].service
    }
}

/// the whole decision, without the emulator: story, surface, way out
pub fn decide(world: &mut World, read: &Reader, p: &Progress, from: (u16, [f32; 3]), to: (u16, [f32; 3])) -> Result<(), Raison> {
    let ((cur, cur_pos), (zone, pos)) = (from, to);
    if !pos.iter().chain(cur_pos.iter()).all(|v| v.is_finite() && v.abs() < 100_000.0) {
        return Err(Raison::Illisible);
    }
    if let Some(l) = no_departure(cur) {
        return Err(Raison::Depart(l));
    }
    if world.surface(read, cur, cur_pos[0], cur_pos[2]) == Some(WATER) {
        return Err(Raison::DepartSurEau);
    }
    story_allows(p, &mut View { world, read }, zone)?;
    match world.surface(read, zone, pos[0], pos[2]) {
        None => return Err(Raison::Illisible),
        Some(WATER) => return Err(Raison::SurEau),
        Some(WALL) => {
            let id = world.load_grid(read, zone).ok_or(Raison::Illisible)?;
            if !world.door_at(&world.grids[&id], pos[0] as i32, pos[2] as i32) {
                return Err(Raison::SansSortie);
            }
        }
        _ => {}
    }
    way_out(world, read, p, (cur, cur_pos), zone, pos)
}

/// is there a walk (no HM) from the arrival to a town service, another known outside place, or the player's own position?
fn way_out(world: &mut World, read: &Reader, p: &Progress, from: (u16, [f32; 3]), zone: u16, pos: [f32; 3]) -> Result<(), Raison> {
    let root = |w: &mut World, z: u16| View { world: w, read }.parent(z);
    let home = root(world, zone);
    let here = (world.field(from.0, 4), ((from.1[0] / 18.0).floor() as i32, (from.1[2] / 18.0).floor() as i32));
    let mut seen = HashSet::from([(zone, u16::MAX)]);
    let mut todo = VecDeque::from([(zone, pos[0], pos[2])]);
    let mut steps = 0;
    while let Some((z, x, y)) = todo.pop_front() {
        steps += 1;
        if steps > 40 {
            break;
        }
        let Some((grid, tiles, doors)) = world.walk(read, z, x, y) else { continue };
        if here.0 == Some(grid) && tiles.contains(&here.1) {
            return Ok(());
        }
        for d in doors {
            if story_allows(p, &mut View { world, read }, d.to).is_err() {
                continue;
            }
            let outside = root(world, d.to) == Some(d.to) && ARRIVAL_FLAGS.iter().any(|e| e.0 == d.to);
            let service = View { world, read }.is_service(d.to);
            if service || (outside && (home != Some(d.to) || z != zone)) {
                return Ok(());
            }
            if seen.insert((d.to, d.to_index)) && world.load_entities(read, d.to).is_some() {
                if let Some(a) = world.entities[&d.to].doors.get(d.to_index as usize) {
                    todo.push_back((d.to, a.x as f32, a.z as f32));
                }
            }
        }
    }
    Err(Raison::SansSortie)
}

// ---------------------------------------------------------------------------------------------------------------------
// the running game
// ---------------------------------------------------------------------------------------------------------------------

/// inside `savedata::SaveData` (= *DataManager): objects and their vtable
const SD_MISC: (u32, u32) = (0x3418, 0x005E_0944);
const SD_MY_STATUS: (u32, u32) = (0x129A0, 0x005E_0AE4);
const SD_EVENT_WORK: (u32, u32) = (0x13140, 0x005D_F40C);
/// first flag byte in EventWork, number of flags
const EW_FLAGS: u32 = 0x2F4;
const FLAG_COUNT: usize = 0xD00;

struct Local {
    trainer: u32,
    zone: u16,
    pos: [f32; 3],
    progress: Progress,
}

fn read_local(sys: &mut System) -> Option<Local> {
    let gm = rd32(sys, GM_SLOT).filter(|&p| is_heap(p))?;
    let dm = rd32(sys, gm + 0x1C).filter(|&p| is_heap(p))?;
    let save = rd32(sys, dm).filter(|&p| is_heap(p))?;
    for (offset, vtable) in [SD_MISC, SD_MY_STATUS, SD_EVENT_WORK] {
        if rd32(sys, save + offset) != Some(vtable) {
            return None;
        }
    }
    let mut flags = vec![0u8; FLAG_COUNT / 8];
    sys.memory.read_bytes(save + SD_EVENT_WORK.0 + EW_FLAGS, &mut flags);
    let badges = rd32(sys, save + SD_MISC.0 + 0x14)? as u8;
    let trainer = rd32(sys, save + SD_MY_STATUS.0 + 8)?;
    let zone = rd32(sys, dm + 0x124)? as u16;
    let mut pos = [0f32; 3];
    for (i, v) in pos.iter_mut().enumerate() {
        *v = f32::from_bits(rd32(sys, dm + 0x134 + i as u32 * 4)?);
    }
    Some(Local { trainer, zone, pos, progress: Progress { flags, badges, walked: BTreeSet::new() } })
}

#[derive(Default)]
pub struct AccessGuard {
    world: Option<World>,
    world_failed: bool,
    trainer: u32,
    walked: BTreeSet<u16>,
    /// zone the player is in, since which frame
    staying: (u16, u64),
}

fn history_file(trainer: u32) -> Option<PathBuf> {
    Some(crate::storage::active_data_dir()?.join("coop_zones").join(format!("{trainer:08x}.txt")))
}

fn parse_history(text: &str) -> BTreeSet<u16> {
    text.split_whitespace().filter_map(|w| w.parse().ok()).collect()
}

impl AccessGuard {
    fn select(&mut self, trainer: u32) {
        if self.trainer != trainer {
            self.trainer = trainer;
            self.staying = (0, 0);
            self.walked = history_file(trainer).and_then(|f| std::fs::read_to_string(f).ok()).map(|t| parse_history(&t)).unwrap_or_default();
        }
    }

    /// once per second in the overworld: remembers the zone the player has been in for 3 seconds
    pub fn note_zone(&mut self, sys: &mut System) {
        let Some(l) = read_local(sys) else { return };
        if l.trainer == 0 {
            return;
        }
        self.select(l.trainer);
        if self.staying.0 != l.zone {
            self.staying = (l.zone, sys.frames);
        } else if sys.frames.saturating_sub(self.staying.1) >= 180 && never(l.zone).is_none() && self.walked.insert(l.zone) {
            if let Some(file) = history_file(l.trainer) {
                let text: Vec<String> = self.walked.iter().map(u16::to_string).collect();
                let saved = file.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::write(&file, text.join("\n")).is_ok();
                if !saved {
                    log::warn!("coop access: cannot write {}", file.display());
                }
            }
        }
    }

    pub fn check(&mut self, sys: &mut System, zone: u16, pos: [f32; 3]) -> Result<(), Raison> {
        let mut l = read_local(sys).ok_or(Raison::Illisible)?;
        self.select(l.trainer);
        l.progress.walked = self.walked.clone();
        let title = sys.title.as_ref().ok_or(Raison::Illisible)?;
        let read = |path: &str, at: u64, len: usize| -> Option<Vec<u8>> {
            let entry = title.romfs.as_ref()?.lookup(path).ok()?;
            title.read_romfs(&entry, at, len).map(<[u8]>::to_vec)
        };
        if self.world.is_none() && !self.world_failed {
            self.world = World::load(&read);
            self.world_failed = self.world.is_none();
            if self.world_failed {
                log::warn!("coop access: zone data of the ROM not readable, teleports are refused");
            }
        }
        let world = self.world.as_mut().ok_or(Raison::Illisible)?;
        decide(world, &read, &l.progress, (l.zone, l.pos), (zone, pos))
    }
}

impl super::CoopRuntime {
    /// May the LOCAL player be teleported to world position `pos` of `zone`, given their own story, right now?
    /// Reads the running game and the ROM only, changes nothing. `Err` carries the reason (`to_string()`: French banner).
    /// It does not check that the game is idle (menu, battle, cutscene): that stays `warp::may_inject`.
    pub fn can_warp_to(&mut self, system: &mut System, zone: u16, pos: [f32; 3]) -> Result<(), Raison> {
        self.access.check(system, zone, pos)
    }

    /// Last known verdict for a teammate's position (refreshed about once per second), for buttons. `None` = allowed.
    /// Unknown yet = refused.
    pub fn warp_refusal(&self, mac: &zakuro_core::room::Mac) -> Option<Raison> {
        match self.warp_verdicts.get(mac) {
            Some((_, verdict)) => verdict.clone().err(),
            None => Some(Raison::Illisible),
        }
    }

    /// Once per second: zone history and the verdict of every teammate whose tile changed. Called by `drive_warp`.
    pub(super) fn refresh_access(&mut self, system: &mut System) {
        if system.frames % 60 != 0 || !self.warp_gate {
            return;
        }
        self.access.note_zone(system);
        let peers: Vec<_> = self.smoothed.iter().map(|(m, r)| (*m, r.presence.zone_id, [r.presence.x, r.presence.y, r.presence.z])).collect();
        self.warp_verdicts.retain(|m, _| peers.iter().any(|p| p.0 == *m));
        for (mac, zone, pos) in peers {
            let verdict = self.can_warp_to(system, zone, pos);
            let old = self.warp_verdicts.insert(mac, (zone, verdict.clone()));
            if old.is_none_or(|(z, v)| z != zone || v != verdict) {
                log::info!("coop access: zone={zone} pos=({:.0},{:.0},{:.0}) -> {verdict:?}", pos[0], pos[1], pos[2]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;
    impl Geo for Fake {
        fn parent(&mut self, zone: u16) -> Option<u16> {
            Some(match zone {
                0..=63 | 71 | 75 | 78 | 82..=86 | 123 | 210 | 445..=447 => zone,
                79..=81 => 78,
                265..=277 => 14,
                284..=300 | 441 => 16,
                364 => 22,
                535 => 399,
                536.. => return None,
                _ => zone,
            })
        }
        fn name(&mut self, zone: u16) -> String {
            format!("Z{zone}")
        }
        fn is_service(&mut self, zone: u16) -> bool {
            matches!(zone, 265 | 266 | 284 | 285 | 364)
        }
    }

    fn progress(zones: &[u16], badges: u8, walked: &[u16]) -> Progress {
        let mut flags = vec![0u8; FLAG_COUNT / 8];
        for z in zones {
            let f = ARRIVAL_FLAGS.iter().find(|e| e.0 == *z).unwrap().1 as usize;
            flags[f / 8] |= 1 << (f % 8);
        }
        Progress { flags, badges, walked: walked.iter().copied().collect() }
    }
    fn ok(p: &Progress, z: u16) -> bool {
        story_allows(p, &mut Fake, z).is_ok()
    }

    #[test]
    fn beginner_only_goes_where_they_have_been() {
        let p = progress(&[6, 7, 23, 24, 25, 13], 0, &[]);
        assert!(ok(&p, 7) && ok(&p, 13) && ok(&p, 24));
        assert_eq!(story_allows(&p, &mut Fake, 14), Err(Raison::JamaisVisitee("Z14".into())));
        // the inside of an unvisited town gives the town as reason
        assert_eq!(story_allows(&p, &mut Fake, 265), Err(Raison::JamaisVisitee("Z14".into())));
        assert!(!ok(&p, 26) && !ok(&p, 445) && !ok(&p, 22));
    }

    #[test]
    fn advanced_save_without_history_is_not_blocked() {
        let all: Vec<u16> = ARRIVAL_FLAGS.iter().map(|e| e.0).collect();
        let p = progress(&all, 0xFF, &[]);
        for z in [6, 14, 20, 21, 22, 26, 34, 35, 36, 38, 46, 49, 79, 265, 270, 277, 284, 290, 364, 441, 445, 446, 447] {
            assert!(ok(&p, z), "zone {z}");
        }
        // 8 badges also open an optional route never visited, but not the League nor a cave
        let p = progress(&[6], 0xFF, &[]);
        assert!(ok(&p, 42) && ok(&p, 11));
        assert!(!ok(&p, 21) && !ok(&p, 22) && !ok(&p, 364) && !ok(&p, 71));
    }

    #[test]
    fn always_refused_places() {
        let all: Vec<u16> = ARRIVAL_FLAGS.iter().map(|e| e.0).collect();
        let every: Vec<u16> = (0..536).collect();
        let p = progress(&all, 0xFF, &every);
        for (z, l) in [
            (0, Lieu::Scene), (65, Lieu::SousEau), (77, Lieu::Legendaire), (118, Lieu::Legendaire), (181, Lieu::Legendaire), (190, Lieu::Mirage),
            (467, Lieu::Mirage), (355, Lieu::Ligue), (363, Lieu::Ligue), (405, Lieu::BaseSecrete), (490, Lieu::BaseSecrete), (516, Lieu::MaisonCombat),
            (93, Lieu::Repaire), (172, Lieu::Repaire), (217, Lieu::Bateau), (454, Lieu::Scene),
        ] {
            assert_eq!(story_allows(&p, &mut Fake, z), Err(Raison::Interdite(l)), "zone {z}");
        }
        for z in [536, 700, 65535] {
            assert_eq!(story_allows(&p, &mut Fake, z), Err(Raison::Inconnue));
        }
    }

    #[test]
    fn sections_gyms_and_buildings() {
        let p = progress(&[13, 14, 16, 37], 0b1, &[]);
        assert!(ok(&p, 26) && ok(&p, 441) && ok(&p, 265) && ok(&p, 277));
        assert_eq!(story_allows(&p, &mut Fake, 35), Err(Raison::Badge(5)));
        assert_eq!(story_allows(&p, &mut Fake, 431), Err(Raison::Badge(5)));
        assert_eq!(story_allows(&p, &mut Fake, 290), Err(Raison::PasEncoreEntre("Z290".into())));
        assert!(ok(&progress(&[16], 1, &[290]), 290));
        // the history never replaces the flag of the town itself
        assert!(!ok(&progress(&[], 0, &[16, 290]), 290));
    }

    #[test]
    fn no_leaving_a_run_in_progress() {
        for z in [354, 360, 516, 517, 410, 66] {
            assert!(no_departure(z).is_some());
        }
        assert!(no_departure(14).is_none() && no_departure(110 + 155).is_none());
    }

    #[test]
    fn tiles_history_and_lz11() {
        assert_eq!([tile_kind(0x20), tile_kind(0x2000_4004), tile_kind(0x3D1A_0006), tile_kind(0x0100_0021), tile_kind(0x4018_0023)], [DRY, DRY, WATER, WALL, WALL]);
        assert_eq!(parse_history("14\n265 x 7"), BTreeSet::from([7, 14, 265]));
        // "ab" then a 6 byte copy at distance 2
        assert_eq!(unpack(&[0x11, 8, 0, 0, 0b0010_0000, b'a', b'b', 0x50, 0x01], usize::MAX).unwrap(), b"abababab");
        assert!(Raison::Badge(5).to_string().starts_with("Zone pas encore accessible : il te faut d'abord"));
    }

    /// against a real ROM: `BLUEORB_TEST_ROM=<file.3ds> cargo test -p zakuro --lib real_rom -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_rom_coverage() {
        let title = zakuro_fs::Title::load(std::env::var("BLUEORB_TEST_ROM").unwrap()).unwrap();
        let read = |path: &str, at: u64, len: usize| -> Option<Vec<u8>> {
            let e = title.romfs.as_ref()?.lookup(path).ok()?;
            title.read_romfs(&e, at, len).map(<[u8]>::to_vec)
        };
        let mut w = World::load(&read).unwrap();
        assert_eq!(w.count(), 536);
        let all: Vec<u16> = ARRIVAL_FLAGS.iter().map(|e| e.0).collect();
        let p = progress(&all, 0xFF, &[]);
        let from = (265, [351.0, 2.0, 441.0]);
        // observed in game: Slateport, its Center, the grass of Route 110; the sea; a wall
        for (z, x, y) in [(14, 342.0, 587.0), (14, 1341.0, 1107.0), (265, 351.0, 441.0), (33, 513.0, 2495.0), (33, 621.0, 2799.0), (277, 333.0, 45.0)] {
            assert_eq!(decide(&mut w, &read, &p, from, (z, [x, 0.0, y])), Ok(()), "{z} {x} {y}");
        }
        let (mut good, mut bad) = (Vec::new(), Vec::new());
        for z in 0..536 {
            if story_allows(&p, &mut View { world: &mut w, read: &read }, z).is_err() {
                continue;
            }
            w.load_entities(&read, z).unwrap();
            let doors = w.entities[&z].doors.clone();
            let n = doors.iter().filter(|d| decide(&mut w, &read, &p, from, (z, [d.x as f32, 0.0, d.z as f32])).is_ok()).count();
            if n == doors.len() && n > 0 { good.push(z) } else { bad.push((z, n, doors.len())) }
        }
        println!("all doors ok: {} zones {good:?}\npartly or not: {bad:?}", good.len());
        assert!(good.len() > 150);
    }
}
