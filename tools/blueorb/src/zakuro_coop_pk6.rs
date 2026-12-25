//! Gen 6 (XY / ORAS) Pokémon data helpers for BlueOrb Co-op trades & ally battles.
//!
//! A party Pokémon in ORAS memory is a 232-byte "box" block (PK6, possibly encrypted)
//! plus a 28-byte party-stats block (status, level, HP, stats). Both Alpha Sapphire and
//! Omega Ruby share this exact layout, which is what makes cross-version trades safe.
//!
//! Every buffer is validated (checksum + species range) before it is sent or written, so a
//! wrong pointer or a corrupted packet can never be written into the player's party.

pub const CORE_SIZE: usize = 232;
pub const EXTRA_SIZE: usize = 28;
const BLOCK_SIZE: usize = 56;
const MAX_SPECIES: u16 = 721;

const BLOCK_POSITION: [u8; 96] = [
    0, 1, 2, 3, 0, 1, 3, 2, 0, 2, 1, 3, 0, 3, 1, 2, 0, 2, 3, 1, 0, 3, 2, 1, //
    1, 0, 2, 3, 1, 0, 3, 2, 2, 0, 1, 3, 3, 0, 1, 2, 2, 0, 3, 1, 3, 0, 2, 1, //
    1, 2, 0, 3, 1, 3, 0, 2, 2, 1, 0, 3, 3, 1, 0, 2, 2, 3, 0, 1, 3, 2, 0, 1, //
    1, 2, 3, 0, 1, 3, 2, 0, 2, 1, 3, 0, 3, 1, 2, 0, 2, 3, 1, 0, 3, 2, 1, 0,
];

const BLOCK_POSITION_INVERT: [u8; 24] = [
    0, 1, 2, 4, 3, 5, 6, 7, 12, 18, 13, 19, 8, 10, 14, 20, 16, 22, 9, 11, 15, 21, 17, 23,
];

/// How a core block is stored in a game's memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Storage {
    Plain,
    Encrypted,
}

/// Human-readable summary of a Pokémon, decoded from validated data.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MonInfo {
    pub species: u16,
    pub level: u8,
    pub hp: u16,
    pub max_hp: u16,
    pub nickname: String,
    pub ot_name: String,
    pub is_egg: bool,
    pub encryption_constant: u32,
    pub pid: u32,
}

impl MonInfo {
    pub fn label(&self) -> String {
        if self.is_egg {
            return "Œuf".to_owned();
        }
        let name = if self.nickname.is_empty() {
            format!("Pokémon n°{}", self.species)
        } else {
            self.nickname.clone()
        };
        format!("{name}  Lv.{}", self.level)
    }

    pub fn same_mon(&self, other: &MonInfo) -> bool {
        self.encryption_constant == other.encryption_constant
            && self.pid == other.pid
            && self.species == other.species
    }
}

pub fn encryption_constant(plain: &[u8]) -> u32 {
    u32_at(plain, 0)
}

fn u16_at(d: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([d[off], d[off + 1]])
}

fn u32_at(d: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([d[off], d[off + 1], d[off + 2], d[off + 3]])
}

fn crypt(data: &mut [u8], seed_init: u32) {
    let mut seed = seed_init;
    let mut i = 8;
    while i + 1 < CORE_SIZE {
        seed = seed.wrapping_mul(0x41C6_4E6D).wrapping_add(0x6073);
        let key = (seed >> 16) as u16;
        let w = u16_at(data, i) ^ key;
        data[i..i + 2].copy_from_slice(&w.to_le_bytes());
        i += 2;
    }
}

fn shuffle(data: &mut [u8], sv: usize) {
    let src = data.to_vec();
    for block in 0..4 {
        let ofs = BLOCK_POSITION[sv * 4 + block] as usize;
        let from = 8 + BLOCK_SIZE * ofs;
        let to = 8 + BLOCK_SIZE * block;
        data[to..to + BLOCK_SIZE].copy_from_slice(&src[from..from + BLOCK_SIZE]);
    }
}

