//! BlueOrb Social Co-op: battle & trade requests, direct party trades, an always-available
//! Co-op Mode switch and synchronized Co-op Double Battles (your lead + your partner's lead).
//!
//! Works between Alpha Sapphire and Omega Ruby on any mix of Windows / macOS / Linux:
//! everything goes through the BlueOrb room as `CoopEvent`s, and Pokémon travel as validated
//! Gen 6 data (identical in both versions).
//!
//! Safety rules:
//! - nothing is ever written unless the source data and the destination slot both pass
//!   the PK6 checksum, and the written bytes are read back and re-validated;
//! - a trade only commits once both players confirmed the exact same pair of Pokémon
//!   (fingerprints), while both are free in the overworld;
//! - the partner's Pokémon used as a battle ally is a temporary copy: the original party slot
//!   is restored after the battle and watched for a few seconds in case the game writes the
//!   ally back (evolution / move learning).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use zakuro_core::memory::Memory;
use zakuro_core::room::{Connection, CoopEvent, Mac};

use super::pk6::{self, MonInfo, Storage};
use super::{is_heap_ptr, read_u32, read_u8, CoopRuntime, SampledWorld, EV_PARTY_ENEMY, EV_PARTY_ENEMY2, EV_PARTY_PARTNER, EV_PARTY_PLAYER};
use crate::menus::Action;
use crate::settings::Settings;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const SOCIAL_HEARTBEAT: Duration = Duration::from_secs(2);
const PARTY_REFRESH: Duration = Duration::from_millis(500);
const ALLY_FRESHNESS: Duration = Duration::from_secs(20);
const RESTORE_DELAY: Duration = Duration::from_secs(2);
// long enough to outlast a whiteout (walk to the Center + healing), when the game rewrites the party late
const RESTORE_GUARD: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    Battle,
    Trade,
}

impl RequestKind {
    fn code(self) -> u8 {
        match self {
            RequestKind::Battle => 0,
            RequestKind::Trade => 1,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(RequestKind::Battle),
            1 => Some(RequestKind::Trade),
            _ => None,
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            RequestKind::Battle => "combat",
            RequestKind::Trade => "échange",
        }
    }
}

/// What the social panel asks the runtime to do.
#[derive(Debug, Clone, PartialEq)]
pub enum CoopAction {
    SendRequest { to: Mac, kind: RequestKind },
    CancelRequest,
    AnswerRequest { id: u32, from: Mac, accept: bool },
    TradeSelect(u8),
    TradeConfirm,
    TradeCancel,
    RestoreParty,
    /// answer to a « X est en combat » card (coop_battle.rs)
    JoinBattle(bool),
    Spectate(super::SpectateAction),
}

