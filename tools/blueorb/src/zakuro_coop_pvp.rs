//! BlueOrb Co-op "pvp": « X vous propose un combat ! » → [Accepter] → the game's own LINK BATTLE starts at once on both
//! machines, each player commanding their own team. (BLUEORB_PVPLINK_V1)
//!
//! The battle engine (`DllBattle`) has a complete communication mode: one machine runs the battle server, both run a client,
//! and every party, trainer card, random seed, command and server order goes through ~10 functions of
//! `gflnet::p2p::NetGame` (exe 0x42Cxxx) that the module reaches through import veneers (`ldr pc, [pc, #-4]` + address).
//! So nothing of the battle is re-implemented here:
//!
//! 1. both machines agree through the room (HELLO / READY), once each field is really free;
//! 2. a guest stub (`G_START_BATTLE`) builds a `field::EventBattleCall` whose BATTLE_SETUP is filled by the game's own
//!    "communication battle" initialiser (exe 0x001D6AF4), heals the *copy* of the party it holds and queues the event;
//! 3. when `DllBattle` is loaded, the address words of its NetGame veneers are pointed at small guest routines working on a
//!    mailbox (private RWX block); the host moves the messages between that mailbox and the room (`CoopEvent::Pvp`);
//! 4. a lost link raises the engine's own "communication error" flag, which ends the battle like on a console.
//!
//! The game itself never copies a communication battle back into the save (party, money, exp, items: `EventBattleReturn`
//! skips setups whose kind is 3); the party is still compared with its snapshot afterwards.
//! Details and addresses: `docs/internals/pvp-functions.md`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use zakuro_core::memory::{Memory, MemoryState, Permission};
use zakuro_core::room::{Connection, CoopEvent, Mac};
use zakuro_core::System;

use super::pk6;
use super::social::slot_ptrs_pub;
use super::warp::exe;
use super::{battle_module_active, is_heap_ptr, read_u32, read_u8, CoopRuntime};

// ───────────────────────────── guest side ─────────────────────────────

// assembled from docs/internals/tools/pvp_blob.py (keystone), loaded at block + 0x100 (the block is 64 KiB aligned)
const GUEST_CODE: [u32; 220] = [
    0xE92D_43F0, 0xE24D_D014, 0xE1A0_4000, 0xE594_5000, 0xE595_6018, 0xE3A0_0008, 0xE59F_C0D8, 0xE12F_FF3C,
    0xE1A0_9000, 0xE1A0_1009, 0xE3A0_0E29, 0xE59F_C0C8, 0xE12F_FF3C, 0xE350_0000, 0x0A00_002C, 0xE1A0_1009,
    0xE59F_C0B8, 0xE12F_FF3C, 0xE1A0_7000, 0xE287_8030, 0xE594_0004, 0xE58D_0000, 0xE594_000C, 0xE58D_0004,
    0xE594_0008, 0xE58D_0008, 0xE58D_900C, 0xE3A0_3000, 0xE594_2010, 0xE1A0_1005, 0xE1A0_0008, 0xE59F_C080,
    0xE12F_FF3C, 0xE587_8020, 0xE3A0_0001, 0xE5C7_0028, 0xE5C7_002B, 0xE598_00A8, 0xE380_0801, 0xE588_00A8,
    0xE288_0C01, 0xE3A0_1006, 0xE5C0_101C, 0xE3A0_5000, 0xE598_004C, 0xE5D0_1018, 0xE155_0001, 0x2A00_0006,
    0xE1A0_1005, 0xE59F_C03C, 0xE12F_FF3C, 0xE59F_C038, 0xE12F_FF3C, 0xE285_5001, 0xEAFF_FFF4, 0xE1A0_1007,
    0xE1A0_0006, 0xE59F_C024, 0xE12F_FF3C, 0xE1A0_0007, 0xE28D_D014, 0xE8BD_83F0, 0x0012_BB5C, 0x0012_3480,
    0x003D_B524, 0x001D_6AF4, 0x003B_6150, 0x0013_9C00, 0x0010_8CB0, 0xE3A0_C0FF, 0xEA00_0000, 0xE59D_C000,
    0xE92D_41F0, 0xE1A0_400F, 0xE1A0_4624, 0xE1A0_4604, 0xE59F_5228, 0xE084_5005, 0xE595_6000, 0xE356_0000,
    0x0A00_0004, 0xE59F_6218, 0xE085_5006, 0xE595_6000, 0xE356_0000, 0x1A00_0015, 0xE59F_6208, 0xE152_0006,
    0x8A00_000F, 0xE1C5_20B8, 0xE5C5_300A, 0xE5C5_C00B, 0xE594_6020, 0xE286_6001, 0xE584_6020, 0xE585_6004,
    0xE285_7010, 0xE252_2001, 0x54D1_8001, 0x54C7_8001, 0x5AFF_FFFB, 0xE3A0_6001, 0xE585_6000, 0xE3A0_0001,
    0xE8BD_81F0, 0xE594_6024, 0xE286_6001, 0xE584_6024, 0xE3A0_0000, 0xE8BD_81F0, 0xE92D_4FFF, 0xE3E0_A000,
    0xEA00_0001, 0xE92D_4FFF, 0xE5DD_A034, 0xE1A0_400F, 0xE1A0_4624, 0xE1A0_4604, 0xE59F_518C, 0xE084_5005,
    0xE3A0_6000, 0xE3E0_7000, 0xE3A0_8005, 0xE595_0000, 0xE350_0001, 0x1A00_0009, 0xE5D5_000A, 0xE37A_0001,
    0x0A00_0001, 0xE150_000A, 0x1A00_0004, 0xE595_0004, 0xE150_0007, 0x2A00_0001, 0xE1A0_7000, 0xE1A0_6005,
    0xE59F_013C, 0xE085_5000, 0xE258_8001, 0x1AFF_FFEE, 0xE356_0000, 0x0A00_001A, 0xE59D_0004, 0xE5D6_100B,
    0xE580_1000, 0xE5D6_200A, 0xE37A_0001, 0x1A00_0002, 0xE59D_0034, 0xE350_0000, 0x15C0_2000, 0xE1D6_30B8,
    0xE59D_0038, 0xE350_0000, 0x11C0_30B0, 0xE59D_100C, 0xE153_0001, 0x81A0_3001, 0xE59D_1008, 0xE286_2010,
    0xE253_3001, 0x54D2_0001, 0x54C1_0001, 0x5AFF_FFFB, 0xE3A0_0000, 0xE586_0000, 0xE3A0_0001, 0xE28D_D010,
    0xE8BD_8FF0, 0xE3A0_0000, 0xE28D_D010, 0xE8BD_8FF0, 0xE1A0_C00F, 0xE1A0_C62C, 0xE1A0_C60C, 0xE58C_1004,
    0xE59C_1008, 0xE281_1001, 0xE58C_1008, 0xE3A0_0000, 0xE12F_FF1E, 0xE1A0_C00F, 0xE1A0_C62C, 0xE1A0_C60C,
    0xE59C_0008, 0xE59C_100C, 0xE151_0000, 0x23A0_0001, 0x33A0_0000, 0xE12F_FF1E, 0xE1A0_C00F, 0xE1A0_C62C,
    0xE1A0_C60C, 0xE59C_0010, 0xE12F_FF1E, 0xE1A0_C00F, 0xE1A0_C62C, 0xE1A0_C60C, 0xE59C_0014, 0xE12F_FF1E,
    0xE1A0_C00F, 0xE1A0_C62C, 0xE1A0_C60C, 0xE59C_0018, 0xE12F_FF1E, 0xE1A0_C00F, 0xE1A0_C62C, 0xE1A0_C60C,
    0xE59C_0018, 0xE270_0001, 0x43A0_0000, 0xE12F_FF1E, 0xE3A0_0002, 0xE12F_FF1E, 0xE3A0_0000, 0xE12F_FF1E,
    0x0000_0C00, 0x0000_1810, 0x0000_1800, 0x0000_3C20,
];
const G_START_BATTLE: u32 = 0x100;
const G_SEND_ALL: u32 = 0x214;
const G_SEND_TO: u32 = 0x21C;
const G_RECV_ANY: u32 = 0x2B8;
const G_RECV_CMD: u32 = 0x2C4;
const G_SYNC_START: u32 = 0x3B0;
const G_SYNC_DONE: u32 = 0x3D4;
const G_LINKED: u32 = 0x3F8;
const G_NET_ERROR: u32 = 0x40C;
const G_MY_INDEX: u32 = 0x420;
const G_IS_HOST: u32 = 0x434;
const G_TWO: u32 = 0x450;
const G_ZERO: u32 = 0x458;

