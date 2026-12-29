//! BlueOrb Co-op "linktrade": « X vous propose un échange ! » → [Accepter] → both players are teleported to a Pokémon
//! Centre both can already reach in their own game (otherwise they stay where they are), the game's own LINK TRADE runs there (choice in the party or the boxes, confirmation, animation, evolution,
//! synchronised save), then everybody goes back where they were. (BLUEORB_LINKTRADE_V1)
//!
//! Nothing of the trade is re-implemented. `field::EventPssProclink` is the event behind the PSS trades: it closes the field,
//! runs `DllTradelist` (choice + confirmation), `DllTradeDemo` (animation), `DllShinkaDemo` (evolution), then the list again,
//! which writes the received Pokémon and saves both games together. Here
//!
//! 1. both machines agree through the room (HELLO / READY + trainer card), walk through `WarpDriver` to the meeting place;
//! 2. a guest stub (`G_START_TRADE`) builds the event with a private vtable: its update routine skips the steps that need
//!    the console network, everything else is the native code;
//! 3. the ~12 network veneers of `DllTradelist` are pointed at small guest routines working on a mailbox (private RWX block),
//!    which the host links to the room (`CoopEvent::LinkTrade`);
//! 4. the synchronised save (write the inactive copy, barrier, make it active) keeps the game's own functions, only the
//!    barriers are ours: a small two-phase commit decided by player 0. Until the second half is ordered, the trade can be
//!    undone: the whole save image, the party and the save file are put back. (The emulator's save archive has no inactive
//!    copy: the first half already writes the real file, hence our own copy of it.)
//! 5. a crash between "my copy is written" and the decision leaves one player in doubt: a note on disk, the question asked
//!    to the friend at the next meeting in a room (LT_ASK / LT_ANSWER), and the swap is finished if the friend committed.
//!
//! Details, addresses and the remaining risk window: `docs/internals/trade-functions.md`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use zakuro_core::memory::{Memory, MemoryState, Permission};
use zakuro_core::room::{Connection, CoopEvent, Mac};
use zakuro_core::System;

use super::pk6;
use super::social::{slot_ptrs_pub, write_mon};
use super::warp::{event_active, exe, GuestCaller, WarpTarget};
use super::{is_heap_ptr, read_u32, read_u8, CoopRuntime};

// ───────────────────────────── guest side ─────────────────────────────

/// Guest routines (ARM), position-independent: they find the block by clearing the low 12 bits of pc.
/// Source: docs/internals/tools/trade_blob.py
const GUEST_CODE: [u32; 303] = [
    0xE92D_41F0, 0xE1A0_4000, 0xE594_5000, 0xE595_6018, 0xE1A0_0006, 0xE59F_C0AC, 0xE12F_FF3C, 0xE1A0_8000,
    0xE1A0_1000, 0xE3A0_0EAD, 0xE59F_C09C, 0xE12F_FF3C, 0xE350_0000, 0x0A00_0022, 0xE1A0_1008, 0xE59F_C08C,
    0xE12F_FF3C, 0xE1A0_7000, 0xE1A0_1008, 0xE3A0_0D06, 0xE59F_C074, 0xE12F_FF3C, 0xE350_0000, 0x0A00_0018,
    0xE59F_C06C, 0xE12F_FF3C, 0xE594_1008, 0xE221_1001, 0xE087_1101, 0xE281_1C0A, 0xE581_003C, 0xE594_100C,
    0xE59F_C050, 0xE12F_FF3C, 0xE1A0_000F, 0xE1A0_0620, 0xE1A0_0600, 0xE280_00C0, 0xE587_0000, 0xE3A0_0001,
    0xE5C7_0021, 0xE5C7_0031, 0xE594_0004, 0xE587_0134, 0xE1A0_1007, 0xE1A0_0006, 0xE59F_C01C, 0xE12F_FF3C,
    0xE1A0_0007, 0xE8BD_81F0, 0x0012_BB54, 0x0012_3480, 0x003E_489C, 0x0046_5098, 0x0046_4924, 0x0010_8CB0,
    0xE3A0_C001, 0xE5C0_C031, 0xE590_202C, 0xE352_0004, 0x3A00_001C, 0xE352_0018, 0x2A00_0008, 0xE3A0_2018,
    0xE3A0_3001, 0xE5C0_3021, 0xE580_202C, 0xE92D_4007, 0xE591_101C, 0xE59F_C054, 0xE12F_FF3C, 0xE8BD_4007,
    0xE3A0_C000, 0xE5C0_C099, 0xE5D0_3021, 0xE352_0018, 0x1A00_0006, 0xE353_0001, 0x0A00_000A, 0xE353_0004,
    0x0A00_0008, 0xE353_0005, 0x0A00_0006, 0xEA00_0003, 0xE352_001B, 0x3A00_0003, 0xE352_002F, 0x2A00_0001,
    0xE3A0_2003, 0xE580_202C, 0xE59F_C004, 0xE12F_FF1C, 0x003E_0E24, 0x003E_27D0, 0xE1A0_C00F, 0xE1A0_C62C,
    0xE1A0_C60C, 0xE28C_C0F0, 0xE580_C000, 0xE12F_FF1E, 0xE59F_C004, 0xE12F_FF1C, 0xE12F_FF1E, 0x002F_F8C0,
    0xE92D_41F0, 0xE1A0_400F, 0xE1A0_4624, 0xE1A0_4604, 0xE59F_52DC, 0xE084_5005, 0xE3A0_8004, 0xE595_6000,
    0xE356_0000, 0x0A00_0004, 0xE59F_62C8, 0xE085_5006, 0xE258_8001, 0x1AFF_FFF8, 0xEA00_0013, 0xE352_0B01,
    0x8A00_000E, 0xE1C5_20B8, 0xE5C5_300A, 0xE594_6020, 0xE286_6001, 0xE584_6020, 0xE585_6004, 0xE285_7010,
    0xE252_2001, 0x54D1_8001, 0x54C7_8001, 0x5AFF_FFFB, 0xE3A0_6001, 0xE585_6000, 0xE3A0_0001, 0xE8BD_81F0,
    0xE594_6024, 0xE286_6001, 0xE584_6024, 0xE3A0_0000, 0xE8BD_81F0, 0xE92D_41FF, 0xE1A0_400F, 0xE1A0_4624,
    0xE1A0_4604, 0xE59F_5250, 0xE084_5005, 0xE3A0_6000, 0xE3E0_7000, 0xE3A0_8008, 0xE595_0000, 0xE350_0001,
    0x1A00_0004, 0xE595_0004, 0xE150_0007, 0x2A00_0001, 0xE1A0_7000, 0xE1A0_6005, 0xE59F_0218, 0xE085_5000,
    0xE258_8001, 0x1AFF_FFF3, 0xE356_0000, 0x0A00_0018, 0xE59D_0004, 0xE5D6_100B, 0xE580_1000, 0xE5D6_200A,
    0xE59D_0028, 0xE350_0000, 0x15C0_2000, 0xE1D6_30B8, 0xE59D_002C, 0xE350_0000, 0x11C0_30B0, 0xE59D_100C,
    0xE153_0001, 0x81A0_3001, 0xE59D_1008, 0xE286_2010, 0xE253_3001, 0x54D2_0001, 0x54C1_0001, 0x5AFF_FFFB,
    0xE3A0_0000, 0xE586_0000, 0xE3A0_0001, 0xE28D_D010, 0xE8BD_81F0, 0xE3A0_0000, 0xE28D_D010, 0xE8BD_81F0,
    0xE1A0_C00F, 0xE1A0_C62C, 0xE1A0_C60C, 0xE59C_0010, 0xE12F_FF1E, 0xE1A0_C00F, 0xE1A0_C62C, 0xE1A0_C60C,
    0xE59C_0014, 0xE12F_FF1E, 0xE1A0_C00F, 0xE1A0_C62C, 0xE1A0_C60C, 0xE59C_0018, 0xE12F_FF1E, 0xE3A0_0000,
    0xE12F_FF1E, 0xE92D_40F8, 0xE1A0_400F, 0xE1A0_4624, 0xE1A0_4604, 0xE1A0_5000, 0xE595_6000, 0xE594_101C,
    0xE594_2028, 0xE351_0000, 0x0A00_000B, 0xE351_0001, 0x0A00_000C, 0xE351_0002, 0x0A00_001D, 0xE351_0003,
    0x0A00_0026, 0xE351_0004, 0x0A00_0035, 0xE351_0005, 0x0A00_003D, 0xE3A0_0000, 0xE8BD_80F8, 0xE3A0_1001,
    0xE584_101C, 0xEAFF_FFFA, 0xE352_0003, 0x0A00_002A, 0xE352_0001, 0x1AFF_FFF6, 0xE596_7018, 0xE1A0_0007,
    0xE59F_C0D8, 0xE12F_FF3C, 0xE596_1000, 0xE281_1EEB, 0xE1A0_0007, 0xE59F_C0C8, 0xE12F_FF3C, 0xE595_1014,
    0xE1A0_0006, 0xE59F_C0BC, 0xE12F_FF3C, 0xE3A0_1002, 0xEAFF_FFEA, 0xE1A0_100D, 0xE1A0_0006, 0xE59F_C0A8,
    0xE12F_FF3C, 0xE350_0000, 0x0AFF_FFE1, 0xE5DD_0000, 0xE350_0000, 0x03A0_1003, 0x13A0_1007, 0xEAFF_FFDF,
    0xE352_0003, 0x0A00_0007, 0xE352_0002, 0x1AFF_FFD8, 0xE595_1014, 0xE1A0_0006, 0xE59F_C070, 0xE12F_FF3C,
    0xE3A0_1004, 0xEAFF_FFD5, 0xE3A0_0000, 0xE5C6_0204, 0xE596_0000, 0xE59F_C058, 0xE12F_FF3C, 0xE3A0_1006,
    0xEAFF_FFCE, 0xE1A0_100D, 0xE1A0_0006, 0xE59F_C044, 0xE12F_FF3C, 0xE350_0000, 0x0AFF_FFC5, 0xE5DD_0000,
    0xE584_002C, 0xE3A0_1005, 0xE584_101C, 0xE3A0_0001, 0xE8BD_80F8, 0x0000_0800, 0x0000_0410, 0x0000_1840,
    0x0046_5230, 0x0046_511C, 0x001E_7554, 0x001E_74E4, 0x0045_D70C, 0x0011_5CCC, 0x001E_72D8,
];
const G_START_TRADE: u32 = 0x100;
const G_UPDATE: u32 = 0x1E0;
const G_GAME_CTOR: u32 = 0x278;
const G_GAME_FREE: u32 = 0x290;
const G_NOTHING: u32 = 0x298;
const G_SEND_ALL: u32 = 0x2A0;
const G_RECV_ANY: u32 = 0x334;
const G_LINKED: u32 = 0x400;
const G_NET_ERROR: u32 = 0x414;
const G_MY_INDEX: u32 = 0x428;
const G_ZERO: u32 = 0x43C;
const G_SAVE_POLL: u32 = 0x444;

