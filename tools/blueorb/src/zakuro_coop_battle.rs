//! BlueOrb Co-op "battle2": one player's wild / trainer battle becomes a double battle shared with ONE partner, and
//! a trainer or a unique Pokémon is beaten only for those who fought it.
//!
//! How it is shared: both games run the SAME battle through the game's own link engine, in its « 2 players against 2 AI »
//! mode (multi mode 2, the one of the Battle Maison), set on the setup of an ordinary wild / trainer battle. The host's
//! machine is the engine's server: same turns, same HP, same luck on both screens. `coop_pvp.rs` carries the messages.
//! The battle keeps its kind (wild / trainer), so each game writes back EXP, levels, HP and PP itself.
//!
//! FALLBACK (« non synchronisé »): when the linked setup cannot be made (`battle2_unlink`), each player's game plays its own
//! copy of the battle next to the other one's lead. There, turns and HP WILL differ; only the outcome travels.
//!
//! Protocol (`CoopEvent::Battle2 { to, kind, id, data }`):
//! 1. the host's battle event appears -> the host's emulator is frozen (at most [`WAIT_AUTO`] / [`WAIT_CARD`]) and an
//!    `OFFER` goes to every eligible partner: with exactly one it is answered automatically, with 2+ each sees a small
//!    « Rejoindre » card;
//! 2. the first `REPLY` yes gets `CONFIRM`, everybody else gets `FULL`. No yes in time -> normal single battle;
//! 3. the confirmed partner's game is forced into the same battle where it stands (guest call of the game's own
//!    factories), both setups become the linked 2v2 before the battle module loads (`SETUP` carries the enemy teams);
//! 4. the engine gives a capture to its server: `OUTCOME` gives it back to the player who threw the ball.
//! Unique Pokémon (legendary ...): who may join = `unique_join_allowed`, one capture per player = `capture_refused`.
//! Trainer victories: flag `0x6CC + trainer id` of `field::EventWork` (VERIFIED static + live), written into the saves of
//! the players of that battle only: nothing is told to the rest of the room, spectators included.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use egui::{Align2, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use zakuro_core::memory::Memory;
use zakuro_core::room::{Connection, CoopEvent, Mac};
use zakuro_core::System;

use super::pk6::{self, Storage};
use super::wild2::{self, Pair};
use super::{
    is_heap_ptr, read_u32, read_u8, social, warp, CoopRuntime, SampledWorld, EV_FORMAT, EV_PARTY_ENEMY, EV_PARTY_ENEMY2, EV_PARTY_PARTNER,
    EV_PARTY_PLAYER, EV_TRAINER_ENEMY, EV_TRAINER_ENEMY2, ORAS_EVENT_BATTLE_CALL_VTABLE,
};
use crate::menus::Action;
use crate::settings::Settings;

/// exe 0x003D9E5C: fills a trainer battle event, `(ev, GameManager*, TrainerBattleParam*)` (called by the factory 0x3D9DE0)
const FN_TRAINER_SETUP: u32 = 0x003D_9E5C;
/// `DataManager + 0x1D0`: result of the last battle (VERIFIED static, switch at exe 0x3E9318)
const DM_BATTLE_RESULT: u32 = 0x1D0;
/// `field::EventWork` inside the SaveData, its flag bytes, the first trainer flag and the flag count (VERIFIED static)
const SD_EVENT_WORK: u32 = 0x1_3140;
const VTABLE_EVENT_WORK: u32 = 0x005D_F40C;
const EW_FLAGS: u32 = 0x2F4;
const FLAG_TRAINER_BASE: u32 = 0x6CC;
const FLAG_COUNT: u32 = 0xD00;

/// `field::EventScriptCall` (the event under a battle started by a script) and the battle flags word of the setup
const VTABLE_EVENT_SCRIPT: u32 = 0x005D_EE28;
const EV_BATTLE_FLAGS: u32 = 0xD8;

/// one eligible partner: it answers by itself within a few frames
const WAIT_AUTO: Duration = Duration::from_millis(3000);
/// two or more: time to click « Rejoindre »
const WAIT_CARD: Duration = Duration::from_secs(8);
/// a partner that said yes waits this long for the confirmation
const WAIT_CONFIRM: Duration = Duration::from_secs(5);
/// a confirmed partner whose forced battle never shows up gives up
const FORCE_TIMEOUT: Duration = Duration::from_secs(15);
/// after a battle: the field must have been free this long before captures are looked at
const SETTLE: Duration = Duration::from_millis(2500);
/// how long a finished wild battle can still be reconciled (the partner may finish much later)
const PAST_TTL: Duration = Duration::from_secs(1800);

// Battle2 kinds
const OFFER: u8 = 0;
const REPLY: u8 = 1;
const CONFIRM: u8 = 2;
const FULL: u8 = 3;
const CLAIM: u8 = 4;
/// up to patch 41: trainers beaten, for the whole room. No longer sent, ignored when an older version sends it.
const WIN: u8 = 5;
const RESULT: u8 = 6;
const ABORT: u8 = 7;
/// host -> partner: the two enemy parties of the linked battle (empty: not linked, everybody plays their own copy)
const SETUP: u8 = 8;
/// host -> partner, end of a linked battle: `[thrower (0 host, 1 partner, 255 nobody), exemplar, other one still standing, result]`
const OUTCOME: u8 = 9;
/// everybody -> everybody: the unique Pokémon this player already fought in this session (species, u16 each)
const SEEN: u8 = 10;
/// unique battle, 3-4 players: those who already fought this Pokémon are asked this long after the others
const WAVE: Duration = Duration::from_secs(4);

/// BATTLE_SETUP result and captured party member
const EV_RESULT: u32 = 0x14C;
const EV_CAUGHT_SLOT: u32 = 0x14D;
/// BATTLE_SETUP +0x118: money won (or lost: negative), added by EventBattleReturn
const EV_MONEY: u32 = 0x148;
/// EventBattleCall: 1 = the event itself sends a beaten player to the Pokémon Center (wild battles, exe 0x3DB378), 0 = the
/// trainer's script does. A forced battle has no script: with 0 a defeat leaves nothing to run and the game exits (seen).
const EV_OWN_DEFEAT: u32 = 0x29;
/// the partner's game waits this long (frozen) for the host's OUTCOME when it threw a ball in the last turn
const WAIT_OUTCOME: Duration = Duration::from_secs(4);
/// the second exemplar waits this long for its player to be free
const EXTRA_TTL: Duration = Duration::from_secs(40);

// BATTLE_SETUP (event + 0x30) of a link battle « 2 players against 2 AI trainers » (exe 0x1E0524 / 0x1E1A48)
const EV_NETGAME: u32 = 0x74;
const EV_COMM_MODE: u32 = 0x78;
const EV_MULTI_MODE: u32 = 0x79;
const EV_COMM_POS: u32 = 0x7A;
const MULTI_PP_AA: u8 = 2;

/// battle result codes at `DM_BATTLE_RESULT`
const RES_LOSE: u8 = 0;
const RES_WIN: u8 = 1;
const RES_RUN: u8 = 3;
const RES_CAPTURE: u8 = 5;
/// the link was lost: no field script knows this one (black screen for ever after a trainer battle, seen in game)
const RES_COMM_ERROR: u8 = 6;

// ───────────────────────────── pure helpers (unit tested) ─────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Fight {
    /// plain core + party stats of the wild foe; `unique`: from the game's static table (legendary ...), not a random roll
    Wild { core: Vec<u8>, extra: Vec<u8>, unique: bool },
    Trainer(u16),
}

impl Fight {
    fn species(&self) -> u16 {
        match self {
            Fight::Wild { core, .. } => u16::from_le_bytes([core[8], core[9]]),
            Fight::Trainer(_) => 0,
        }
    }
    fn level(&self) -> u8 {
        match self {
            Fight::Wild { extra, .. } => extra[4],
            Fight::Trainer(_) => 0,
        }
    }
}

/// `[card][0 = wild][unique][0][core + extra]` or `[card][1 = trainer][trainer u16]`
fn encode_offer(card: bool, fight: &Fight) -> Vec<u8> {
    let mut v = vec![card as u8];
    match fight {
        Fight::Wild { core, extra, unique } => {
            v.extend_from_slice(&[0, *unique as u8, 0]);
            v.extend_from_slice(&core[..pk6::CORE_SIZE]);
            v.extend_from_slice(&extra[..pk6::EXTRA_SIZE]);
        }
        Fight::Trainer(id) => {
            v.push(1);
            v.extend_from_slice(&id.to_le_bytes());
        }
    }
    v
}

fn decode_offer(d: &[u8]) -> Option<(bool, Fight)> {
    let card = *d.first()? != 0;
    match *d.get(1)? {
        0 if d.len() == 4 + pk6::CORE_SIZE + pk6::EXTRA_SIZE => {
            let (core, extra) = d[4..].split_at(pk6::CORE_SIZE);
            let (plain, Storage::Plain) = pk6::to_plain(core)? else { return None };
            let species = u16::from_le_bytes([plain[8], plain[9]]);
            if !(1..=721).contains(&species) || !(1..=100).contains(&extra[4]) || !pk6::extra_is_valid(extra) {
                return None;
            }
            Some((card, Fight::Wild { core: plain, extra: extra.to_vec(), unique: d[2] != 0 }))
        }
        1 if d.len() == 4 => {
            let id = u16::from_le_bytes([d[2], d[3]]);
            trainer_flag(id).map(|_| (card, Fight::Trainer(id)))
        }
        _ => None,
    }
}

/// `(byte offset in the flag array, mask)` of the "this trainer was beaten" flag
fn trainer_flag(id: u16) -> Option<(u32, u8)> {
    let f = FLAG_TRAINER_BASE + id as u32;
    (id != 0 && f < FLAG_COUNT).then_some((f >> 3, 1u8 << (f & 7)))
}

fn encode_ids(ids: &[u16]) -> Vec<u8> {
    ids.iter().flat_map(|i| i.to_le_bytes()).collect()
}

/// `TrainerBattleParam`: kind u8 at 0 (0 = plain trainer), trainer id u16 at 4 (VERIFIED live)
fn trainer_param(id: u16) -> [u8; 16] {
    let mut p = [0u8; 16];
    p[4..6].copy_from_slice(&id.to_le_bytes());
    p
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// rolled from an encounter table (grass, surf, fishing, cave, rock smash), or in doubt
    Random,
    /// one entry of the game's static table: a Pokémon that only appears once
    Unique,
    /// chained to the story in a way that needs the 1 v 1: never shared
    Story,
}

/// Where a wild battle comes from. The game's static-encounter function (DllField+0x8A01C, table of 59 rows at
/// DllField+0xF1B20) is the only one that sets these bits of the battle flags (`ev+0xD8`, exe 0x3DA384): 0x80 = fixed
/// Pokémon (Voltorb, Electrode, Kecleon, Spiritomb), 4 = legendary, 0x200 = Rayquaza, 0x20000 = very first battle,
/// 0x80000 = Deoxys of the Delta episode. The random tables (grass 0x77E590, fishing 0x78AEF8, rock smash 0x78AFB4) never do.
fn origin(flags: u32, scripted: bool, species: u16, level: u8) -> Origin {
    if flags & (0x200 | 0x2_0000 | 0x8_0000) != 0 || (scripted && level <= 5) {
        Origin::Story
    } else if flags & (0x80 | 4) != 0 || (scripted && is_legendary(species)) {
        Origin::Unique
    } else {
        Origin::Random
    }
}

/// safety net only: legendary / mythical species up to generation 6
fn is_legendary(species: u16) -> bool {
    matches!(species, 144..=146 | 150 | 151 | 243..=245 | 249..=251 | 377..=386 | 480..=494 | 638..=649 | 716..=721)
}

/// The host's question to its partners: exactly one winner, whatever the order of the answers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ask {
    pub card: bool,
    waiting: Vec<Mac>,
    /// asked only when the first ones refused or did not answer for [`WAVE`]
    later: Vec<Mac>,
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Wait,
    /// this partner joins, the others are told the battle is full
    Joined(Mac, Vec<Mac>),
    /// nobody will come
    Single,
}

impl Ask {
    fn new(eligible: &[Mac]) -> Self {
        Ask { card: !eligible.is_empty(), waiting: eligible.to_vec(), later: Vec::new() }
    }
    /// Players who never fought this Pokémon first, then the others.
    fn in_waves(eligible: &[Mac], veteran: impl Fn(&Mac) -> bool) -> Self {
        let (later, first): (Vec<Mac>, Vec<Mac>) = eligible.iter().partition(|m| veteran(m));
        // even with a single partner: joining is always their choice
        let card = !eligible.is_empty();
        if first.is_empty() { Ask { card, waiting: later, later: first } } else { Ask { card, waiting: first, later } }
    }
    /// The second wave, once, when it is its turn.
    fn next_wave(&mut self, elapsed: Duration) -> Vec<Mac> {
        if self.later.is_empty() || !(self.waiting.is_empty() || elapsed >= WAVE) {
            return Vec::new();
        }
        let next = std::mem::take(&mut self.later);
        self.waiting.extend(&next);
        next
    }
    fn wait(&self, waves: bool) -> Duration {
        match (self.card, waves) {
            (false, _) => WAIT_AUTO,
            (true, false) => WAIT_CARD,
            (true, true) => WAVE + WAIT_CARD,
        }
    }
    fn reply(&mut self, from: Mac, yes: bool) -> Verdict {
        let Some(i) = self.waiting.iter().position(|m| *m == from) else { return Verdict::Wait };
        self.waiting.remove(i);
        if yes {
            let mut others = std::mem::take(&mut self.waiting);
            others.append(&mut self.later);
            Verdict::Joined(from, others)
        } else {
            self.status()
        }
    }
    fn keep(&mut self, present: impl Fn(&Mac) -> bool) -> Verdict {
        self.waiting.retain(|m| present(m));
        self.later.retain(|m| present(m));
        self.status()
    }
    fn status(&self) -> Verdict {
        if self.waiting.is_empty() && self.later.is_empty() { Verdict::Single } else { Verdict::Wait }
    }
}

