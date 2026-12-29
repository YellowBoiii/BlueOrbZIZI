//! BlueOrb Co-op "wild2": the two exemplars of a shared wild battle, and their capture.
//!
//! * RANDOM encounter (grass, surf, fishing, cave, rock smash): the Pokémon the host's game rolled, untouched, plus a
//!   NORMAL copy. Nothing is made shiny; a naturally shiny one stays shiny and only one of the two is.
//! * UNIQUE encounter (the game's static table: legendaries, Voltorb, Kecleon ...): one normal + one shiny.
//!
//! Pure data / memory helpers only; the session logic (who joins, forced battle, claims) is in `coop_battle.rs`.
//! Both players fight the same species / level / nature / IVs with the same two encryption constants (the exemplar's
//! identity). The PID is computed from each player's own TID / SID, so a shiny one is really shiny for whoever catches it.
//! Offsets and their proof level: `docs/internals/combats-functions.md`.

use zakuro_core::memory::Memory;

use super::pk6::{self, Storage};
use super::{is_heap_ptr, read_u32, read_u8, social, EV_PARTY_ENEMY};

/// exe 0x003DA1E8: fills a wild battle event, `(ev, GameManager*, EncountDesc*, flags, stack0 = 0)` (called by the game's
/// factory 0x3DADE8, traced live)
pub(crate) const FN_WILD_SETUP: u32 = 0x003D_A1E8;
/// battle flags passed by the game's own grass-encounter code (VERIFIED live: r3 = 0x101)
pub(crate) const WILD_FLAGS: u32 = 0x101;
/// `desc+0x7C`: terrain/encounter flags seen on the real Route 110 grass encounters (VERIFIED live: 0x20004004)
const DESC_TERRAIN: u32 = 0x2000_4004;
pub(crate) const DESC_SIZE: usize = 0xB0;

// ───────────────────────────── pure helpers (unit tested) ─────────────────────────────

/// The pair of exemplars of one wild battle. Exemplar 0 is the Pokémon rolled by the host's game, exemplar 1 the other one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pair {
    pub id: u32,
    base_ec: u32,
    shiny: [bool; 2],
}

impl Pair {
    pub fn new(id: u32, base_plain: &[u8], unique: bool) -> Self {
        let (tid, sid) = core_tid_sid(base_plain);
        let natural = is_shiny(tid, sid, core_pid(base_plain));
        Pair { id, base_ec: pk6::encryption_constant(base_plain), shiny: [natural, unique && !natural] }
    }
    pub fn is_shiny(&self, ex: usize) -> bool {
        self.shiny[ex & 1]
    }
    /// one of the two is special: only one player may keep it
    pub fn contested(&self) -> bool {
        self.shiny[0] != self.shiny[1]
    }
    pub fn label(&self, ex: usize) -> &'static str {
        if self.is_shiny(ex) { "chromatique" } else { "normal" }
    }
    pub fn ec(&self, ex: usize) -> u32 {
        if ex & 1 == 0 { self.base_ec } else { mix(self.id, 0x1001) | 1 }
    }
    fn pid(&self, ex: usize, tid: u16, sid: u16) -> u32 {
        make_pid(self.id ^ (ex as u32 & 1), self.is_shiny(ex), tid, sid)
    }
    /// Writes the identity of exemplar `ex` into a core that belongs to the trainer `tid` / `sid`.
    pub fn stamp(&self, plain: &mut [u8], ex: usize, tid: u16, sid: u16) {
        plain[0..4].copy_from_slice(&self.ec(ex).to_le_bytes());
        plain[0x0C..0x0E].copy_from_slice(&tid.to_le_bytes());
        plain[0x0E..0x10].copy_from_slice(&sid.to_le_bytes());
        plain[0x18..0x1C].copy_from_slice(&self.pid(ex, tid, sid).to_le_bytes());
        pk6::refresh_checksum(plain);
    }
}

/// Gen 6 shininess: `(TID ^ SID ^ PID_high ^ PID_low) < 16`.
pub(crate) fn shiny_xor(tid: u16, sid: u16, pid: u32) -> u16 {
    tid ^ sid ^ (pid >> 16) as u16 ^ pid as u16
}

pub(crate) fn is_shiny(tid: u16, sid: u16, pid: u32) -> bool {
    shiny_xor(tid, sid, pid) < 16
}

fn mix(a: u32, b: u32) -> u32 {
    let mut x = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA6B) ^ 0x1B87_3593;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^ (x >> 15)
}