const BLOCK_SIZE: u32 = 0xC000;
const CODE_AT: u32 = 0x100;
// mailbox words (block offsets)
const MB_SYNC_ID: u32 = 0x04;
const MB_SYNC_MINE: u32 = 0x08;
const MB_SYNC_PEER: u32 = 0x0C;
const MB_LINKED: u32 = 0x10;
const MB_ERROR: u32 = 0x14;
const MB_INDEX: u32 = 0x18;
const MB_TX_SEQ: u32 = 0x20;
const MB_TX_TOO_BIG: u32 = 0x24;
/// field situation (0x28 bytes) and arguments of `G_START_BATTLE`
const MB_SITUATION: u32 = 0x40;
const MB_ARGS: u32 = 0x80;
// message slots: { state u32, sequence u32, size u16, command u8, mask (tx) / sender (rx) u8, pad } + data
const SLOT_HEADER: u32 = 0x10;
const SLOT_DATA: u32 = 0x1800;
const SLOT_STRIDE: u32 = SLOT_HEADER + SLOT_DATA;
const TX_AT: u32 = 0xC00;
const TX_SLOTS: u32 = 2;
const RX_AT: u32 = TX_AT + TX_SLOTS * SLOT_STRIDE;
const RX_SLOTS: u32 = 5;

/// NetGame command of the messages from the battle server to its clients
const CMD_SERVER: u8 = 7;
/// where the big modules are loaded
const DLL_BATTLE: u32 = 0x006F_3000;
/// `ldr pc, [pc, #-4]`
const VENEER: u32 = 0xE51F_F004;
/// NetGame veneers of DllBattle: (module offset, exe function it must point at, our routine)
const VENEERS: [(u32, u32, u32); 16] = [
    (0x06C8, 0x0042_C1FC, G_ZERO),       // enter the session
    (0x06E8, 0x0042_C5C8, G_LINKED),     // is the session up
    (0x0780, 0x0042_C48C, G_SYNC_START), // timing barrier: begin
    (0x19D0, 0x0042_C43C, G_SYNC_DONE),  // timing barrier: everybody there
    (0x0770, 0x0042_CA30, G_SEND_ALL),
    (0x1A08, 0x0042_CB14, G_SEND_TO),
    (0x0778, 0x0042_C88C, G_RECV_ANY),
    (0x0798, 0x0042_CB38, G_RECV_CMD),
    (0x1DD8, 0x0042_CAA8, G_TWO),        // players in the session
    (0x0800, 0x0042_D020, G_ZERO),       // leave the session
    (0x08D8, 0x0042_D040, G_MY_INDEX),
    (0x08B0, 0x0042_D0A4, G_IS_HOST),
    (0x0890, 0x0042_D0B4, G_ZERO),       // unreliable receive (turn clock, unused without a time limit)
    (0x08B8, 0x0042_D22C, G_ZERO),       // unreliable send
    (0x06E0, 0x0012_C7DC, G_NET_ERROR),
    (0x06D8, 0x0042_131C, G_ZERO),
];