#[derive(Debug, Clone)]
pub(crate) struct PartySlot {
    pub slot: u8,
    pub info: MonInfo,
    plain: Vec<u8>,
    extra: Vec<u8>,
    storage: Storage,
    core_ptr: u32,
    extra_ptr: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct OfferedMon {
    pub slot: u8,
    pub info: MonInfo,
    plain: Vec<u8>,
    extra: Vec<u8>,
}

impl OfferedMon {
    fn fingerprint(&self) -> u64 {
        pk6::fingerprint(&self.plain, &self.extra)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct OutgoingRequest {
    pub id: u32,
    pub to: Mac,
    pub nickname: String,
    pub kind: RequestKind,
    at: Instant,
}

#[derive(Debug, Clone)]
pub(crate) struct IncomingRequest {
    pub id: u32,
    pub from: Mac,
    pub nickname: String,
    pub kind: RequestKind,
    at: Instant,
}

#[derive(Debug, Clone)]
pub(crate) struct TradeSession {
    pub partner: Mac,
    pub partner_nick: String,
    pub mine: Option<OfferedMon>,
    pub theirs: Option<OfferedMon>,
    pub my_confirmed: bool,
    their_confirm: Option<(u64, u64)>,
    pending_commit: bool,
    pending_revert: bool,
    pub committed_at: Option<Instant>,
    pub status: String,
}

impl TradeSession {
    fn new(partner: Mac, partner_nick: String) -> Self {
        Self {
            partner,
            partner_nick,
            mine: None,
            theirs: None,
            my_confirmed: false,
            their_confirm: None,
            pending_commit: false,
            pending_revert: false,
            committed_at: None,
            status: "Choisissez le Pokémon à proposer.".to_owned(),
        }
    }

    pub fn partner_confirmed(&self) -> bool {
        match (&self.their_confirm, &self.mine, &self.theirs) {
            (Some((their_mine, their_theirs)), Some(m), Some(t)) => {
                *their_mine == t.fingerprint() && *their_theirs == m.fingerprint()
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PeerAlly {
    pub info: MonInfo,
    plain: Vec<u8>,
    extra: Vec<u8>,
    at: Instant,
}

#[derive(Debug, Clone)]
pub(crate) struct InjectedAlly {
    team_ptr: u32,
    appended: bool,
    /// party slot the ally was written into (disambiguates identical Pokémon on restore)
    target: u8,
    orig_count: u8,
    orig_core: Vec<u8>,
    orig_extra: Vec<u8>,
    /// every OTHER live slot was already at full HP before the battle (to detect a Center heal after a whiteout)
    others_full_before: bool,
    pub ally: MonInfo,
    pub partner: Mac,
    pub partner_nick: String,
    left_battle_at: Option<Instant>,
    restored_at: Option<Instant>,
}

pub(crate) struct SocialState {
    pub local_party: Vec<PartySlot>,
    last_party_read: Instant,
    pub peer_coop: HashMap<Mac, (bool, Instant)>,
    pub peer_allies: HashMap<Mac, PeerAlly>,
    last_heartbeat: Instant,
    last_coop_mode: Option<bool>,
    next_request_id: u32,
    pub outgoing: Option<OutgoingRequest>,
    pub incoming: Vec<IncomingRequest>,
    pub trade: Option<TradeSession>,
    pub injected: Option<InjectedAlly>,
    pub fighting_with: Option<(String, Instant)>,
    pub can_trade_now: bool,
    force_restore: bool,
}

impl SocialState {
    pub fn new() -> Self {
        let now = Instant::now();
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(1);
        Self {
            local_party: Vec::new(),
            last_party_read: now - PARTY_REFRESH,
            peer_coop: HashMap::new(),
            peer_allies: HashMap::new(),
            last_heartbeat: now - SOCIAL_HEARTBEAT,
            last_coop_mode: None,
            next_request_id: seed | 1,
            outgoing: None,
            incoming: Vec::new(),
            trade: None,
            injected: None,
            fighting_with: None,
            can_trade_now: false,
            force_restore: false,
        }
    }

    /// Clears everything tied to a running game (the memory it pointed at is gone).
    pub fn reset_game(&mut self) {
        self.local_party.clear();
        self.injected = None;
        self.trade = None;
        self.can_trade_now = false;
        self.force_restore = false;
    }

    pub fn peer_in_coop(&self, mac: &Mac) -> Option<bool> {
        self.peer_coop
            .get(mac)
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(8))
            .map(|(on, _)| *on)
    }

    /// The lead of this partner, when it was announced recently and can fight.
    pub(super) fn ally_of(&self, mac: &Mac) -> Option<PeerAlly> {
        self.peer_allies.get(mac).filter(|a| a.at.elapsed() < ALLY_FRESHNESS && a.info.hp > 0).cloned()
    }

    /// No borrowed Pokémon in the local party (never injected, or already taken out: only the late-rewrite guard may remain).
    pub(super) fn ally_out(&self) -> bool {
        self.injected.as_ref().is_none_or(|i| i.restored_at.is_some())
    }
}

fn nickname_of(conn: &Connection, mac: &Mac) -> String {
    conn.members()
        .into_iter()
        .find(|m| &m.mac == mac)
        .map(|m| m.nickname)
        .unwrap_or_else(|| "Partenaire".to_owned())
}

// ───────────────────────────── memory access ─────────────────────────────

pub(super) fn slot_ptrs_pub(mem: &mut Memory, team_ptr: u32, slot: u8) -> Option<(u32, u32)> {
    slot_ptrs(mem, team_ptr, slot)
}

fn slot_ptrs(mem: &mut Memory, team_ptr: u32, slot: u8) -> Option<(u32, u32)> {
    let param = read_u32(mem, team_ptr.wrapping_add(slot as u32 * 4)).filter(|&p| is_heap_ptr(p))?;
    let core = read_u32(mem, param.wrapping_add(4)).filter(|&p| is_heap_ptr(p))?;
    let extra = read_u32(mem, param.wrapping_add(8)).filter(|&p| is_heap_ptr(p))?;
    (mem.is_readable(core, pk6::CORE_SIZE as u32) && mem.is_readable(extra, pk6::EXTRA_SIZE as u32))
        .then_some((core, extra))
}

fn read_raw(mem: &mut Memory, core: u32, extra: u32) -> (Vec<u8>, Vec<u8>) {
    let mut c = vec![0u8; pk6::CORE_SIZE];
    let mut e = vec![0u8; pk6::EXTRA_SIZE];
    mem.read_bytes(core, &mut c);
    mem.read_bytes(extra, &mut e);
    (c, e)
}

/// Reads and validates every party slot. Slots that fail validation are skipped.
pub(crate) fn read_party_slots(mem: &mut Memory, team_ptr: u32) -> Vec<PartySlot> {
    let count = read_u8(mem, team_ptr.wrapping_add(0x18)).unwrap_or(0).min(6);
    let mut out = Vec::with_capacity(count as usize);
    for slot in 0..count {
        let Some((core_ptr, extra_ptr)) = slot_ptrs(mem, team_ptr, slot) else { continue };
        let (raw, extra) = read_raw(mem, core_ptr, extra_ptr);
        let Some((plain, storage)) = pk6::to_plain(&raw) else { continue };
        // an encrypted Pokémon keeps its party stats encrypted too
        let extra = match storage {
            Storage::Encrypted => pk6::crypt_extra(&extra, pk6::encryption_constant(&plain)),
            Storage::Plain => extra,
        };
        let info = pk6::describe(&plain, &extra);
        if !info.is_egg && !pk6::extra_is_valid(&extra) {
            continue;
        }
        out.push(PartySlot { slot, info, plain, extra, storage, core_ptr, extra_ptr });
    }
    out
}

/// Writes a validated plain block + stats into a slot, in that slot's storage format, and verifies it.
pub(super) fn write_mon(mem: &mut Memory, core_ptr: u32, extra_ptr: u32, storage: Storage, plain: &[u8], extra: &[u8]) -> bool {
    if !mem.is_writable(core_ptr, pk6::CORE_SIZE as u32) || !mem.is_writable(extra_ptr, pk6::EXTRA_SIZE as u32) {
        return false;
    }
    let raw = pk6::from_plain(plain, storage);
    let extra_raw = match storage {
        Storage::Encrypted => pk6::crypt_extra(extra, pk6::encryption_constant(plain)),
        Storage::Plain => extra[..pk6::EXTRA_SIZE].to_vec(),
    };
    mem.write_bytes(core_ptr, &raw);
    mem.write_bytes(extra_ptr, &extra_raw);
    let (back, back_extra) = read_raw(mem, core_ptr, extra_ptr);
    pk6::to_plain(&back).is_some_and(|(p, _)| p == plain[..pk6::CORE_SIZE]) && back_extra == extra_raw
}

fn write_raw(mem: &mut Memory, core_ptr: u32, extra_ptr: u32, core: &[u8], extra: &[u8]) -> bool {
    if !mem.is_writable(core_ptr, pk6::CORE_SIZE as u32) || !mem.is_writable(extra_ptr, pk6::EXTRA_SIZE as u32) {
        return false;
    }
    mem.write_bytes(core_ptr, core);
    mem.write_bytes(extra_ptr, extra);
    true
}

/// True when the battle is against a trainer. VERIFIED LIVE: the format word ev+0x30 is 1 in a
/// trainer battle (Youngster Calvin) and 0 in a wild one; trainer data pointers at ev+0x90..0x9C are
/// also treated as "trainer" (conservative).
pub(super) fn event_is_trainer(mem: &mut Memory, ev: u32) -> bool {
    read_u32(mem, ev.wrapping_add(super::EV_FORMAT)).is_some_and(|f| f & 1 != 0)
        || (0x90..=0x9C).step_by(4).any(|off| read_u32(mem, ev.wrapping_add(off)).is_some_and(is_heap_ptr))
}

/// Checks that a running `field::EventBattleCall` is a plain single battle that may become a
/// double. Returns the setup's PLAYER party (the battle works on a copy of the live party).
pub(super) fn eligible_battle_event(
    mem: &mut Memory,
    ev: u32,
    healthy_party_count: u8,
    recent_scripted_event: bool,
) -> Option<u32> {
    let player = read_u32(mem, ev.wrapping_add(EV_PARTY_PLAYER)).filter(|&p| is_heap_ptr(p))?;
    let enemy = read_u32(mem, ev.wrapping_add(EV_PARTY_ENEMY)).filter(|&p| is_heap_ptr(p))?;
    let is_against_trainer = event_is_trainer(mem, ev);
    let opp_count = read_u8(mem, enemy.wrapping_add(0x18)).unwrap_or(0);
    let has_native_ally_or_multi = read_u32(mem, ev.wrapping_add(EV_PARTY_PARTNER)).is_some_and(is_heap_ptr)
        || read_u32(mem, ev.wrapping_add(EV_PARTY_ENEMY2)).is_some_and(is_heap_ptr);
    // already a double / horde / triple-like format: leave it alone
    // Trainer doubles work (VERIFIED LIVE on Youngster Calvin: 2 v 2 with Linoone + Swellow) as long as the
    // trainer is also written into the second enemy trainer slot (+0xA4, done by apply_double_battle_format).
    // Trainer battles are always started from a script, so the "recent cutscene" guard cannot apply to them.
    let trainer_ok = is_against_trainer
        && opp_count >= 2
        && read_u32(mem, ev.wrapping_add(super::EV_TRAINER_ENEMY)).is_some_and(is_heap_ptr)
        && read_u32(mem, ev.wrapping_add(super::EV_TRAINER_ENEMY2)) == Some(0)
        && read_u32(mem, ev.wrapping_add(super::EV_FORMAT)) == Some(1);
    let wild_ok = !is_against_trainer && read_u32(mem, ev.wrapping_add(super::EV_FORMAT)).is_some_and(|f| f & 0x500 == 0);
    let scripted = recent_scripted_event && !is_against_trainer;
    let ok = (wild_ok || trainer_ok)
        && super::should_upgrade_battle_to_double(
            healthy_party_count,
            0,
            is_against_trainer,
            opp_count,
            false,
            false,
            false,
            has_native_ally_or_multi,
            scripted,
        );
    (ok && mem.is_writable(player.wrapping_add(0x18), 1)).then_some(player)
}

/// Puts a temporary copy of the partner's lead into the local party (second battle position),
/// then upgrades the battle to a 2v2 Double Battle. Returns what is needed to undo it.
pub(super) fn try_coop_battle_with_ally(
    mem: &mut Memory,
    ev: u32,
    live_team: u32,
    ally: &PeerAlly,
    partner: Mac,
    partner_nick: &str,
    recent_scripted: bool,
) -> Option<InjectedAlly> {
    // the battle plays on a COPY of the party stored in its setup: that is what gets the ally
    let team_ptr = read_u32(mem, ev.wrapping_add(EV_PARTY_PLAYER)).filter(|&p| is_heap_ptr(p))?;
    let slots = read_party_slots(mem, team_ptr);
    let storage = slots.first()?.storage;
    let healthy: Vec<u8> = slots
        .iter()
        .filter(|s| !s.info.is_egg && s.info.hp > 0)
        .map(|s| s.slot)
        .collect();
    let lead = *healthy.first()?;
    let count = read_u8(mem, team_ptr.wrapping_add(0x18))?.min(6);

    eligible_battle_event(mem, ev, healthy.len() as u8 + 1, recent_scripted)?;

    let (target, appended) = match healthy.get(1) {
        Some(&second) => (second, false),
        None if count < 6 => (count, true),
        None => ((0..count).find(|&s| s != lead)?, false),
    };
    let (core_ptr, extra_ptr) = slot_ptrs(mem, team_ptr, target)?;
    if appended && !mem.is_writable(team_ptr.wrapping_add(0x18), 1) {
        return None;
    }
    let (orig_core, orig_extra) = read_raw(mem, core_ptr, extra_ptr);
    if !write_mon(mem, core_ptr, extra_ptr, storage, &ally.plain, &ally.extra) {
        write_raw(mem, core_ptr, extra_ptr, &orig_core, &orig_extra);
        return None;
    }
    if appended {
        mem.write_bytes(team_ptr.wrapping_add(0x18), &[count + 1]);
    }
    super::apply_double_battle_format(mem, ev);

    // what the LIVE party looked like before the battle: the game may copy the battle party back
    // into it afterwards, and then restore_party() must be able to undo the ally.
    let live_count = read_u8(mem, live_team.wrapping_add(0x18)).unwrap_or(0).min(6);
    let live_target = if appended { live_count } else { target };
    let (live_core, live_extra) = match slot_ptrs(mem, live_team, live_target) {
        Some((c, e)) => read_raw(mem, c, e),
        None => (orig_core.clone(), orig_extra.clone()),
    };
    Some(InjectedAlly {
        team_ptr: live_team,
        appended,
        target: live_target,
        orig_count: live_count,
        orig_core: live_core,
        orig_extra: live_extra,
        others_full_before: live_others_full(mem, live_team, live_target),
        ally: ally.info.clone(),
        partner,
        partner_nick: partner_nick.to_owned(),
        left_battle_at: None,
        restored_at: None,
    })
}


/// True when every live party slot except `skip` is at full HP (or there is none).
fn live_others_full(mem: &mut Memory, team: u32, skip: u8) -> bool {
    read_party_slots(mem, team)
        .iter()
        .filter(|s| s.slot != skip && !s.info.is_egg)
        .all(|s| s.info.hp >= s.info.max_hp)
}

/// The original Pokémon's stats block with HP restored to max and the status cleared: what the Pokémon
/// Center did to the rest of the party while the ally was standing in this slot (whiteout).
fn healed_extra(orig_core: &[u8], orig_extra: &[u8]) -> Vec<u8> {
    let Some((plain, storage)) = pk6::to_plain(orig_core) else { return orig_extra.to_vec() };
    let mut e = match storage {
        Storage::Encrypted => pk6::crypt_extra(orig_extra, pk6::encryption_constant(&plain)),
        Storage::Plain => orig_extra.to_vec(),
    };
    if e.len() >= 12 {
        let max = [e[10], e[11]];
        e[8] = max[0];
        e[9] = max[1];
        e[0] = 0;
    }
    match storage {
        Storage::Encrypted => pk6::crypt_extra(&e, pk6::encryption_constant(&plain)),
        Storage::Plain => e,
    }
}

/// Removes the temporary ally from the party and puts the original slot back. Returns false if
/// the ally could not be found (already gone).
fn restore_party(mem: &mut Memory, inj: &InjectedAlly, strict: bool) -> bool {
    let team = inj.team_ptr;
    let Some(count) = read_u8(mem, team.wrapping_add(0x18)).map(|c| c.min(6)) else { return false };
    let slots = read_party_slots(mem, team);
    let Some(found) = slots
        .iter()
        .find(|s| s.slot == inj.target && s.info.same_mon(&inj.ally))
        .or_else(|| if strict { None } else { slots.iter().rev().find(|s| s.info.same_mon(&inj.ally)) })
        .map(|s| s.slot)
    else {
        return false;
    };
    // Whiteout: the Center healed everybody else while the ally stood in this slot, so heal the original too.
    let healed_now = !inj.others_full_before
        && slots.iter().filter(|s| s.slot != found && !s.info.is_egg).count() > 0
        && slots.iter().filter(|s| s.slot != found && !s.info.is_egg).all(|s| s.info.hp >= s.info.max_hp);
    let orig_extra_now = if healed_now { healed_extra(&inj.orig_core, &inj.orig_extra) } else { inj.orig_extra.clone() };
    if inj.appended {
        if count <= inj.orig_count {
            return false;
        }
        // shift the following Pokémon (e.g. one caught during the battle) down by one
        for i in found..count - 1 {
            let (Some(dst), Some(src)) = (slot_ptrs(mem, team, i), slot_ptrs(mem, team, i + 1)) else { return false };
            let (c, e) = read_raw(mem, src.0, src.1);
            write_raw(mem, dst.0, dst.1, &c, &e);
        }
        if let Some(last) = slot_ptrs(mem, team, count - 1) {
            write_raw(mem, last.0, last.1, &inj.orig_core, &orig_extra_now);
        }
        if mem.is_writable(team.wrapping_add(0x18), 1) {
            mem.write_bytes(team.wrapping_add(0x18), &[count - 1]);
        }
        true
    } else {
        let Some((core, extra)) = slot_ptrs(mem, team, found) else { return false };
        write_raw(mem, core, extra, &inj.orig_core, &orig_extra_now)
    }
}

// ───────────────────────────── runtime ─────────────────────────────

impl CoopRuntime {
    /// Handles a social `CoopEvent` received from the room.
    pub(crate) fn handle_social_event(&mut self, from: Mac, event: CoopEvent, conn: &Connection) {
        let me = conn.mac();
        match event {
            CoopEvent::CoopMode(on) => {
                let was = self.social.peer_in_coop(&from);
                self.social.peer_coop.insert(from, (on, Instant::now()));
                if was.is_some() && was != Some(on) {
                    let nick = nickname_of(conn, &from);
                    self.set_banner(if on {
                        format!("{nick} a activé le mode Coop")
                    } else {
                        format!("{nick} a désactivé le mode Coop")
                    });
                }
                if !on {
                    self.social.peer_allies.remove(&from);
                }
            }
            CoopEvent::AllyMon { core, extra } => {
                if let Some((plain, Storage::Plain)) = pk6::to_plain(&core) {
                    if pk6::extra_is_valid(&extra) {
                        let info = pk6::describe(&plain, &extra);
                        if !info.is_egg {
                            self.social
                                .peer_allies
                                .insert(from, PeerAlly { info, plain, extra, at: Instant::now() });
                        }
                    }
                }
            }
            CoopEvent::AllyBattle { to, active } if to == me => {
                if active {
                    let nick = nickname_of(conn, &from);
                    self.set_banner(format!("Ton Pokémon combat aux côtés de {nick} !"));
                    self.social.fighting_with = Some((nick, Instant::now()));
                } else {
                    self.social.fighting_with = None;
                }
            }
            CoopEvent::Request { to, id, kind } if to == me => {
                let Some(kind) = RequestKind::from_code(kind) else { return };
                if self.social.incoming.iter().any(|r| r.id == id && r.from == from) {
                    return;
                }
                if self.spectate.is_watching() {
                    // the pop-up would be hidden by the battle being watched
                    conn.send_coop(CoopEvent::RequestReply { to: from, id, kind: kind.code(), accepted: false });
                    return;
                }
                let nickname = nickname_of(conn, &from);
                // BLUEORB_FOUR_V1: with 3 partners somebody else may ask while a trade / a PvP battle is open between two of us:
                // refused at once (the asker is told), nothing of the open session is touched
                if self.linktrade.active() || self.pvp.active() || self.social.trade.is_some() {
                    conn.send_coop(CoopEvent::RequestReply { to: from, id, kind: kind.code(), accepted: false });
                    self.set_banner(format!("{nickname} vous a sollicité : un échange ou un combat entre joueurs est déjà en cours."));
                    return;
                }
                // no banner: the request pop-up (Accepter / Refuser) already says it; the banner duplicated the text
                self.social.incoming.push(IncomingRequest { id, from, nickname, kind, at: Instant::now() });
            }
            CoopEvent::RequestCancel { to, id } if to == me => {
                self.social.incoming.retain(|r| !(r.id == id && r.from == from));
            }
            CoopEvent::RequestReply { to, id, kind, accepted } if to == me => {
                let Some(out) = self.social.outgoing.clone().filter(|o| o.id == id && o.to == from) else { return };
                self.social.outgoing = None;
                let nick = out.nickname.clone();
                if !accepted {
                    self.set_banner(format!("{nick} a refusé le {}.", out.kind.noun()));
                    return;
                }
                match RequestKind::from_code(kind) {
                    // BLUEORB_LINKTRADE_V1: the game's own link trade starts on both machines
                    Some(RequestKind::Trade) if !self.linktrade.window => match self.trade_open(from, nick.clone(), id, conn) {
                        Ok(()) => self.set_banner(format!("{nick} a accepté l'échange !")),
                        Err(why) => self.set_banner(why.0),
                    },
                    Some(RequestKind::Trade) => {
                        self.social.trade = Some(TradeSession::new(from, nick.clone()));
                        self.set_banner(format!("{nick} a accepté l'échange !"));
                    }
                    Some(RequestKind::Battle) => {
                        // BLUEORB_PVPLINK_V1: the game's own link battle starts on both machines
                        match self.pvp_open(from, nick.clone(), id, conn) {
                            Ok(()) => self.set_banner(format!("{nick} a accepté le combat !")),
                            Err(why) => self.set_banner(why.0),
                        }
                    }
                    None => {}
                }
            }
            CoopEvent::TradeOffer { to, slot, core, extra } if to == me => {
                let Some(trade) = self.social.trade.as_mut().filter(|t| t.partner == from && t.committed_at.is_none()) else {
                    return;
                };
                match pk6::to_plain(&core) {
                    Some((plain, Storage::Plain)) if pk6::extra_is_valid(&extra) || pk6::describe(&plain, &extra).is_egg => {
                        let info = pk6::describe(&plain, &extra);
                        trade.status = format!("{} propose {}.", trade.partner_nick, info.label());
                        trade.theirs = Some(OfferedMon { slot, info, plain, extra });
                        trade.my_confirmed = false;
                        trade.their_confirm = None;
                    }
                    _ => {
                        trade.status = "Offre reçue invalide (données corrompues) — ignorée.".to_owned();
                    }
                }
            }
            CoopEvent::TradeConfirm { to, mine, theirs } if to == me => {
                if let Some(trade) = self.social.trade.as_mut().filter(|t| t.partner == from) {
                    trade.their_confirm = Some((mine, theirs));
                    if trade.my_confirmed && trade.partner_confirmed() {
                        trade.pending_commit = true;
                    } else if !trade.my_confirmed {
                        trade.status = format!("{} a confirmé. À vous !", trade.partner_nick);
                    }
                }
            }
            CoopEvent::TradeCancel { to } if to == me => {
                let Some(t) = self.social.trade.as_mut().filter(|t| t.partner == from) else { return };
                if t.committed_at.is_some() {
                    // our side already swapped: undo it so nobody loses a Pokémon
                    t.pending_revert = true;
                } else {
                    let nick = t.partner_nick.clone();
                    self.social.trade = None;
                    self.set_banner(format!("{nick} a annulé l'échange."));
                }
            }
            _ => {}
        }
    }

    /// Applies a click from the social panel.
    pub fn handle_action(&mut self, action: CoopAction, room: Option<&Connection>) {
        if let CoopAction::Spectate(a) = action {
            self.spectate_action(a, room);
            return;
        }
        match action {
            CoopAction::RestoreParty => {
                self.social.force_restore = true;
                return;
            }
            _ => {}
        }
        let Some(conn) = room else {
            self.set_banner("Connectez-vous d'abord à un salon (F4).");
            return;
        };
        match action {
            CoopAction::JoinBattle(yes) => self.battle2_answer(yes, conn),
            CoopAction::SendRequest { to, kind } => {
                if kind == RequestKind::Trade && !self.linktrade.window {
                    if let Err(why) = self.trade_check_free() {
                        self.set_banner(why.0);
                        return;
                    }
                }
                if kind == RequestKind::Battle {
                    if let Err(why) = self.pvp_check_free() {
                        self.set_banner(why.0);
                        return;
                    }
                }
                if let Some(old) = self.social.outgoing.take() {
                    conn.send_coop(CoopEvent::RequestCancel { to: old.to, id: old.id });
                }
                self.social.next_request_id = self.social.next_request_id.wrapping_add(2);
                let id = self.social.next_request_id;
                let nickname = nickname_of(conn, &to);
                conn.send_coop(CoopEvent::Request { to, id, kind: kind.code() });
                self.set_banner(format!("Demande de {} envoyée à {nickname}…", kind.noun()));
                self.social.outgoing = Some(OutgoingRequest { id, to, nickname, kind, at: Instant::now() });
            }
            CoopAction::CancelRequest => {
                if let Some(old) = self.social.outgoing.take() {
                    conn.send_coop(CoopEvent::RequestCancel { to: old.to, id: old.id });
                }
            }
            CoopAction::AnswerRequest { id, from, accept } => {
                let Some(req) = self.social.incoming.iter().find(|r| r.id == id && r.from == from).cloned() else { return };
                if accept && req.kind == RequestKind::Trade && !self.linktrade.window {
                    if let Err(why) = self.trade_check_free() {
                        self.set_banner(why.0);
                        return;
                    }
                }
                if accept && req.kind == RequestKind::Battle {
                    // in a menu / dialogue / battle: a small message, the card stays
                    if let Err(why) = self.pvp_check_free() {
                        self.set_banner(why.0);
                        return;
                    }
                }
                self.social.incoming.retain(|r| !(r.id == id && r.from == from));
                conn.send_coop(CoopEvent::RequestReply { to: from, id, kind: req.kind.code(), accepted: accept });
                if accept {
                    match req.kind {
                        RequestKind::Trade if !self.linktrade.window => {
                            // BLUEORB_LINKTRADE_V1
                            if let Err(why) = self.trade_open(from, req.nickname.clone(), id, conn) {
                                self.set_banner(why.0);
                            }
                        }
                        RequestKind::Trade => {
                            if let Some(old) = self.social.trade.take() {
                                conn.send_coop(CoopEvent::TradeCancel { to: old.partner });
                            }
                            self.social.trade = Some(TradeSession::new(from, req.nickname.clone()));
                        }
                        RequestKind::Battle => {
                            // BLUEORB_PVPLINK_V1
                            if let Err(why) = self.pvp_open(from, req.nickname.clone(), id, conn) {
                                self.set_banner(why.0);
                            }
                        }
                    }
                }
            }
            CoopAction::TradeSelect(slot) => {
                let Some(mon) = self.social.local_party.iter().find(|s| s.slot == slot).cloned() else { return };
                let can_trade = self.social.can_trade_now;
                let Some(trade) = self.social.trade.as_mut().filter(|t| t.committed_at.is_none()) else { return };
                if !can_trade {
                    trade.status = "Impossible pour l'instant : soyez libre sur la carte (pas en combat ni cinématique).".to_owned();
                    return;
                }
                trade.mine = Some(OfferedMon { slot, info: mon.info.clone(), plain: mon.plain.clone(), extra: mon.extra.clone() });
                trade.my_confirmed = false;
                trade.status = format!("Vous proposez {}.", mon.info.label());
                conn.send_coop(CoopEvent::TradeOffer { to: trade.partner, slot, core: mon.plain, extra: mon.extra });
            }
            CoopAction::TradeConfirm => {
                let can_trade = self.social.can_trade_now;
                let party = self.social.local_party.clone();
                let Some(trade) = self.social.trade.as_mut().filter(|t| t.committed_at.is_none()) else { return };
                let (Some(mine), Some(theirs)) = (trade.mine.clone(), trade.theirs.clone()) else {
                    trade.status = "Les deux joueurs doivent d'abord proposer un Pokémon.".to_owned();
                    return;
                };
                if !can_trade {
                    trade.status = "Impossible pour l'instant : soyez libre sur la carte (pas en combat ni cinématique).".to_owned();
                    return;
                }
                let other_fighters = party
                    .iter()
                    .filter(|s| s.slot != mine.slot && !s.info.is_egg)
                    .count()
                    + usize::from(!theirs.info.is_egg);
                if other_fighters == 0 {
                    trade.status = "Échange refusé : il vous resterait seulement un Œuf dans l'équipe.".to_owned();
                    return;
                }
                trade.my_confirmed = true;
                conn.send_coop(CoopEvent::TradeConfirm { to: trade.partner, mine: mine.fingerprint(), theirs: theirs.fingerprint() });
                if trade.partner_confirmed() {
                    trade.pending_commit = true;
                } else {
                    trade.status = format!("Confirmé. En attente de {}…", trade.partner_nick);
                }
            }
            CoopAction::TradeCancel => {
                if let Some(t) = self.social.trade.take() {
                    if t.committed_at.is_none() {
                        conn.send_coop(CoopEvent::TradeCancel { to: t.partner });
                    }
                }
            }
            CoopAction::RestoreParty | CoopAction::Spectate(_) => {}
        }
    }

    /// Per-frame social logic: party cache, heartbeats, ally battles, trade commits, timeouts.
    pub(crate) fn social_frame(
        &mut self,
        memory: &mut Memory,
        room: Option<&Connection>,
        settings: &Settings,
        world: Option<&SampledWorld>,
    ) {
        let now = Instant::now();
        self.social.incoming.retain(|r| r.at.elapsed() < REQUEST_TIMEOUT);
        if self.social.outgoing.as_ref().is_some_and(|o| o.at.elapsed() >= REQUEST_TIMEOUT) {
            self.social.outgoing = None;
            self.set_banner("Pas de réponse à votre demande.");
        }
        if self.social.fighting_with.as_ref().is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(600)) {
            self.social.fighting_with = None;
        }
        if self.social.trade.as_ref().and_then(|t| t.committed_at).is_some_and(|at| at.elapsed() > Duration::from_secs(5)) {
            self.social.trade = None;
        }

        // Peers that left the room (or a dropped connection) can no longer answer anything
        {
            let present: Option<Vec<Mac>> = room.map(|c| c.members().into_iter().map(|m| m.mac).collect());
            let gone = |mac: &Mac| present.as_ref().is_none_or(|p| !p.contains(mac));
            self.social.incoming.retain(|r| !gone(&r.from));
            if self.social.outgoing.as_ref().is_some_and(|o| gone(&o.to)) {
                self.social.outgoing = None;
                self.set_banner("Le joueur a quitté le salon : demande annulée.");
            }
            if self.social.trade.as_ref().is_some_and(|t| t.committed_at.is_none() && gone(&t.partner)) {
                self.social.trade = None;
                self.set_banner("Le partenaire a quitté le salon : échange annulé.");
            }
            if present.as_ref().is_none_or(|p| p.len() < 2) {
                self.social.fighting_with = None;
            }
        }

        let Some(world) = world else {
            self.social.can_trade_now = false;
            return;
        };
        let in_battle = world.presence.in_battle;
        self.social.can_trade_now = world.in_overworld
            && !in_battle
            && !world.in_cutscene
            && world.player_slot.is_some()
            && self.social.ally_out();

        if let Some(team_ptr) = world.team_ptr {
            if self.social.last_party_read.elapsed() >= PARTY_REFRESH {
                self.social.last_party_read = now;
                self.social.local_party = read_party_slots(memory, team_ptr);
            }
        } else {
            self.social.local_party.clear();
        }

        // Heartbeat: Co-op Mode state + the Pokémon that will join the partner's battles
        if let Some(conn) = room {
            let changed = self.social.last_coop_mode != Some(settings.coop_mode);
            if changed || self.social.last_heartbeat.elapsed() >= SOCIAL_HEARTBEAT {
                self.social.last_heartbeat = now;
                self.social.last_coop_mode = Some(settings.coop_mode);
                conn.send_coop(CoopEvent::CoopMode(settings.coop_mode));
                if settings.coop_mode && !in_battle && self.social.ally_out() {
                    if let Some(lead) = self.social.local_party.iter().find(|s| !s.info.is_egg && s.info.hp > 0) {
                        conn.send_coop(CoopEvent::AllyMon { core: lead.plain.clone(), extra: lead.extra.clone() });
                    }
                }
            }
        }

        // Put the original party back once the battle is over, then guard it for a few seconds
        let mut finished = false;
        let force = std::mem::take(&mut self.social.force_restore);
        if let Some(inj) = self.social.injected.as_mut() {
            if in_battle && !force {
                inj.left_battle_at = None;
            } else {
                let left = *inj.left_battle_at.get_or_insert(now);
                match inj.restored_at {
                    None => {
                        let free = world.in_overworld && !world.in_cutscene;
                        if force || (free && left.elapsed() >= RESTORE_DELAY) {
                            restore_party(memory, inj, false);
                            inj.restored_at = Some(now);
                            if let Some(conn) = room {
                                conn.send_coop(CoopEvent::AllyBattle { to: inj.partner, active: false });
                            }
                        }
                    }
                    Some(at) if at.elapsed() < RESTORE_GUARD => {
                        // the game may write the ally back after an evolution / new move screen
                        restore_party(memory, inj, true);
                    }
                    Some(_) => finished = true,
                }
            }
        }
        if finished {
            self.social.injected = None;
            self.social.last_party_read = now - PARTY_REFRESH;
        }

        // Trade revert (the partner's side failed after ours succeeded)
        if self.social.trade.as_ref().is_some_and(|t| t.pending_revert) {
            let reverted = self.revert_trade(memory, world);
            if let Some(t) = self.social.trade.as_mut() {
                t.pending_revert = false;
                t.status = if reverted {
                    "L'échange a échoué chez votre partenaire : votre Pokémon vous a été rendu.".to_owned()
                } else {
                    "L'échange a échoué chez votre partenaire.".to_owned()
                };
            }
            self.social.last_party_read = now - PARTY_REFRESH;
        }

        // Trade commit
        let commit = self.social.trade.as_ref().is_some_and(|t| t.pending_commit && t.committed_at.is_none());
        if commit {
            let result = self.commit_trade(memory, world);
            let Some(trade) = self.social.trade.as_mut() else { return };
            trade.pending_commit = false;
            let partner = trade.partner;
            let banner = match result {
                Ok(label) => {
                    trade.committed_at = Some(now);
                    trade.status = format!("Échange réussi ! Vous recevez {label}. Pensez à sauvegarder en jeu.");
                    Some(format!("Échange réussi : {label} rejoint votre équipe !"))
                }
                Err(reason) => {
                    trade.status = format!("Échange annulé : {reason}");
                    trade.my_confirmed = false;
                    if let Some(conn) = room {
                        conn.send_coop(CoopEvent::TradeCancel { to: partner });
                    }
                    None
                }
            };
            if let Some(msg) = banner {
                self.social.last_party_read = now - PARTY_REFRESH;
                self.set_banner(msg);
            }
        }
    }

    fn revert_trade(&mut self, memory: &mut Memory, world: &SampledWorld) -> bool {
        let Some(trade) = self.social.trade.as_ref() else { return false };
        let (Some(mine), Some(theirs)) = (trade.mine.clone(), trade.theirs.clone()) else { return false };
        let Some(team_ptr) = world.team_ptr else { return false };
        let current = read_party_slots(memory, team_ptr);
        let Some(slot) = current.iter().find(|s| s.slot == mine.slot && s.info.same_mon(&theirs.info)) else {
            return false;
        };
        write_mon(memory, slot.core_ptr, slot.extra_ptr, slot.storage, &mine.plain, &mine.extra)
    }

    fn commit_trade(&mut self, memory: &mut Memory, world: &SampledWorld) -> Result<String, String> {
        let trade = self.social.trade.as_ref().ok_or("aucune session")?;
        let mine = trade.mine.clone().ok_or("aucune offre")?;
        let theirs = trade.theirs.clone().ok_or("aucune offre du partenaire")?;
        if !self.social.can_trade_now {
            return Err("vous n'êtes pas libre sur la carte".to_owned());
        }
        let team_ptr = world.team_ptr.ok_or("équipe introuvable")?;
        let current = read_party_slots(memory, team_ptr);
        let slot = current
            .iter()
            .find(|s| s.slot == mine.slot && s.info.same_mon(&mine.info))
            .ok_or("le Pokémon proposé n'est plus à sa place dans l'équipe")?;
        if write_mon(memory, slot.core_ptr, slot.extra_ptr, slot.storage, &theirs.plain, &theirs.extra) {
            Ok(theirs.info.label())
        } else {
            // put ours back exactly as it was
            write_mon(memory, slot.core_ptr, slot.extra_ptr, slot.storage, &slot.plain, &slot.extra);
            Err("écriture mémoire refusée".to_owned())
        }
    }
}

// ───────────────────────────── UI ─────────────────────────────

fn card(ui: &mut egui::Ui, stroke: Color32, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(12, 20, 36, 236))
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, add);
}

fn hotkey_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘4"
    } else {
        "F4"
    }
}

/// Draws the Multiplayer side panel next to the game, plus request pop-ups, the trade window
/// and the party tools.
pub fn draw_social_overlay(
    ctx: &egui::Context,
    menu_open: bool,
    settings: &mut Settings,
    room: Option<&Connection>,
    coop: &CoopRuntime,
) -> Vec<Action> {
    let mut actions = super::spectate::draw_spectate(ctx, settings, coop);
    if coop.spectate.is_watching() {
        return actions; // the battle watched covers everything
    }
    actions.extend(super::battle2::draw_battle2(ctx, coop));
    if menu_open {
        return actions;
    }
    let s = &coop.social;
    let before = settings.clone();

    // ── Side panel
    // the side panel is gone: everything (mode Coop, combat, échange) lives in the F4 window
    if false && settings.coop_social_panel {
        let collapsed_id = egui::Id::new("blueorb_social_collapsed");
        let collapsed = ctx.data(|d| d.get_temp::<bool>(collapsed_id)).unwrap_or(false);
        egui::Area::new(egui::Id::new("blueorb_social_panel"))
            .order(egui::Order::Foreground)
            .anchor(Align2::LEFT_CENTER, Vec2::new(8.0, 0.0))
            .show(ctx, |ui| {
                if collapsed {
                    let badge = s.incoming.len();
                    let text = if badge > 0 { format!("Multi ({badge})") } else { "Multi".to_owned() };
                    if ui.add(egui::Button::new(RichText::new(text).strong()).corner_radius(CornerRadius::same(8))).clicked() {
                        ctx.data_mut(|d| d.insert_temp(collapsed_id, false));
                    }
                    return;
                }
                let accent = if settings.coop_mode { Color32::from_rgb(86, 214, 150) } else { Color32::from_rgb(98, 112, 140) };
                card(ui, accent, |ui| {
                    ui.set_width(232.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Multijoueur").size(14.0).strong().color(Color32::WHITE));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("–").on_hover_text("Réduire le panneau").clicked() {
                                ctx.data_mut(|d| d.insert_temp(collapsed_id, true));
                            }
                        });
                    });

                    // Co-op Mode switch
                    let (label, fill) = if settings.coop_mode {
                        ("Mode Coop : ACTIVÉ", Color32::from_rgb(28, 120, 78))
                    } else {
                        ("Mode Coop : désactivé", Color32::from_rgb(52, 58, 72))
                    };
                    if ui
                        .add_sized([232.0, 30.0], egui::Button::new(RichText::new(label).strong().color(Color32::WHITE)).fill(fill))
                        .on_hover_text("Activable / désactivable à tout moment. Quand vous êtes tous les deux en mode Coop, chaque combat devient un combat double avec le Pokémon de tête de votre partenaire.")
                        .clicked()
                    {
                        settings.coop_mode = !settings.coop_mode;
                    }

                    let Some(conn) = room else {
                        ui.add_space(4.0);
                        ui.label(RichText::new("Pas connecté à un salon.").size(11.5).color(Color32::from_rgb(252, 206, 108)));
                        if ui.button(format!("Héberger / Rejoindre ({})", hotkey_hint())).clicked() {
                            actions.push(Action::OpenMultiplayer);
                        }
                        return;
                    };

                    ui.label(RichText::new(format!("Salon : {}", conn.room())).size(11.0).color(Color32::from_rgb(150, 178, 214)));
                    let me = conn.mac();
                    let others: Vec<_> = conn.members().into_iter().filter(|m| m.mac != me).collect();
                    if others.is_empty() {
                        ui.label(RichText::new("En attente d'un partenaire…").size(11.5).color(Color32::from_rgb(252, 206, 108)));
                    }
                    for m in others.iter() {
                        ui.separator();
                        let coop_on = s.peer_in_coop(&m.mac);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&m.nickname).size(12.5).strong().color(Color32::WHITE));
                            let (t, c) = match coop_on {
                                Some(true) => ("Coop ON", Color32::from_rgb(112, 240, 168)),
                                Some(false) => ("Coop OFF", Color32::from_rgb(176, 188, 210)),
                                None => ("…", Color32::from_rgb(176, 188, 210)),
                            };
                            ui.label(RichText::new(t).size(10.5).monospace().color(c));
                        });
                        if !m.game.is_empty() {
                            ui.label(RichText::new(&m.game).size(10.5).color(Color32::from_rgb(150, 178, 214)));
                        }
                        if let Some(remote) = coop.smoothed.get(&m.mac) {
                            let st = if remote.presence.in_battle {
                                "En combat".to_owned()
                            } else if remote.presence.zone_id == 0 {
                                "Menu / Titre".to_owned()
                            } else {
                                format!("Zone {}", remote.presence.zone_id)
                            };
                            ui.label(RichText::new(st).size(10.5).monospace().color(Color32::from_rgb(142, 198, 255)));
                        }
                        if let Some(ally) = s.peer_allies.get(&m.mac).filter(|_| coop_on == Some(true)) {
                            ui.label(RichText::new(format!("Allié : {}", ally.info.label())).size(10.5).color(Color32::from_rgb(174, 222, 255)));
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Combat").on_hover_text("Demander un combat").clicked() {
                                actions.push(Action::Coop(CoopAction::SendRequest { to: m.mac, kind: RequestKind::Battle }));
                            }
                            if ui.button("Échange").on_hover_text("Demander un échange").clicked() {
                                actions.push(Action::Coop(CoopAction::SendRequest { to: m.mac, kind: RequestKind::Trade }));
                            }
                        });
                    }

                    if let Some(out) = &s.outgoing {
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("Demande de {} → {}…", out.kind.noun(), out.nickname)).size(11.0));
                            if ui.small_button("Annuler").clicked() {
                                actions.push(Action::Coop(CoopAction::CancelRequest));
                            }
                        });
                    }
                    if let Some(inj) = &s.injected {
                        ui.separator();
                        ui.label(
                            RichText::new(format!("Allié temporaire : {} ({})", inj.ally.label(), inj.partner_nick))
                                .size(11.0)
                                .color(Color32::from_rgb(255, 228, 138)),
                        );
                        if ui
                            .small_button("Retirer l'allié maintenant")
                            .on_hover_text("Remet immédiatement votre équipe d'origine (à utiliser hors combat).")
                            .clicked()
                        {
                            actions.push(Action::Coop(CoopAction::RestoreParty));
                        }
                    }
                    if let Some((nick, _)) = &s.fighting_with {
                        ui.separator();
                        ui.label(RichText::new(format!("Votre Pokémon combat avec {nick} !")).size(11.0).color(Color32::from_rgb(255, 228, 138)));
                    }
                    ui.separator();
                    if ui.small_button(format!("Salon et options ({})", hotkey_hint())).clicked() {
                        actions.push(Action::OpenMultiplayer);
                    }
                });
            });
    }

    // ── Incoming request pop-ups (always shown, even with the panel hidden)
    for (i, req) in s.incoming.iter().enumerate().take(3) {
        egui::Area::new(egui::Id::new(("blueorb_social_req", req.id)))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 16.0 + i as f32 * 86.0))
            .show(ctx, |ui| {
                card(ui, Color32::from_rgb(250, 204, 96), |ui| {
                    ui.set_width(320.0);
                    ui.label(
                        RichText::new(format!("{} vous propose un {} !", req.nickname, req.kind.noun()))
                            .size(13.5)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new("Accepter").strong()).clicked() {
                            actions.push(Action::Coop(CoopAction::AnswerRequest { id: req.id, from: req.from, accept: true }));
                        }
                        if ui.button("Refuser").clicked() {
                            actions.push(Action::Coop(CoopAction::AnswerRequest { id: req.id, from: req.from, accept: false }));
                        }
                    });
                });
            });
    }

    // ── Trade window
    if let Some(trade) = &s.trade {
        let mut open = true;
        egui::Window::new(format!("Échange avec {}", trade.partner_nick))
            .id(egui::Id::new("blueorb_trade_window"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(440.0);
                ui.columns(2, |cols| {
                    cols[0].label(RichText::new("Votre équipe").strong());
                    if s.local_party.is_empty() {
                        cols[0].label(RichText::new("Lecture de l'équipe…").weak());
                    }
                    for slot in &s.local_party {
                        let selected = trade.mine.as_ref().is_some_and(|m| m.slot == slot.slot);
                        if cols[0]
                            .add_enabled(trade.committed_at.is_none(), egui::Button::selectable(selected, slot.info.label()))
                            .clicked()
                        {
                            actions.push(Action::Coop(CoopAction::TradeSelect(slot.slot)));
                        }
                    }
                    cols[1].label(RichText::new(format!("Offre de {}", trade.partner_nick)).strong());
                    match &trade.theirs {
                        Some(t) => {
                            cols[1].label(RichText::new(t.info.label()).size(14.0).strong().color(Color32::from_rgb(132, 212, 255)));
                            if !t.info.ot_name.is_empty() {
                                cols[1].label(RichText::new(format!("DO : {}", t.info.ot_name)).weak());
                            }
                            if !t.info.is_egg {
                                cols[1].label(RichText::new(format!("PV {}/{}", t.info.hp, t.info.max_hp)).weak());
                            }
                        }
                        None => {
                            cols[1].label(RichText::new("En attente de son choix…").weak());
                        }
                    }
                    if trade.partner_confirmed() {
                        cols[1].label(RichText::new("✔ Confirmé").color(Color32::from_rgb(112, 240, 168)));
                    }
                });
                ui.separator();
                ui.label(RichText::new(&trade.status).size(12.0));
                if trade.committed_at.is_none() {
                    ui.horizontal(|ui| {
                        let ready = trade.mine.is_some() && trade.theirs.is_some() && !trade.my_confirmed;
                        if ui.add_enabled(ready, egui::Button::new(RichText::new("Confirmer l'échange").strong())).clicked() {
                            actions.push(Action::Coop(CoopAction::TradeConfirm));
                        }
                        if ui.button("Annuler").clicked() {
                            actions.push(Action::Coop(CoopAction::TradeCancel));
                        }
                    });
                    if !s.can_trade_now {
                        ui.label(
                            RichText::new("Soyez libre sur la carte (pas en combat, menu ou cinématique) pour échanger.")
                                .size(11.0)
                                .color(Color32::from_rgb(252, 206, 108)),
                        );
                    }
                }
            });
        if !open {
            actions.push(Action::Coop(CoopAction::TradeCancel));
        }
    }

    if *settings != before {
        actions.push(Action::Settings);
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use zakuro_core::room::Server;

    fn fake_slot(slot: u8, ec: u32, species: u16) -> PartySlot {
        let mut plain = vec![0u8; pk6::CORE_SIZE];
        plain[0..4].copy_from_slice(&ec.to_le_bytes());
        plain[0x08..0x0A].copy_from_slice(&species.to_le_bytes());
        pk6::refresh_checksum(&mut plain);
        let mut extra = vec![0u8; pk6::EXTRA_SIZE];
        extra[4] = 20;
        extra[8..10].copy_from_slice(&50u16.to_le_bytes());
        extra[10..12].copy_from_slice(&60u16.to_le_bytes());
        let info = pk6::describe(&plain, &extra);
        PartySlot { slot, info, plain, extra, storage: Storage::Encrypted, core_ptr: 0, extra_ptr: 0 }
    }

    fn pump(rt: &mut CoopRuntime, conn: &Connection) -> usize {
        let mut n = 0;
        for _ in 0..200 {
            let evs = conn.drain_coop();
            if !evs.is_empty() {
                n += evs.len();
                for (from, ev) in evs {
                    rt.handle_social_event(from, ev, conn);
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        n
    }

    #[test]
    fn two_players_request_and_confirm_a_trade_over_a_room() {
        let server = Server::start(0, "trade", "", 2).unwrap();
        let address = format!("127.0.0.1:{}", server.port());
        let alice = Connection::join(&address, "Alice", "").unwrap();
        let bob = Connection::join(&address, "Bob", "").unwrap();
        let (mut ra, mut rb) = (CoopRuntime::new(), CoopRuntime::new());
        (ra.linktrade.window, rb.linktrade.window) = (true, true); // the old window of the mod
        ra.social.local_party = vec![fake_slot(0, 0x1111, 25), fake_slot(1, 0x2222, 258)];
        rb.social.local_party = vec![fake_slot(0, 0x3333, 280)];
        ra.social.can_trade_now = true;
        rb.social.can_trade_now = true;
        for _ in 0..200 {
            if alice.members().len() == 2 && bob.members().len() == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        ra.handle_action(CoopAction::SendRequest { to: bob.mac(), kind: RequestKind::Trade }, Some(&alice));
        assert!(pump(&mut rb, &bob) > 0);
        let req = rb.social.incoming.first().cloned().expect("Bob sees the request");
        assert_eq!(req.kind, RequestKind::Trade);
        assert_eq!(req.nickname, "Alice");

        rb.handle_action(CoopAction::AnswerRequest { id: req.id, from: req.from, accept: true }, Some(&bob));
        assert!(rb.social.trade.is_some());
        pump(&mut ra, &alice);
        assert!(ra.social.trade.is_some(), "Alice's trade window opens");
        assert!(ra.social.outgoing.is_none());

        ra.handle_action(CoopAction::TradeSelect(1), Some(&alice));
        rb.handle_action(CoopAction::TradeSelect(0), Some(&bob));
        pump(&mut rb, &bob);
        pump(&mut ra, &alice);
        assert_eq!(ra.social.trade.as_ref().unwrap().theirs.as_ref().unwrap().info.species, 280);
        assert_eq!(rb.social.trade.as_ref().unwrap().theirs.as_ref().unwrap().info.species, 258);

        ra.handle_action(CoopAction::TradeConfirm, Some(&alice));
        assert!(!ra.social.trade.as_ref().unwrap().pending_commit, "waits for Bob");
        pump(&mut rb, &bob);
        rb.handle_action(CoopAction::TradeConfirm, Some(&bob));
        assert!(rb.social.trade.as_ref().unwrap().pending_commit);
        pump(&mut ra, &alice);
        assert!(ra.social.trade.as_ref().unwrap().pending_commit, "both sides commit the same pair");
    }

    #[test]
    fn a_changed_offer_invalidates_the_partner_confirmation() {
        let server = Server::start(0, "trade2", "", 2).unwrap();
        let address = format!("127.0.0.1:{}", server.port());
        let alice = Connection::join(&address, "Alice", "").unwrap();
        let bob = Connection::join(&address, "Bob", "").unwrap();
        let (mut ra, mut rb) = (CoopRuntime::new(), CoopRuntime::new());
        (ra.linktrade.window, rb.linktrade.window) = (true, true); // the old window of the mod
        ra.social.local_party = vec![fake_slot(0, 0x1111, 25), fake_slot(1, 0x2222, 258)];
        rb.social.local_party = vec![fake_slot(0, 0x3333, 280), fake_slot(1, 0x4444, 252)];
        ra.social.can_trade_now = true;
        rb.social.can_trade_now = true;
        ra.social.trade = Some(TradeSession::new(bob.mac(), "Bob".into()));
        rb.social.trade = Some(TradeSession::new(alice.mac(), "Alice".into()));

        ra.handle_action(CoopAction::TradeSelect(0), Some(&alice));
        rb.handle_action(CoopAction::TradeSelect(0), Some(&bob));
        pump(&mut rb, &bob);
        pump(&mut ra, &alice);
        rb.handle_action(CoopAction::TradeConfirm, Some(&bob));
        pump(&mut ra, &alice);
        assert!(ra.social.trade.as_ref().unwrap().partner_confirmed());

        // Alice switches to another Pokémon: Bob's confirmation no longer matches
        ra.handle_action(CoopAction::TradeSelect(1), Some(&alice));
        assert!(!ra.social.trade.as_ref().unwrap().partner_confirmed());
        ra.handle_action(CoopAction::TradeConfirm, Some(&alice));
        assert!(!ra.social.trade.as_ref().unwrap().pending_commit);
        pump(&mut rb, &bob);
        assert!(!rb.social.trade.as_ref().unwrap().my_confirmed, "Bob must re-confirm the new offer");
    }

    #[test]
    fn four_players_a_request_reaches_only_its_target_and_a_busy_player_refuses_at_once() {
        let server = Server::start(0, "four-social", "", 4).unwrap();
        let address = format!("127.0.0.1:{}", server.port());
        let a = Connection::join(&address, "Alice", "").unwrap();
        let b = Connection::join(&address, "Bob", "").unwrap();
        let c = Connection::join(&address, "Cleo", "").unwrap();
        let d = Connection::join(&address, "Dan", "").unwrap();
        for _ in 0..400 {
            if [&a, &b, &c, &d].iter().all(|m| m.members().len() == 4) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let (mut ra, mut rb, mut rc, mut rd) = (CoopRuntime::new(), CoopRuntime::new(), CoopRuntime::new(), CoopRuntime::new());
        for r in [&mut ra, &mut rb, &mut rc, &mut rd] {
            r.linktrade.window = true; // the old window of the mod: no game state needed
            r.social.can_trade_now = true;
            r.social.local_party = vec![fake_slot(0, 0x1111, 25)];
        }
        // Alice asks Cleo, and only Cleo hears it
        ra.handle_action(CoopAction::SendRequest { to: c.mac(), kind: RequestKind::Trade }, Some(&a));
        assert!(pump(&mut rc, &c) > 0);
        assert_eq!(rc.social.incoming.len(), 1);
        std::thread::sleep(Duration::from_millis(150));
        assert!(b.drain_coop().is_empty(), "Bob must not receive a request addressed to Cleo");
        assert!(d.drain_coop().is_empty(), "Dan must not receive a request addressed to Cleo");
        // Cleo is busy with a session (any kind): Dan's request is refused at once and she gets no pop-up
        rc.social.incoming.clear();
        rc.social.trade = Some(TradeSession::new(a.mac(), "Alice".to_owned()));
        rd.handle_action(CoopAction::SendRequest { to: c.mac(), kind: RequestKind::Trade }, Some(&d));
        assert!(rd.social.outgoing.is_some());
        pump(&mut rc, &c);
        assert!(rc.social.incoming.is_empty());
        assert_eq!(rc.social.trade.as_ref().map(|t| t.partner), Some(a.mac()), "her session is untouched");
        pump(&mut rd, &d);
        assert!(rd.social.outgoing.is_none(), "Dan learns that Cleo is busy");
        // a request to somebody else is still fine
        rd.handle_action(CoopAction::SendRequest { to: b.mac(), kind: RequestKind::Trade }, Some(&d));
        assert!(pump(&mut rb, &b) > 0);
        assert_eq!(rb.social.incoming.first().map(|r| r.kind), Some(RequestKind::Trade));
    }
}