/// WHO MAY JOIN A UNIQUE BATTLE (legendary, mythical, fixed Pokémon). The one place to change the rule: today, a player of
/// the same room who stands in the same zone of the game as the one who triggered it. Random wild and trainers: no condition.
fn unique_join_allowed(host_zone: u16, peer_zone: u16) -> bool {
    host_zone != 0 && host_zone == peer_zone
}

/// ONE PER PLAYER: is the capture refused in this player's OWN encounter? Only for a legendary they already caught while
/// helping somebody. Never for the Pokémon the story needs caught or may need caught (Kyogre, Groudon, Rayquaza): in doubt, allowed.
fn capture_refused(helped: &[u16], species: u16, unique: bool) -> bool {
    unique && is_legendary(species) && !matches!(species, 382..=384) && helped.contains(&species)
}

/// Legendaries caught while helping: `blueorb-coop-captures.txt` in the data folder, one line `TID SID species` each. Not in
/// the game's save. A capture is written only once the game itself was saved after it (quitting without saving loses both).
#[derive(Default)]
struct Helped {
    entries: Vec<(u16, u16, u16)>,
    loaded: bool,
    /// caught, the game was not saved yet: (entry, when)
    unsaved: Vec<((u16, u16, u16), SystemTime)>,
    checked: Option<Instant>,
}

impl Helped {
    const FILE: &'static str = "blueorb-coop-captures.txt";

    fn parse(text: &str) -> Vec<(u16, u16, u16)> {
        let line = |l: &str| {
            let mut n = l.split_whitespace().map(|v| v.parse::<u16>().ok());
            Some((n.next()??, n.next()??, n.next()??))
        };
        text.lines().filter_map(line).collect()
    }
    fn print(entries: &[(u16, u16, u16)]) -> String {
        entries.iter().map(|(t, s, p)| format!("{t} {s} {p}\n")).collect()
    }
    fn load(&mut self, dir: Option<&Path>) {
        if !std::mem::replace(&mut self.loaded, true) {
            self.entries = dir.and_then(|d| std::fs::read_to_string(d.join(Self::FILE)).ok()).map(|t| Self::parse(&t)).unwrap_or_default();
        }
    }
    /// species caught by this trainer, saved or not
    fn species(&self, ids: (u16, u16)) -> Vec<u16> {
        self.entries.iter().chain(self.unsaved.iter().map(|(e, _)| e)).filter(|e| (e.0, e.1) == ids).map(|e| e.2).collect()
    }
    fn caught(&mut self, ids: (u16, u16), species: u16, now: SystemTime) {
        if is_legendary(species) && !self.species(ids).contains(&species) {
            self.unsaved.push(((ids.0, ids.1, species), now));
        }
    }
    /// The game's save was written at `saved`: the captures made before are now durable. True = the file must be written.
    fn commit(&mut self, saved: SystemTime) -> bool {
        let before = self.entries.len();
        let entries = &mut self.entries;
        self.unsaved.retain(|(e, at)| {
            if saved > *at {
                entries.push(*e);
            }
            saved <= *at
        });
        self.entries.len() > before
    }
    /// every 2 s while something waits for a save
    fn tick(&mut self, dir: Option<&Path>) {
        let Some(dir) = dir.filter(|_| !self.unsaved.is_empty() && self.checked.is_none_or(|t| t.elapsed() > Duration::from_secs(2))) else { return };
        self.checked = Some(Instant::now());
        let Some(saved) = last_save(dir) else { return };
        if self.commit(saved) {
            let (path, tmp) = (dir.join(Self::FILE), dir.join("blueorb-coop-captures.tmp"));
            let done = std::fs::write(&tmp, Self::print(&self.entries)).and_then(|()| std::fs::rename(&tmp, &path));
            log::info!("battle2: capture register written: {done:?}");
        }
    }
}

/// when the game last wrote its save (`user/savedata/<title>/main`)
fn last_save(dir: &Path) -> Option<SystemTime> {
    let titles = std::fs::read_dir(dir.join("user").join("savedata")).ok()?;
    titles.flatten().filter_map(|t| t.path().join("main").metadata().ok()?.modified().ok()).max()
}

/// Clash rule: both players own the same exemplar. Whoever already knew the other's claim when its own battle ended was
/// second and converts; claims that crossed on the wire are settled by MAC order.
fn must_convert(knew_before: bool, me: Mac, peer: Mac) -> bool {
    knew_before || me > peer
}

// ───────────────────────────── state ─────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    /// host: offers sent, the emulator is frozen
    Asking(Ask),
    /// guest: the « Rejoindre » card is on screen
    Card,
    /// guest: said yes, waiting for the host's confirmation
    Answered,
    /// guest: the forced battle is being created
    Forcing,
    /// host / guest: the double battle runs (or is about to)
    Fighting,
}

#[derive(Debug, Clone)]
struct Session {
    id: u32,
    host: bool,
    peer: Mac,
    nick: String,
    fight: Fight,
    phase: Phase,
    since: Instant,
    /// the setup was turned into the shared 2v2
    applied: bool,
    battle_seen: bool,
    free_since: Option<Instant>,
    /// exemplar (0 / 1) I / the partner captured
    mine: Option<usize>,
    theirs: Option<usize>,
    link: Link,
    /// guest: the enemy parties sent by the host
    setup: Option<Vec<u8>>,
    /// linked wild battle: the module was unloaded, the result is being settled
    ended: Option<Instant>,
    outcome: Option<Outcome>,
    outcome_done: bool,
    /// host: some partners are asked after the others
    waves: bool,
    /// guest: the battle module's object and my team as it shows it
    main: Option<u32>,
    main_at: Option<Instant>,
    live: Vec<Live>,
    /// guest: HP left in the whole team at the end
    last_hp: Option<u32>,
    /// ended by a lost link
    broken: bool,
    /// host: event flags before the battle
    flags: Option<Vec<u8>>,
}

/// How a linked wild battle ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Outcome {
    /// who caught (0 host, 1 partner), None = no capture
    thrower: Option<u8>,
    /// the exemplar that was caught
    ex: u8,
    /// the other exemplar was not knocked out
    other_alive: bool,
    /// battle result on the host's machine (the only one that knows a defeat: the partner's engine keeps « won »)
    result: u8,
    /// money won or lost there
    money: i32,
}

impl Outcome {
    fn encode(self) -> Vec<u8> {
        let mut v = vec![self.thrower.unwrap_or(255), self.ex, self.other_alive as u8, self.result];
        v.extend_from_slice(&self.money.to_le_bytes());
        v
    }
    fn decode(d: &[u8]) -> Option<Self> {
        let &[t, ex, alive, result, a, b, c, e] = d else { return None };
        (ex < 2).then_some(Outcome { thrower: (t < 2).then_some(t), ex, other_alive: alive != 0, result, money: i32::from_le_bytes([a, b, c, e]) })
    }
}

/// The exemplar the partner left behind, fought alone right after the shared battle.
#[derive(Debug, Clone)]
struct Extra {
    core: Vec<u8>,
    extra: Vec<u8>,
    pair: Pair,
    ex: usize,
    nick: String,
    at: Instant,
    call: Call,
    /// left by the host to the player who helped
    helper: bool,
}

/// The game's own multi-player engine for this battle (same turns, HP and luck on both machines).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    /// to be prepared as soon as the event exists
    Wanted,
    /// the guest routine that completes the setup runs
    Calling(u32),
    /// both engines are linked
    On,
    /// not possible here: each player plays their own copy of the battle
    Off,
}

/// a finished wild battle: the partner's claim may still arrive
#[derive(Debug, Clone)]
struct Past {
    id: u32,
    peer: Mac,
    nick: String,
    species: u16,
    pair: Pair,
    mine: Option<usize>,
    at: Instant,
}