/// the GameManager pointer slot
const GM_SLOT: u32 = 0x0062_F7C4;
/// vtable of `field::EventBattleCall`
const VTABLE_BATTLE_CALL: u32 = 0x005D_ED9C;
/// first words of the exe functions used, checked before the first call (another version of the game = a clean refusal)
const SIGNATURES: [(u32, u32); 8] = [
    (0x0010_8CB0, 0xE590_2000), // EventManager::Call
    (0x0012_3480, 0xE92D_4070), // operator new
    (0x0012_BB5C, 0xE92D_4010), // heap by number
    (0x0013_9C00, 0xE92D_41F0), // PokemonParam::RecoverAll
    (0x001D_6AF4, 0xE92D_5FFF), // BATTLE_SETUP for a communication battle
    (0x003B_6150, 0xE351_0006), // PokeParty::GetMember
    (0x003D_B524, 0xE92D_4010), // EventBattleCall::EventBattleCall
    (0x0042_CA30, 0xE52D_E004), // NetGame send
];
/// BATTLE_SETUP inside the event, its result byte and the value our stub puts there before the battle
const EVENT_SETUP: u32 = 0x30;
const SETUP_RESULT: u32 = 0x11C;
const RESULT_NONE: u8 = 6;
/// BATTLE_SETUP communication mode: 1 = local wireless
const COMM_WIRELESS: u32 = 1;

// ───────────────────────────── tunables ─────────────────────────────

/// both machines must be ready within this time after « Accepter »
const READY_TTL: Duration = Duration::from_secs(20);
/// the battle module must be there this long after the event was queued
const MODULE_TTL: Duration = Duration::from_secs(25);
/// the friend left the room / stopped answering while we are still fighting
const LOST_TTL: Duration = Duration::from_secs(4);
const SILENCE_TTL: Duration = Duration::from_secs(60);
/// the friend is there but its game never said anything: its battle did not start
const FIRST_TTL: Duration = Duration::from_secs(30);
/// the friend's battle is over but ours still runs
const ENDED_TTL: Duration = Duration::from_secs(60);
const PING_EVERY: Duration = Duration::from_secs(2);
const CALL_TIMEOUT_FRAMES: u64 = 600;
/// frames without a menu / dialogue / event before the battle may start
const CALM_FRAMES: u32 = 20;

// CoopEvent::Pvp kinds
const PVP_HELLO: u8 = 0;
const PVP_READY: u8 = 1;
const PVP_CANCEL: u8 = 2;
/// one NetGame message: data = [command, payload...]
const PVP_MSG: u8 = 3;
/// timing barrier reached: data = [count u32, id u32]
const PVP_SYNC: u8 = 4;
/// the battle is over here: data = [reason]
const PVP_END: u8 = 5;
const PVP_PING: u8 = 6;
// cancel reasons (data[0])
const WHY_BUSY: u8 = 0;
const WHY_LEFT: u8 = 1;
const WHY_ERROR: u8 = 2;

// ───────────────────────────── pure helpers (unit-tested) ─────────────────────────────

/// The field situation of a link battle: the values `EventNetworkBattleCall` (exe 0x003EC844) builds, the same on both
/// machines (neutral stage, no weather, no terrain).
fn link_situation() -> [u8; 0x28] {
    let mut s = [0u8; 0x28];
    s[0] = 9;
    s[4..14].copy_from_slice(&[0x0B, 0, 0, 0x0B, 0, 0, 0, 0, 0, 2]);
    s[0x10..0x14].copy_from_slice(&0xFFFFu32.to_le_bytes());
    s
}

/// The engine's result, seen from this machine.
fn outcome_text(result: Option<u8>, nick: &str) -> String {
    match result {
        Some(0) => format!("Défaite contre {nick}."),
        Some(1) => format!("Victoire contre {nick} !"),
        Some(2) => format!("Match nul contre {nick}."),
        Some(3) => format!("Vous avez abandonné contre {nick}."),
        Some(4) => format!("Victoire : {nick} a abandonné !"),
        _ => format!("Combat contre {nick} terminé."),
    }
}

/// Slot of this machine in the battle: both must compute opposite answers.
fn my_index(me: &Mac, peer: &Mac) -> u32 {
    u32::from(me > peer)
}

/// Barriers are counted, not compared by id: both machines cross the same ones in the same order.
fn sync_payload(count: u32, id: u32) -> Vec<u8> {
    let mut v = count.to_le_bytes().to_vec();
    v.extend_from_slice(&id.to_le_bytes());
    v
}

fn parse_sync(data: &[u8]) -> Option<(u32, u32)> {
    let d: &[u8; 8] = data.try_into().ok()?;
    Some((u32::from_le_bytes([d[0], d[1], d[2], d[3]]), u32::from_le_bytes([d[4], d[5], d[6], d[7]])))
}

fn message_ok(data: &[u8]) -> bool {
    !data.is_empty() && data.len() <= 1 + SLOT_DATA as usize
}

// ───────────────────────────── state ─────────────────────────────

#[derive(Debug, Clone)]
struct SnapMon {
    slot: u8,
    core: Vec<u8>,
    extra: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// waiting for both fields to be free
    Agreeing,
    /// the guest stub runs (frame it started)
    Calling(u64),
    /// event queued, `DllBattle` not there yet
    Loading,
    /// veneers patched, the battle runs
    Fighting,
    /// the module is gone, waiting for the field
    Leaving,
}

#[derive(Debug)]
struct Session {
    peer: Mac,
    nick: String,
    /// session number: the id of the request both players know
    id: u32,
    index: u32,
    phase: Phase,
    since: Instant,
    calm: u32,
    i_am_ready: bool,
    peer_ready: bool,
    snapshot: Vec<SnapMon>,
    /// messages for the game that did not fit in the mailbox yet: (sender, command, payload)
    inbox: VecDeque<(u8, u8, Vec<u8>)>,
    rx_seq: u32,
    sync_sent: u32,
    peer_sync: u32,
    last_heard: Instant,
    last_ping: Instant,
    missing_since: Option<Instant>,
    peer_ended: Option<Instant>,
    /// why the engine was told the link is lost
    broken: Option<&'static str>,
    counts: [u32; 2],
    /// the running `EventBattleCall`, and the result byte of its BATTLE_SETUP
    event: u32,
    result: Option<u8>,
    /// a battle fought TOGETHER (coop_battle.rs): it owns the event, the messages and the end of the battle
    shared: bool,
    /// shared battle: what every client chose this turn, and the last orders of the server
    actions: Vec<u8>,
    orders: Vec<u8>,
}