/// A PID that is (or is not) shiny for this trainer ID pair.
fn make_pid(seed: u32, shiny: bool, tid: u16, sid: u16) -> u32 {
    let lo = (mix(seed, 0x2000) & 0xFFFF) as u16;
    let x = if shiny { (mix(seed, 0x3001) & 7) as u16 } else { 16 + (mix(seed, 0x3000) % 0xFFF0) as u16 };
    (((tid ^ sid ^ lo ^ x) as u32) << 16) | lo as u32
}

pub(crate) fn core_tid_sid(plain: &[u8]) -> (u16, u16) {
    (u16::from_le_bytes([plain[0x0C], plain[0x0D]]), u16::from_le_bytes([plain[0x0E], plain[0x0F]]))
}

pub(crate) fn core_pid(plain: &[u8]) -> u32 {
    u32::from_le_bytes([plain[0x18], plain[0x19], plain[0x1A], plain[0x1B]])
}

/// The encounter descriptor the game's own grass code builds (VERIFIED live on Electrike / Gulpin): species and
/// level at +0/+4, the zone id at +0x78, terrain flags at +0x7C, a random seed at +0x98, flags at +0xA0; the rest is 0.
pub(crate) fn build_descriptor(species: u16, level: u8, zone: u16, seed: u32) -> [u8; DESC_SIZE] {
    let mut d = [0u8; DESC_SIZE];
    d[0..4].copy_from_slice(&(species as u32).to_le_bytes());
    d[4..8].copy_from_slice(&(level as u32).to_le_bytes());
    // +0x6C/+0x70/+0x74 = 1 / 0xC / 1 and +0x80 = 0.5f on every natural grass encounter traced (a descriptor with these at 0
    // makes the generator return an EMPTY party: foe slot constructed, count 0)
    d[0x6C..0x70].copy_from_slice(&1u32.to_le_bytes());
    d[0x70..0x74].copy_from_slice(&0xCu32.to_le_bytes());
    d[0x74..0x78].copy_from_slice(&1u32.to_le_bytes());
    d[0x78..0x7A].copy_from_slice(&zone.to_le_bytes());
    d[0x80..0x84].copy_from_slice(&0x3F00_0000u32.to_le_bytes());
    d[0x7C..0x80].copy_from_slice(&DESC_TERRAIN.to_le_bytes());
    d[0x98..0x9C].copy_from_slice(&seed.to_le_bytes());
    d[0xA0..0xA4].copy_from_slice(&0x11u32.to_le_bytes());
    d
}

pub(crate) fn new_id() -> u32 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7);
    (mix(t as u32, (t >> 32) as u32) | 1).max(2)
}

// ───────────────────────────── memory side ─────────────────────────────

/// (plain core, plain party stats) of the first foe of the battle setup
pub(crate) fn read_foe(mem: &mut Memory, ev: u32, slot: u8) -> Option<(Vec<u8>, Vec<u8>)> {
    let party = read_u32(mem, ev.wrapping_add(EV_PARTY_ENEMY)).filter(|&p| is_heap_ptr(p))?;
    read_member(mem, party, slot)
}

/// (plain core, plain party stats) of one slot of a battle party
pub(crate) fn read_member(mem: &mut Memory, party: u32, slot: u8) -> Option<(Vec<u8>, Vec<u8>)> {
    let (core, extra) = social::slot_ptrs_pub(mem, party, slot)?;
    let mut c = vec![0u8; pk6::CORE_SIZE];
    let mut e = vec![0u8; pk6::EXTRA_SIZE];
    mem.read_bytes(core, &mut c);
    mem.read_bytes(extra, &mut e);
    let (plain, storage) = pk6::to_plain(&c)?;
    let extra = match storage {
        Storage::Encrypted => pk6::crypt_extra(&e, pk6::encryption_constant(&plain)),
        Storage::Plain => e,
    };
    Some((plain, extra))
}

pub(crate) fn write_foe(mem: &mut Memory, ev: u32, slot: u8, plain: &[u8], extra: &[u8]) -> bool {
    let Some(party) = read_u32(mem, ev.wrapping_add(EV_PARTY_ENEMY)).filter(|&p| is_heap_ptr(p)) else { return false };
    write_member(mem, party, slot, plain, extra)
}

pub(crate) fn write_member(mem: &mut Memory, party: u32, slot: u8, plain: &[u8], extra: &[u8]) -> bool {
    let Some((core, ex)) = social::slot_ptrs_pub(mem, party, slot) else { return false };
    if !mem.is_writable(core, pk6::CORE_SIZE as u32) || !mem.is_writable(ex, pk6::EXTRA_SIZE as u32) {
        return false;
    }
    // the foe slots hold the game's encrypted form
    let raw = pk6::from_plain(plain, Storage::Encrypted);
    let extra_raw = pk6::crypt_extra(extra, pk6::encryption_constant(plain));
    mem.write_bytes(core, &raw);
    mem.write_bytes(ex, &extra_raw);
    let mut back = vec![0u8; pk6::CORE_SIZE];
    mem.read_bytes(core, &mut back);
    pk6::to_plain(&back).is_some_and(|(p, _)| p == plain[..pk6::CORE_SIZE])
}