fn shuffle_value(ec: u32) -> usize {
    (((ec >> 13) & 31) % 24) as usize
}

pub fn decrypt(enc: &[u8]) -> Vec<u8> {
    let mut d = enc[..CORE_SIZE].to_vec();
    let ec = u32_at(&d, 0);
    crypt(&mut d, ec);
    shuffle(&mut d, shuffle_value(ec));
    d
}

pub fn encrypt(plain: &[u8]) -> Vec<u8> {
    let mut d = plain[..CORE_SIZE].to_vec();
    let ec = u32_at(&d, 0);
    shuffle(&mut d, BLOCK_POSITION_INVERT[shuffle_value(ec)] as usize);
    crypt(&mut d, ec);
    d
}

pub fn checksum(plain: &[u8]) -> u16 {
    let mut sum: u16 = 0;
    let mut i = 8;
    while i + 1 < CORE_SIZE {
        sum = sum.wrapping_add(u16_at(plain, i));
        i += 2;
    }
    sum
}

/// Recomputes the checksum of a decrypted block in place.
#[cfg(test)]
pub fn refresh_checksum(plain: &mut [u8]) {
    let sum = checksum(plain);
    plain[6..8].copy_from_slice(&sum.to_le_bytes());
}

fn plain_is_valid(plain: &[u8]) -> bool {
    if plain.len() < CORE_SIZE {
        return false;
    }
    let species = u16_at(plain, 0x08);
    (1..=MAX_SPECIES).contains(&species) && checksum(plain) == u16_at(plain, 0x06)
}

/// Detects whether `raw` is a valid plain or encrypted core block and returns it decrypted.
pub fn to_plain(raw: &[u8]) -> Option<(Vec<u8>, Storage)> {
    if raw.len() < CORE_SIZE {
        return None;
    }
    if plain_is_valid(raw) {
        return Some((raw[..CORE_SIZE].to_vec(), Storage::Plain));
    }
    let dec = decrypt(raw);
    plain_is_valid(&dec).then_some((dec, Storage::Encrypted))
}

/// Converts a validated plain block to the storage format of the target memory slot.
pub fn from_plain(plain: &[u8], storage: Storage) -> Vec<u8> {
    match storage {
        Storage::Plain => plain[..CORE_SIZE].to_vec(),
        Storage::Encrypted => encrypt(plain),
    }
}

fn decode_string(plain: &[u8], off: usize, chars: usize) -> String {
    let mut out = String::new();
    for i in 0..chars {
        let c = u16_at(plain, off + i * 2);
        if c == 0 {
            break;
        }
        let ch = match c {
            0xE08E => '♂',
            0xE08F => '♀',
            _ => char::from_u32(c as u32).unwrap_or('?'),
        };
        out.push(ch);
    }
    out.trim().to_owned()
}

/// Decodes a validated plain core block plus its 28-byte party-stats block.
pub fn describe(plain: &[u8], extra: &[u8]) -> MonInfo {
    let iv32 = u32_at(plain, 0x74);
    let (level, hp, max_hp) = if extra.len() >= EXTRA_SIZE {
        (extra[0x04], u16_at(extra, 0x08), u16_at(extra, 0x0A))
    } else {
        (0, 0, 0)
    };
    MonInfo {
        species: u16_at(plain, 0x08),
        level,
        hp,
        max_hp,
        nickname: decode_string(plain, 0x40, 12),
        ot_name: decode_string(plain, 0xB0, 12),
        is_egg: (iv32 >> 30) & 1 == 1,
        encryption_constant: u32_at(plain, 0x00),
        pid: u32_at(plain, 0x18),
    }
}