/// The private guest block: code, mailbox and (at the very top, shared with nothing) the stack of the starting thread.
#[derive(Default)]
struct Block {
    base: u32,
}

#[derive(Default)]
pub(crate) struct PvpState {
    session: Option<Session>,
    block: Block,
    caller: super::warp::GuestCaller,
    /// what arrived before the session was opened here (HELLO/READY can overtake a deferred accept)
    early: Vec<(Mac, u32, u8, Instant)>,
    /// a game reset / a refusal queued without a connection at hand
    outbox: Vec<CoopEvent>,
    /// engine messages of a shared battle that is still being created here
    early_msgs: Vec<(Mac, u32, u8, Vec<u8>, Instant)>,
    calm_frames: u32,
}

impl PvpState {
    pub fn reset_game(&mut self) {
        let outbox = self
            .session
            .as_ref()
            .map(|s| vec![CoopEvent::Pvp { to: s.peer, kind: PVP_CANCEL, id: s.id, data: vec![WHY_LEFT] }])
            .unwrap_or_default();
        *self = PvpState { outbox, ..PvpState::default() };
    }

    /// (choices of the last turn, last server orders) of the shared battle
    pub(super) fn shared_last_turn(&self) -> Option<(Vec<u8>, Vec<u8>)> {
        self.session.as_ref().filter(|s| s.shared).map(|s| (s.actions.clone(), s.orders.clone()))
    }

    pub(super) fn shared_event(&self) -> Option<u32> {
        self.session.as_ref().filter(|s| s.shared).map(|s| s.event)
    }

    /// a PvP session is running: the other co-op battle logic (ally, double upgrade, follow the leader) must stay out
    pub fn active(&self) -> bool {
        self.session.is_some()
    }
}

/// Why a PvP battle cannot start right now: a short message for the player.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PvpRefusal(pub String);

fn dbg(msg: impl FnOnce() -> String) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    if *ON.get_or_init(|| std::env::var_os("BLUEORB_PVP_DEBUG").is_some()) {
        // the same line is not repeated frame after frame
        let msg = msg();
        if let Ok(mut last) = LAST.lock() {
            if *last != msg {
                log::info!("pvp: {msg}");
                *last = msg;
            }
        }
    }
}

fn wr32(mem: &mut Memory, a: u32, v: u32) {
    if mem.is_writable(a, 4) {
        mem.write_bytes(a, &v.to_le_bytes());
    }
}

// ───────────────────────────── guest block ─────────────────────────────

impl Block {
    /// maps the block and writes the code (once per game)
    fn ensure(&mut self, sys: &mut System) -> bool {
        if self.base != 0 {
            return true;
        }
        let mut at = 0x0C00_0000u32;
        while at < 0x0E00_0000 && sys.memory.mappings().any(|m| m.base < at + BLOCK_SIZE && at < m.base.saturating_add(m.size)) {
            at += 0x10_0000;
        }
        let region = sys.kernel.memory_region;
        // never starve the game: it may still grow its heap
        if at >= 0x0E00_0000 || sys.memory.phys.region_free(region) < BLOCK_SIZE + 0x2_0000 {
            return false;
        }
        let Some(block) = sys.memory.phys.allocate_top(region, BLOCK_SIZE) else { return false };
        sys.memory.map(at, block.addr, block.size, Permission::READ | Permission::WRITE | Permission::EXECUTE, MemoryState::Private);
        for (i, word) in GUEST_CODE.iter().enumerate() {
            sys.memory.write_bytes(at + CODE_AT + i as u32 * 4, &exe(sys.kernel.program_id, *word).to_le_bytes());
        }
        self.base = at;
        true
    }

    /// empties the mailbox for a new battle
    fn clear(&self, mem: &mut Memory, index: u32) {
        for off in (0..CODE_AT).step_by(4) {
            wr32(mem, self.base + off, 0);
        }
        for i in 0..TX_SLOTS + RX_SLOTS {
            wr32(mem, self.base + TX_AT + i * SLOT_STRIDE, 0);
        }
        wr32(mem, self.base + MB_INDEX, index);
        mem.write_bytes(self.base + MB_SITUATION, &link_situation());
    }

    /// the messages the game queued, oldest first: (command, mask, payload)
    fn take_sent(&self, mem: &mut Memory) -> Vec<(u8, u8, Vec<u8>)> {
        let mut out = Vec::new();
        for i in 0..TX_SLOTS {
            let slot = self.base + TX_AT + i * SLOT_STRIDE;
            if read_u32(mem, slot) != Some(1) {
                continue;
            }
            let seq = read_u32(mem, slot + 4).unwrap_or(0);
            let mut head = [0u8; 4];
            mem.read_bytes(slot + 8, &mut head);
            let size = u16::from_le_bytes([head[0], head[1]]) as u32;
            let mut data = vec![0u8; size.min(SLOT_DATA) as usize];
            mem.read_bytes(slot + SLOT_HEADER, &mut data);
            wr32(mem, slot, 0);
            out.push((seq, head[2], head[3], data));
        }
        out.sort_by_key(|m| m.0);
        out.into_iter().map(|(_, cmd, mask, data)| (cmd, mask, data)).collect()
    }

    /// hands one message to the game, false when the mailbox is full
    fn deliver(&self, mem: &mut Memory, seq: u32, sender: u8, cmd: u8, data: &[u8]) -> bool {
        for i in 0..RX_SLOTS {
            let slot = self.base + RX_AT + i * SLOT_STRIDE;
            if read_u32(mem, slot) != Some(0) {
                continue;
            }
            mem.write_bytes(slot + SLOT_HEADER, data);
            wr32(mem, slot + 4, seq);
            let size = (data.len() as u16).to_le_bytes();
            mem.write_bytes(slot + 8, &[size[0], size[1], cmd, sender]);
            wr32(mem, slot, 1);
            return true;
        }
        false
    }
}