const BLOCK_SIZE: u32 = 0x4000;
const CODE_AT: u32 = 0x100;
// mailbox words (block offsets)
const MB_LINKED: u32 = 0x10;
const MB_ERROR: u32 = 0x14;
const MB_INDEX: u32 = 0x18;
/// progress of the synchronised save, see `SAVE_*`
const MB_SAVE_STATE: u32 = 0x1C;
const MB_TX_TOO_BIG: u32 = 0x24;
/// what the host allows: 1 = first half, 2 = second half, 3 = give up
const MB_SAVE_GO: u32 = 0x28;
const MB_SAVE_ERROR: u32 = 0x2C;
/// arguments of `G_START_TRADE`
const MB_ARGS: u32 = 0x80;
/// private copy of the vtable of `EventPssProclink`
const VTABLE_AT: u32 = 0xC0;
/// vtable of our stand-in for `NetGame`
const GAME_VTABLE_AT: u32 = 0xF0;
// message slots: { state u32, sequence u32, size u16, command u8, sender u8, pad } + data
const SLOT_HEADER: u32 = 0x10;
const SLOT_DATA: u32 = 0x400;
const SLOT_STRIDE: u32 = SLOT_HEADER + SLOT_DATA;
const TX_AT: u32 = 0x800;
const TX_SLOTS: u32 = 4;
const RX_AT: u32 = TX_AT + TX_SLOTS * SLOT_STRIDE;
const RX_SLOTS: u32 = 8;
/// stand-in for the PSS session object of the event (all zero = "no session"), and its vtable
const SESSION_AT: u32 = 0x3900;
const SESSION_VTABLE_AT: u32 = 0x3AC0;
/// trainer card of the friend
const CARD_AT: u32 = 0x3B00;
const CARD_SIZE: usize = 0x170;

// MB_SAVE_STATE
const SAVE_IDLE: u32 = 0;
/// the received Pokémon is in the party / box (in memory), nothing saved yet
const SAVE_READY: u32 = 1;
/// the inactive copy of the save is written
const SAVE_WRITTEN: u32 = 3;
const SAVE_DONE: u32 = 5;
const SAVE_DROPPED: u32 = 6;
const SAVE_FAILED: u32 = 7;
const GO_WRITE: u32 = 1;
const GO_COMMIT: u32 = 2;
const GO_DROP: u32 = 3;

/// where the modules are loaded
const MODULE: u32 = 0x006F_3000;
/// `ldr pc, [pc, #-4]`
const VENEER: u32 = 0xE51F_F004;
/// network veneers of DllTradelist: (module offset, exe function it must point at, our routine)
const VENEERS: [(u32, u32, u32); 14] = [
    (0x0190, 0x0042_C5C8, G_LINKED),    // is the session up
    (0x01A8, 0x0042_CA30, G_SEND_ALL),
    (0x01B8, 0x0042_C88C, G_RECV_ANY),
    (0x01C0, 0x0042_D040, G_MY_INDEX),
    (0x0200, 0x0042_D2F8, G_GAME_CTOR), // NetGame::NetGame
    (0x0208, 0x0042_C1FC, G_ZERO),      // enter the session
    (0x0218, 0x0042_D020, G_ZERO),      // leave it
    (0x0360, 0x0044_B218, G_SAVE_POLL), // synchronised save, one step
    (0x0378, 0x0042_157C, G_ZERO),      // "do not disconnect now"
    (0x0548, 0x0042_131C, G_ZERO),      // console network error
    (0x0550, 0x0012_C7DC, G_NET_ERROR),
    (0x0558, 0x0042_12FC, G_ZERO),      // error seen
    (0x0820, 0x0042_18AC, G_ZERO),      // send queue full
    (0x0370, 0x0013_9650, 0),           // network manager getter: only a signature, not changed
];

const GM_SLOT: u32 = 0x0062_F7C4;
const VTABLE_PROCLINK: u32 = 0x005D_EF54;
/// `EventPssProclink::update`, slot of the vtable we replace
const UPDATE_SLOT: u32 = 4;
const FN_UPDATE: u32 = 0x003E_27D0;
/// the console's "who am I in the session": `[0x617970+0x50]` is looked up in the 4 ids at 0x686F10
const LOCAL_ID: u32 = 0x0061_79C0;
const SESSION_IDS: u32 = 0x0068_6F10;
const FAKE_ID: u32 = 0x424F;
/// first words of the exe functions used, checked before the first call (another version of the game = a clean refusal)
const SIGNATURES: [(u32, u32); 7] = [
    (0x0010_8CB0, 0xE590_2000), // EventManager::Call
    (0x0012_3480, 0xE92D_4070), // operator new
    (0x003E_489C, 0xE92D_41F0), // EventPssProclink::EventPssProclink
    (0x003E_27D0, 0xE92D_4FF0), // EventPssProclink::update
    (0x0046_5098, 0xE92D_4010), // MyStatus::MyStatus
    (0x001E_7554, 0xE92D_4010), // save, first half
    (0x0045_D70C, 0xE92D_4010), // save, second half
];
// fields of the event
const EV_SUB: u32 = 0x21;
const EV_STEP: u32 = 0x2C;
/// result of the trade list: 0/1 cancelled, 2 traded, 5 network, 6 timeout
const EV_RESULT: u32 = 0x94;
/// the first step of the way back to the field
const STEP_CLOSING: u32 = 3;
/// the save image: `*DataManager`, its MyStatus and its party
const SAVE_IMAGE: u32 = 0x76000;
const SAVE_MYSTATUS: u32 = 0x129A0;
const DM_SAVE: u32 = 0x00;
const DM_TEAM: u32 = 0x14;
const DM_PLAYTIME: u32 = 0x18;

// commands of DllTradelist we look at (the others only pass)
/// a chosen Pokémon: 0x104 bytes, party format
const CMD_POKEMON: u8 = 1;
/// answer of the last check: 1 = trade
const CMD_VERDICT: u8 = 10;
const POKEMON_SIZE: usize = pk6::CORE_SIZE + pk6::EXTRA_SIZE;

// ───────────────────────────── tunables ─────────────────────────────

/// both machines must be ready within this time after « Accepter »
const READY_TTL: Duration = Duration::from_secs(20);
/// ... and at the meeting place within this one
const MEET_TTL: Duration = Duration::from_secs(45);
/// the trade list must be there this long after the event was queued
const MODULE_TTL: Duration = Duration::from_secs(30);
/// the friend left the room / stopped answering
const LOST_TTL: Duration = Duration::from_secs(2);
const SILENCE_TTL: Duration = Duration::from_secs(20);
/// the friend's scene is over but ours still runs
const ENDED_TTL: Duration = Duration::from_secs(15);
const PING_EVERY: Duration = Duration::from_secs(1);
const ASK_EVERY: Duration = Duration::from_secs(5);
const CALL_TIMEOUT_FRAMES: u64 = 600;
/// frames without a menu / dialogue / event before something may start
const CALM_FRAMES: u32 = 20;
/// the way back is tried this many times
const RETURN_TRIES: u32 = 3;