/// The 28-byte party-stats block of an encrypted Pokémon is XORed with a keystream restarted from the
/// encryption constant (same generator as the core). XOR is its own inverse: decrypts and encrypts.
pub fn crypt_extra(extra: &[u8], ec: u32) -> Vec<u8> {
    let mut out = extra[..EXTRA_SIZE.min(extra.len())].to_vec();
    let mut seed = ec;
    let mut i = 0;
    while i + 1 < out.len() {
        seed = seed.wrapping_mul(0x41C6_4E6D).wrapping_add(0x6073);
        let key = (seed >> 16) as u16;
        let w = u16_at(&out, i) ^ key;
        out[i..i + 2].copy_from_slice(&w.to_le_bytes());
        i += 2;
    }
    out
}

/// Checks a party-stats block looks sane (level 1-100, HP <= max HP).
pub fn extra_is_valid(extra: &[u8]) -> bool {
    extra.len() >= EXTRA_SIZE
        && (1..=100).contains(&extra[0x04])
        && (1..=999).contains(&u16_at(extra, 0x0A))
        && u16_at(extra, 0x08) <= u16_at(extra, 0x0A)
}

/// Stable FNV-1a hash used to make both players agree on the exact trade contents.
pub fn fingerprint(core: &[u8], extra: &[u8]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in core.iter().chain(extra.iter()) {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_plain() -> Vec<u8> {
        let mut d = vec![0u8; CORE_SIZE];
        d[0..4].copy_from_slice(&0x1234_ABCDu32.to_le_bytes());
        d[0x08..0x0A].copy_from_slice(&383u16.to_le_bytes());
        d[0x18..0x1C].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        for (i, c) in "Groudon".encode_utf16().enumerate() {
            d[0x40 + i * 2..0x42 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        // moves / PP area only, so the IV word at 0x74 (egg flag) stays clear
        for i in 0x5A..0x74 {
            d[i] = (i * 7) as u8;
        }
        refresh_checksum(&mut d);
        d
    }

    #[test]
    fn encrypt_then_decrypt_roundtrips_every_shuffle() {
        for ec_hi in 0..32u32 {
            let mut p = sample_plain();
            p[0..4].copy_from_slice(&((ec_hi << 13) | 0x55).to_le_bytes());
            refresh_checksum(&mut p);
            let enc = encrypt(&p);
            assert_ne!(enc, p);
            assert_eq!(decrypt(&enc), p);
        }
    }

    #[test]
    fn storage_is_detected_and_converted() {
        let p = sample_plain();
        let (plain, st) = to_plain(&p).unwrap();
        assert_eq!(st, Storage::Plain);
        assert_eq!(plain, p);
        let enc = encrypt(&p);
        let (plain2, st2) = to_plain(&enc).unwrap();
        assert_eq!(st2, Storage::Encrypted);
        assert_eq!(plain2, p);
        assert_eq!(from_plain(&plain2, Storage::Encrypted), enc);
    }

    #[test]
    fn garbage_and_empty_slots_are_rejected() {
        assert!(to_plain(&[0u8; CORE_SIZE]).is_none());
        let mut p = sample_plain();
        p[0x60] ^= 0xFF;
        assert!(to_plain(&p).is_none());
        assert!(to_plain(&[1u8; 10]).is_none());
    }

    #[test]
    fn describe_reads_name_level_and_egg_flag() {
        let p = sample_plain();
        let mut extra = [0u8; EXTRA_SIZE];
        extra[4] = 45;
        extra[8..10].copy_from_slice(&120u16.to_le_bytes());
        extra[10..12].copy_from_slice(&150u16.to_le_bytes());
        assert!(extra_is_valid(&extra));
        let info = describe(&p, &extra);
        assert_eq!(info.species, 383);
        assert_eq!(info.nickname, "Groudon");
        assert_eq!(info.level, 45);
        assert!(!info.is_egg);
        assert_eq!(info.label(), "Groudon  Lv.45");
        assert_ne!(fingerprint(&p, &extra), fingerprint(&p, &[0u8; EXTRA_SIZE]));
    }
}