/// Points the NetGame veneers of the freshly loaded `DllBattle` at our routines: all of them or none.
fn patch_veneers(mem: &mut Memory, game: u64, block: u32) -> Result<(), String> {
    for (off, target, _) in VENEERS {
        let target = exe(game, target);
        let at = DLL_BATTLE + off;
        let (code, to) = (read_u32(mem, at), read_u32(mem, at + 4));
        if code != Some(VENEER) || to != Some(target) || !mem.is_writable(at + 4, 4) && !mem.is_readable(at + 4, 4) {
            return Err(format!("veneer {at:08X}: {code:08X?} -> {to:08X?}, expected {target:08X}"));
        }
    }
    for (off, _, routine) in VENEERS {
        mem.write_bytes(DLL_BATTLE + off + 4, &(block + routine).to_le_bytes());
    }
    Ok(())
}

/// Raw (as stored in memory) copy of every real party slot.
fn snapshot_party(mem: &mut Memory, team_ptr: u32) -> Vec<SnapMon> {
    let count = read_u8(mem, team_ptr.wrapping_add(0x18)).unwrap_or(0).min(6);
    let mut out = Vec::new();
    for slot in 0..count {
        let Some((core_ptr, extra_ptr)) = slot_ptrs_pub(mem, team_ptr, slot) else { continue };
        let mut core = vec![0u8; pk6::CORE_SIZE];
        let mut extra = vec![0u8; pk6::EXTRA_SIZE];
        mem.read_bytes(core_ptr, &mut core);
        mem.read_bytes(extra_ptr, &mut extra);
        out.push(SnapMon { slot, core, extra });
    }
    out
}

/// Puts the snapshot back where it differs. Returns how many slots had to be restored, `None` when the party is not the
/// one we knew any more (nothing is written then).
fn restore_party(mem: &mut Memory, team_ptr: u32, snap: &[SnapMon]) -> Option<usize> {
    let count = read_u8(mem, team_ptr.wrapping_add(0x18)).unwrap_or(0);
    if snap.is_empty() || usize::from(count) != snap.len() {
        return None;
    }
    let now = snapshot_party(mem, team_ptr);
    let mut changed = 0;
    for (m, cur) in snap.iter().zip(&now) {
        if m.core == cur.core && m.extra == cur.extra {
            continue;
        }
        let (core_ptr, extra_ptr) = slot_ptrs_pub(mem, team_ptr, m.slot)?;
        if !mem.is_writable(core_ptr, pk6::CORE_SIZE as u32) || !mem.is_writable(extra_ptr, pk6::EXTRA_SIZE as u32) {
            return None;
        }
        mem.write_bytes(core_ptr, &m.core);
        mem.write_bytes(extra_ptr, &m.extra);
        changed += 1;
    }
    Some(changed)
}

// ───────────────────────────── runtime ─────────────────────────────

impl CoopRuntime {
    /// Can a PvP battle start right now? The error is shown to the player.
    pub(super) fn pvp_check_free(&self) -> Result<(), PvpRefusal> {
        let busy = |m: &str| Err(PvpRefusal(m.to_owned()));
        let Some(w) = self.last_sample.as_ref() else {
            return busy("Combat impossible : chargez d'abord votre partie.");
        };
        if self.pvp.session.is_some() || self.linktrade.active() {
            return busy("Un combat entre joueurs est déjà en cours.");
        }
        if w.presence.in_battle {
            return busy("Impossible : vous êtes déjà en combat.");
        }
        if !w.in_overworld || w.in_cutscene || w.player_slot.is_none() {
            return busy("Impossible maintenant : fermez le menu ou le dialogue en cours.");
        }
        if self.pvp.calm_frames < 5 {
            return busy("Impossible maintenant : fermez le menu ou le dialogue en cours.");
        }
        if self.social.trade.is_some() || self.social.injected.is_some() {
            return busy("Impossible : un échange ou un combat coop se termine.");
        }
        if self.battle2.busy() {
            return busy("Impossible : un combat partagé se prépare ou se termine.");
        }
        if self.warp_driver.busy() || self.warp_request.is_some() {
            return busy("Impossible pendant une téléportation.");
        }
        if w.team_ptr.is_none() || !self.social.local_party.iter().any(|m| !m.info.is_egg) {
            return busy("Impossible : aucun Pokémon en état de combattre.");
        }
        Ok(())
    }

    /// Opens the session on both sides (when accepting, and when the acceptance arrives). `id` is the request's.
    pub(super) fn pvp_open(&mut self, peer: Mac, nick: String, id: u32, conn: &Connection) -> Result<(), PvpRefusal> {
        if let Err(why) = self.pvp_check_free() {
            conn.send_coop(CoopEvent::Pvp { to: peer, kind: PVP_CANCEL, id, data: vec![WHY_BUSY] });
            return Err(why);
        }
        let now = Instant::now();
        let early = std::mem::take(&mut self.pvp.early);
        let mine = |k: u8| early.iter().any(|(m, i, kind, at)| *m == peer && *i == id && *kind == k && at.elapsed() < READY_TTL);
        if mine(PVP_CANCEL) {
            return Err(PvpRefusal(format!("{nick} n'est pas disponible pour le moment.")));
        }
        let peer_ready = mine(PVP_READY);
        self.pvp.session = Some(Session {
            peer,
            nick,
            id,
            index: my_index(&conn.mac(), &peer),
            phase: Phase::Agreeing,
            since: now,
            calm: 0,
            i_am_ready: false,
            peer_ready,
            snapshot: Vec::new(),
            inbox: VecDeque::new(),
            rx_seq: 0,
            sync_sent: 0,
            peer_sync: 0,
            last_heard: now,
            last_ping: now,
            missing_since: None,
            peer_ended: None,
            broken: None,
            counts: [0; 2],
            event: 0,
            result: None,
            shared: false,
            actions: Vec::new(),
            orders: Vec::new(),
        });
        conn.send_coop(CoopEvent::Pvp { to: peer, kind: PVP_HELLO, id, data: Vec::new() });
        Ok(())
    }