/// Meeting places, in order of preference (at most 8): zone, one spot per player. A place is used only when BOTH players
/// may go there (`trade_places`); without any, the scene runs where they stand, it does not need them side by side.
const MEETING: [(u16, [[f32; 3]; 2]); 1] = [
    // Pokémon Centre of Slateport, verified in game
    (265, [[333.0, 2.0, 387.0], [369.0, 2.0, 387.0]]),
];
/// model of the player on foot (girl, boy): a teleport must not take away the bike or the surf Pokémon
const ON_FOOT: [u16; 2] = [0xAB, 0xAC];

// CoopEvent::LinkTrade kinds
const LT_HELLO: u8 = 0;
/// free to start: data = trainer card, then one byte: the meeting places this player may use (bit = index in `MEETING`)
const LT_READY: u8 = 1;
const LT_CANCEL: u8 = 2;
/// one message of the trade list: data = [command, payload...]
const LT_MSG: u8 = 3;
/// at the meeting place
const LT_THERE: u8 = 4;
/// synchronised save: data = [trade number, step]
const LT_SAVE: u8 = 5;
const LT_END: u8 = 6;
const LT_PING: u8 = 7;
/// "did you save this trade?": id = the session, data = [trade number]; outside any session
const LT_ASK: u8 = 8;
/// data = [trade number, 1 = saved]
const LT_ANSWER: u8 = 9;
// cancel reasons (data[0])
const WHY_BUSY: u8 = 0;
const WHY_LEFT: u8 = 1;
const WHY_ERROR: u8 = 2;
// steps of LT_SAVE
const S_READY: u8 = 1;
const S_WRITTEN: u8 = 2;
const S_COMMIT: u8 = 3;
const S_DROP: u8 = 4;

// ───────────────────────────── pure helpers (unit-tested) ─────────────────────────────

/// Slot of this machine in the trade: both must compute opposite answers.
fn my_index(me: &Mac, peer: &Mac) -> u32 {
    u32::from(me > peer)
}

/// Order for the guest at one point of the synchronised save.
///
/// Player 0 decides: it commits once the friend says its copy is written, and tells it. Player 1 only commits on that word.
/// `lost` = the link is gone; it never cancels an order already given.
fn save_order(index: u32, state: u32, go: u32, peer: PeerSave, lost: bool) -> u32 {
    match (state, go) {
        (SAVE_READY, 0) if peer.dropped || lost => GO_DROP,
        (SAVE_READY, 0) if peer.ready => GO_WRITE,
        (SAVE_FAILED, _) => GO_DROP,
        (SAVE_WRITTEN, GO_WRITE) => {
            // a commit that arrived counts even when the friend left right after
            if index == 1 && peer.commit {
                GO_COMMIT
            } else if peer.dropped || lost {
                GO_DROP
            } else if index == 0 && peer.written {
                GO_COMMIT
            } else {
                go
            }
        }
        _ => go,
    }
}

/// How the friend stands in the current synchronised save.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct PeerSave {
    ready: bool,
    written: bool,
    commit: bool,
    dropped: bool,
}

impl PeerSave {
    fn note(&mut self, step: u8) {
        match step {
            S_READY => self.ready = true,
            S_WRITTEN => self.written = true,
            S_COMMIT => self.commit = true,
            S_DROP => self.dropped = true,
            _ => {}
        }
    }
}

/// The first meeting place open to both.
fn common_place(mine: u8, theirs: u8) -> Option<usize> {
    (0..MEETING.len()).find(|i| mine & theirs & (1 << i) != 0)
}

fn message_ok(data: &[u8]) -> bool {
    !data.is_empty() && data.len() <= 1 + SLOT_DATA as usize
}

fn near(a: [f32; 3], b: [f32; 3], within: f32) -> bool {
    (a[0] - b[0]).hypot(a[2] - b[2]) <= within
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

/// Where a player must go back to; also written to disk, see `note_return`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Origin {
    zone: u16,
    pos: [f32; 3],
    dir: u16,
}

impl Origin {
    fn to_line(self, stamp: u32) -> String {
        format!("{stamp} {} {} {} {} {}", self.zone, self.pos[0], self.pos[1], self.pos[2], self.dir)
    }

    /// (origin, stamp of the save it belongs to)
    fn from_line(line: &str) -> Option<(Origin, u32)> {
        let w: Vec<&str> = line.split_whitespace().collect();
        let [stamp, zone, x, y, z, dir] = w[..] else { return None };
        let pos = [x.parse().ok()?, y.parse().ok()?, z.parse().ok()?];
        let o = Origin { zone: zone.parse().ok()?, pos, dir: dir.parse().ok()? };
        (pos.iter().all(|v: &f32| v.is_finite()) && (1..536).contains(&o.zone)).then_some((o, stamp.parse().ok()?))
    }
}

// ───────────────────────────── state ─────────────────────────────

/// Everything a trade can change in the memory of the game.
#[derive(Clone, Default)]
struct Snapshot {
    image: Vec<u8>,
    /// (slot, core, extra) as stored
    party: Vec<(u8, Vec<u8>, Vec<u8>)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// waiting for both fields to be free
    Agreeing,
    /// on the way to the meeting place (`true` once the map change was asked)
    Going(bool),
    /// there, waiting for the friend
    Meeting,
    /// the guest stub runs (frame it started)
    Calling(u64),
    /// the event runs
    Trading,
    /// the event is gone, waiting for the field
    Leaving,
    /// on the way back (tries)
    Returning(u32),
}

struct Session {
    peer: Mac,
    nick: String,
    /// session number: the id of the request both players know
    id: u32,
    index: u32,
    phase: Phase,
    since: Instant,
    i_am_ready: bool,
    peer_card: Option<Vec<u8>>,
    /// meeting places open here, and the one agreed
    places: u8,
    place: Option<usize>,
    peer_there: bool,
    origin: Option<Origin>,
    /// messages for the game that did not fit in the mailbox yet: (sender, command, payload)
    inbox: VecDeque<(u8, u8, Vec<u8>)>,
    rx_seq: u32,
    last_heard: Instant,
    last_ping: Instant,
    missing_since: Option<Instant>,
    peer_ended: Option<Instant>,
    /// why the game was told the link is lost
    broken: Option<String>,
    event: u32,
    /// the trade list was linked at least once
    linked: bool,
    before: Snapshot,
    /// the save file as it was before the current synchronised save
    backup: Option<Vec<u8>>,
    /// last Pokémon shown by each player (0 = here), and their verdicts
    shown: [Option<Vec<u8>>; 2],
    verdict: [bool; 2],
    /// both said yes, not saved yet
    decided: bool,
    /// number of the current trade in this session, and progress of its save
    round: u8,
    save_state: u32,
    peer_save: PeerSave,
    /// steps of the friend for the next round
    peer_next: Vec<(u8, u8)>,
    done: u32,
    undone: bool,
    result: u16,
}

/// The private guest block: code and mailbox.
#[derive(Default)]
struct Block {
    base: u32,
}

#[derive(Default)]
pub(crate) struct LinkTradeState {
    session: Option<Session>,
    block: Block,
    caller: GuestCaller,
    /// what arrived before the session was opened here
    early: Vec<(Mac, u32, u8, Vec<u8>, Instant)>,
    outbox: Vec<CoopEvent>,
    calm_frames: u32,
    /// the save just loaded was checked for an unfinished way back
    checked_return: bool,
    resume: Option<(Origin, u32)>,
    /// trades to finish, same content as the note on disk
    doubts: Vec<Doubt>,
    last_ask: Option<Instant>,
    last_check: Option<Instant>,
    /// switch: `true` = the old trade window of the mod (kept in coop_social.rs) instead of the game's own scene
    pub window: bool,
}

impl LinkTradeState {
    pub fn reset_game(&mut self) {
        let outbox = self
            .session
            .as_ref()
            .map(|s| vec![CoopEvent::LinkTrade { to: s.peer, kind: LT_CANCEL, id: s.id, data: vec![WHY_LEFT] }])
            .unwrap_or_default();
        *self = LinkTradeState { outbox, window: self.window, ..LinkTradeState::default() };
    }

    /// a trade session runs: the other co-op logic (follow the leader, battles) must stay out
    pub fn active(&self) -> bool {
        self.session.is_some() || self.resume.is_some()
    }
}

/// Why a trade cannot start right now: a short message for the player.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TradeRefusal(pub String);