impl Session {
    fn pair(&self) -> Option<Pair> {
        match &self.fight {
            Fight::Wild { core, unique, .. } => Some(Pair::new(self.id, core, *unique)),
            Fight::Trainer(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Call {
    #[default]
    Idle,
    Running,
    /// the event exists (complete, not queued yet)
    Built(u32),
}

#[derive(Default)]
pub(crate) struct Battle2State {
    session: Option<Session>,
    past: Vec<Past>,
    call: Call,
    /// the current battle event was already dealt with
    handled: bool,
    /// first classification of the current event (must be the same on two consecutive frames)
    seen: Option<bool>,
    event_since: Option<Instant>,
    /// trainers of the battle being fought locally + did the battle module really run
    fighting: Vec<u16>,
    module_seen: bool,
    after_battle: Option<Instant>,
    /// members who know which unique Pokémon I already fought
    told: HashSet<Mac>,
    /// short notice at the top left (« combat complet »)
    notice: Option<(String, Instant)>,
    frozen_frames: u64,
    /// battle whose exemplar is owned twice
    clash: Option<u32>,
    extra: Option<Extra>,
    /// the battle running now is the exemplar left to a helper (species)
    extra_fight: Option<u16>,
    helped: Helped,
    /// my own unique battle whose capture is refused: (event, species)
    refused: Option<(u32, u16)>,
    /// unique Pokémon already fought in this session, by me / by the others
    fought: Vec<u16>,
    veterans: HashMap<Mac, Vec<u16>>,
}

impl Battle2State {
    /// A shared battle is being offered, prepared or fought, or the exemplar left to a helper is about to appear: no trade,
    /// PvP battle or teleport may start meanwhile (they share the link engine and the guest caller).
    pub fn busy(&self) -> bool {
        self.session.is_some() || self.extra.is_some() || self.call != Call::Idle
    }

    /// The memory is gone (game closed / reloaded, maybe without saving).
    pub fn reset_game(&mut self) {
        let told = std::mem::take(&mut self.told);
        // (a capture that was never saved is gone with the memory: it does not count)
        let helped = Helped { unsaved: Vec::new(), ..std::mem::take(&mut self.helped) };
        let (fought, veterans) = (std::mem::take(&mut self.fought), std::mem::take(&mut self.veterans));
        *self = Battle2State { told, helped, fought, veterans, ..Default::default() };
    }
}

// ───────────────────────────── memory side ─────────────────────────────

#[derive(Debug, PartialEq)]
enum Class {
    NotReady,
    /// scripted / multi / horde ...: never shared
    Leave,
    Share(Fight),
}

fn heap(mem: &mut Memory, a: u32) -> Option<u32> {
    read_u32(mem, a).filter(|&p| is_heap_ptr(p))
}

fn data_manager(mem: &mut Memory) -> Option<u32> {
    let gm = heap(mem, warp::GM_SLOT)?;
    heap(mem, gm.wrapping_add(0x1C))
}

fn battle_result(mem: &mut Memory) -> Option<u8> {
    let dm = data_manager(mem)?;
    read_u8(mem, dm.wrapping_add(DM_BATTLE_RESULT))
}

fn trainer_ids(mem: &mut Memory, ev: u32) -> Vec<u16> {
    let mut out = Vec::new();
    for slot in [EV_TRAINER_ENEMY, EV_TRAINER_ENEMY2] {
        if let Some(td) = heap(mem, ev.wrapping_add(slot)) {
            let id = read_u32(mem, td.wrapping_add(8)).unwrap_or(0);
            if id <= u16::MAX as u32 && trainer_flag(id as u16).is_some() && !out.contains(&(id as u16)) {
                out.push(id as u16);
            }
        }
    }
    out
}

/// What the battle event is. Only a plain 1 v 1 setup is ever shared.
fn classify(mem: &mut Memory, ev: u32) -> Class {
    if read_u32(mem, ev) != Some(ORAS_EVENT_BATTLE_CALL_VTABLE) {
        return Class::NotReady;
    }
    let (Some(_), Some(enemy)) = (heap(mem, ev.wrapping_add(EV_PARTY_PLAYER)), heap(mem, ev.wrapping_add(EV_PARTY_ENEMY))) else {
        return Class::NotReady;
    };
    let count = read_u8(mem, enemy.wrapping_add(0x18)).unwrap_or(0);
    let Some((core, extra)) = wild2::read_foe(mem, ev, 0).filter(|(c, _)| count > 0 && (c[8] != 0 || c[9] != 0)) else {
        return Class::NotReady;
    };
    let multi = heap(mem, ev.wrapping_add(EV_PARTY_PARTNER)).is_some() || heap(mem, ev.wrapping_add(EV_PARTY_ENEMY2)).is_some();
    let fmt = read_u32(mem, ev.wrapping_add(EV_FORMAT)).unwrap_or(u32::MAX);
    if multi || fmt & 0x500 != 0 {
        return Class::Leave;
    }
    if social::event_is_trainer(mem, ev) {
        let ids = trainer_ids(mem, ev);
        if ids.len() == 1 && fmt == 1 && read_u32(mem, ev.wrapping_add(EV_TRAINER_ENEMY2)) == Some(0) {
            Class::Share(Fight::Trainer(ids[0]))
        } else {
            Class::Leave
        }
    } else if count == 1 && pk6::extra_is_valid(&extra) {
        let scripted = heap(mem, ev.wrapping_add(4)).is_some_and(|prev| read_u32(mem, prev) == Some(VTABLE_EVENT_SCRIPT));
        let flags = read_u32(mem, ev.wrapping_add(EV_BATTLE_FLAGS)).unwrap_or(0);
        let species = u16::from_le_bytes([core[8], core[9]]);
        match origin(flags, scripted, species, extra[4]) {
            Origin::Story => Class::Leave,
            o => Class::Share(Fight::Wild { core, extra, unique: o == Origin::Unique }),
        }
    } else {
        Class::Leave
    }
}

/// Copies the only foe of the setup into the second slot (a 2v2 needs two foes).
fn duplicate_lone_foe(mem: &mut Memory, ev: u32) -> bool {
    let Some(enemy) = heap(mem, ev.wrapping_add(EV_PARTY_ENEMY)) else { return false };
    if read_u8(mem, enemy.wrapping_add(0x18)) != Some(1) {
        return true;
    }
    let (Some((c0, e0)), Some((c1, e1))) = (social::slot_ptrs_pub(mem, enemy, 0), social::slot_ptrs_pub(mem, enemy, 1)) else { return false };
    if !mem.is_writable(c1, pk6::CORE_SIZE as u32) || !mem.is_writable(e1, pk6::EXTRA_SIZE as u32) || !mem.is_writable(enemy + 0x18, 1) {
        return false;
    }
    let mut core = [0u8; pk6::CORE_SIZE];
    let mut extra = [0u8; pk6::EXTRA_SIZE];
    mem.read_bytes(c0, &mut core);
    mem.read_bytes(e0, &mut extra);
    mem.write_bytes(c1, &core);
    mem.write_bytes(e1, &extra);
    mem.write_bytes(enemy + 0x18, &[2]);
    true
}

/// Sets the "beaten" flag. `Some(true)` = it was not set before, `None` = the save is not readable now.
fn set_trainer_flag(mem: &mut Memory, id: u16) -> Option<bool> {
    let (off, mask) = trainer_flag(id)?;
    let dm = data_manager(mem)?;
    let ew = heap(mem, dm)?.wrapping_add(SD_EVENT_WORK);
    let addr = ew + EW_FLAGS + off;
    if read_u32(mem, ew) != Some(VTABLE_EVENT_WORK) || !mem.is_writable(addr, 1) {
        return None;
    }
    let old = read_u8(mem, addr)?;
    mem.write_bytes(addr, &[old | mask]);
    Some(old & mask == 0)
}

/// Every event flag of the save.
fn event_flags(mem: &mut Memory) -> Option<Vec<u8>> {
    let ew = data_manager(mem).and_then(|dm| heap(mem, dm))?.wrapping_add(SD_EVENT_WORK);
    if read_u32(mem, ew) != Some(VTABLE_EVENT_WORK) || !mem.is_readable(ew + EW_FLAGS, FLAG_COUNT / 8) {
        return None;
    }
    let mut v = vec![0u8; (FLAG_COUNT / 8) as usize];
    mem.read_bytes(ew + EW_FLAGS, &mut v);
    Some(v)
}

/// After a battle cut by a lost link: did the script do nothing but mark this trainer as beaten? (An ordinary trainer. When
/// anything else moved, a story battle or a gym, the flag must stay with the rest.)
fn only_trainer_marked(before: &[u8], after: &[u8], id: u16) -> bool {
    let Some((off, mask)) = trainer_flag(id) else { return false };
    before.len() == after.len() && before.iter().zip(after).enumerate().all(|(i, (b, a))| b ^ a == if i as u32 == off { mask } else { 0 })
}

/// Trainer ids of this save (`MyStatus`, SaveData + 0x129A0)
fn local_ids(mem: &mut Memory) -> Option<(u16, u16)> {
    let v = data_manager(mem).and_then(|dm| heap(mem, dm)).and_then(|sd| read_u32(mem, sd + 0x1_29A0 + 8))?;
    Some((v as u16, (v >> 16) as u16))
}

/// The choice of each of the 4 clients in a server message `0A`: `[0A 00 len len 01 xx]` then `[client << 5 | n, n x u32]`.
/// Low 4 bits of a choice: 0 nothing (knocked out), 1 fight, 2 item (item id from bit 7), 3 switch, 4 run.
fn parse_choices(d: &[u8]) -> [u32; 4] {
    let mut out = [0u32; 4];
    let mut at = 6;
    while at < d.len() {
        let (client, n) = ((d[at] >> 5) as usize, (d[at] & 0x1F) as usize);
        let Some(v) = d.get(at + 1..at + 5) else { break };
        if client < 4 {
            out[client] = u32::from_le_bytes([v[0], v[1], v[2], v[3]]);
        }
        at += 1 + 4 * n.max(1);
    }
    out
}

fn is_ball(choice: u32) -> bool {
    choice & 0xF == 2 && ball_of_item(choice >> 7 & 0x3FF) != 0
}

/// `ball` byte of a Pokémon for a ball item (0 = not a ball)
fn ball_of_item(item: u32) -> u8 {
    match item {
        1..=16 => item as u8,
        492..=499 => (item - 492 + 17) as u8,
        576 => 25,
        _ => 0,
    }
}

/// (caught exemplar, is the other one still standing). The server ends with « 50 pp 00 » (pp = 8 x client): the caught one.
fn caught_exemplar(choices: &[u32; 4], orders: &[u8]) -> (u8, bool) {
    let ex = orders.windows(3).rev().find_map(|w| match w {
        [0x50, 0x08, 0] => Some(0),
        [0x50, 0x18, 0] => Some(1),
        _ => None,
    });
    let ex = ex.unwrap_or(u8::from(choices[1] == 0));
    (ex, choices[if ex == 0 { 3 } else { 1 }] != 0)
}

/// The battle module's main object (`+0x10` = setup, `+0x815` = my position), always built there; searched for otherwise.
const BTL_MAIN: u32 = 0x081F_B500;
/// its two sets of 4 teams `[6 x battle Pokémon*, count]` (stride 0x1C, one team per position). `+0x88` is what the player
/// sees; `+0x428` is ahead of it, but on the partner's machine it stops at the first experience gain (measured)
const BTL_TEAMS: u32 = 0x88 + 4;

/// HP and PP of one of my Pokémon as the battle shows them.
#[derive(Debug, Clone, PartialEq)]
struct Live {
    ec: u32,
    hp: u16,
    /// (move, PP left)
    pp: [(u16, u8); 4],
}

fn battle_main(mem: &mut Memory, ev: u32, pos: u8) -> Option<u32> {
    let is_main = |mem: &mut Memory, m: u32| read_u32(mem, m + 0x10) == Some(ev + 0x30) && read_u8(mem, m + 0x815) == Some(pos);
    if is_main(mem, BTL_MAIN) {
        return Some(BTL_MAIN);
    }
    (0x0810_0000u32..0x0840_0000).step_by(4).find(|&m| is_main(mem, m))
}

/// My team in the running battle. Offsets of a battle Pokémon (DllBattle 0x76D594): 0 source Pokémon, 0x0E max HP, 0x10 HP,
/// 0x116 + 14 x i move / PP.
fn live_team(mem: &mut Memory, main: u32, pos: u8) -> Vec<Live> {
    let team = main + BTL_TEAMS + 0x1C * pos as u32;
    let mut out = Vec::new();
    for i in 0..read_u8(mem, team + 0x18).filter(|&n| n <= 6).unwrap_or(0) as u32 {
        let Some(mon) = heap(mem, team + 4 * i) else { return Vec::new() };
        let ec = heap(mem, mon).and_then(|src| heap(mem, src + 4)).and_then(|core| read_u32(mem, core));
        let (Some(ec), Some(max), Some(hp)) = (ec, read_u32(mem, mon + 0x0C), read_u32(mem, mon + 0x10)) else { return Vec::new() };
        let (max, hp) = ((max >> 16) as u16, hp as u16);
        if max == 0 || max > 999 || hp > 999 {
            return Vec::new();
        }
        let mut raw = [0u8; 14 * 4];
        mem.read_bytes(mon + 0x116, &mut raw);
        out.push(Live { ec, hp: hp.min(max), pp: std::array::from_fn(|m| (u16::from_le_bytes([raw[14 * m], raw[14 * m + 1]]), raw[14 * m + 2])) });
    }
    out
}

/// Writes HP / PP into a Pokémon; false = already right.
fn apply_live(core: &mut [u8], extra: &mut [u8], live: &Live) -> bool {
    let before = (core.to_vec(), extra.to_vec());
    let max = u16::from_le_bytes([extra[10], extra[11]]);
    extra[8..10].copy_from_slice(&live.hp.min(max).to_le_bytes());
    for i in 0..4 {
        let mv = u16::from_le_bytes([core[0x5A + 2 * i], core[0x5B + 2 * i]]);
        if mv != 0 && mv == live.pp[i].0 {
            core[0x62 + i] = live.pp[i].1;
        }
    }
    pk6::refresh_checksum(core);
    before != (core.to_vec(), extra.to_vec())
}

type Team = Vec<(Vec<u8>, Vec<u8>)>;

/// The enemies of the shared battle, one team per enemy position: a trainer's Pokémon are dealt out alternately (a lone
/// one is doubled), a wild battle has one exemplar on each side.
fn enemy_teams(mem: &mut Memory, ev: u32, pair: Option<&Pair>) -> Option<[Team; 2]> {
    let party = heap(mem, ev.wrapping_add(EV_PARTY_ENEMY))?;
    let count = read_u8(mem, party.wrapping_add(0x18))?.min(6);
    let mut all = Team::new();
    for i in 0..count {
        all.push(wild2::read_member(mem, party, i)?);
    }
    if let (Some(pair), Some((core, extra))) = (pair, all.first().cloned()) {
        let (tid, sid) = wild2::core_tid_sid(&core);
        let mut other = core.clone();
        pair.stamp(&mut other, 1, tid, sid);
        return Some([vec![(core, extra.clone())], vec![(other, extra)]]);
    }
    deal(all)
}

fn deal(all: Team) -> Option<[Team; 2]> {
    let first = all.first()?.clone();
    let (mut a, mut b) = (Team::new(), Team::new());
    for (i, m) in all.into_iter().enumerate() {
        if i % 2 == 0 { a.push(m) } else { b.push(m) }
    }
    if b.is_empty() {
        b.push(first);
    }
    Some([a, b])
}

fn encode_teams(t: &[Team; 2]) -> Vec<u8> {
    let mut v = vec![t[0].len() as u8, t[1].len() as u8];
    for (core, extra) in t.iter().flatten() {
        v.extend_from_slice(&core[..pk6::CORE_SIZE]);
        v.extend_from_slice(&extra[..pk6::EXTRA_SIZE]);
    }
    v
}

fn decode_teams(d: &[u8]) -> Option<[Team; 2]> {
    const MON: usize = pk6::CORE_SIZE + pk6::EXTRA_SIZE;
    let (&[a, b], body) = d.split_first_chunk::<2>()?;
    let (a, b) = (a as usize, b as usize);
    if !(1..=6).contains(&a) || !(1..=6).contains(&b) || body.len() != (a + b) * MON {
        return None;
    }
    let mut mons = Team::new();
    for m in body.chunks_exact(MON) {
        let (core, extra) = m.split_at(pk6::CORE_SIZE);
        let (plain, storage) = pk6::to_plain(core)?;
        if storage != Storage::Plain || !pk6::extra_is_valid(extra) {
            return None;
        }
        mons.push((plain, extra.to_vec()));
    }
    let second = mons.split_off(a);
    Some([mons, second])
}

fn write_teams(mem: &mut Memory, ev: u32, teams: &[Team; 2]) -> Result<(), &'static str> {
    for (off, team) in [(EV_PARTY_ENEMY, &teams[0]), (EV_PARTY_ENEMY2, &teams[1])] {
        let party = heap(mem, ev.wrapping_add(off)).ok_or("équipe adverse absente")?;
        for (i, (core, extra)) in team.iter().enumerate() {
            if !wild2::write_member(mem, party, i as u8, core, extra) {
                return Err("équipe adverse non modifiable");
            }
        }
        // the engine sends the 6 slots and counts them again: the trainer's Pokémon given to the other side must go
        for i in team.len()..6 {
            wild2::write_member(mem, party, i as u8, &[0; pk6::CORE_SIZE], &[0; pk6::EXTRA_SIZE]);
        }
        mem.write_bytes(party + 0x18, &[team.len() as u8]);
    }
    Ok(())
}

fn send(conn: &Connection, to: Mac, kind: u8, id: u32, data: Vec<u8>) {
    conn.send_coop(CoopEvent::Battle2 { to, kind, id, data });
}

// ───────────────────────────── runtime ─────────────────────────────

impl CoopRuntime {
    /// true while the host's game waits for a partner's answer: the emulator must not run the next frame.
    pub fn battle2_frozen(&self) -> bool {
        self.battle2.session.as_ref().is_some_and(|s| {
            matches!(s.phase, Phase::Asking(_)) || (s.ended.is_some_and(|t| t.elapsed() < WAIT_OUTCOME) && !s.host && s.outcome.is_none() && !s.outcome_done)
        })
    }

    /// I host a shared battle that is running or about to (its card offers to watch it).
    /// Over as soon as the partner is gone, even while my game still waits for my next choice.
    pub(super) fn battle2_shown(&self, conn: &Connection, in_battle: bool) -> bool {
        self.battle2.session.as_ref().is_some_and(|s| s.host && conn.members().iter().any(|m| m.mac == s.peer) && s.phase == Phase::Fighting && (in_battle || !s.battle_seen))
    }

    /// Room members that could fight next to me: Co-op Mode on, in the game, not in a battle, menu or cutscene.
    fn battle2_eligible(&self, conn: &Connection, fight: &Fight, zone: u16) -> Vec<Mac> {
        let me = conn.mac();
        let unique = matches!(fight, Fight::Wild { unique: true, .. });
        conn.members()
            .iter()
            .map(|m| m.mac)
            .filter(|mac| {
                *mac != me
                    && self.social.peer_in_coop(mac) == Some(true)
                    && self.smoothed.get(mac).is_some_and(|r| r.presence.zone_id != 0 && !r.presence.in_battle && (!unique || unique_join_allowed(zone, r.presence.zone_id)))
                    && !self.peer_cutscenes.get(mac).is_some_and(|(on, at)| *on && at.elapsed() < Duration::from_secs(6))
            })
            .collect()
    }

    /// Free in the overworld (no menu, cutscene, battle, trade, warp in flight) with somebody able to fight.
    fn battle2_free(&self) -> bool {
        self.last_sample.as_ref().is_some_and(|w| {
            w.in_overworld && !w.in_cutscene && !w.presence.in_battle && w.battle_event.is_none() && w.player_slot.is_some() && w.team_ptr.is_some()
        }) && self.social.trade.is_none()
            && self.social.ally_out()
            && !self.warp_driver.busy()
            && !self.pvp.active()
            && !self.linktrade.active()
            && !self.spectate.is_watching()
            && self.battle2.call == Call::Idle
            && self.social.local_party.iter().any(|s| !s.info.is_egg && s.info.hp > 0)
    }

    fn battle2_nick(&self, conn: &Connection, mac: &Mac) -> String {
        conn.members().into_iter().find(|m| &m.mac == mac).map(|m| m.nickname).unwrap_or_else(|| "Partenaire".to_owned())
    }

    pub(crate) fn battle2_event(&mut self, from: Mac, event: CoopEvent, conn: &Connection, settings: &Settings) {
        let CoopEvent::Battle2 { to, kind, id, data } = event else { return };
        if to != conn.mac() {
            return;
        }
        let nick = self.battle2_nick(conn, &from);
        match kind {
            OFFER => {
                let ok = settings.coop_mode && settings.coop_double_battle && self.battle2.session.is_none() && self.battle2_free() && self.tutorial_unlocked(settings);
                let Some((card, fight)) = decode_offer(&data).filter(|_| ok) else {
                    send(conn, from, REPLY, id, vec![0]);
                    return;
                };
                if !card {
                    send(conn, from, REPLY, id, vec![1]);
                }
                self.battle2.session = Some(Session {
                    id,
                    host: false,
                    peer: from,
                    nick,
                    fight,
                    phase: if card { Phase::Card } else { Phase::Answered },
                    since: Instant::now(),
                    applied: false,
                    battle_seen: false,
                    free_since: None,
                    mine: None,
                    theirs: None,
                    link: Link::Wanted,
                    setup: None,
                    ended: None,
                    outcome: None,
                    outcome_done: false,
                    waves: false,
                    main: None,
                    main_at: None,
                    live: Vec::new(),
                    last_hp: None,
                    broken: false,
                    flags: None,
                });
            }
            REPLY => {
                let yes = data.first() == Some(&1);
                let verdict = match self.battle2.session.as_mut().filter(|s| s.host && s.id == id) {
                    Some(Session { phase: Phase::Asking(ask), .. }) => ask.reply(from, yes),
                    _ => {
                        if yes {
                            send(conn, from, FULL, id, Vec::new());
                        }
                        return;
                    }
                };
                self.battle2_verdict(conn, verdict);
            }
            CONFIRM => {
                if let Some(s) = self.battle2.session.as_mut().filter(|s| !s.host && s.id == id && s.peer == from && s.phase == Phase::Answered) {
                    s.phase = Phase::Forcing;
                    s.since = Instant::now();
                    let unique = matches!(s.fight, Fight::Wild { unique: true, .. }).then(|| s.fight.species());
                    if let Some(species) = unique {
                        self.battle2_fought(Some(conn), species);
                    }
                } else {
                    send(conn, from, ABORT, id, Vec::new());
                }
            }
            FULL => {
                // (no session: a player of the second wave, never asked)
                let never_asked = data.is_empty() && self.battle2.session.is_none() && self.battle2_free();
                if never_asked {
                    self.spectate_offer_card(from, nick);
                } else if self.battle2.session.as_ref().is_some_and(|s| !s.host && s.id == id && matches!(s.phase, Phase::Card | Phase::Answered)) {
                    self.battle2.session = None;
                    if data.first() == Some(&1) {
                        self.battle2.notice = Some(("Trop tard : le combat a commencé".to_owned(), Instant::now()));
                    } else {
                        self.spectate_offer_card(from, nick);
                    }
                }
            }
            CLAIM => {
                let Some(v) = data.first().map(|&v| v as usize).filter(|&v| v < 2) else { return };
                let label = if let Some(s) = self.battle2.session.as_mut().filter(|s| s.id == id && s.peer == from) {
                    s.theirs = Some(v);
                    s.pair().map(|p| p.label(v))
                } else if let Some(p) = self.battle2.past.iter().find(|p| p.id == id && p.peer == from) {
                    let clash = p.mine == Some(v);
                    let label = p.pair.label(v);
                    if clash {
                        self.battle2.clash = Some(id);
                    }
                    Some(label)
                } else {
                    None
                };
                if let Some(label) = label {
                    self.set_banner(format!("{nick} a capturé l'exemplaire {label} !"));
                }
            }
            WIN => {}
            RESULT => {
                if self.battle2.session.as_ref().is_some_and(|s| s.id == id && s.peer == from && s.link != Link::On) {
                    let text = match data.first().copied() {
                        Some(RES_LOSE) => "a perdu son combat",
                        Some(RES_WIN) => "a gagné son combat",
                        Some(RES_RUN) => "a pris la fuite",
                        _ => return,
                    };
                    self.set_banner(format!("{nick} {text}. Le vôtre continue."));
                }
            }
            SETUP => {
                if let Some(s) = self.battle2.session.as_mut().filter(|s| !s.host && s.id == id && s.peer == from) {
                    if data.is_empty() {
                        s.link = Link::Off;
                    }
                    s.setup = Some(data);
                }
            }
            OUTCOME => {
                if let Some(s) = self.battle2.session.as_mut().filter(|s| !s.host && s.id == id && s.peer == from) {
                    s.outcome = Outcome::decode(&data);
                }
            }
            ABORT => {
                if self.battle2.session.as_ref().is_some_and(|s| !s.host && s.id == id && s.peer == from && s.phase == Phase::Forcing) {
                    self.battle2.session = None;
                    self.battle2.call = Call::Idle;
                }
                if self.battle2.session.as_ref().is_some_and(|s| s.host && s.id == id && s.peer == from) {
                    self.set_banner(format!("{nick} n'a pas pu rejoindre le combat."));
                }
            }
            SEEN => {
                self.battle2.veterans.insert(from, data.chunks_exact(2).take(64).map(|c| u16::from_le_bytes([c[0], c[1]])).collect());
            }
            _ => {}
        }
    }

    /// I fight this unique Pokémon: the room knows it (those who never did are asked first next time).
    fn battle2_fought(&mut self, room: Option<&Connection>, species: u16) {
        if self.battle2.fought.contains(&species) {
            return;
        }
        self.battle2.fought.push(species);
        if let Some(conn) = room {
            for m in conn.members().into_iter().filter(|m| m.mac != conn.mac()) {
                send(conn, m.mac, SEEN, 0, encode_ids(&self.battle2.fought));
            }
        }
    }

    /// Caught while helping: refused later in this player's own encounter (once the game is saved).
    fn battle2_helped(&mut self, memory: &mut Memory, species: u16) {
        if let Some(ids) = local_ids(memory) {
            log::info!("battle2: #{species} caught while helping (trainer {ids:?})");
            self.battle2.helped.caught(ids, species, SystemTime::now());
        }
    }

    /// My own unique battle: is its capture refused? (looked at even without a room)
    fn battle2_guard(&mut self, memory: &mut Memory, ev: Option<u32>, module: bool) {
        let dir = crate::storage::active_data_dir();
        self.battle2.helped.load(dir.as_deref());
        self.battle2.helped.tick(dir.as_deref());
        let b = &self.battle2;
        let watch = !module && !b.module_seen && b.refused.is_none() && !(b.helped.entries.is_empty() && b.helped.unsaved.is_empty());
        let Some(ev) = ev.filter(|_| watch) else { return };
        let Class::Share(Fight::Wild { core, unique: true, .. }) = classify(memory, ev) else { return };
        let species = u16::from_le_bytes([core[8], core[9]]);
        let Some(ids) = local_ids(memory) else { return };
        if capture_refused(&self.battle2.helped.species(ids), species, true) {
            log::info!("battle2: #{species} was caught while helping: capture refused in this battle");
            self.battle2.refused = Some((ev, species));
            self.set_banner("Vous avez déjà capturé ce Pokémon en aidant un joueur : combattez-le, mais la capture sera refusée.");
        }
    }

    /// A refused capture ends the battle like a victory: the story goes on, the Pokémon does not join the party.
    fn battle2_drive_refusal(&mut self, system: &mut System) {
        let Some((ev, species)) = self.battle2.refused else { return };
        if super::battle_module_active(&mut system.memory) || !self.battle2.module_seen {
            return;
        }
        let mem = &mut system.memory;
        if read_u32(mem, ev) == Some(ORAS_EVENT_BATTLE_CALL_VTABLE) && read_u8(mem, ev + EV_RESULT) == Some(RES_CAPTURE) {
            mem.write_bytes(ev + EV_RESULT, &[RES_WIN]);
            log::info!("battle2: capture of #{species} refused");
            self.battle2.refused = None;
            self.set_banner("Capture refusée : vous avez déjà capturé ce Pokémon en aidant un joueur.");
        }
    }

    /// host: applies the outcome of the question
    fn battle2_verdict(&mut self, conn: &Connection, verdict: Verdict) {
        let Some(s) = self.battle2.session.as_mut() else { return };
        match verdict {
            Verdict::Wait => {}
            Verdict::Joined(mac, others) => {
                let id = s.id;
                s.peer = mac;
                s.phase = Phase::Fighting;
                s.since = Instant::now();
                s.nick = conn.members().into_iter().find(|m| m.mac == mac).map(|m| m.nickname).unwrap_or_else(|| "Partenaire".to_owned());
                log::info!("battle2: {} joins (id={id:08X}), {} other(s) told it is full", s.nick, others.len());
                send(conn, mac, CONFIRM, id, Vec::new());
                for o in others {
                    send(conn, o, FULL, id, Vec::new());
                }
            }
            Verdict::Single => {
                log::info!("battle2: nobody joins (id={:08X}): normal single battle", s.id);
                self.battle2.session = None;
            }
        }
    }

    /// guest: « Rejoindre » / « Ignorer » clicked
    pub(crate) fn battle2_answer(&mut self, accept: bool, conn: &Connection) {
        let free = self.battle2_free();
        let Some(s) = self.battle2.session.as_mut().filter(|s| s.phase == Phase::Card) else { return };
        let yes = accept && free;
        send(conn, s.peer, REPLY, s.id, vec![yes as u8]);
        if yes {
            s.phase = Phase::Answered;
            s.since = Instant::now();
        } else {
            self.battle2.session = None;
            if accept {
                self.battle2.notice = Some(("Impossible : terminez d'abord ce que vous faites".to_owned(), Instant::now()));
            }
        }
    }

    /// Per-frame logic (memory side). Called from `sample_game` just before the social frame.
    pub(crate) fn battle2_frame(&mut self, memory: &mut Memory, room: Option<&Connection>, settings: &Settings, world: Option<&SampledWorld>) {
        self.battle2_wins(memory, room, settings, world);
        self.battle2.past.retain(|p| p.at.elapsed() < PAST_TTL);
        let module = super::battle_module_active(memory);
        let ev = world.and_then(|w| w.battle_event);
        self.battle2_guard(memory, ev, module);

        // ── a battle event just appeared here: offer it (one decision per battle)
        if ev.is_none() && !module && !world.is_some_and(|w| w.presence.in_battle) {
            self.battle2.handled = false;
            self.battle2.seen = None;
            self.battle2.event_since = None;
            if world.is_some_and(|w| w.in_overworld) && !self.battle2.module_seen {
                self.battle2.refused = None;
            }
        }
        if let (Some(ev), Some(world), Some(conn), false) = (ev, world, room, self.battle2.handled) {
            let since = *self.battle2.event_since.get_or_insert_with(Instant::now);
            let coop_on = settings.coop_mode && settings.coop_double_battle && settings.coop_enabled && self.tutorial_unlocked(settings);
            if matches!(self.battle2.session.as_ref().map(|s| &s.phase), Some(Phase::Card)) {
                // my own battle comes first: the card goes away
                self.battle2_answer(false, conn);
            }
            if !coop_on || self.battle2.session.is_some() || self.pvp.active() || self.linktrade.active() || module || since.elapsed() > Duration::from_secs(5) {
                log::info!("battle2: this battle is not offered (on={coop_on} session={} module={module} after {} ms)", self.battle2.session.is_some(), since.elapsed().as_millis());
                self.battle2.handled = true;
            } else {
                match classify(memory, ev) {
                    Class::NotReady => self.battle2.seen = None,
                    Class::Leave if self.battle2.seen == Some(false) => {
                        log::info!("battle2: this battle is not offered (story battle, or not one against one)");
                        self.battle2.handled = true;
                    }
                    Class::Share(fight) if self.battle2.seen == Some(true) => {
                        self.battle2.handled = true;
                        self.battle2_ask(conn, world, fight);
                    }
                    c => self.battle2.seen = Some(matches!(c, Class::Share(_))),
                }
            }
        }

        let Some(mut s) = self.battle2.session.take() else { return };
        let keep = self.battle2_step(memory, room, settings, world, ev, module, &mut s);
        if keep {
            self.battle2.session = Some(s);
        }
    }

    fn battle2_ask(&mut self, conn: &Connection, world: &SampledWorld, fight: Fight) {
        let unique = matches!(fight, Fight::Wild { unique: true, .. });
        if unique {
            self.battle2_fought(Some(conn), fight.species());
        }
        let eligible = self.battle2_eligible(conn, &fight, world.presence.zone_id);
        if eligible.is_empty() || !world.party_mons.iter().any(|m| m.hp > 0) {
            log::info!("battle2: nobody can join (room of {}, positions of {})", conn.members().len(), self.smoothed.len());
            return;
        }
        let id = wild2::new_id();
        let veterans = &self.battle2.veterans;
        let ask = Ask::in_waves(&eligible, |m| unique && veterans.get(m).is_some_and(|v| v.contains(&fight.species())));
        for m in &ask.waiting {
            send(conn, *m, OFFER, id, encode_offer(ask.card, &fight));
        }
        log::info!("battle2: offer id={id:08X} {:?} to {} partner(s), card={}", kind_text(&fight), eligible.len(), ask.card);
        self.battle2.session = Some(Session {
            id,
            host: true,
            peer: eligible[0],
            nick: String::new(),
            fight,
            waves: !ask.later.is_empty(),
            main: None,
            main_at: None,
            live: Vec::new(),
            last_hp: None,
            broken: false,
            flags: None,
            phase: Phase::Asking(ask),
            since: Instant::now(),
            applied: false,
            battle_seen: false,
            free_since: None,
            mine: None,
            theirs: None,
            link: Link::Wanted,
            setup: None,
            ended: None,
            outcome: None,
            outcome_done: false,
        });
    }

    /// Advances the session. Returns false when it is over.
    #[allow(clippy::too_many_arguments)]
    fn battle2_step(
        &mut self,
        memory: &mut Memory,
        room: Option<&Connection>,
        settings: &Settings,
        world: Option<&SampledWorld>,
        ev: Option<u32>,
        module: bool,
        s: &mut Session,
    ) -> bool {
        let members: Vec<Mac> = room.map(|c| c.members().into_iter().map(|m| m.mac).collect()).unwrap_or_default();
        let peer_here = members.contains(&s.peer);
        match &mut s.phase {
            Phase::Asking(ask) => {
                let over = room.is_none() || !settings.coop_mode || s.since.elapsed() >= ask.wait(s.waves);
                if over || ask.keep(|m| members.contains(m)) == Verdict::Single {
                    log::info!("battle2: no answer (id={:08X}): normal single battle", s.id);
                    if let Some(conn) = room {
                        for m in &ask.waiting {
                            send(conn, *m, FULL, s.id, vec![1]);
                        }
                    }
                    return false;
                }
                let next = ask.next_wave(s.since.elapsed());
                if let Some(conn) = room {
                    for m in next {
                        send(conn, m, OFFER, s.id, encode_offer(ask.card, &s.fight));
                    }
                }
                true
            }
            Phase::Card => peer_here && settings.coop_mode && s.since.elapsed() < WAIT_CARD + Duration::from_secs(1),
            Phase::Answered => peer_here && s.since.elapsed() < WAIT_CONFIRM,
            Phase::Forcing => {
                // built but not queued: nothing of the game looks at it yet, so it is patched in peace, then queued
                if let (Call::Built(event), None, false, Link::Off) = (self.battle2.call, ev, module, s.link) {
                    self.battle2.call = Call::Idle; // (battle2_free wants no call in flight)
                    if self.battle2_free() && warp::manager_idle(memory) {
                        let ready = matches!(classify(memory, event), Class::Share(_)) && self.battle2_apply(memory, world, event, s);
                        if ready && warp::queue_event(memory, event) {
                            self.battle2.handled = true;
                            s.phase = Phase::Fighting;
                            s.since = Instant::now();
                            return true;
                        }
                        log::warn!("battle2: the forced battle cannot be used (ready={ready})");
                        self.social.injected = None; // never started: nothing to take back out of the party
                        s.since = Instant::now().checked_sub(FORCE_TIMEOUT).unwrap_or(s.since);
                    } else {
                        self.battle2.call = Call::Built(event); // a menu was opened meanwhile: wait for it to close
                    }
                }
                if module || s.since.elapsed() > FORCE_TIMEOUT {
                    log::warn!("battle2: the forced battle did not start (module={module} call={:?})", self.battle2.call);
                    self.battle2.call = Call::Idle;
                    if let Some(conn) = room {
                        send(conn, s.peer, ABORT, s.id, Vec::new());
                    }
                    self.set_banner("Impossible de rejoindre le combat.");
                    return false;
                }
                true
            }
            Phase::Fighting => {
                if s.host && !s.applied && !s.battle_seen && s.link == Link::Off {
                    if let (Some(ev), false) = (ev, module) {
                        if !self.battle2_apply(memory, world, ev, s) {
                            return false;
                        }
                    }
                }
                s.battle_seen |= module;
                if !s.battle_seen {
                    // the event vanished before any battle: forget it
                    return s.since.elapsed() < Duration::from_secs(60);
                }
                let free = !module && world.is_some_and(|w| w.in_overworld && !w.in_cutscene && !w.presence.in_battle && w.team_ptr.is_some());
                if !free || !self.social.ally_out() {
                    s.free_since = None;
                    return true;
                }
                if s.free_since.get_or_insert_with(Instant::now).elapsed() < SETTLE {
                    return true;
                }
                self.battle2_settle(memory, room, world.and_then(|w| w.team_ptr), s);
                false
            }
        }
    }

    /// Turns the local setup into the shared 2v2: two foes, the partner's lead at my side, double format.
    fn battle2_apply(&mut self, memory: &mut Memory, world: Option<&SampledWorld>, ev: u32, s: &mut Session) -> bool {
        let Some(team) = world.and_then(|w| w.team_ptr).or(self.last_team_ptr) else { return false };
        if !duplicate_lone_foe(memory, ev) {
            log::warn!("battle2: the second foe could not be created");
            return false;
        }
        let ally = self.social.ally_of(&s.peer);
        let mut with = String::new();
        let injected = ally.as_ref().and_then(|a| social::try_coop_battle_with_ally(memory, ev, team, a, s.peer, &s.nick, false));
        if let Some(inj) = injected {
            with = inj.ally.label();
            self.social.injected = Some(inj);
        } else {
            let healthy = self.social.local_party.iter().filter(|m| !m.info.is_egg && m.info.hp > 0).count();
            if healthy < 2 {
                log::warn!("battle2: no ally and a single able Pokémon: stays a single battle");
                // back to one foe
                if let Some(enemy) = heap(memory, ev.wrapping_add(EV_PARTY_ENEMY)).filter(|_| matches!(s.fight, Fight::Wild { .. })) {
                    memory.write_bytes(enemy + 0x18, &[1]);
                }
                return false;
            }
            super::apply_double_battle_format(memory, ev);
        }
        let mut what = "contre un dresseur !";
        if let (Fight::Wild { core, extra, unique }, Some(pair)) = (&s.fight, s.pair()) {
            let ids = local_ids(memory);
            if let Err(why) = wild2::write_exemplars(memory, ev, &pair, s.host, core, extra, ids) {
                log::warn!("battle2: {why}");
            }
            what = match (unique, pair.contested()) {
                (true, _) => ": un exemplaire normal et un chromatique !",
                (false, true) => ": l'un des deux est chromatique !",
                (false, false) => "contre deux Pokémon sauvages !",
            };
            log::info!("battle2: exemplars unique={unique} shiny={:?}", [pair.is_shiny(0), pair.is_shiny(1)]);
        }
        s.applied = true;
        self.battle_double_applied = true;
        log::info!("battle2: setup patched id={:08X} host={} {} ally={with:?}", s.id, s.host, kind_text(&s.fight));
        let who = if s.host { format!("{} rejoint votre combat", s.nick) } else { format!("Vous rejoignez {}", s.nick) };
        self.set_banner(format!("{who} {what}"));
        true
    }

    /// My battle is over: tell the partner, claim the captured exemplar.
    fn battle2_settle(&mut self, memory: &mut Memory, room: Option<&Connection>, team: Option<u32>, s: &mut Session) {
        let result = battle_result(memory);
        log::info!("battle2: over id={:08X} result={result:?}", s.id);
        if let (Some(conn), Some(r)) = (room, result) {
            send(conn, s.peer, RESULT, s.id, vec![r]);
        }
        if let (true, Fight::Trainer(id), Some(before)) = (s.broken, &s.fight, &s.flags) {
            let ordinary = event_flags(memory).is_some_and(|after| only_trainer_marked(before, &after, *id));
            if let (true, Some((off, mask)), Some(sd)) = (ordinary, trainer_flag(*id), data_manager(memory).and_then(|dm| heap(memory, dm))) {
                let addr = sd + SD_EVENT_WORK + EW_FLAGS + off;
                let old = read_u8(memory, addr).unwrap_or(0);
                memory.write_bytes(addr, &[old & !mask]);
                self.set_banner("Connexion perdue : ce dresseur n'est pas battu, vous pouvez le défier à nouveau.");
            }
            log::info!("battle2: trainer {id} after a lost link: ordinary={ordinary} (flag cleared if so)");
        }
        let Some(pair) = s.pair() else { return };
        if s.link == Link::On {
            if !s.host && s.outcome.is_some_and(|o| o.thrower == Some(1)) && matches!(s.fight, Fight::Wild { unique: true, .. }) {
                self.battle2_helped(memory, s.fight.species());
            }
            self.battle2_after_linked(memory, s, pair);
            return;
        }
        if s.applied && !s.host && result == Some(RES_CAPTURE) && matches!(s.fight, Fight::Wild { unique: true, .. }) {
            self.battle2_helped(memory, s.fight.species());
        }
        if s.applied && result == Some(RES_CAPTURE) {
            for ex in 0..2 {
                let locs = wild2::locate_mons(memory, team, pair.ec(ex), s.fight.species());
                if let Some(plain) = locs.first().and_then(|l| wild2::read_mon(memory, *l)) {
                    let (tid, sid) = wild2::core_tid_sid(&plain);
                    log::info!("battle2: captured exemplar {ex} tid={tid} sid={sid} shiny={}", wild2::is_shiny(tid, sid, wild2::core_pid(&plain)));
                    s.mine = Some(ex);
                }
            }
        }
        let Some(mine) = s.mine.filter(|_| pair.contested()) else { return };
        self.battle2.past.push(Past { id: s.id, peer: s.peer, nick: s.nick.clone(), species: s.fight.species(), pair, mine: s.mine, at: Instant::now() });
        if s.theirs == Some(mine) {
            // the partner was first: this one is the other exemplar
            self.battle2_convert(memory, room, team, s.id, true);
        } else {
            if let Some(conn) = room {
                send(conn, s.peer, CLAIM, s.id, vec![mine as u8]);
            }
            self.set_banner(format!("Vous avez capturé l'exemplaire {} !", pair.label(mine)));
        }
    }

    /// A linked wild battle is over and the field is back: words + the exemplar left for the one who caught nothing.
    fn battle2_after_linked(&mut self, memory: &mut Memory, s: &Session, pair: Pair) {
        if let (true, true, Fight::Wild { core, extra, unique: true }) = (s.broken, s.host, &s.fight) {
            let (core, extra) = (core.clone(), extra.clone());
            self.battle2.extra = Some(Extra { core, extra, pair, ex: 0, nick: String::new(), at: Instant::now(), call: Call::Idle, helper: false });
            return;
        }
        let (Some(o), Fight::Wild { core, extra, unique }) = (s.outcome, &s.fight) else { return };
        let Some(thrower) = o.thrower else { return };
        let refused = s.host && local_ids(memory).is_some_and(|ids| capture_refused(&self.battle2.helped.species(ids), s.fight.species(), *unique));
        let label = |ex: u8| if pair.contested() { format!("l'exemplaire {}", pair.label(ex as usize)) } else { "un exemplaire".to_owned() };
        if (thrower == 0) == s.host && refused {
            // (said by battle2_drive_refusal)
        } else if (thrower == 0) == s.host {
            self.set_banner(format!("Vous avez capturé {} !", label(o.ex)));
        } else if o.other_alive && refused {
            self.set_banner(format!("{} a capturé {}. Vous aviez déjà le vôtre en aidant.", s.nick, label(o.ex)));
        } else if o.other_alive {
            self.set_banner(format!("{} a capturé {} : le second est pour vous !", s.nick, label(o.ex)));
            log::info!("battle2: exemplar {} left for me (unique={unique})", 1 - o.ex);
            self.battle2.extra = Some(Extra {
                core: core.clone(),
                extra: extra.clone(),
                pair,
                ex: 1 - o.ex as usize,
                nick: s.nick.clone(),
                at: Instant::now(),
                call: Call::Idle,
                helper: !s.host && *unique,
            });
        } else {
            self.set_banner(format!("{} a capturé {} !", s.nick, label(o.ex)));
        }
    }

    /// Both players own the same exemplar: rewrites mine into the other one when it is up to me.
    fn battle2_convert(&mut self, memory: &mut Memory, room: Option<&Connection>, team: Option<u32>, id: u32, knew: bool) {
        let Some(i) = self.battle2.past.iter().position(|p| p.id == id) else { return };
        let p = self.battle2.past[i].clone();
        let (Some(mine), Some(conn)) = (p.mine, room) else { return };
        if !must_convert(knew, conn.mac(), p.peer) {
            return;
        }
        let want = 1 - mine;
        let locs = wild2::locate_mons(memory, team, p.pair.ec(mine), p.species);
        let done = locs.iter().filter(|l| wild2::convert_mon(memory, **l, &p.pair, want)).count();
        log::info!("battle2: clash on exemplar {mine}: {done}/{} copies became exemplar {want}", locs.len());
        if done > 0 {
            self.battle2.past[i].mine = Some(want);
            send(conn, p.peer, CLAIM, id, vec![want as u8]);
            self.set_banner(format!("{} a eu l'exemplaire {} en premier : le vôtre est {}.", p.nick, p.pair.label(mine), p.pair.label(want)));
        }
    }

    /// End of a battle I fought: a trainer beaten is marked in my save (the others' victories never are).
    fn battle2_wins(&mut self, memory: &mut Memory, room: Option<&Connection>, settings: &Settings, world: Option<&SampledWorld>) {
        if let Some(clash) = self.battle2.clash.take() {
            let team = world.and_then(|w| w.team_ptr);
            self.battle2_convert(memory, room, team, clash, false);
        }
        let Some(world) = world else { return };
        let module = super::battle_module_active(memory);
        if let (Some(ev), false) = (world.battle_event, module) {
            if !self.battle2.module_seen {
                let ids = if social::event_is_trainer(memory, ev) { trainer_ids(memory, ev) } else { Vec::new() };
                self.battle2.fighting = ids;
            }
        }
        self.battle2.module_seen |= module;
        let free = !module && world.in_overworld && !world.in_cutscene && !world.presence.in_battle && world.battle_event.is_none() && world.team_ptr.is_some();
        if !free {
            self.battle2.after_battle = None;
            return;
        }
        if self.battle2.after_battle.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(700) {
            return;
        }
        if std::mem::take(&mut self.battle2.module_seen) {
            let ids = std::mem::take(&mut self.battle2.fighting);
            let result = battle_result(memory);
            if let Some(species) = self.battle2.extra_fight.take().filter(|_| result == Some(RES_CAPTURE)) {
                self.battle2_helped(memory, species);
            }
            if !ids.is_empty() {
                log::info!("battle2: trainer battle {ids:?} over, result={result:?}");
            }
            if result == Some(RES_WIN) && settings.coop_mode && room.is_some() {
                for id in ids {
                    // a forced battle has no field script: the flag is written here too
                    set_trainer_flag(memory, id);
                }
            }
        } else {
            self.battle2.fighting.clear();
        }
        // somebody new in the room: the unique Pokémon I already fought
        if let Some(conn) = room {
            let members: Vec<Mac> = conn.members().into_iter().map(|m| m.mac).filter(|m| *m != conn.mac()).collect();
            self.battle2.told.retain(|m| members.contains(m));
            for m in members {
                if self.battle2.told.insert(m) {
                    if !self.battle2.fought.is_empty() {
                        send(conn, m, SEEN, 0, encode_ids(&self.battle2.fought));
                    }
                }
            }
        }
    }

    /// The linked setup cannot be made here: back to one battle each, on both machines.
    fn battle2_unlink(&mut self, room: Option<&Connection>, why: &str) {
        let Some(s) = self.battle2.session.as_mut() else { return };
        log::warn!("battle2: not linked ({why})");
        s.link = Link::Off;
        if let (Some(conn), true) = (room, s.host) {
            send(conn, s.peer, SETUP, s.id, Vec::new());
        }
    }

    /// Turns a finished 1 v 1 setup into the linked 2 v 2. `Ok` = both engines will run the same battle.
    fn battle2_link(&mut self, system: &mut System, conn: &Connection, ev: u32) -> Result<(), &'static str> {
        let Some(s) = self.battle2.session.as_ref() else { return Err("plus de session") };
        let (host, peer, nick, id, setup) = (s.host, s.peer, s.nick.clone(), s.id, s.setup.clone());
        let teams = if host {
            enemy_teams(&mut system.memory, ev, s.pair().as_ref()).ok_or("équipe adverse illisible")?
        } else {
            setup.as_deref().and_then(decode_teams).ok_or("équipes reçues illisibles")?
        };
        let index = u32::from(!host);
        let netgame = self.pvp_open_shared(system, peer, nick, id, index, ev, conn).ok_or("moteur de liaison indisponible")?;
        write_teams(&mut system.memory, ev, &teams)?;
        let mem = &mut system.memory;
        mem.write_bytes(ev + EV_FORMAT + 1, &[1]);
        mem.write_bytes(ev + EV_NETGAME, &netgame.to_le_bytes());
        mem.write_bytes(ev + EV_COMM_MODE, &[1]);
        mem.write_bytes(ev + EV_MULTI_MODE, &[MULTI_PP_AA]);
        mem.write_bytes(ev + EV_COMM_POS, &[index as u8 * 2]);
        if host {
            send(conn, peer, SETUP, id, encode_teams(&teams));
        }
        self.battle_double_applied = true;
        let flags = event_flags(&mut system.memory).filter(|_| host);
        let Some(s) = self.battle2.session.as_mut() else { return Err("plus de session") };
        s.flags = flags;
        s.link = Link::On;
        s.applied = true;
        log::info!("battle2: linked id={id:08X} host={host} {} foes={}+{}", kind_text(&s.fight), teams[0].len(), teams[1].len());
        let text = if host { format!("{} rejoint votre combat !", s.nick) } else { format!("Vous rejoignez {} !", s.nick) };
        self.set_banner(text);
        Ok(())
    }

    /// The link engine writes the team back only on its server's machine; on the partner's one it stops at the last
    /// experience gain. So the partner's HP and PP are followed during the battle and written before `EventBattleReturn`.
    fn battle2_drive_guest_team(&mut self, system: &mut System) {
        let Some(ev) = self.pvp.shared_event() else { return };
        let mem = &mut system.memory;
        let module = super::battle_module_active(mem);
        let Some(s) = self.battle2.session.as_mut() else { return };
        if s.host || s.link != Link::On || !s.battle_seen {
            return;
        }
        if module {
            let near = s.main.filter(|&m| read_u32(mem, m + 0x10) == Some(ev + 0x30));
            if near.is_none() && s.main_at.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
                s.main_at = Some(Instant::now());
                s.main = battle_main(mem, ev, 2);
            }
            if let Some(m) = near {
                let live = live_team(mem, m, 2);
                if !live.is_empty() {
                    s.live = live;
                }
            }
            return;
        }
        let live = std::mem::take(&mut s.live);
        if !live.is_empty() {
            s.last_hp = Some(live.iter().map(|l| l.hp as u32).sum());
        }
        let Some(party) = heap(mem, ev + EV_PARTY_PLAYER).filter(|_| read_u32(mem, ev) == Some(ORAS_EVENT_BATTLE_CALL_VTABLE)) else { return };
        for i in 0..6 {
            let Some((mut core, mut extra)) = wild2::read_member(mem, party, i) else { continue };
            let Some(l) = live.iter().find(|l| l.ec == pk6::encryption_constant(&core)) else { continue };
            if apply_live(&mut core, &mut extra, l) {
                let ok = wild2::write_member(mem, party, i, &core, &extra);
                log::info!("battle2: my Pokémon {i} ends with {l:?} (written={ok})");
            }
        }
    }

    /// The partner is gone: the engine stops with « communication error ». For the game it becomes « got away »: no
    /// whiteout, no money. A trainer's script takes everything but a defeat for a victory (seen in game): `battle2_settle`
    /// takes the mark back for an ordinary trainer; the room is never told. A unique Pokémon comes back at once in a single battle.
    fn battle2_drive_broken(&mut self, system: &mut System) {
        let Some(ev) = self.pvp.shared_event() else { return };
        let mem = &mut system.memory;
        let module = super::battle_module_active(mem);
        let Some(s) = self.battle2.session.as_mut() else { return };
        if s.link != Link::On || !s.battle_seen || module || s.broken {
            return;
        }
        if read_u32(mem, ev) != Some(ORAS_EVENT_BATTLE_CALL_VTABLE) || read_u8(mem, ev + EV_RESULT) != Some(RES_COMM_ERROR) {
            return;
        }
        s.broken = true;
        s.outcome_done = true;
        mem.write_bytes(ev + EV_RESULT, &[RES_RUN]);
        mem.write_bytes(ev + EV_MONEY, &0u32.to_le_bytes());
        log::info!("battle2: link lost, battle id={:08X} ends as « got away »", s.id);
    }

    /// The engine gives every capture to the machine that runs its server (it was only made for solo wild battles): between
    /// the end of the battle module and `EventBattleReturn`, the result is given to the player who threw the ball.
    fn battle2_drive_outcome(&mut self, system: &mut System, room: Option<&Connection>) {
        let Some(ev) = self.pvp.shared_event() else { return };
        let turn = self.pvp.shared_last_turn();
        let refused = self.battle2.refused.is_some();
        let module = super::battle_module_active(&mut system.memory);
        let Some(s) = self.battle2.session.as_mut() else { return };
        if s.link != Link::On || s.outcome_done || !s.battle_seen || module {
            return;
        }
        let pair = s.pair();
        let mem = &mut system.memory;
        if read_u32(mem, ev) != Some(ORAS_EVENT_BATTLE_CALL_VTABLE) {
            s.outcome_done = true;
            return;
        }
        let ended = *s.ended.get_or_insert_with(Instant::now);
        let (actions, orders) = turn.unwrap_or_default();
        let choices = parse_choices(&actions);
        if s.host {
            let result = read_u8(mem, ev + EV_RESULT).unwrap_or(RES_WIN);
            let caught = pair.is_some() && result == RES_CAPTURE;
            let (ex, other_alive) = caught_exemplar(&choices, &orders);
            // a ball thrown by the partner only (position 2); both threw: the host's one counts
            let thrower = caught.then_some(u8::from(!is_ball(choices[0]) && is_ball(choices[2])));
            let money = read_u32(mem, ev + EV_MONEY).unwrap_or(0) as i32;
            let o = Outcome { thrower, ex, other_alive, result, money };
            s.outcome = Some(o);
            if let Some(conn) = room {
                send(conn, s.peer, OUTCOME, s.id, o.encode());
            }
        }
        let Some(o) = s.outcome else {
            if ended.elapsed() >= WAIT_OUTCOME {
                s.outcome_done = true;
                if s.last_hp == Some(0) {
                    mem.write_bytes(ev + EV_RESULT, &[RES_LOSE]);
                    mem.write_bytes(ev + EV_MONEY, &0u32.to_le_bytes());
                }
            }
            return;
        };
        s.outcome_done = true;
        if !s.host && o.thrower.is_none() && matches!(o.result, RES_LOSE | RES_WIN | RES_RUN) {
            mem.write_bytes(ev + EV_RESULT, &[o.result]);
            if o.result != RES_WIN {
                // the partner's engine had counted a victory
                mem.write_bytes(ev + EV_MONEY, &o.money.min(0).to_le_bytes());
            }
            if let (Fight::Trainer(id), RES_WIN) = (&s.fight, o.result) {
                // at once: this trainer stands in front of the player and would challenge them again
                set_trainer_flag(mem, *id);
            }
        }
        log::info!("battle2: linked battle over: {o:?} choices={choices:X?}");
        let mine = o.thrower == Some(u8::from(!s.host));
        if o.thrower.is_some() && !mine {
            if s.host {
                mem.write_bytes(ev + EV_RESULT, &[RES_WIN]);
            }
        } else if let (true, Some(pair)) = (mine && !(s.host && refused), pair) {
            // EventBattleReturn takes this member of the first enemy party
            let Fight::Wild { core, extra, .. } = &s.fight else { return };
            let slot = if s.host { read_u8(mem, ev + EV_CAUGHT_SLOT).filter(|&v| v < 6).unwrap_or(0) } else { 0 };
            let (tid, sid) = local_ids(mem).unwrap_or_else(|| wild2::core_tid_sid(core));
            let mut plain = core.clone();
            pair.stamp(&mut plain, o.ex as usize, tid, sid);
            plain[0xDC] = ball_of_item(choices[if s.host { 0 } else { 2 }] >> 7 & 0x3FF);
            pk6::refresh_checksum(&mut plain);
            let party = heap(mem, ev + EV_PARTY_ENEMY);
            let ok = party.is_some_and(|p| wild2::write_member(mem, p, slot, &plain, extra));
            if ok {
                mem.write_bytes(ev + EV_CAUGHT_SLOT, &[slot]);
                mem.write_bytes(ev + EV_RESULT, &[RES_CAPTURE]);
            }
            log::info!("battle2: my capture is exemplar {} shiny={} written={ok}", o.ex, pair.is_shiny(o.ex as usize));
        }
    }

    /// Fights the exemplar the partner left (a plain single wild battle of this machine). True = a guest call runs.
    fn battle2_drive_extra(&mut self, system: &mut System) -> bool {
        let Some(x) = self.battle2.extra.clone() else { return false };
        if x.at.elapsed() > EXTRA_TTL || self.battle2.session.is_some() {
            if x.call != Call::Running {
                self.battle2.extra = None;
            }
            return false;
        }
        let set = |b: &mut Battle2State, call: Call| {
            if let Some(x) = b.extra.as_mut() {
                x.call = call;
            }
        };
        match x.call {
            Call::Idle => {
                if x.at.elapsed() < Duration::from_millis(1500) || !self.battle2_free() || self.pvp.active() || warp::event_active(system) {
                    return false;
                }
                let Some(gm) = heap(&mut system.memory, warp::GM_SLOT) else { return false };
                let Some(em) = heap(&mut system.memory, gm.wrapping_add(0x18)) else { return false };
                let zone = self.last_sample.as_ref().map(|w| w.presence.zone_id).unwrap_or(0);
                let caller = self.warp_driver.caller();
                let Some(scratch) = caller.scratch(system) else { return false };
                let species = u16::from_le_bytes([x.core[8], x.core[9]]);
                system.memory.write_bytes(scratch, &wild2::build_descriptor(species, x.extra[4], zone, x.pair.id));
                if self.warp_driver.caller().start_battle_event(system, wild2::FN_WILD_SETUP, gm, em, scratch, wild2::WILD_FLAGS) {
                    set(&mut self.battle2, Call::Running);
                }
                true
            }
            Call::Running => {
                match self.warp_driver.caller().poll(system) {
                    None => {}
                    Some(Some(ev)) if is_heap_ptr(ev) => set(&mut self.battle2, Call::Built(ev)),
                    Some(_) => self.battle2.extra = None,
                }
                true
            }
            Call::Built(ev) => {
                if !self.battle2_free() || !warp::manager_idle(&mut system.memory) {
                    return true;
                }
                let mem = &mut system.memory;
                let foe = wild2::read_foe(mem, ev, 0).map(|(c, _)| wild2::core_tid_sid(&c));
                let own = foe.map(|f| local_ids(mem).unwrap_or(f));
                self.battle2.extra = None;
                let Some((tid, sid)) = own else { return true };
                let mut plain = x.core.clone();
                x.pair.stamp(&mut plain, x.ex, tid, sid);
                if wild2::write_foe(mem, ev, 0, &plain, &x.extra) && warp::queue_event(mem, ev) {
                    self.battle2.handled = true;
                    self.battle2.extra_fight = x.helper.then(|| u16::from_le_bytes([x.core[8], x.core[9]]));
                    log::info!("battle2: second exemplar {} shiny={} ids={own:?} (the game rolled {foe:?})", x.ex, x.pair.is_shiny(x.ex));
                    if x.nick.is_empty() {
                        self.set_banner("Connexion perdue : le combat reprend, seul.");
                    } else {
                        self.set_banner(format!("{} vous a laissé l'autre exemplaire !", x.nick));
                    }
                }
                true
            }
        }
    }

    /// Prepares the link while the emulator runs: the setup is completed by a guest routine, then patched. True = busy.
    fn battle2_drive_link(&mut self, system: &mut System, room: Option<&Connection>) -> bool {
        let Some((host, link, ready, fight)) = self.battle2.session.as_ref().map(|s| {
            (s.host, s.link, if s.host { s.phase == Phase::Fighting } else { s.phase == Phase::Forcing && s.setup.is_some() }, s.fight.clone())
        }) else {
            return false;
        };
        if !ready || !matches!(link, Link::Wanted | Link::Calling(_)) {
            return false;
        }
        let ev = if host {
            self.last_sample.as_ref().and_then(|w| w.battle_event)
        } else if let Call::Built(ev) = self.battle2.call {
            Some(ev)
        } else {
            None
        };
        let (Some(ev), Some(conn)) = (ev, room) else { return false };
        if super::battle_module_active(&mut system.memory) {
            self.battle2_unlink(room, "le combat a déjà commencé");
            return false;
        }
        if link == Link::Wanted {
            let trainer = if let Fight::Trainer(t) = fight { t as u32 } else { 0 };
            let gm = heap(&mut system.memory, warp::GM_SLOT);
            let em = gm.and_then(|gm| heap(&mut system.memory, gm.wrapping_add(0x18)));
            let dm = data_manager(&mut system.memory);
            let started = matches!((dm, em), (Some(dm), Some(em)) if self.warp_driver.caller().start_add_allies(system, ev, dm, trainer, em));
            if started {
                if let Some(s) = self.battle2.session.as_mut() {
                    s.link = Link::Calling(ev);
                }
            } else {
                self.battle2_unlink(room, "appel refusé");
            }
            return true;
        }
        let Some(done) = self.warp_driver.caller().poll(system) else { return true };
        let result = if done == Some(1) && link == Link::Calling(ev) { self.battle2_link(system, conn, ev) } else { Err("le jeu n'a pas complété le combat") };
        match result {
            Err(why) => {
                // what the routine added would make the setup look like a multi battle (a few bytes stay allocated)
                for off in [EV_PARTY_PARTNER, EV_PARTY_ENEMY2, 0x94, 0xA8] {
                    if system.memory.is_writable(ev + off, 4) {
                        system.memory.write_bytes(ev + off, &0u32.to_le_bytes());
                    }
                }
                self.battle2_unlink(room, why)
            }
            Ok(()) if !host => {
                self.battle2.call = Call::Idle;
                if warp::manager_idle(&mut system.memory) && warp::queue_event(&mut system.memory, ev) {
                    self.battle2.handled = true;
                    if let Some(s) = self.battle2.session.as_mut() {
                        s.phase = Phase::Fighting;
                        s.since = Instant::now();
                    }
                }
            }
            Ok(()) => {}
        }
        true
    }

    /// Needs the whole `System`: creates the confirmed partner's battle. Called every frame right after `sample_game`.
    pub fn drive_battle2(&mut self, system: &mut System, room: Option<&Connection>) {
        if self.battle2_frozen() {
            self.battle2.frozen_frames += 1;
        }
        if self.battle2.call == Call::Running {
            match self.warp_driver.caller().poll(system) {
                None => {}
                Some(Some(ev)) if is_heap_ptr(ev) && warp::rd32_pub(system, ev) == Some(ORAS_EVENT_BATTLE_CALL_VTABLE) => {
                    log::info!("battle2: forced battle event {ev:08X} (own defeat {:?})", read_u8(&mut system.memory, ev + EV_OWN_DEFEAT));
                    system.memory.write_bytes(ev + EV_OWN_DEFEAT, &[1]);
                    self.battle2.call = Call::Built(ev);
                }
                Some(res) => {
                    log::warn!("battle2: the game did not create the battle ({res:X?})");
                    self.battle2.call = Call::Idle;
                    if let Some(s) = self.battle2.session.as_mut() {
                        s.since = Instant::now().checked_sub(FORCE_TIMEOUT).unwrap_or(s.since);
                    }
                }
            }
            return;
        }
        if self.battle2_drive_link(system, room) || self.battle2_drive_extra(system) {
            return;
        }
        self.battle2_drive_guest_team(system);
        self.battle2_drive_broken(system);
        self.battle2_drive_outcome(system, room);
        self.battle2_drive_refusal(system);
        let Some((fight, id)) = self.battle2.session.as_ref().filter(|s| s.phase == Phase::Forcing).map(|s| (s.fight.clone(), s.id)) else { return };
        if self.battle2.call != Call::Idle || !self.battle2_free() || warp::event_active(system) {
            return;
        }
        let Some(gm) = warp::rd32_pub(system, warp::GM_SLOT).filter(|&p| is_heap_ptr(p)) else { return };
        let Some(em) = warp::rd32_pub(system, gm.wrapping_add(0x18)).filter(|&p| is_heap_ptr(p)) else { return };
        let zone = self.last_sample.as_ref().map(|w| w.presence.zone_id).unwrap_or(0);
        let caller = self.warp_driver.caller();
        let Some(scratch) = caller.scratch(system) else { return };
        let started = match &fight {
            Fight::Wild { .. } => {
                system.memory.write_bytes(scratch, &wild2::build_descriptor(fight.species(), fight.level(), zone, id));
                caller.start_battle_event(system, wild2::FN_WILD_SETUP, gm, em, scratch, wild2::WILD_FLAGS)
            }
            Fight::Trainer(t) => {
                system.memory.write_bytes(scratch, &trainer_param(*t));
                caller.start_battle_event(system, FN_TRAINER_SETUP, gm, em, scratch, 0)
            }
        };
        if started {
            self.battle2.call = Call::Running;
        }
    }

    /// Debug: one status line.
    #[allow(dead_code)]
    pub fn battle2_status(&self) -> String {
        let b = &self.battle2;
        let s = b.session.as_ref().map(|s| {
            let phase = match &s.phase {
                Phase::Asking(a) => format!("Asking(card={} waiting={})", a.card, a.waiting.len()),
                p => format!("{p:?}"),
            };
            format!("{} {phase} {} id={:08X} applied={} link={:?} theirs={:?}", if s.host { "host" } else { "guest" }, kind_text(&s.fight), s.id, s.applied, s.link, s.theirs)
        });
        format!(
            "b2={} call={:?} frozen={} past={:?} notice={:?}",
            s.unwrap_or_else(|| "-".to_owned()),
            b.call,
            b.frozen_frames,
            b.past.last().map(|p| p.mine),
            b.notice.as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(4)).map(|(t, _)| t)
        )
    }
}