    /// Links a battle event that was not started yet to the same battle of `peer` (`index` 0 = runs the battle server).
    /// Returns the guest address the setup must use as its NetGame, `None` when it cannot be done.
    pub(super) fn pvp_open_shared(&mut self, sys: &mut System, peer: Mac, nick: String, id: u32, index: u32, event: u32, conn: &Connection) -> Option<u32> {
        if self.pvp.session.is_some() || self.linktrade.active() || SIGNATURES.iter().any(|&(a, w)| read_u32(&mut sys.memory, exe(sys.kernel.program_id, a)) != Some(w)) || !self.pvp.block.ensure(sys) {
            return None;
        }
        let now = Instant::now();
        self.pvp.block.clear(&mut sys.memory, index);
        wr32(&mut sys.memory, self.pvp.block.base + MB_LINKED, 1);
        self.pvp.session = Some(Session {
            peer,
            nick,
            id,
            index,
            phase: Phase::Loading,
            since: now,
            calm: 0,
            i_am_ready: true,
            peer_ready: true,
            snapshot: Vec::new(),
            inbox: VecDeque::new(),
            rx_seq: 0,
            sync_sent: 0,
            peer_sync: 0,
            last_heard: now,
            last_ping: now,
            missing_since: None,
            peer_ended: None,
            broken: None,
            counts: [0; 2],
            event,
            result: None,
            shared: true,
            actions: Vec::new(),
            orders: Vec::new(),
        });
        let me = conn.mac();
        for (from, eid, kind, data, _) in std::mem::take(&mut self.pvp.early_msgs) {
            if eid == id && from == peer {
                self.pvp_event(from, CoopEvent::Pvp { to: me, kind, id, data }, conn);
            }
        }
        Some(self.pvp.block.base)
    }

    /// Handles a `CoopEvent::Pvp` from the room.
    pub(super) fn pvp_event(&mut self, from: Mac, ev: CoopEvent, conn: &Connection) {
        let CoopEvent::Pvp { to, kind, id, data } = ev else { return };
        if to != conn.mac() {
            return;
        }
        let Some(s) = self.pvp.session.as_mut().filter(|s| s.peer == from && s.id == id) else {
            if matches!(kind, PVP_READY | PVP_CANCEL) {
                self.pvp.early.retain(|e| e.3.elapsed() < READY_TTL);
                self.pvp.early.push((from, id, kind, Instant::now()));
            }
            if matches!(kind, PVP_MSG | PVP_SYNC) && data.len() <= 1 + SLOT_DATA as usize {
                self.pvp.early_msgs.retain(|e| e.4.elapsed() < SILENCE_TTL);
                if self.pvp.early_msgs.len() < 64 {
                    self.pvp.early_msgs.push((from, id, kind, data, Instant::now()));
                }
            }
            return;
        };
        s.last_heard = Instant::now();
        match kind {
            PVP_READY => s.peer_ready = true,
            PVP_MSG if message_ok(&data) => s.inbox.push_back((1 - s.index as u8, data[0], data[1..].to_vec())),
            PVP_SYNC => {
                if let Some((count, sync_id)) = parse_sync(&data) {
                    s.peer_sync = s.peer_sync.max(count);
                    dbg(|| format!("peer barrier #{count} id {sync_id}"));
                }
            }
            PVP_END => s.peer_ended = Some(Instant::now()),
            PVP_CANCEL => {
                let nick = s.nick.clone();
                if s.phase == Phase::Agreeing {
                    self.pvp.session = None;
                    self.set_banner(match data.first() {
                        Some(&WHY_BUSY) => format!("{nick} n'est pas disponible pour le moment."),
                        _ => format!("Combat annulé par {nick}."),
                    });
                } else if s.broken.is_none() {
                    s.broken = Some("l'autre joueur a quitté le combat");
                }
            }
            _ => {}
        }
    }

    /// Called every frame right after `sample_game`: needs the whole `System` (guest calls, module memory).
    pub fn drive_pvp(&mut self, system: &mut System, room: Option<&Connection>) {
        let queued = std::mem::take(&mut self.pvp.outbox);
        if let Some(conn) = room {
            for ev in queued {
                conn.send_coop(ev);
            }
        }
        // the local party of the social panel is only refreshed on the field: `calm` counts frames where nothing runs
        let calm = self.last_sample.as_ref().is_some_and(|w| w.in_overworld && !w.in_cutscene && !w.presence.in_battle)
            && !super::warp::event_active(system)
            && !battle_module_active(&mut system.memory);
        self.pvp.calm_frames = if calm { self.pvp.calm_frames.saturating_add(1) } else { 0 };

        let Some(mut s) = self.pvp.session.take() else { return };
        let keep = self.pvp_step(&mut s, system, room);
        if keep {
            self.pvp.session = Some(s);
        }
    }