/// Writes the exemplars into a setup that already has two foes. The host's own foe (exemplar 0) is left exactly as the
/// game rolled it; the guest's copy of it only gets the guest's trainer ids and a PID of the same shininess.
pub(crate) fn write_exemplars(mem: &mut Memory, ev: u32, pair: &Pair, host: bool, base_core: &[u8], base_extra: &[u8], ids: Option<(u16, u16)>) -> Result<(), &'static str> {
    let (own_core, _) = read_foe(mem, ev, 0).ok_or("Pokémon sauvage illisible")?;
    let (tid, sid) = ids.unwrap_or_else(|| core_tid_sid(&own_core));
    for ex in usize::from(host)..2 {
        let mut core = base_core[..pk6::CORE_SIZE].to_vec();
        pair.stamp(&mut core, ex, tid, sid);
        if !write_foe(mem, ev, ex as u8, &core, base_extra) {
            return Err("écriture des exemplaires refusée");
        }
    }
    Ok(())
}

// ───────────────────────────── captures ─────────────────────────────

#[derive(Debug, Clone, Copy)]
pub(crate) struct MonLoc {
    core: u32,
    /// party stats block (party slots only)
    extra: Option<u32>,
    storage: Storage,
}

fn mon_at(mem: &mut Memory, addr: u32, ec: u32, species: u16) -> Option<MonLoc> {
    if !mem.is_readable(addr, pk6::CORE_SIZE as u32) {
        return None;
    }
    let mut raw = vec![0u8; pk6::CORE_SIZE];
    mem.read_bytes(addr, &mut raw);
    let (plain, storage) = pk6::to_plain(&raw)?;
    let ot_set = plain[0xB0] != 0 || plain[0xB1] != 0; // a foe that was never caught has no original trainer
    (pk6::encryption_constant(&plain) == ec && u16::from_le_bytes([plain[8], plain[9]]) == species && ot_set).then_some(MonLoc { core: addr, extra: None, storage })
}

/// Every copy of the captured Pokémon with this EC: party slots first, then the PC boxes (save buffer in the
/// application heap; stale battle copies may match too, which is harmless: all of them are converted together).
pub(crate) fn locate_mons(mem: &mut Memory, team: Option<u32>, ec: u32, species: u16) -> Vec<MonLoc> {
    let mut out = Vec::new();
    if let Some(team) = team {
        let count = read_u8(mem, team.wrapping_add(0x18)).unwrap_or(0).min(6);
        for slot in 0..count {
            if let Some((core, extra)) = social::slot_ptrs_pub(mem, team, slot) {
                out.extend(mon_at(mem, core, ec, species).map(|l| MonLoc { extra: Some(extra), ..l }));
            }
        }
    }
    if !out.is_empty() {
        return out;
    }
    let needle = ec.to_le_bytes();
    let mut chunk = vec![0u8; 0x1000];
    for base in (0x0800_0000u32..0x0E00_0000).step_by(0x1000) {
        if !mem.is_readable(base, 0x1000) {
            continue;
        }
        mem.read_bytes(base, &mut chunk);
        for i in (0..0x1000usize).step_by(4) {
            if chunk[i..i + 4] == needle {
                out.extend(mon_at(mem, base + i as u32, ec, species));
            }
        }
    }
    out
}

pub(crate) fn read_mon(mem: &mut Memory, loc: MonLoc) -> Option<Vec<u8>> {
    let mut raw = vec![0u8; pk6::CORE_SIZE];
    mem.read_bytes(loc.core, &mut raw);
    pk6::to_plain(&raw).map(|(p, _)| p)
}