fn kind_text(f: &Fight) -> String {
    match f {
        Fight::Wild { unique, .. } => format!("wild #{} lv{} unique={unique}", f.species(), f.level()),
        Fight::Trainer(id) => format!("trainer {id}"),
    }
}

// ───────────────────────────── UI ─────────────────────────────

/// Compact card at the top left: « X est en combat — Rejoindre », the host's waiting line, « combat complet ».
pub(crate) fn draw_battle2(ctx: &egui::Context, coop: &CoopRuntime) -> Vec<Action> {
    let mut actions = Vec::new();
    let b = &coop.battle2;
    let left = |since: Instant, max: Duration| max.saturating_sub(since.elapsed()).as_secs() + 1;
    let show = |add: &mut dyn FnMut(&mut egui::Ui)| {
        egui::Area::new(egui::Id::new("blueorb_battle2")).order(egui::Order::Foreground).anchor(Align2::LEFT_TOP, Vec2::new(8.0, 8.0)).show(ctx, |ui| {
            egui::Frame::NONE
                .fill(Color32::from_rgb(12, 20, 36))
                .stroke(Stroke::new(1.0, Color32::from_rgb(86, 156, 214)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.spacing_mut().button_padding = Vec2::new(7.0, 2.0);
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.spacing_mut().interact_size.y = 18.0;
                    add(ui)
                });
        });
    };
    match b.session.as_ref() {
        Some(s) if s.phase == Phase::Card => {
            ctx.request_repaint();
            show(&mut |ui| {
                ui.horizontal(|ui| {
                    let what = if matches!(s.fight, Fight::Wild { unique: true, .. }) { " (Pokémon unique)" } else { "" };
                    ui.label(RichText::new(format!("{} est en combat{what}", s.nick)).size(11.5).color(Color32::WHITE));
                    if ui.button(RichText::new(format!("Rejoindre ({} s)", left(s.since, WAIT_CARD))).size(11.5).strong()).clicked() {
                        actions.push(Action::Coop(social::CoopAction::JoinBattle(true)));
                    }
                    if ui.small_button("×").on_hover_text("Ignorer").clicked() {
                        actions.push(Action::Coop(social::CoopAction::JoinBattle(false)));
                    }
                });
            });
        }
        Some(Session { phase: Phase::Asking(ask), since, .. }) if ask.card => {
            ctx.request_repaint();
            show(&mut |ui| {
                ui.label(RichText::new(format!("En attente d'un allié… {} s", left(*since, WAIT_CARD))).size(11.5).color(Color32::WHITE));
            });
        }
        _ => {
            if let Some((mac, nick)) = coop.spectate.card() {
                ctx.request_repaint_after(Duration::from_millis(250));
                show(&mut |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Combat complet").size(11.5).color(Color32::WHITE)).on_hover_text(format!("Le combat de {nick}"));
                        if ui.button(RichText::new("Regarder").size(11.5).strong()).clicked() {
                            actions.push(Action::Coop(social::CoopAction::Spectate(super::SpectateAction::Watch(mac))));
                        }
                    });
                });
            } else if let Some((text, _)) = b.notice.as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(4)) {
                show(&mut |ui| {
                    ui.label(RichText::new(text).size(12.0).color(Color32::from_rgb(214, 226, 244)));
                });
            }
        }
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Mac = [2, 0, 0, 0, 0, 1];
    const B: Mac = [2, 0, 0, 0, 0, 2];
    const C: Mac = [2, 0, 0, 0, 0, 3];

    #[test]
    fn one_partner_is_automatic_two_get_a_card() {
        assert!(!Ask::new(&[]).card);
        assert!(Ask::new(&[A]).card, "a lone partner is asked too");
        assert!(Ask::new(&[A, B]).card);
        assert_eq!(Ask::new(&[A, B, C]).wait(false), Duration::from_secs(8));
    }

    #[test]
    fn only_the_first_yes_joins() {
        let mut ask = Ask::new(&[A, B, C]);
        assert_eq!(ask.reply(C, false), Verdict::Wait);
        assert_eq!(ask.reply(B, true), Verdict::Joined(B, vec![A]));
        assert_eq!(ask.reply(A, true), Verdict::Wait, "too late: not a second ally");
    }

    #[test]
    fn everybody_declining_or_leaving_means_a_single_battle() {
        let mut ask = Ask::new(&[A, B]);
        assert_eq!(ask.reply(A, false), Verdict::Wait);
        assert_eq!(ask.reply(B, false), Verdict::Single);
        let mut ask = Ask::new(&[A]);
        assert_eq!(ask.keep(|m| *m != A), Verdict::Single);
    }

    #[test]
    fn those_who_never_fought_it_are_asked_first() {
        let mut ask = Ask::in_waves(&[A, B, C], |m| *m == A);
        assert_eq!((ask.card, ask.waiting.clone(), ask.later.clone()), (true, vec![B, C], vec![A]));
        assert!(ask.next_wave(Duration::from_secs(1)).is_empty());
        assert_eq!(ask.reply(B, false), Verdict::Wait);
        assert_eq!(ask.reply(C, false), Verdict::Wait, "A was not asked yet");
        assert_eq!(ask.next_wave(Duration::from_secs(1)), vec![A], "everybody refused: at once");
        assert!(ask.next_wave(Duration::from_secs(9)).is_empty(), "once");
        assert_eq!(ask.reply(A, true), Verdict::Joined(A, vec![]));
        let mut ask = Ask::in_waves(&[A, B], |m| *m == A);
        assert_eq!(ask.next_wave(WAVE), vec![A]);
        assert_eq!(ask.reply(B, true), Verdict::Joined(B, vec![A]), "the first ones can still say yes");
        let ask = Ask::in_waves(&[A], |_| true);
        assert_eq!((ask.card, ask.waiting.len()), (true, 1), "a lone veteran is asked at once");
    }

    #[test]
    fn a_unique_battle_is_joined_from_the_same_zone_only() {
        assert!(unique_join_allowed(77, 77));
        assert!(!unique_join_allowed(77, 78) && !unique_join_allowed(0, 0));
    }

    #[test]
    fn one_legendary_per_player_but_never_against_the_story() {
        assert!(capture_refused(&[377], 377, true));
        assert!(!capture_refused(&[], 377, true), "helped without catching");
        assert!(!capture_refused(&[377], 378, true) && !capture_refused(&[377], 377, false));
        for story in 382..=384 {
            assert!(!capture_refused(&[story], story, true));
        }
        assert!(!capture_refused(&[100], 100, true), "Voltorb: several of them, never refused");
    }

    #[test]
    fn a_helped_capture_counts_once_the_game_is_saved() {
        let t = |s| SystemTime::UNIX_EPOCH + Duration::from_secs(s);
        let mut h = Helped::default();
        h.caught((1, 2), 377, t(100));
        h.caught((1, 2), 377, t(101));
        h.caught((1, 2), 100, t(100));
        assert_eq!((h.species((1, 2)), h.species((1, 3))), (vec![377], vec![]));
        assert!(!h.commit(t(50)), "older save");
        assert!(h.commit(t(120)) && !h.commit(t(130)));
        assert_eq!(Helped::parse(&Helped::print(&h.entries)), vec![(1, 2, 377)]);
        assert_eq!(Helped::parse("x y\n1 2\n70000 1 1\n5 6 7 \n"), vec![(5, 6, 7)]);
        // quitting without saving
        let mut b = Battle2State::default();
        b.helped.caught((1, 2), 380, t(100));
        b.reset_game();
        assert!(b.helped.species((1, 2)).is_empty());
    }

    #[test]
    fn the_partner_keeps_the_hp_and_pp_of_the_battle() {
        let mut core = vec![0u8; pk6::CORE_SIZE];
        core[8] = 25;
        core[0x5A] = 94;
        core[0x62] = 10;
        core[0x5C] = 45;
        core[0x63] = 30;
        pk6::refresh_checksum(&mut core);
        let mut extra = vec![0u8; pk6::EXTRA_SIZE];
        extra[8] = 100;
        extra[10] = 120;
        let mut l = Live { ec: 0, hp: 33, pp: [(94, 8), (99, 1), (0, 0), (0, 0)] };
        assert!(apply_live(&mut core, &mut extra, &l));
        assert_eq!((extra[8], core[0x62], core[0x63]), (33, 8, 30), "another move (forgotten since): its PP stay");
        assert!(pk6::to_plain(&core).is_some() && !apply_live(&mut core, &mut extra, &l));
        l.hp = 500;
        apply_live(&mut core, &mut extra, &l);
        assert_eq!(extra[8], 120, "never above the maximum");
    }

    #[test]
    fn a_lost_link_only_undoes_an_ordinary_trainer() {
        let before = vec![0u8; (FLAG_COUNT / 8) as usize];
        let (off, mask) = trainer_flag(198).unwrap();
        let mut after = before.clone();
        assert!(!only_trainer_marked(&before, &after, 198), "nothing to undo");
        after[off as usize] |= mask;
        assert!(only_trainer_marked(&before, &after, 198));
        after[3] |= 1;
        assert!(!only_trainer_marked(&before, &after, 198), "the script did more: badge, story");
        assert!(!only_trainer_marked(&before, &[], 198));
    }

    #[test]
    fn trainer_flags_match_the_live_measure() {
        // Calvin (0xC6): byte 0x3E6 of the EventWork object, bit 2 (measured before / after the battle)
        let (off, mask) = trainer_flag(0xC6).unwrap();
        assert_eq!((EW_FLAGS + off, mask), (0x3E6, 1 << 2));
        assert_eq!(trainer_flag(0), None);
        assert!(trainer_flag((FLAG_COUNT - FLAG_TRAINER_BASE) as u16).is_none(), "never outside the flag array");
    }

    #[test]
    fn offers_round_trip_and_are_validated() {
        let t = Fight::Trainer(0x1E2);
        assert_eq!(decode_offer(&encode_offer(true, &t)), Some((true, t)));
        assert_eq!(decode_offer(&[0, 1, 0, 0]), None, "trainer 0");
        assert_eq!(decode_offer(&[]), None);
        let mut core = vec![0u8; pk6::CORE_SIZE];
        core[0] = 9;
        core[8] = 25;
        pk6::refresh_checksum(&mut core);
        let mut extra = vec![0u8; pk6::EXTRA_SIZE];
        extra[4] = 12;
        extra[8] = 30;
        extra[10] = 30;
        let w = Fight::Wild { core, extra, unique: true };
        let wire = encode_offer(false, &w);
        assert_eq!(decode_offer(&wire), Some((false, w)));
        let mut bad = wire.clone();
        bad[20] ^= 1;
        assert_eq!(decode_offer(&bad), None, "checksum");
    }

    #[test]
    fn only_static_encounters_are_unique() {
        assert_eq!(origin(0x12, false, 309, 11), Origin::Random, "grass, flags read live");
        assert_eq!(origin(0x12, true, 74, 30), Origin::Random, "rock smash runs in a script but rolls a table");
        assert_eq!(origin(0x12 | 4, true, 377, 40), Origin::Unique);
        assert_eq!(origin(0x12 | 0x80, true, 100, 25), Origin::Unique);
        assert_eq!(origin(0x12, true, 377, 40), Origin::Unique, "safety net");
        assert_eq!(origin(0x12, false, 377, 40), Origin::Random, "in doubt: random");
        assert_eq!(origin(0x200, true, 384, 70), Origin::Story);
        assert_eq!(origin(0x12, true, 265, 3), Origin::Story, "catching tutorial");
    }

    #[test]
    fn a_trainer_team_is_dealt_between_the_two_enemies() {
        let mon = |i: u8| (vec![i; pk6::CORE_SIZE], vec![i; pk6::EXTRA_SIZE]);
        let [a, b] = deal((1..=5).map(mon).collect()).unwrap();
        assert_eq!((a.iter().map(|m| m.0[0]).collect::<Vec<_>>(), b.iter().map(|m| m.0[0]).collect::<Vec<_>>()), (vec![1, 3, 5], vec![2, 4]));
        let [a, b] = deal(vec![mon(7)]).unwrap();
        assert_eq!((a.len(), b.len(), b[0].0[0]), (1, 1, 7));
        assert!(deal(Vec::new()).is_none());
        assert!(decode_teams(&[1, 1, 0]).is_none() && decode_teams(&[]).is_none() && decode_teams(&[0, 9]).is_none());
    }

    #[test]
    fn the_last_turn_tells_who_threw_and_what_was_caught() {
        // recorded in game: the partner throws a Master Ball, both foes standing, the first one is caught
        let a = [0x0A, 0, 0x16, 0, 1, 0x94, 1, 1, 0xA1, 1, 0, 0x21, 1, 0x7C, 0, 0, 0x41, 0x82, 0, 0, 0, 0x61, 1, 0x19, 1, 0];
        let c = parse_choices(&a);
        assert!(!is_ball(c[0]) && is_ball(c[2]) && ball_of_item(c[2] >> 7 & 0x3FF) == 1);
        assert_eq!(caught_exemplar(&c, &[0x4E, 1, 0, 0x50, 0x08, 0, 0x1B, 6, 0]), (0, true));
        // recorded in game: the host throws, the second foe was knocked out before
        let b = [0x0A, 0, 0x16, 0, 1, 0x94, 1, 0x82, 0, 0, 0, 0x21, 0x21, 0xD1, 0, 0, 0x41, 1, 0xA1, 1, 0, 0x61, 0, 0, 0, 0];
        let c = parse_choices(&b);
        assert!(is_ball(c[0]) && !is_ball(c[2]));
        assert_eq!(caught_exemplar(&c, &[]), (0, false));
        assert_eq!(parse_choices(&[]), [0; 4]);
        for o in [Outcome { thrower: None, ex: 0, other_alive: true, result: RES_LOSE, money: -1000 }, Outcome { thrower: Some(1), ex: 1, other_alive: false, result: RES_CAPTURE, money: 0 }] {
            assert_eq!(Outcome::decode(&o.encode()), Some(o));
        }
        assert_eq!(Outcome::decode(&[0, 2, 0, 1, 0, 0, 0, 0]), None);
    }

    #[test]
    fn exactly_one_side_converts_a_clash() {
        assert!(must_convert(true, A, B) && must_convert(true, B, A));
        assert_ne!(must_convert(false, A, B), must_convert(false, B, A));
    }
}