    /// One frame of a session, false when it is over.
    fn pvp_step(&mut self, s: &mut Session, system: &mut System, room: Option<&Connection>) -> bool {
        let (to, id) = (s.peer, s.id);
        let send = |kind: u8, data: Vec<u8>| {
            if let Some(conn) = room {
                conn.send_coop(CoopEvent::Pvp { to, kind, id, data });
            }
        };
        // ── is the friend still there ?
        let present = room.is_some_and(|c| c.members().iter().any(|m| m.mac == s.peer));
        if present {
            s.missing_since = None;
        } else {
            s.missing_since.get_or_insert_with(Instant::now);
        }
        if s.last_ping.elapsed() >= PING_EVERY {
            s.last_ping = Instant::now();
            send(PVP_PING, Vec::new());
        }

        match s.phase {
            Phase::Agreeing => {
                if !present || s.since.elapsed() > READY_TTL {
                    send(PVP_CANCEL, vec![WHY_BUSY]);
                    let nick = &s.nick;
                    let msg = if !present {
                        format!("{nick} a quitté le salon : combat annulé.")
                    } else if s.i_am_ready {
                        format!("Combat annulé : {nick} n'est pas prêt.")
                    } else {
                        "Combat annulé : fermez les menus et dialogues avant d'accepter.".to_owned()
                    };
                    self.set_banner(msg);
                    return false;
                }
                let free = self.pvp.calm_frames >= CALM_FRAMES && !self.warp_driver.busy();
                if free && !s.i_am_ready {
                    if SIGNATURES.iter().any(|&(a, w)| read_u32(&mut system.memory, exe(system.kernel.program_id, a)) != Some(w)) {
                        send(PVP_CANCEL, vec![WHY_ERROR]);
                        self.set_banner("Combat impossible avec cette version du jeu.");
                        return false;
                    }
                    if !self.pvp.block.ensure(system) {
                        send(PVP_CANCEL, vec![WHY_ERROR]);
                        self.set_banner("Combat impossible : mémoire du jeu insuffisante.");
                        return false;
                    }
                    s.i_am_ready = true;
                    send(PVP_READY, Vec::new());
                }
                self.set_banner(format!("Combat contre {} : préparation…", s.nick));
                if !(s.i_am_ready && s.peer_ready && free) {
                    return true;
                }
                let Some(team) = self.last_sample.as_ref().and_then(|w| w.team_ptr) else { return true };
                let Some(gm) = read_u32(&mut system.memory, GM_SLOT).filter(|&p| is_heap_ptr(p)) else { return true };
                let base = self.pvp.block.base;
                s.snapshot = snapshot_party(&mut system.memory, team);
                self.pvp.block.clear(&mut system.memory, s.index);
                // the game only tests this handle against null and passes it to the routines we replace
                let args = [gm, base, s.index, COMM_WIRELESS, base + MB_SITUATION];
                for (i, a) in args.iter().enumerate() {
                    wr32(&mut system.memory, base + MB_ARGS + i as u32 * 4, *a);
                }
                if self.pvp.caller.start(system, base + G_START_BATTLE, [base + MB_ARGS, 0, 0, 0]) {
                    dbg(|| format!("starting: index {} block {base:08X} team of {}", s.index, s.snapshot.len()));
                    s.phase = Phase::Calling(system.frames);
                }
            }
            Phase::Calling(started) => {
                let done = self.pvp.caller.poll(system);
                if done.is_none() && system.frames.saturating_sub(started) <= CALL_TIMEOUT_FRAMES {
                    return true;
                }
                let ev = done.flatten().filter(|&e| is_heap_ptr(e) && read_u32(&mut system.memory, e) == Some(VTABLE_BATTLE_CALL));
                let Some(ev) = ev else {
                    send(PVP_CANCEL, vec![WHY_ERROR]);
                    self.set_banner("Combat impossible : le jeu n'a pas créé le combat.");
                    return false;
                };
                dbg(|| format!("battle event {ev:08X} queued"));
                s.event = ev;
                s.phase = Phase::Loading;
                s.since = Instant::now();
                wr32(&mut system.memory, self.pvp.block.base + MB_LINKED, 1);
                self.set_banner(format!("Combat contre {} !", s.nick));
            }
            Phase::Loading => {
                self.pvp_pump(s, system, room);
                if battle_module_active(&mut system.memory) {
                    match patch_veneers(&mut system.memory, system.kernel.program_id, self.pvp.block.base) {
                        Ok(()) => {
                            dbg(|| format!("DllBattle linked after {} ms (frame {})", s.since.elapsed().as_millis(), system.frames));
                            s.phase = Phase::Fighting;
                            s.since = Instant::now();
                            s.last_heard = Instant::now();
                        }
                        // the module may still be relocating: retried next frame
                        Err(why) => {
                            if s.broken.is_none() && s.since.elapsed() > MODULE_TTL {
                                log::warn!("pvp: DllBattle not linked: {why}");
                                s.broken = Some("le combat n'a pas pu être relié");
                                // the friend must not wait for us
                                send(PVP_CANCEL, vec![WHY_ERROR]);
                            }
                            dbg(|| why);
                        }
                    }
                } else if s.since.elapsed() > MODULE_TTL && self.pvp.calm_frames > CALM_FRAMES {
                    send(PVP_CANCEL, vec![WHY_ERROR]);
                    self.set_banner("Le combat n'a pas pu démarrer.");
                    return false;
                }
            }
            Phase::Fighting => {
                self.pvp_pump(s, system, room);
                self.pvp_result(s, &mut system.memory);
                if let Some(why) = s.broken {
                    // the engine only looks at the link between two choices
                    self.set_banner(format!("Combat interrompu : {why}. Choisissez une attaque pour quitter."));
                }
                if !battle_module_active(&mut system.memory) {
                    dbg(|| format!("battle over: {} sent, {} received, {} barriers, broken {:?}", s.counts[0], s.counts[1], s.sync_sent, s.broken));
                    send(PVP_END, Vec::new());
                    s.phase = Phase::Leaving;
                    s.since = Instant::now();
                }
            }
            Phase::Leaving => {
                self.pvp_result(s, &mut system.memory);
                if self.pvp.calm_frames < CALM_FRAMES {
                    return true;
                }
                if s.shared {
                    return false;
                }
                let team = self.last_sample.as_ref().and_then(|w| w.team_ptr);
                let restored = team.and_then(|t| restore_party(&mut system.memory, t, &s.snapshot));
                dbg(|| format!("back on the field, party slots restored: {restored:?}"));
                self.set_banner(match (s.broken, restored) {
                    (_, None) => format!("Combat contre {} terminé. Vérifiez votre équipe.", s.nick),
                    (Some(why), _) => format!("Combat interrompu : {why}. Votre équipe est intacte."),
                    (None, _) => format!("{} Votre équipe est intacte.", outcome_text(s.result, &s.nick)),
                });
                return false;
            }
        }
        true
    }

    /// Follows the result byte while the event exists (it is freed with the event).
    fn pvp_result(&self, s: &mut Session, mem: &mut Memory) {
        if read_u32(mem, s.event) != Some(VTABLE_BATTLE_CALL) {
            return;
        }
        let now = read_u8(mem, s.event + EVENT_SETUP + SETUP_RESULT).filter(|&r| r != RESULT_NONE);
        if now.is_some() && now != s.result {
            dbg(|| format!("result {now:?}"));
            s.result = now;
        }
    }