fn dbg(msg: impl FnOnce() -> String) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    if *ON.get_or_init(|| std::env::var_os("BLUEORB_TRADE_DEBUG").is_some()) {
        let msg = msg();
        if let Ok(mut last) = LAST.lock() {
            if *last != msg {
                log::info!("linktrade: {msg}");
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

fn read_vec(mem: &mut Memory, a: u32, len: usize) -> Option<Vec<u8>> {
    if !mem.is_readable(a, len as u32) {
        return None;
    }
    let mut v = vec![0u8; len];
    mem.read_bytes(a, &mut v);
    Some(v)
}

fn data_manager(mem: &mut Memory) -> Option<u32> {
    let gm = read_u32(mem, GM_SLOT).filter(|&p| is_heap_ptr(p))?;
    read_u32(mem, gm + 0x1C).filter(|&p| is_heap_ptr(p))
}

fn save_image(mem: &mut Memory) -> Option<u32> {
    let dm = data_manager(mem)?;
    read_u32(mem, dm + DM_SAVE).filter(|&p| is_heap_ptr(p))
}

/// "last saved" date of the play time block: identifies a save among the saves of a player
fn save_stamp(mem: &mut Memory) -> Option<u32> {
    let dm = data_manager(mem)?;
    let t = read_u32(mem, dm + DM_PLAYTIME).filter(|&p| is_heap_ptr(p))?;
    read_u32(mem, t + 8)
}

impl Snapshot {
    fn take(mem: &mut Memory) -> Option<Snapshot> {
        let dm = data_manager(mem)?;
        let save = save_image(mem)?;
        let image = read_vec(mem, save, SAVE_IMAGE as usize)?;
        let team = read_u32(mem, dm + DM_TEAM).filter(|&p| is_heap_ptr(p))?;
        let count = read_u8(mem, team + 0x18).unwrap_or(0).min(6);
        let mut party = Vec::new();
        for slot in 0..count {
            let (core, extra) = slot_ptrs_pub(mem, team, slot)?;
            party.push((slot, read_vec(mem, core, pk6::CORE_SIZE)?, read_vec(mem, extra, pk6::EXTRA_SIZE)?));
        }
        (!party.is_empty()).then_some(Snapshot { image, party })
    }

    /// Puts everything back. `false` = nothing was written.
    fn restore(&self, mem: &mut Memory) -> bool {
        let (Some(dm), Some(save)) = (data_manager(mem), save_image(mem)) else { return false };
        let Some(team) = read_u32(mem, dm + DM_TEAM).filter(|&p| is_heap_ptr(p)) else { return false };
        if self.party.is_empty() || read_u8(mem, team + 0x18) != Some(self.party.len() as u8) || !mem.is_writable(save, SAVE_IMAGE) {
            return false;
        }
        let mut at = Vec::new();
        for (slot, _, _) in &self.party {
            let Some(p) = slot_ptrs_pub(mem, team, *slot) else { return false };
            at.push(p);
        }
        mem.write_bytes(save, &self.image);
        for ((_, core, extra), (c, e)) in self.party.iter().zip(at) {
            mem.write_bytes(c, core);
            mem.write_bytes(e, extra);
        }
        true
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

    /// empties the mailbox and builds the tables for a new trade
    fn prepare(&self, mem: &mut Memory, gm: u32, index: u32, card: &[u8]) {
        let b = self.base;
        for off in (0..CODE_AT).step_by(4).chain((SESSION_AT..CARD_AT).step_by(4)) {
            wr32(mem, b + off, 0);
        }
        for i in 0..TX_SLOTS + RX_SLOTS {
            wr32(mem, b + TX_AT + i * SLOT_STRIDE, 0);
        }
        wr32(mem, b + MB_INDEX, index);
        wr32(mem, b + MB_LINKED, 1);
        for slot in 0..9 {
            let f = read_u32(mem, VTABLE_PROCLINK + slot * 4).unwrap_or(0);
            wr32(mem, b + VTABLE_AT + slot * 4, if slot == UPDATE_SLOT { b + G_UPDATE } else { f });
        }
        for slot in 0..3 {
            wr32(mem, b + GAME_VTABLE_AT + slot * 4, b + if slot == 1 { G_GAME_FREE } else { G_NOTHING });
            wr32(mem, b + SESSION_VTABLE_AT + slot * 4, b + G_NOTHING);
        }
        wr32(mem, b + SESSION_AT, b + SESSION_VTABLE_AT);
        mem.write_bytes(b + CARD_AT, card);
        for (i, a) in [gm, b + SESSION_AT, index, b + CARD_AT].iter().enumerate() {
            wr32(mem, b + MB_ARGS + i as u32 * 4, *a);
        }
    }

    /// the messages the game queued, oldest first: (command, payload)
    fn take_sent(&self, mem: &mut Memory) -> Vec<(u8, Vec<u8>)> {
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
            out.push((seq, head[2], data));
        }
        out.sort_by_key(|m| m.0);
        out.into_iter().map(|(_, cmd, data)| (cmd, data)).collect()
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

    /// Points the network veneers of a freshly loaded `DllTradelist` at our routines: all of them or none.
    /// The module is loaded again after each animation. `true` = done now.
    fn link_module(&self, mem: &mut Memory, game: u64) -> bool {
        for (off, target, _) in VENEERS {
            let target = exe(game, target);
            if read_u32(mem, MODULE + off) != Some(VENEER) || read_u32(mem, MODULE + off + 4) != Some(target) {
                return false;
            }
        }
        for (off, _, routine) in VENEERS.iter().filter(|v| v.2 != 0) {
            mem.write_bytes(MODULE + off + 4, &(self.base + routine).to_le_bytes());
        }
        true
    }
}

// ───────────────────────────── files ─────────────────────────────

/// The game saves at the meeting place: the way back is kept on disk until the player saves elsewhere, so that a game
/// closed too early still brings the player home the next time.
fn return_file() -> Option<std::path::PathBuf> {
    Some(crate::storage::active_data_dir()?.join("blueorb-trade-return.txt"))
}

fn note_return(origin: Origin, stamp: u32) {
    if let Some(p) = return_file() {
        let _ = std::fs::write(p, origin.to_line(stamp));
    }
}

fn trades_log() -> Option<std::path::PathBuf> {
    Some(crate::storage::active_data_dir()?.join("blueorb-trades.log"))
}

/// Both Pokémon of every decided trade are kept in clear text, whatever happens next.
fn journal(line: &str) {
    use std::io::Write;
    let Some(p) = trades_log() else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{at} {line}");
        let _ = f.sync_data();
    }
}

/// What this machine knows of a trade from its journal: `Some(true)` = saved, `Some(false)` = given up, `None` = unknown.
fn journal_verdict(text: &str, id: u32, round: u8) -> Option<bool> {
    let key = format!("{id:08x}.{round}");
    let has = |word: &str| text.lines().any(|l| l.split_whitespace().skip(1).take(2).eq([word, key.as_str()]));
    has("trade").then(|| has("commit"))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Outcome {
    /// only the friend knows (player 1, copy written, no word yet)
    Ask,
    /// decided: ours must become the friend's Pokémon
    Saved,
    /// given up: the friend's must become ours again
    Dropped,
}

/// A trade whose save was started and not finished: it must end like the friend's.
#[derive(Debug, Clone, PartialEq)]
struct Doubt {
    id: u32,
    round: u8,
    outcome: Outcome,
    /// as sent (core + extra)
    given: Vec<u8>,
    received: Vec<u8>,
    /// done in memory; the note goes away once a loaded save shows it
    applied: bool,
    checked: bool,
}

impl Doubt {
    fn to_line(&self) -> String {
        format!("{:08x} {} {} {} {}", self.id, self.round, self.outcome as u8, hex(&self.given), hex(&self.received))
    }

    fn from_line(line: &str) -> Option<Doubt> {
        let w: Vec<&str> = line.split_whitespace().collect();
        let [id, round, outcome, given, received] = w[..] else { return None };
        let mon = |t: &str| -> Option<Vec<u8>> {
            let v = (0..t.len() / 2).map(|i| u8::from_str_radix(t.get(i * 2..i * 2 + 2)?, 16).ok()).collect::<Option<Vec<u8>>>()?;
            (v.len() == POKEMON_SIZE && plain_mon(&v).is_some()).then_some(v)
        };
        Some(Doubt {
            id: u32::from_str_radix(id, 16).ok()?,
            round: round.parse().ok()?,
            outcome: match outcome {
                "0" => Outcome::Ask,
                "1" => Outcome::Saved,
                "2" => Outcome::Dropped,
                _ => return None,
            },
            given: mon(given)?,
            received: mon(received)?,
            applied: false,
            checked: false,
        })
    }
}

fn doubt_file() -> Option<std::path::PathBuf> {
    Some(crate::storage::active_data_dir()?.join("blueorb-trade-unfinished.txt"))
}

fn write_doubts(list: &[Doubt]) {
    let Some(p) = doubt_file() else { return };
    if list.is_empty() {
        let _ = std::fs::remove_file(p);
        return;
    }
    let text: String = list.iter().map(|d| d.to_line() + "\n").collect();
    let tmp = p.with_extension("tmp");
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        std::io::Write::write_all(&mut f, text.as_bytes())?;
        f.sync_all()
    });
    if written.is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

/// Replaces a file in one go, or in place when it is held open.
fn put_file(path: &std::path::Path, data: &[u8]) -> bool {
    let tmp = path.with_file_name("main.blueorb-tmp");
    (std::fs::write(&tmp, data).is_ok() && std::fs::rename(&tmp, path).is_ok()) || {
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(path, data).is_ok()
    }
}

/// (core, extra) in clear of a Pokémon as sent
fn plain_mon(m: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let (core, extra) = m.split_at_checked(pk6::CORE_SIZE)?;
    let (plain, _) = pk6::to_plain(core)?;
    let extra = &extra[..pk6::EXTRA_SIZE.min(extra.len())];
    let extra = if pk6::extra_is_valid(extra) { extra.to_vec() } else { pk6::crypt_extra(extra, pk6::encryption_constant(&plain)) };
    Some((plain, extra))
}

/// encryption constant, trainer ids and personality: what never changes in a Pokémon
fn identity(plain: &[u8]) -> [&[u8]; 3] {
    [&plain[..4], &plain[0x0C..0x10], &plain[0x18..0x1C]]
}

/// Makes the loaded game match the outcome, in the party or in the boxes. `false` = nothing to replace, it already does.
fn finish_swap(mem: &mut Memory, d: &Doubt) -> Option<bool> {
    let (old, new) = match d.outcome {
        Outcome::Saved => (&d.given, &d.received),
        Outcome::Dropped => (&d.received, &d.given),
        Outcome::Ask => return None,
    };
    let (given, _) = plain_mon(old)?;
    let (received, extra) = plain_mon(new)?;
    let dm = data_manager(mem)?;
    let team = read_u32(mem, dm + DM_TEAM).filter(|&p| is_heap_ptr(p))?;
    for slot in 0..read_u8(mem, team + 0x18)?.min(6) {
        let (core, ex) = slot_ptrs_pub(mem, team, slot)?;
        let Some((plain, storage)) = pk6::to_plain(&read_vec(mem, core, pk6::CORE_SIZE)?) else { continue };
        if identity(&plain) == identity(&given) {
            return Some(write_mon(mem, core, ex, storage, &received, &extra));
        }
    }
    let image = save_image(mem)?;
    let bytes = read_vec(mem, image, SAVE_IMAGE as usize)?;
    for at in (0..bytes.len() - pk6::CORE_SIZE).step_by(4) {
        if bytes[at..at + 4] != given[..4] {
            continue;
        }
        let Some((plain, storage)) = pk6::to_plain(&bytes[at..at + pk6::CORE_SIZE]) else { continue };
        if identity(&plain) == identity(&given) {
            mem.write_bytes(image + at as u32, &pk6::from_plain(&received, storage));
            return Some(true);
        }
    }
    Some(false)
}

// ───────────────────────────── runtime ─────────────────────────────

impl CoopRuntime {
    /// Can a trade start right now? The error is shown to the player.
    pub(super) fn trade_check_free(&self) -> Result<(), TradeRefusal> {
        let busy = |m: &str| Err(TradeRefusal(m.to_owned()));
        let Some(w) = self.last_sample.as_ref() else {
            return busy("Échange impossible : chargez d'abord votre partie.");
        };
        if self.linktrade.active() || self.pvp.active() {
            return busy("Un échange ou un combat entre joueurs est déjà en cours.");
        }
        if w.presence.in_battle {
            return busy("Échange impossible : vous êtes en combat.");
        }
        if !w.in_overworld || w.in_cutscene || w.player_slot.is_none() || self.linktrade.calm_frames < 5 {
            return busy("Échange impossible : fermez le menu ou le dialogue en cours.");
        }
        if self.social.injected.is_some() {
            return busy("Échange impossible : un combat coop se termine.");
        }
        if self.battle2.busy() {
            return busy("Échange impossible : un combat partagé se prépare ou se termine.");
        }
        if self.warp_driver.busy() || self.warp_request.is_some() {
            return busy("Échange impossible pendant une téléportation.");
        }
        if w.team_ptr.is_none() || w.party_count == 0 {
            return busy("Échange impossible : aucun Pokémon dans l'équipe.");
        }
        Ok(())
    }

    /// Opens the session on both sides (when accepting, and when the acceptance arrives). `id` is the request's.
    pub(super) fn trade_open(&mut self, peer: Mac, nick: String, id: u32, conn: &Connection) -> Result<(), TradeRefusal> {
        if let Err(why) = self.trade_check_free() {
            conn.send_coop(CoopEvent::LinkTrade { to: peer, kind: LT_CANCEL, id, data: vec![WHY_BUSY] });
            return Err(why);
        }
        let now = Instant::now();
        let early = std::mem::take(&mut self.linktrade.early);
        let mut early = early.into_iter().filter(|e| e.0 == peer && e.1 == id && e.4.elapsed() < READY_TTL).collect::<Vec<_>>();
        if early.iter().any(|e| e.2 == LT_CANCEL) {
            return Err(TradeRefusal(format!("{nick} n'est pas disponible pour le moment.")));
        }
        let peer_card = early.iter_mut().find(|e| e.2 == LT_READY).map(|e| std::mem::take(&mut e.3)).filter(|c| c.len() == CARD_SIZE + 1);
        self.pending_warp = None;
        self.linktrade.session = Some(Session {
            peer,
            nick,
            id,
            index: my_index(&conn.mac(), &peer),
            phase: Phase::Agreeing,
            since: now,
            i_am_ready: false,
            peer_card,
            places: 0,
            place: None,
            peer_there: false,
            origin: None,
            inbox: VecDeque::new(),
            rx_seq: 0,
            last_heard: now,
            last_ping: now,
            missing_since: None,
            peer_ended: None,
            broken: None,
            event: 0,
            linked: false,
            before: Snapshot::default(),
            backup: None,
            shown: [None, None],
            verdict: [false; 2],
            decided: false,
            round: 0,
            save_state: SAVE_IDLE,
            peer_save: PeerSave::default(),
            peer_next: Vec::new(),
            done: 0,
            undone: false,
            result: 0,
        });
        conn.send_coop(CoopEvent::LinkTrade { to: peer, kind: LT_HELLO, id, data: Vec::new() });
        Ok(())
    }

    /// Handles a `CoopEvent::LinkTrade` from the room.
    pub(super) fn trade_event(&mut self, from: Mac, ev: CoopEvent, conn: &Connection) {
        let CoopEvent::LinkTrade { to, kind, id, data } = ev else { return };
        if to != conn.mac() {
            return;
        }
        match (kind, &data[..]) {
            (LT_ASK, &[round]) => {
                // not while this very trade is still being decided here
                if self.linktrade.session.as_ref().is_none_or(|s| s.id != id) {
                    let text = trades_log().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
                    if let Some(yes) = journal_verdict(&text, id, round) {
                        conn.send_coop(CoopEvent::LinkTrade { to: from, kind: LT_ANSWER, id, data: vec![round, u8::from(yes)] });
                    }
                }
                return;
            }
            (LT_ANSWER, &[round, yes]) => {
                let list = &mut self.linktrade.doubts;
                if let Some(i) = list.iter().position(|d| d.id == id && d.round == round && d.outcome == Outcome::Ask) {
                    journal(&format!("answer {id:08x}.{round} {yes}"));
                    list[i].outcome = if yes == 1 { Outcome::Saved } else { Outcome::Dropped };
                    write_doubts(list);
                }
                return;
            }
            _ => {}
        }
        let Some(s) = self.linktrade.session.as_mut().filter(|s| s.peer == from && s.id == id) else {
            if matches!(kind, LT_READY | LT_CANCEL) {
                self.linktrade.early.retain(|e| e.4.elapsed() < READY_TTL);
                self.linktrade.early.push((from, id, kind, data, Instant::now()));
            }
            return;
        };
        s.last_heard = Instant::now();
        match kind {
            LT_READY if data.len() == CARD_SIZE + 1 => s.peer_card = Some(data),
            LT_THERE => s.peer_there = true,
            LT_MSG if message_ok(&data) => {
                let (cmd, body) = (data[0], data[1..].to_vec());
                s.watch(1, cmd, &body);
                s.inbox.push_back((1 - s.index as u8, cmd, body));
            }
            LT_SAVE if data.len() == 2 => {
                dbg(|| format!("peer save round {} step {}", data[0], data[1]));
                if data[0] == s.round {
                    s.peer_save.note(data[1]);
                } else {
                    s.peer_next.push((data[0], data[1]));
                }
            }
            LT_END => s.peer_ended = Some(Instant::now()),
            LT_CANCEL if s.broken.is_none() => {
                let nick = &s.nick;
                s.broken = Some(match data.first() {
                    Some(&WHY_BUSY) => format!("{nick} n'est pas disponible"),
                    Some(&WHY_ERROR) => format!("le jeu de {nick} n'a pas pu lancer l'échange"),
                    _ => format!("{nick} a quitté l'échange"),
                });
            }
            _ => {}
        }
    }

    /// Called every frame right after `sample_game`: needs the whole `System` (guest calls, module memory).
    pub fn drive_trade(&mut self, system: &mut System, room: Option<&Connection>) {
        let queued = std::mem::take(&mut self.linktrade.outbox);
        if let Some(conn) = room {
            for ev in queued {
                conn.send_coop(ev);
            }
        }
        // (during the intro the save is already in memory, "Continue" loads it again: a party in the sample means in game)
        let calm = self.last_sample.as_ref().is_some_and(|w| w.party_count > 0 && w.team_ptr.is_some() && w.in_overworld && !w.in_cutscene && !w.presence.in_battle && w.player_slot.is_some())
            && !event_active(system);
        self.linktrade.calm_frames = if calm { self.linktrade.calm_frames.saturating_add(1) } else { 0 };
        self.trade_resume(system);
        self.trade_settle(system, room);

        let Some(mut s) = self.linktrade.session.take() else { return };
        // a follow-the-leader warp must not cross ours
        self.pending_warp = None;
        let keep = self.trade_step(&mut s, system, room);
        if keep {
            self.linktrade.session = Some(s);
        }
    }

    /// The loaded save was written at the meeting place by a trade whose way back never happened: finish it.
    fn trade_resume(&mut self, system: &mut System) {
        if self.linktrade.calm_frames < CALM_FRAMES * 3 || self.linktrade.session.is_some() {
            return;
        }
        if !self.linktrade.checked_return {
            self.linktrade.checked_return = true;
            self.linktrade.doubts =
                doubt_file().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| t.lines().filter_map(Doubt::from_line).collect()).unwrap_or_default();
            let Some(path) = return_file() else { return };
            let Some((origin, stamp)) = std::fs::read_to_string(&path).ok().and_then(|t| Origin::from_line(&t)) else { return };
            let at_meeting = self.trade_here().is_some_and(|h| MEETING.iter().any(|(z, at)| h.zone == *z && at.iter().any(|m| near(*m, h.pos, 40.0))));
            if at_meeting && save_stamp(&mut system.memory) == Some(stamp) {
                self.linktrade.resume = Some((origin, RETURN_TRIES));
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
        let Some((origin, tries)) = self.linktrade.resume else { return };
        if self.warp_driver.busy() {
            return;
        }
        if tries == 0 || self.trade_here().is_some_and(|h| h.zone == origin.zone && near(h.pos, origin.pos, 60.0)) {
            self.linktrade.resume = None;
            return;
        }
        self.set_banner("Retour à l'endroit d'avant l'échange…");
        self.warp_driver.begin(system, WarpTarget { zone: origin.zone, pos: origin.pos, dir: origin.dir });
        self.linktrade.resume = Some((origin, tries - 1));
    }

    /// May this player be sent there at this point of their story? THE single check before the teleport of a trade.
    fn trade_can_warp(&mut self, system: &mut System, zone: u16, pos: [f32; 3]) -> bool {
        self.can_warp_to(system, zone, pos).is_ok()
    }

    /// Meeting places this player may be sent to. The way back is not checked: the player comes from there.
    fn trade_places(&mut self, system: &mut System, index: u32) -> u8 {
        let slot = self.last_sample.as_ref().and_then(|w| w.player_slot);
        let model = slot.and_then(|p| read_u32(&mut system.memory, p + 0x10)).unwrap_or(0) as u16;
        dbg(|| format!("player model {model:04X}"));
        if !ON_FOOT.contains(&model) {
            return 0;
        }
        let mut bits = 0;
        for (i, (zone, spots)) in MEETING.iter().enumerate() {
            bits |= u8::from(self.trade_can_warp(system, *zone, spots[index as usize & 1])) << i;
        }
        bits
    }

    /// Finishes the trades a crash or a cut left undecided here.
    fn trade_settle(&mut self, system: &mut System, room: Option<&Connection>) {
        let st = &mut self.linktrade;
        if st.calm_frames < CALM_FRAMES || st.session.is_some() || !st.checked_return || st.doubts.is_empty() {
            return;
        }
        // looked at again regularly: the game may load the save again without saving
        if st.last_check.is_none_or(|t| t.elapsed() > ASK_EVERY) {
            st.last_check = Some(Instant::now());
            for d in st.doubts.iter_mut() {
                d.checked = false;
            }
        }
        if let Some(i) = st.doubts.iter().position(|d| d.outcome != Outcome::Ask && !d.checked) {
            st.doubts[i].checked = true;
            let done = finish_swap(&mut system.memory, &st.doubts[i]);
            if done != Some(true) && st.doubts[i].applied {
                return;
            }
            let key = format!("{:08x}.{}", st.doubts[i].id, st.doubts[i].round);
            journal(&format!("settled {key} {done:?}"));
            if done == Some(true) {
                st.doubts[i].applied = true;
                self.set_banner("Un échange interrompu vient d'être remis en ordre : sauvegardez votre partie !");
            } else {
                // the save already has the right one
                st.doubts.remove(i);
                write_doubts(&st.doubts);
            }
            return;
        }
        let Some(conn) = room else { return };
        if st.last_ask.is_none_or(|t| t.elapsed() > ASK_EVERY) {
            st.last_ask = Some(Instant::now());
            for d in st.doubts.iter().filter(|d| d.outcome == Outcome::Ask) {
                for m in conn.members().iter().filter(|m| m.mac != conn.mac()) {
                    conn.send_coop(CoopEvent::LinkTrade { to: m.mac, kind: LT_ASK, id: d.id, data: vec![d.round] });
                }
            }
        }
    }

    fn trade_here(&self) -> Option<Origin> {
        let p = &self.last_sample.as_ref()?.presence;
        Some(Origin { zone: p.zone_id, pos: [p.x, p.y, p.z], dir: 1 })
    }

    /// One frame of a session, false when it is over.
    fn trade_step(&mut self, s: &mut Session, system: &mut System, room: Option<&Connection>) -> bool {
        let (to, id) = (s.peer, s.id);
        let send = |kind: u8, data: Vec<u8>| {
            if let Some(conn) = room {
                conn.send_coop(CoopEvent::LinkTrade { to, kind, id, data });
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
            send(LT_PING, Vec::new());
        }
        if s.broken.is_none() && s.peer_ended.is_none() {
            if s.missing_since.is_some_and(|t| t.elapsed() > LOST_TTL) {
                s.broken = Some(format!("{} a quitté le salon", s.nick));
            } else if s.last_heard.elapsed() > SILENCE_TTL {
                s.broken = Some(format!("{} ne répond plus", s.nick));
            }
        }
        let calm = self.linktrade.calm_frames >= CALM_FRAMES && !self.warp_driver.busy();

        match s.phase {
            Phase::Agreeing => {
                if s.broken.is_none() && s.since.elapsed() > READY_TTL {
                    s.broken = Some(if s.i_am_ready { format!("{} n'est pas prêt", s.nick) } else { "fermez les menus et dialogues avant d'accepter".to_owned() });
                }
                if let Some(why) = &s.broken {
                    send(LT_CANCEL, vec![WHY_BUSY]);
                    self.set_banner(format!("Échange annulé : {why}."));
                    return false;
                }
                self.set_banner(format!("Échange avec {} : préparation…", s.nick));
                if calm && !s.i_am_ready {
                    let refusal = if SIGNATURES.iter().any(|&(a, w)| read_u32(&mut system.memory, exe(system.kernel.program_id, a)) != Some(w))
                        || read_u32(&mut system.memory, VTABLE_PROCLINK + UPDATE_SLOT * 4) != Some(exe(system.kernel.program_id, FN_UPDATE))
                    {
                        Some("impossible avec cette version du jeu")
                    } else if !self.linktrade.block.ensure(system) {
                        Some("mémoire du jeu insuffisante")
                    } else {
                        None
                    };
                    let card = save_image(&mut system.memory).and_then(|i| read_vec(&mut system.memory, i + SAVE_MYSTATUS + 8, CARD_SIZE));
                    let (None, Some(card)) = (refusal, card) else {
                        send(LT_CANCEL, vec![WHY_ERROR]);
                        self.set_banner(format!("Échange annulé : {}.", refusal.unwrap_or("partie illisible")));
                        return false;
                    };
                    s.i_am_ready = true;
                    s.places = self.trade_places(system, s.index);
                    let mut data = card;
                    data.push(s.places);
                    send(LT_READY, data);
                }
                if s.i_am_ready && s.peer_card.is_some() && calm {
                    let theirs = s.peer_card.as_ref().and_then(|c| c.last().copied()).unwrap_or(0);
                    s.place = common_place(s.places, theirs);
                    dbg(|| format!("places {:02x} / {theirs:02x} -> {:?}", s.places, s.place));
                    s.origin = self.trade_here();
                    s.phase = Phase::Going(false);
                    s.since = Instant::now();
                }
            }
            Phase::Going(asked) => {
                let Some((zone, spots)) = s.place.map(|i| MEETING[i]) else {
                    // no place open to both: the scene starts here
                    send(LT_THERE, Vec::new());
                    s.phase = Phase::Meeting;
                    return true;
                };
                let target = spots[s.index as usize & 1];
                let there = self.trade_here().is_some_and(|h| h.zone == zone && near(h.pos, target, 40.0));
                if calm && there {
                    send(LT_THERE, Vec::new());
                    s.phase = Phase::Meeting;
                } else if s.broken.is_some() || s.since.elapsed() > MEET_TTL || (asked && calm && matches!(self.warp_driver.last_result, Some(Err(_)))) {
                    if calm {
                        s.broken.get_or_insert_with(|| "la téléportation a échoué".to_owned());
                        send(LT_CANCEL, vec![WHY_ERROR]);
                        s.phase = Phase::Leaving;
                    }
                } else if calm && !asked {
                    self.set_banner(format!("Échange avec {} : rendez-vous au Centre Pokémon…", s.nick));
                    if self.warp_driver.begin(system, WarpTarget { zone, pos: target, dir: 0 }) {
                        s.phase = Phase::Going(true);
                    }
                }
            }
            Phase::Meeting => {
                if s.broken.is_none() && s.since.elapsed() > MEET_TTL {
                    s.broken = Some(format!("{} n'est pas arrivé au rendez-vous", s.nick));
                }
                if s.broken.is_some() {
                    send(LT_CANCEL, vec![WHY_LEFT]);
                    s.phase = Phase::Leaving;
                    return true;
                }
                if !(calm && s.peer_there) {
                    return true;
                }
                let Some(gm) = read_u32(&mut system.memory, GM_SLOT).filter(|&p| is_heap_ptr(p)) else { return true };
                let Some(before) = Snapshot::take(&mut system.memory) else {
                    send(LT_CANCEL, vec![WHY_ERROR]);
                    s.broken = Some("partie illisible".to_owned());
                    s.phase = Phase::Leaving;
                    return true;
                };
                s.before = before;
                let base = self.linktrade.block.base;
                self.linktrade.block.prepare(&mut system.memory, gm, s.index, s.peer_card.as_deref().map_or(&[][..], |c| &c[..CARD_SIZE]));
                set_session_ids(&mut system.memory, Some(s.index));
                if self.linktrade.caller.start(system, base + G_START_TRADE, [base + MB_ARGS, 0, 0, 0]) {
                    dbg(|| format!("starting: index {} block {base:08X}", s.index));
                    s.phase = Phase::Calling(system.frames);
                }
            }
            Phase::Calling(started) => {
                let done = self.linktrade.caller.poll(system);
                if done.is_none() && system.frames.saturating_sub(started) <= CALL_TIMEOUT_FRAMES {
                    return true;
                }
                let vtable = self.linktrade.block.base + VTABLE_AT;
                let ev = done.flatten().filter(|&e| is_heap_ptr(e) && read_u32(&mut system.memory, e) == Some(vtable));
                s.since = Instant::now();
                let Some(ev) = ev else {
                    send(LT_CANCEL, vec![WHY_ERROR]);
                    s.broken = Some("le jeu n'a pas pu lancer l'échange".to_owned());
                    s.phase = Phase::Leaving;
                    return true;
                };
                dbg(|| format!("event {ev:08X} queued"));
                s.event = ev;
                s.phase = Phase::Trading;
                self.set_banner(format!("Échange avec {} !", s.nick));
            }
            Phase::Trading => self.trade_pump(s, system, room),
            Phase::Leaving => {
                if !calm {
                    return true;
                }
                set_session_ids(&mut system.memory, None);
                s.phase = Phase::Returning(0);
            }
            Phase::Returning(tries) => {
                if !calm {
                    return true;
                }
                let home = s.origin.filter(|o| self.trade_here().is_none_or(|h| h.zone != o.zone || !near(h.pos, o.pos, 60.0)));
                if let Some(o) = home.filter(|_| tries < RETURN_TRIES) {
                    if self.warp_driver.begin(system, WarpTarget { zone: o.zone, pos: o.pos, dir: o.dir }) {
                        s.phase = Phase::Returning(tries + 1);
                    }
                    return true;
                }
                let end = match (s.done, &s.broken) {
                    (0, Some(why)) => format!("Échange annulé : {why}. Vos Pokémon n'ont pas changé."),
                    (0, None) => "Échange annulé. Vos Pokémon n'ont pas changé.".to_owned(),
                    (_, Some(why)) if s.undone => format!("Dernier échange annulé : {why}. Les échanges précédents sont sauvegardés."),
                    (1, _) => format!("Échange avec {} terminé et sauvegardé.", s.nick),
                    (n, _) => format!("{n} échanges avec {} terminés et sauvegardés.", s.nick),
                };
                self.set_banner(if home.is_some() { format!("{end} Le retour a échoué : utilisez Vol ou la porte.") } else { end });
                dbg(|| format!("over: {} done, undone {}, broken {:?}", s.done, s.undone, s.broken));
                return false;
            }
        }
        true
    }

    /// The scene runs: messages, link, synchronised save.
    fn trade_pump(&mut self, s: &mut Session, system: &mut System, room: Option<&Connection>) {
        let (to, id) = (s.peer, s.id);
        let send = |kind: u8, data: Vec<u8>| {
            if let Some(conn) = room {
                conn.send_coop(CoopEvent::LinkTrade { to, kind, id, data });
            }
        };
        let save_file = system.services.fs.user_dir.join("savedata").join(format!("{:016X}", system.kernel.program_id)).join("main");
        let game = system.kernel.program_id;
        let LinkTradeState { block, doubts, .. } = &mut self.linktrade;
        let base = block.base;
        let mem = &mut system.memory;
        let alive = read_u32(mem, s.event) == Some(base + VTABLE_AT);
        let step = if alive { read_u32(mem, s.event + EV_STEP).unwrap_or(0) } else { u32::MAX };
        if alive {
            let sub = read_u8(mem, s.event + EV_SUB).unwrap_or(0);
            if step == 0x1A && sub == 1 {
                s.result = read_vec(mem, s.event + EV_RESULT, 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
            }
            dbg(|| format!("step {step:02X} sub {sub} result {}", s.result));
        }
        if block.link_module(mem, game) {
            dbg(|| "trade list linked".to_owned());
            s.linked = true;
        }

        // ── messages
        for (cmd, data) in block.take_sent(mem) {
            dbg(|| format!("tx cmd {cmd} size {}", data.len()));
            let mut wire = vec![cmd];
            wire.extend_from_slice(&data);
            send(LT_MSG, wire);
            s.watch(0, cmd, &data);
            // like the console's session, a player also receives what it broadcasts
            s.inbox.push_back((s.index as u8, cmd, data));
        }
        while let Some((sender, cmd, data)) = s.inbox.front() {
            if !block.deliver(mem, s.rx_seq + 1, *sender, *cmd, data) {
                break;
            }
            s.rx_seq += 1;
            s.inbox.pop_front();
        }

        // ── link
        if s.broken.is_none() {
            if s.peer_ended.is_some_and(|t| t.elapsed() > ENDED_TTL) {
                s.broken = Some(format!("{} a déjà terminé", s.nick));
            } else if read_u32(mem, base + MB_TX_TOO_BIG).unwrap_or(0) != 0 {
                s.broken = Some("message d'échange trop long".to_owned());
            } else if !s.linked && s.since.elapsed() > MODULE_TTL {
                s.broken = Some("la scène d'échange n'a pas démarré".to_owned());
            }
        }

        // ── synchronised save
        let state = read_u32(mem, base + MB_SAVE_STATE).unwrap_or(0);
        let go = read_u32(mem, base + MB_SAVE_GO).unwrap_or(0);
        if state != s.save_state {
            dbg(|| format!("save state {} -> {state} (round {})", s.save_state, s.round));
            s.save_state = state;
            match state {
                SAVE_READY => send(LT_SAVE, vec![s.round, S_READY]),
                SAVE_WRITTEN => {
                    // the file on disk now says "at the meeting place"
                    if let (Some(_), Some(o), Some(stamp)) = (s.place, s.origin, save_stamp(mem)) {
                        note_return(o, stamp);
                    }
                    send(LT_SAVE, vec![s.round, S_WRITTEN]);
                }
                _ => {}
            }
        }
        if state == SAVE_FAILED && s.broken.is_none() {
            s.broken = Some("la sauvegarde a échoué".to_owned());
        }
        let order = save_order(s.index, state, go, s.peer_save, s.broken.is_some());
        if order != go {
            dbg(|| format!("save order {order} (state {state}, peer {:?}, broken {:?})", s.peer_save, s.broken));
            match order {
                GO_WRITE => {
                    // the save file changes from here on: if this machine stops now, player 0 knows nothing was decided,
                    // player 1 will have to ask
                    s.backup = std::fs::read(&save_file).ok();
                    if let (Some(b), Some(dir)) = (&s.backup, crate::storage::active_data_dir()) {
                        let _ = std::fs::write(dir.join("blueorb-save-before-trade.sav"), b);
                    }
                    s.note_doubt(doubts, if s.index == 0 { Outcome::Dropped } else { Outcome::Ask });
                }
                GO_COMMIT => {
                    // the decision is on disk, then travels, before our own second half starts
                    s.note_doubt(doubts, Outcome::Saved);
                    journal(&format!("commit {id:08x}.{}", s.round));
                    if s.index == 0 {
                        send(LT_SAVE, vec![s.round, S_COMMIT]);
                    }
                }
                GO_DROP => {
                    send(LT_SAVE, vec![s.round, S_DROP]);
                    if state == SAVE_FAILED {
                        // the game already dropped its copy
                        wr32(mem, base + MB_SAVE_STATE, SAVE_DROPPED);
                    }
                }
                _ => {}
            }
            wr32(mem, base + MB_SAVE_GO, order);
        }
        if state == SAVE_DONE {
            let error = read_u32(mem, base + MB_SAVE_ERROR).unwrap_or(0);
            journal(&format!("saved {id:08x}.{} error {error}", s.round));
            if error == 0 {
                s.forget_doubt(doubts);
            }
            s.done += 1;
            s.backup = None;
            s.next_round();
            wr32(mem, base + MB_SAVE_GO, 0);
            wr32(mem, base + MB_SAVE_STATE, SAVE_IDLE);
            s.save_state = SAVE_IDLE;
            // from now on this is what must never be lost
            if let Some(now) = Snapshot::take(mem) {
                s.before = now;
            }
        }
        // a trade that will not be saved is undone as soon as the save engine is idle
        let idle = matches!(state, SAVE_IDLE | SAVE_DROPPED);
        if s.broken.is_some() && idle && read_u32(mem, base + MB_ERROR) == Some(0) {
            dbg(|| format!("link broken: {:?}", s.broken));
            send(LT_CANCEL, vec![WHY_LEFT]);
            wr32(mem, base + MB_ERROR, 1);
        }
        let closing = !alive || step == STEP_CLOSING;
        if s.decided && !s.undone && (state == SAVE_DROPPED || (closing && idle)) {
            let ok = s.before.restore(mem);
            if let Some(file) = s.backup.take() {
                let ok = put_file(&save_file, &file);
                journal(&format!("save file put back {id:08x}.{} {ok}", s.round));
                // player 0 decides, and a friend who gave up never saved: nothing left to ask
                if ok && (s.index == 0 || s.peer_save.dropped) {
                    s.forget_doubt(doubts);
                }
            }
            journal(&format!("undone {id:08x}.{} restored {ok} ({})", s.round, s.broken.as_deref().unwrap_or("?")));
            dbg(|| format!("trade undone, restored {ok}"));
            s.undone = true;
        }

        if closing {
            send(LT_END, Vec::new());
        }
        if !alive {
            dbg(|| "event gone".to_owned());
            s.phase = Phase::Leaving;
            s.since = Instant::now();
        }
    }
}

impl Session {
    /// Follows the choice and the verdicts of both players (0 = here).
    fn watch(&mut self, who: usize, cmd: u8, data: &[u8]) {
        match cmd {
            CMD_POKEMON if data.len() >= POKEMON_SIZE => {
                self.shown[who] = Some(data[..POKEMON_SIZE].to_vec());
                self.verdict = [false; 2];
            }
            CMD_VERDICT => self.verdict[who] = data.first() == Some(&1),
            _ => {}
        }
        if self.verdict == [true; 2] && !self.decided {
            self.decided = true;
            let clear = |m: &Option<Vec<u8>>| {
                m.as_ref().map_or_else(String::new, |m| {
                    let (core, extra) = m.split_at(pk6::CORE_SIZE);
                    let plain = pk6::to_plain(core).map_or_else(|| core.to_vec(), |p| p.0);
                    hex(&plain) + &hex(extra)
                })
            };
            journal(&format!("trade {:08x}.{} with {} given {} received {}", self.id, self.round, self.nick, clear(&self.shown[0]), clear(&self.shown[1])));
        }
    }

    fn note_doubt(&self, list: &mut Vec<Doubt>, outcome: Outcome) {
        let (Some(given), Some(received)) = (&self.shown[0], &self.shown[1]) else { return };
        list.retain(|d| (d.id, d.round) != (self.id, self.round));
        list.push(Doubt { id: self.id, round: self.round, outcome, given: given.clone(), received: received.clone(), applied: false, checked: false });
        write_doubts(list);
    }

    fn forget_doubt(&self, list: &mut Vec<Doubt>) {
        list.retain(|d| (d.id, d.round) != (self.id, self.round));
        write_doubts(list);
    }

    fn next_round(&mut self) {
        self.round = self.round.wrapping_add(1);
        self.decided = false;
        self.verdict = [false; 2];
        self.peer_save = PeerSave::default();
        let (now, later) = std::mem::take(&mut self.peer_next).into_iter().partition(|m| m.0 == self.round);
        self.peer_next = later;
        let now: Vec<(u8, u8)> = now;
        for (_, step) in now {
            self.peer_save.note(step);
        }
    }
}

/// Fills (or empties) the console's table of session members, read directly by the event.
fn set_session_ids(mem: &mut Memory, index: Option<u32>) {
    wr32(mem, LOCAL_ID, if index.is_some() { FAKE_ID } else { 0 });
    for i in 0..4 {
        wr32(mem, SESSION_IDS + i * 4, if index == Some(i) { FAKE_ID } else { 0 });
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
    fn the_mailbox_fits_and_matches_the_guest_code() {
        assert_eq!((TX_AT, RX_AT, SLOT_STRIDE), (0x800, 0x1840, 0x410), "hard coded in the guest routines");
        assert!(RX_AT + RX_SLOTS * SLOT_STRIDE <= SESSION_AT);
        assert!(SESSION_VTABLE_AT >= SESSION_AT + 0x120 && SESSION_VTABLE_AT + 12 <= CARD_AT);
        assert!(CARD_AT as usize + CARD_SIZE <= BLOCK_SIZE as usize);
        assert!(CODE_AT as usize + GUEST_CODE.len() * 4 <= TX_AT as usize);
        assert!(VENEERS.iter().all(|v| v.2 == 0 || (v.2 >= CODE_AT && ((v.2 - CODE_AT) / 4) < GUEST_CODE.len() as u32)));
    }

    /// Plays the synchronised save of both players, the link being cut after `cut` exchanged steps. Returns who committed.
    fn play(cut: usize) -> [bool; 2] {
        let mut state = [SAVE_READY; 2];
        let mut go = [0u32; 2];
        let mut peer = [PeerSave::default(); 2];
        let mut steps = 0;
        let mut send = |from: usize, step: u8, peer: &mut [PeerSave; 2]| {
            if steps < cut {
                peer[1 - from].note(step);
            }
            steps += 1;
            // the cut is only noticed after a message got lost
            steps > cut
        };
        let mut lost = cut == 0;
        for i in 0..2 {
            lost |= send(i, S_READY, &mut peer);
        }
        for _ in 0..12 {
            for i in 0..2 {
                let order = save_order(i as u32, state[i], go[i], peer[i], lost);
                if order == go[i] {
                    continue;
                }
                go[i] = order;
                match order {
                    GO_WRITE => {
                        state[i] = SAVE_WRITTEN;
                        lost |= send(i, S_WRITTEN, &mut peer);
                    }
                    GO_COMMIT => {
                        if i == 0 {
                            lost |= send(i, S_COMMIT, &mut peer);
                        }
                        state[i] = SAVE_DONE;
                    }
                    _ => state[i] = SAVE_DROPPED,
                }
            }
        }
        [state[0] == SAVE_DONE, state[1] == SAVE_DONE]
    }

    #[test]
    fn a_cut_only_splits_the_players_when_the_commit_itself_is_lost() {
        assert_eq!(play(usize::MAX), [true, true]);
        for cut in 0..4 {
            assert_eq!(play(cut), [false, false], "cut after {cut} messages");
        }
        // the only window: player 0 committed and its word never arrived
        assert_eq!(play(4), [true, false]);
        assert_eq!(play(5), [true, true]);
    }

    #[test]
    fn an_order_given_is_never_taken_back() {
        let p = PeerSave { ready: true, written: true, commit: true, dropped: true };
        for state in [2, SAVE_WRITTEN, 4, SAVE_DONE] {
            assert_eq!(save_order(0, state, GO_COMMIT, p, true), GO_COMMIT);
        }
        assert_eq!(save_order(1, SAVE_WRITTEN, GO_WRITE, p, true), GO_COMMIT, "the word arrived before the cut");
    }

    #[test]
    fn a_meeting_place_must_be_open_to_both() {
        assert_eq!(common_place(1, 1), Some(0));
        assert_eq!(common_place(1, 0), None);
        assert_eq!(common_place(0, 1), None);
        assert_eq!(common_place(0xFE, 0xFE), None, "bits without a place are ignored");
        assert!(MEETING.len() <= 8);
    }

    #[test]
    fn an_unfinished_trade_is_remembered_and_answered() {
        let mon = |ec: u32| {
            let mut m = vec![0u8; POKEMON_SIZE];
            m[..4].copy_from_slice(&ec.to_le_bytes());
            m[8] = 25;
            m[pk6::CORE_SIZE + 4] = 50; // level
            pk6::refresh_checksum(&mut m[..pk6::CORE_SIZE]);
            m
        };
        let d = Doubt { id: 0xAB, round: 2, outcome: Outcome::Saved, given: mon(5), received: mon(9), applied: false, checked: false };
        assert_eq!(Doubt::from_line(&d.to_line()), Some(d.clone()));
        assert_eq!(Doubt::from_line(&d.to_line()[..200]), None);
        let log = "1 trade 000000ab.2 with x given 00 received 00\n2 commit 000000ab.2\n3 trade 000000ab.3 with x\n4 undone 000000ab.3 restored true (x)\n";
        assert_eq!(journal_verdict(log, 0xAB, 2), Some(true));
        assert_eq!(journal_verdict(log, 0xAB, 3), Some(false));
        assert_eq!(journal_verdict(log, 0xAB, 4), None);
    }

    #[test]
    fn the_way_back_survives_a_restart() {
        let o = Origin { zone: 14, pos: [342.3, 20.0, 587.4], dir: 1 };
        assert_eq!(Origin::from_line(&o.to_line(77)), Some((o, 77)));
        assert_eq!(Origin::from_line("1 2 3"), None);
        assert_eq!(Origin::from_line("1 14 NaN 0 0 1"), None);
        assert_eq!(Origin::from_line("1 0 1 0 0 1"), None);
    }
}