/// Rewrites a captured exemplar into exemplar `want` for ITS owner's trainer ids.
pub(crate) fn convert_mon(mem: &mut Memory, loc: MonLoc, pair: &Pair, want: usize) -> bool {
    let Some(mut plain) = read_mon(mem, loc) else { return false };
    let (tid, sid) = core_tid_sid(&plain);
    if !mem.is_writable(loc.core, pk6::CORE_SIZE as u32) {
        return false;
    }
    let old_ec = pk6::encryption_constant(&plain);
    pair.stamp(&mut plain, want, tid, sid);
    let raw = pk6::from_plain(&plain, loc.storage);
    if let (Storage::Encrypted, Some(extra)) = (loc.storage, loc.extra) {
        // the party stats block is encrypted with the encryption constant that just changed
        let mut e = vec![0u8; pk6::EXTRA_SIZE];
        mem.read_bytes(extra, &mut e);
        let e = pk6::crypt_extra(&pk6::crypt_extra(&e, old_ec), pair.ec(want));
        mem.write_bytes(extra, &e);
    }
    mem.write_bytes(loc.core, &raw);
    read_mon(mem, loc).is_some_and(|p| p == plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_core() -> Vec<u8> {
        let mut d = vec![0u8; pk6::CORE_SIZE];
        d[0..4].copy_from_slice(&0x1111_2222u32.to_le_bytes());
        d[0x08..0x0A].copy_from_slice(&309u16.to_le_bytes());
        d[0x0C..0x0E].copy_from_slice(&6105u16.to_le_bytes());
        d[0x0E..0x10].copy_from_slice(&30088u16.to_le_bytes());
        d[0x18..0x1C].copy_from_slice(&0x7591_5040u32.to_le_bytes());
        for i in 0x5A..0x74 {
            d[i] = (i * 3) as u8;
        }
        pk6::refresh_checksum(&mut d);
        d
    }

    #[test]
    fn shiny_rule_matches_gen6() {
        assert!(is_shiny(1, 2, (1 ^ 2) << 16));
        assert!(!is_shiny(1, 2, 0x1234_5678));
        assert_eq!(shiny_xor(0xFFFF, 0, 0xFFFF_0000), 0);
    }

    fn pair_core(p: &Pair, ex: usize, tid: u16, sid: u16) -> Vec<u8> {
        let mut c = base_core();
        p.stamp(&mut c, ex, tid, sid);
        c
    }

    fn shiny(core: &[u8]) -> bool {
        let (t, s) = core_tid_sid(core);
        is_shiny(t, s, core_pid(core))
    }

    #[test]
    fn a_random_encounter_never_creates_a_shiny() {
        for id in [2u32, 99, 0xDEAD_BEEF] {
            let p = Pair::new(id, &base_core(), false);
            assert!(!p.contested());
            for (t, s) in [(6105, 30088), (0, 0), (65535, 65535), (12345, 1)] {
                assert!(!shiny(&pair_core(&p, 0, t, s)) && !shiny(&pair_core(&p, 1, t, s)));
            }
        }
    }

    #[test]
    fn a_natural_shiny_stays_shiny_and_single() {
        let mut base = base_core();
        let (t, s) = core_tid_sid(&base);
        base[0x18..0x1C].copy_from_slice(&(((t ^ s) as u32) << 16).to_le_bytes());
        pk6::refresh_checksum(&mut base);
        for unique in [false, true] {
            let p = Pair::new(7, &base, unique);
            assert!(p.is_shiny(0) && !p.is_shiny(1));
        }
    }

    #[test]
    fn a_unique_encounter_has_one_normal_and_one_shiny_for_any_trainer() {
        let p = Pair::new(77, &base_core(), true);
        assert!(p.contested());
        for (t, s) in [(6105, 30088), (0, 0), (65535, 65535), (12345, 1)] {
            let (a, b) = (pair_core(&p, 0, t, s), pair_core(&p, 1, t, s));
            assert!(!shiny(&a) && shiny(&b));
            assert_eq!(core_tid_sid(&b), (t, s));
            assert_eq!(pk6::encryption_constant(&a), 0x1111_2222, "exemplar 0 keeps the identity the game rolled");
            assert_ne!(pk6::encryption_constant(&a), pk6::encryption_constant(&b));
            assert_eq!(&a[0x5A..0x74], &base_core()[0x5A..0x74]);
            let (back, st) = pk6::to_plain(&pk6::from_plain(&b, Storage::Encrypted)).unwrap();
            assert_eq!((back, st), (b, Storage::Encrypted));
        }
    }

    #[test]
    fn descriptor_layout() {
        let d = build_descriptor(0x135, 11, 33, 0xAABB_CCDD);
        assert_eq!(&d[0..4], &0x135u32.to_le_bytes());
        assert_eq!(&d[4..8], &11u32.to_le_bytes());
        assert_eq!(&d[0x78..0x7A], &33u16.to_le_bytes());
        assert_eq!(&d[0x7C..0x80], &0x2000_4004u32.to_le_bytes());
        assert_eq!(d[0x8B], 0);
        assert_eq!(d.len(), 0xB0);
    }
}