    /// Moves the messages between the mailbox and the room, watches the link.
    fn pvp_pump(&mut self, s: &mut Session, system: &mut System, room: Option<&Connection>) {
        let block = &self.pvp.block;
        let mem = &mut system.memory;
        let (to, id) = (s.peer, s.id);
        let send = |kind: u8, data: Vec<u8>| {
            if let Some(conn) = room {
                conn.send_coop(CoopEvent::Pvp { to, kind, id, data });
            }
        };
        for (cmd, mask, data) in block.take_sent(mem) {
            dbg(|| format!("tx cmd {cmd} mask {mask:02X} size {} {:02X?}", data.len(), &data[..data.len().min(if cmd > 6 { 600 } else { 0 })]));
            if mask & (1 << (1 - s.index)) != 0 {
                let mut wire = Vec::with_capacity(1 + data.len());
                wire.push(cmd);
                wire.extend_from_slice(&data);
                send(PVP_MSG, wire);
                s.counts[0] += 1;
            }
            // like the console's session, a player also receives what it broadcasts
            if mask & (1 << s.index) != 0 {
                s.inbox.push_back((s.index as u8, cmd, data));
            }
        }
        while let Some((sender, cmd, data)) = s.inbox.front() {
            if !block.deliver(mem, s.rx_seq + 1, *sender, *cmd, data) {
                break;
            }
            dbg(|| format!("rx cmd {cmd} from {sender} size {} {:02X?}", data.len(), &data[..data.len().min(if *cmd > 6 { 80 } else { 0 })]));
            if s.shared && *cmd == CMD_SERVER {
                match data.first() {
                    // the choices of a whole turn (byte 4: 1 = turn, 2 = replacements after a K.O.)
                    Some(0x0A) if data.get(4) == Some(&1) => s.actions = data.clone(),
                    Some(0x08) if data.len() > 8 => s.orders = data.clone(),
                    _ => {}
                }
            }
            s.counts[1] += u32::from(u32::from(*sender) != s.index);
            s.rx_seq += 1;
            s.inbox.pop_front();
        }
        let mine = read_u32(mem, block.base + MB_SYNC_MINE).unwrap_or(0);
        if mine != s.sync_sent {
            let id = read_u32(mem, block.base + MB_SYNC_ID).unwrap_or(0);
            dbg(|| format!("my barrier #{mine} id {id}"));
            s.sync_sent = mine;
            send(PVP_SYNC, sync_payload(mine, id));
        }
        // the friend finished normally: nobody will cross our last barriers any more
        let peer_sync = if s.peer_ended.is_some() { u32::MAX } else { s.peer_sync };
        wr32(mem, block.base + MB_SYNC_PEER, peer_sync);

        if s.broken.is_none() {
            s.broken = if s.missing_since.is_some_and(|t| t.elapsed() > LOST_TTL) && s.peer_ended.is_none() {
                Some("connexion perdue avec l'autre joueur")
            } else if s.last_heard.elapsed() > SILENCE_TTL && s.peer_ended.is_none() {
                Some("l'autre joueur ne répond plus")
            } else if s.phase == Phase::Fighting && s.counts[1] == 0 && s.since.elapsed() > FIRST_TTL {
                Some("le combat n'a pas démarré chez l'autre joueur")
            } else if s.peer_ended.is_some_and(|t| t.elapsed() > ENDED_TTL) {
                Some("l'autre joueur a déjà terminé")
            } else if read_u32(mem, block.base + MB_TX_TOO_BIG).unwrap_or(0) != 0 {
                Some("message de combat trop long")
            } else {
                None
            };
        }
        if let Some(why) = s.broken {
            if read_u32(mem, block.base + MB_ERROR) == Some(0) {
                dbg(|| format!("link broken: {why} (tx {:?})", read_u32(mem, block.base + MB_TX_SEQ)));
                wr32(mem, block.base + MB_ERROR, 1);
                send(PVP_CANCEL, vec![WHY_LEFT]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_machines_get_opposite_slots() {
        let (a, b) = ([2, 0, 0, 0, 0, 1], [2, 0, 0, 0, 0, 9]);
        assert_eq!(my_index(&a, &b) + my_index(&b, &a), 1);
    }

    #[test]
    fn results_are_worded_for_the_local_player() {
        assert!(outcome_text(Some(1), "Léa").starts_with("Victoire contre Léa"));
        assert!(outcome_text(Some(3), "Léa").contains("Vous avez abandonné"));
        assert!(outcome_text(Some(4), "Léa").contains("Léa a abandonné"));
        assert_eq!(outcome_text(None, "Léa"), "Combat contre Léa terminé.");
    }

    #[test]
    fn barriers_round_trip_and_garbage_is_refused() {
        assert_eq!(parse_sync(&sync_payload(7, 31)), Some((7, 31)));
        assert_eq!(parse_sync(&[1, 2, 3]), None);
        assert!(!message_ok(&[]));
        assert!(message_ok(&[4]));
        assert!(!message_ok(&vec![0; SLOT_DATA as usize + 2]));
    }

    #[test]
    fn the_mailbox_fits_its_block_and_the_code_its_page() {
        assert!(RX_AT + RX_SLOTS * SLOT_STRIDE <= BLOCK_SIZE);
        // the routines find the block by clearing the low 12 bits of pc
        assert!(CODE_AT as usize + GUEST_CODE.len() * 4 <= TX_AT as usize);
        assert_eq!(RX_AT, 0x3C20, "hard coded in the guest routine");
        assert!(VENEERS.iter().all(|v| v.2 >= CODE_AT && ((v.2 - CODE_AT) / 4) < GUEST_CODE.len() as u32));
    }

    #[test]
    fn the_situation_matches_the_link_battle_of_the_game() {
        let s = link_situation();
        assert_eq!((s[0], s[4], s[7], s[13]), (9, 0x0B, 0x0B, 2));
        assert_eq!(&s[0x10..0x14], &[0xFF, 0xFF, 0, 0]);
    }
}
