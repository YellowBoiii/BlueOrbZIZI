//! Co-op "follow the leader" real map change (WARPER).
//!
//! Writing `MapManager+0xF8` never changed zone. The game changes map with `field::EventMapChange*` events queued in the
//! EventManager (GM+0x18). This module builds such an event by *calling guest code from the host*:
//!
//!  * `GuestCaller` runs a guest function (ARM, up to 4 register args) in a fresh low priority guest thread whose entry is a
//!    tiny trampoline we write into a private RWX block. A low priority thread only runs when the game's main thread sleeps
//!    (vsync wait), i.e. at a quiet point of the frame, like any other game worker.
//!  * `WarpDriver` is the state machine: `EventMapChangeTeleport` ctor (exe 0x003D63B4, `(GM*) -> event*`), patch the
//!    56-byte "Location" the event carries (`ev+0x24`: kind byte 2 = explicit, zone u16 +2, direction u16 +6, x/y/z f32 +0x10),
//!    then queue it with `EventManager::Call` (exe 0x00108CB0, `(EM*, event*)`).
//!
//! All the addresses are the EXE image of Pokemon Omega Ruby. Alpha Sapphire has the same code, but a stretch of it sits
//! 4 or 8 bytes lower: every exe address goes through [`exe`] before it is used (data and vtables are identical).

use zakuro_core::memory::{MemoryState, Permission};
use zakuro_core::System;

/// exe 0x003D63B4: `field::EventMapChangeTeleport` factory, `(GameManager*) -> GameEvent*` (allocates 0x7C bytes, NOT queued)
pub const FN_TELEPORT_NEW: u32 = 0x003D_63B4;
/// exe 0x00108CB0: queues an event in the EventManager, `(EventManager*, GameEvent*)`
pub const FN_EVENT_CALL: u32 = 0x0010_8CB0;
/// vtable of `field::EventMapChangeTeleport`
pub const VTABLE_TELEPORT: u32 = 0x005D_F204;
/// where the 56 byte Location lives inside a MapChange event
pub const EV_LOCATION: u32 = 0x24;
/// the GameManager pointer slot
pub const GM_SLOT: u32 = 0x0062_F7C4;

const ALPHA_SAPPHIRE: u64 = 0x0004_0000_0011_C500;

/// Omega Ruby exe address (or any other word: it is returned unchanged) -> the address of the same code in the running game.
/// Found by comparing the two code images: only 0x003D1AA0..0x00579FC0 is shifted.
pub fn exe(program_id: u64, addr: u32) -> u32 {
    match addr {
        0x003D_1AA0..0x003E_9580 if program_id == ALPHA_SAPPHIRE => addr - 4,
        0x003E_9580..0x0057_9FC0 if program_id == ALPHA_SAPPHIRE => addr - 8,
        _ => addr,
    }
}

const BLOCK_SIZE: u32 = 0x8000;
const CALL_BLOCK: u32 = 0x100;
const STACK_LOW: u32 = 0x1000;

/// ARM trampoline: `fn(block)`: r0..r3 = block[0..4], blx block[4], block[5] = r0, block[6] = 1, return to the thread exit magic
const TRAMPOLINE: [u32; 9] = [
    0xE92D_4010, // push {r4, lr}
    0xE1A0_4000, // mov r4, r0
    0xE594_C010, // ldr ip, [r4, #16]
    0xE894_000F, // ldm r4, {r0-r3}
    0xE12F_FF3C, // blx ip
    0xE584_0014, // str r0, [r4, #20]
    0xE3A0_1001, // mov r1, #1
    0xE584_1018, // str r1, [r4, #24]
    0xE8BD_8010, // pop {r4, pc}
];

/// ARM routine `fn(block)`: builds a `field::EventBattleCall` like the game's own factories (exe 0x3D9DE0 / 0x3DADE8) but
/// WITHOUT queueing it. The factories queue the event before its setup is filled (they load files in between), so the
/// main thread could update a half built event: null deref at +0xA8, then the title exited after the battle (SEEN live).
/// block: 0 gm, 4 em, 8 param, 12 flags, 16 setup fn, 20 result, 24 done, 28 stack arg, 32 GetHeap, 36 Alloc, 40 ctor.
const BUILD_EVENT: [u32; 30] = [
    0xE92D_4070, // push {r4, r5, r6, lr}
    0xE1A0_4000, // mov r4, r0
    0xE594_0004, // ldr r0, [r4, #4]      ; EventManager
    0xE594_C020, // ldr ip, [r4, #32]
    0xE12F_FF3C, // blx ip                ; heap
    0xE1A0_6000, // mov r6, r0
    0xE1A0_1000, // mov r1, r0
    0xE3A0_0E29, // mov r0, #0x290
    0xE594_C024, // ldr ip, [r4, #36]
    0xE12F_FF3C, // blx ip                ; alloc(0x290, heap)
    0xE350_0000, // cmp r0, #0
    0x0A00_000E, // beq done
    0xE1A0_1006, // mov r1, r6
    0xE594_C028, // ldr ip, [r4, #40]
    0xE12F_FF3C, // blx ip                ; ctor(ev, heap)
    0xE1A0_5000, // mov r5, r0
    0xE24D_D008, // sub sp, sp, #8
    0xE594_C01C, // ldr ip, [r4, #28]
    0xE58D_C000, // str ip, [sp]
    0xE1A0_0005, // mov r0, r5
    0xE594_1000, // ldr r1, [r4]          ; GameManager
    0xE594_2008, // ldr r2, [r4, #8]      ; param
    0xE594_300C, // ldr r3, [r4, #12]     ; flags
    0xE594_C010, // ldr ip, [r4, #16]
    0xE12F_FF3C, // blx ip                ; setup(ev, gm, param, flags, 0)
    0xE28D_D008, // add sp, sp, #8
    0xE584_5014, // str r5, [r4, #20]
    0xE3A0_1001, // done: mov r1, #1
    0xE584_1018, // str r1, [r4, #24]
    0xE8BD_8070, // pop {r4, r5, r6, pc}
];
/// offset of `BUILD_EVENT` inside the block
const BUILD_EVENT_AT: u32 = 0x40;
/// ARM routine `fn(ev, DataManager*, trainer id or 0, EventManager*) -> bool`: gives the setup of a plain 1 v 1 battle what
/// the game's own "2 humans against 2 AI trainers" link battle has (Battle Maison multi, exe 0x1E1A48): empty party +
/// MyStatus of the teammate (index 2), second enemy (index 3: same trainer, or a copy of the wild party), work buffer.
/// Source: docs/internals/tools/battle_allies.py
const ADD_ALLIES: [u32; 81] = [
    0xE92D_43F0, 0xE24D_D00C, 0xE280_4030, 0xE1A0_5001, 0xE1A0_6002, 0xE1A0_0003, 0xE59F_C0F8, 0xE12F_FF3C,
    0xE1A0_7000, 0xE3A0_8054, 0xE3A0_001C, 0xE1A0_1007, 0xE59F_C0E4, 0xE12F_FF3C, 0xE350_0000, 0x0A00_0032,
    0xE1A0_1007, 0xE59F_C0D4, 0xE12F_FF3C, 0xE784_0008, 0xE288_8004, 0xE358_005C, 0x3AFF_FFF2, 0xE59F_00C0,
    0xE1A0_1007, 0xE59F_C0BC, 0xE12F_FF3C, 0xE350_0000, 0x0A00_0025, 0xE59F_C0B0, 0xE12F_FF3C, 0xE584_0064,
    0xE594_0120, 0xE350_0000, 0x1A00_0004, 0xE3A0_0B03, 0xE1A0_1007, 0xE59F_C094, 0xE12F_FF3C, 0xE584_0120,
    0xE356_0000, 0x0A00_0012, 0xE3A0_0038, 0xE1A0_1007, 0xE59F_C07C, 0xE12F_FF3C, 0xE350_0000, 0x0A00_0012,
    0xE1A0_1007, 0xE59F_C06C, 0xE12F_FF3C, 0xE584_0078, 0xE58D_6000, 0xE58D_7004, 0xE594_3058, 0xE3A0_2003,
    0xE1A0_1005, 0xE1A0_0004, 0xE59F_C04C, 0xE12F_FF3C, 0xEA00_0003, 0xE594_0058, 0xE594_1050, 0xE59F_C03C,
    0xE12F_FF3C, 0xE3A0_0001, 0xEA00_0000, 0xE3A0_0000, 0xE28D_D00C, 0xE8BD_83F0, 0x0012_BB54, 0x0012_3480,
    0x0011_2A04, 0x0000_0180, 0x0012_3480, 0x0046_5098, 0x0012_344C, 0x0012_3480, 0x001F_036C, 0x0036_75CC,
    0x003B_6428,
];
const ADD_ALLIES_AT: u32 = 0x800;
/// exe: `(EventManager*) -> heap`, `gfl::heap::Allocate(size, heap)`, `EventBattleCall::EventBattleCall(this, heap)`
const BATTLE_EVENT_FNS: [u32; 3] = [0x0012_BB54, 0x0012_3480, 0x003D_B524];
/// offset of the scratch area (data a guest call may need, e.g. an encounter descriptor), 0x400 bytes
const SCRATCH_AT: u32 = 0x400;

pub fn rd32_pub(sys: &mut System, a: u32) -> Option<u32> {
    rd32(sys, a)
}

pub(super) fn rd32(sys: &mut System, a: u32) -> Option<u32> {
    if !sys.memory.is_readable(a, 4) {
        return None;
    }
    let mut b = [0u8; 4];
    sys.memory.read_bytes(a, &mut b);
    Some(u32::from_le_bytes(b))
}

fn wr32(sys: &mut System, a: u32, v: u32) -> bool {
    if !sys.memory.is_writable(a, 4) {
        return false;
    }
    sys.memory.write_bytes(a, &v.to_le_bytes());
    true
}

pub(super) fn is_heap(p: u32) -> bool {
    (0x0800_0000..0x0E00_0000).contains(&p) || (0x1400_0000..0x1800_0000).contains(&p)
}

#[derive(Default)]
pub struct GuestCaller {
    base: u32,
    /// thread running the call, if any
    thread: Option<u32>,
    started_frame: u64,
}

impl GuestCaller {
    /// maps the private block and writes the trampoline (once)
    fn ensure(&mut self, sys: &mut System) -> bool {
        if self.base != 0 {
            return true;
        }
        // a free 32 KiB window well above the application heap, below the stacks
        let mut candidate = 0x0C00_0000u32;
        let mut found = 0;
        while candidate < 0x0E00_0000 {
            let end = candidate + BLOCK_SIZE;
            let clash = sys.memory.mappings().any(|m| m.base < end && candidate < m.base.saturating_add(m.size));
            if !clash {
                found = candidate;
                break;
            }
            candidate += 0x10_0000;
        }
        if found == 0 {
            return false;
        }
        let region = sys.kernel.memory_region;
        // never starve the game: it may still grow its heap
        if sys.memory.phys.region_free(region) < 0x2_0000 {
            return false;
        }
        let Some(block) = sys.memory.phys.allocate_top(region, BLOCK_SIZE) else {
            return false;
        };
        sys.memory.map(found, block.addr, block.size, Permission::READ | Permission::WRITE | Permission::EXECUTE, MemoryState::Private);
        for (i, word) in TRAMPOLINE.iter().enumerate() {
            sys.memory.write_bytes(found + i as u32 * 4, &word.to_le_bytes());
        }
        for (i, word) in BUILD_EVENT.iter().enumerate() {
            sys.memory.write_bytes(found + BUILD_EVENT_AT + i as u32 * 4, &word.to_le_bytes());
        }
        for (i, word) in ADD_ALLIES.iter().enumerate() {
            sys.memory.write_bytes(found + ADD_ALLIES_AT + i as u32 * 4, &exe(sys.kernel.program_id, *word).to_le_bytes());
        }
        self.base = found;
        true
    }

    /// guest address of a 0x400 byte scratch area inside the private block (None when the block cannot be set up)
    pub fn scratch(&mut self, sys: &mut System) -> Option<u32> {
        self.ensure(sys).then_some(self.base + SCRATCH_AT)
    }

    /// Builds a battle event with `setup(ev, gm, param, flags, 0)` in a guest thread; `poll` returns the event. It is NOT
    /// queued: finish it, then use [`queue_event`].
    pub fn start_battle_event(&mut self, sys: &mut System, setup: u32, gm: u32, em: u32, param: u32, flags: u32) -> bool {
        if self.thread.is_some() || !self.ensure(sys) {
            return false;
        }
        let block = self.base + CALL_BLOCK;
        let game = sys.kernel.program_id;
        let [heap, alloc, ctor] = BATTLE_EVENT_FNS.map(|f| exe(game, f));
        let setup = exe(game, setup);
        for (i, v) in [gm, em, param, flags, setup, 0, 0, 0, heap, alloc, ctor].into_iter().enumerate() {
            wr32(sys, block + i as u32 * 4, v);
        }
        let stack_top = self.base + BLOCK_SIZE - 0x10;
        let id = sys.kernel.create_thread("coopbattle", self.base + BUILD_EVENT_AT, stack_top, block, zakuro_core::kernel::LOWEST_PRIORITY - 1, 0);
        sys.map_tls_page(id);
        self.thread = Some(id);
        self.started_frame = sys.frames;
        true
    }

    /// runs `ADD_ALLIES` on a battle event; `poll` returns 1 when everything was allocated
    pub fn start_add_allies(&mut self, sys: &mut System, ev: u32, dm: u32, trainer: u32, em: u32) -> bool {
        if !self.ensure(sys) {
            return false;
        }
        let func = self.base + ADD_ALLIES_AT;
        self.start(sys, func, [ev, dm, trainer, em])
    }

    pub fn busy(&self) -> bool {
        self.thread.is_some()
    }

    /// starts `func(a0..a3)` in a guest thread. false when a call is still running or the block cannot be set up
    pub fn start(&mut self, sys: &mut System, func: u32, args: [u32; 4]) -> bool {
        if self.thread.is_some() || !self.ensure(sys) {
            return false;
        }
        let block = self.base + CALL_BLOCK;
        for (i, a) in args.iter().enumerate() {
            wr32(sys, block + i as u32 * 4, *a);
        }
        let func = exe(sys.kernel.program_id, func);
        wr32(sys, block + 16, func);
        wr32(sys, block + 20, 0);
        wr32(sys, block + 24, 0);
        let stack_top = self.base + BLOCK_SIZE - 0x10;
        let id = sys.kernel.create_thread("coopwarp", self.base, stack_top, block, zakuro_core::kernel::LOWEST_PRIORITY - 1, 0);
        sys.map_tls_page(id);
        self.thread = Some(id);
        self.started_frame = sys.frames;
        true
    }

    /// `Some(Some(result))` done, `Some(None)` gave up (timeout), `None` still running
    pub fn poll(&mut self, sys: &mut System) -> Option<Option<u32>> {
        let _ = self.thread?;
        let block = self.base + CALL_BLOCK;
        if rd32(sys, block + 24) == Some(1) {
            self.thread = None;
            return Some(rd32(sys, block + 20));
        }
        // 600 frames (10 s): the thread never got to run, drop it (it is lowest priority, it will simply finish later)
        if sys.frames.saturating_sub(self.started_frame) > 600 {
            self.thread = None;
            return Some(None);
        }
        None
    }
}

/// a position/direction in a zone
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarpTarget {
    pub zone: u16,
    pub pos: [f32; 3],
    /// 0 up, 1 down, 2 left, 3 right (PlayerWork direction)
    pub dir: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Creating,
    /// event built and patched, waiting for the EventManager to be idle before queueing it
    Ready,
    Queueing,
    Watching,
}

pub struct WarpDriver {
    caller: GuestCaller,
    phase: Phase,
    target: Option<WarpTarget>,
    event: u32,
    started_frame: u64,
    saw_event: bool,
    queued_frame: u64,
    /// result of the last request, for banners / tests
    pub last_result: Option<Result<(), &'static str>>,
}

/// pure decision: may a map change event be injected right now?
/// `event_active` = EventManager has a current event (menu, cutscene, battle call, previous map change ...)
pub fn may_inject(in_overworld: bool, in_battle: bool, in_cutscene: bool, event_active: bool, on_cooldown: bool) -> bool {
    in_overworld && !in_battle && !in_cutscene && !event_active && !on_cooldown
}

/// pure decision: must the follower still be moved? different zone, or same zone but more than ~4 tiles away
pub fn warp_needed(cur_zone: u16, cur_pos: [f32; 3], target_zone: u16, target_pos: [f32; 3]) -> bool {
    if cur_zone != target_zone {
        return true;
    }
    let (dx, dz) = (cur_pos[0] - target_pos[0], cur_pos[2] - target_pos[2]);
    dx * dx + dz * dz > 72.0 * 72.0
}

/// true while the EventManager has a current event (menu, cutscene, battle call, a previous map change ...)
pub fn event_active(sys: &mut System) -> bool {
    let Some(gm) = rd32(sys, GM_SLOT).filter(|&p| is_heap(p)) else { return true };
    let Some(em) = rd32(sys, gm.wrapping_add(0x18)).filter(|&p| is_heap(p)) else { return true };
    rd32(sys, em).is_none_or(|cur| cur != 0)
}

fn idle_manager(mem: &mut zakuro_core::memory::Memory) -> Option<u32> {
    let mut rd = |a: u32| {
        let mut b = [0u8; 4];
        mem.is_readable(a, 4).then(|| mem.read_bytes(a, &mut b))?;
        Some(u32::from_le_bytes(b))
    };
    let gm = rd(GM_SLOT).filter(|&p| is_heap(p))?;
    let em = rd(gm.wrapping_add(0x18)).filter(|&p| is_heap(p))?;
    (rd(em) == Some(0)).then_some(em)
}

/// true when the EventManager has no current event
pub fn manager_idle(mem: &mut zakuro_core::memory::Memory) -> bool {
    idle_manager(mem).is_some()
}

/// What `EventManager::Call` (exe 0x108CB0) does: `ev->prev = em->current; em->current = ev`. Only when the manager is idle.
pub fn queue_event(mem: &mut zakuro_core::memory::Memory, ev: u32) -> bool {
    let Some(em) = idle_manager(mem) else { return false };
    if !mem.is_writable(em, 4) || !mem.is_writable(ev, 8) {
        return false;
    }
    mem.write_bytes(ev + 4, &0u32.to_le_bytes());
    mem.write_bytes(em, &ev.to_le_bytes());
    true
}

impl Default for WarpDriver {
    fn default() -> Self {
        WarpDriver { caller: GuestCaller::default(), phase: Phase::Idle, target: None, event: 0, started_frame: 0, saw_event: false, queued_frame: 0, last_result: None }
    }
}

impl WarpDriver {
    pub fn busy(&self) -> bool {
        self.phase != Phase::Idle
    }

    /// the guest-call machinery, shared with other features (wild2) while no warp is in flight
    pub fn caller(&mut self) -> &mut GuestCaller {
        &mut self.caller
    }

    /// begins a warp, the caller must have checked `may_inject`
    pub fn begin(&mut self, sys: &mut System, target: WarpTarget) -> bool {
        if self.busy() || !(1..2048).contains(&target.zone) || !target.pos.iter().all(|v| v.is_finite() && v.abs() < 100_000.0) {
            return false;
        }
        let Some(gm) = rd32(sys, GM_SLOT).filter(|&p| is_heap(p)) else { return false };
        if !self.caller.start(sys, FN_TELEPORT_NEW, [gm, 0, 0, 0]) {
            return false;
        }
        self.phase = Phase::Creating;
        self.target = Some(target);
        self.started_frame = sys.frames;
        self.last_result = None;
        true
    }

    fn fail(&mut self, why: &'static str) {
        self.phase = Phase::Idle;
        self.target = None;
        self.event = 0;
        self.last_result = Some(Err(why));
    }

    /// call every frame; returns true while a warp is in flight
    pub fn tick(&mut self, sys: &mut System) -> bool {
        if self.phase == Phase::Idle {
            return false;
        }
        let Some(target) = self.target else {
            self.phase = Phase::Idle;
            return false;
        };
        if sys.frames.saturating_sub(self.started_frame) > 1500 {
            self.fail("timeout");
            return false;
        }
        match self.phase {
            Phase::Creating => match self.caller.poll(sys) {
                None => {}
                Some(None) => self.fail("create call did not finish"),
                Some(Some(ev)) => {
                    if !is_heap(ev) || rd32(sys, ev) != Some(VTABLE_TELEPORT) {
                        return self.fail_false("unexpected event object");
                    }
                    // patch the Location (kind 2 = explicit coordinates): zone, direction, position
                    let loc = ev + EV_LOCATION;
                    let mut raw = [0u8; 8];
                    sys.memory.read_bytes(loc, &mut raw);
                    let kind = raw[0];
                    if kind != 2 {
                        return self.fail_false("unexpected location kind");
                    }
                    sys.memory.write_bytes(loc + 2, &target.zone.to_le_bytes());
                    sys.memory.write_bytes(loc + 6, &target.dir.to_le_bytes());
                    for (i, v) in target.pos.iter().enumerate() {
                        sys.memory.write_bytes(loc + 0x10 + i as u32 * 4, &v.to_le_bytes());
                    }
                    self.event = ev;
                    self.phase = Phase::Ready;
                }
            },
            Phase::Ready => {
                // the player may have opened a menu / a cutscene may have started meanwhile: wait for a quiet EventManager
                if !event_active(sys) {
                    let Some(gm) = rd32(sys, GM_SLOT) else { return self.fail_false("no GameManager") };
                    let Some(em) = rd32(sys, gm.wrapping_add(0x18)).filter(|&p| is_heap(p)) else {
                        return self.fail_false("no EventManager");
                    };
                    if !self.caller.start(sys, FN_EVENT_CALL, [em, self.event, 0, 0]) {
                        return self.fail_false("cannot queue");
                    }
                    self.phase = Phase::Queueing;
                }
            }
            Phase::Queueing => match self.caller.poll(sys) {
                None => {}
                Some(None) => self.fail("queue call did not finish"),
                Some(Some(_)) => {
                    self.phase = Phase::Watching;
                    self.saw_event = false;
                    self.queued_frame = sys.frames;
                }
            },
            Phase::Watching => {
                // the EventManager runs the event (fade -> load -> arrive); finished when it has been current and is gone
                let active = event_active(sys);
                self.saw_event |= active;
                let waited = sys.frames.saturating_sub(self.queued_frame);
                if self.saw_event && !active {
                    self.phase = Phase::Idle;
                    self.last_result = Some(Ok(()));
                } else if waited > 600 {
                    self.fail("map change event never ran");
                    return false;
                }
            }
            Phase::Idle => {}
        }
        self.phase != Phase::Idle
    }

    fn fail_false(&mut self, why: &'static str) -> bool {
        self.fail(why);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_addresses_follow_the_running_game() {
        // (Omega Ruby, Alpha Sapphire), read in both code images
        for (or, alpha) in [
            (0x003B_6428, 0x003B_6428), // Heap getter
            (0x003D_63B4, 0x003D_63B0), // EventMapChangeTeleport factory
            (0x003D_A1E8, 0x003D_A1E4), // wild battle setup
            (0x003D_B524, 0x003D_B520), // EventBattleCall::EventBattleCall
            (0x003E_27D0, 0x003E_27CC), // EventPssProclink::update
            (0x0042_CA30, 0x0042_CA28), // NetGame send
            (0x0046_5098, 0x0046_5090), // MyStatus::MyStatus
            (0x0062_F7C4, 0x0062_F7C4), // GameManager slot
            (0xE12F_FF3C, 0xE12F_FF3C), // an instruction, not an address
        ] {
            assert_eq!(exe(ALPHA_SAPPHIRE, or), alpha);
            assert_eq!(exe(0x0004_0000_0011_C400, or), or);
        }
        // instructions written next to the addresses are never mistaken for one
        for w in TRAMPOLINE.iter().chain(&BUILD_EVENT) {
            assert_eq!(exe(ALPHA_SAPPHIRE, *w), *w);
        }
    }

    #[test]
    fn injects_only_when_game_is_idle() {
        assert!(may_inject(true, false, false, false, false));
        assert!(!may_inject(false, false, false, false, false));
        assert!(!may_inject(true, true, false, false, false));
        assert!(!may_inject(true, false, true, false, false));
        assert!(!may_inject(true, false, false, true, false));
        assert!(!may_inject(true, false, false, false, true));
    }

    #[test]
    fn warp_needed_logic() {
        assert!(warp_needed(14, [0.0; 3], 265, [0.0; 3]));
        assert!(!warp_needed(14, [100.0, 20.0, 100.0], 14, [120.0, 20.0, 110.0]));
        assert!(warp_needed(14, [100.0, 20.0, 100.0], 14, [400.0, 20.0, 110.0]));
        assert!(warp_needed(14, [100.0, 20.0, 100.0], 14, [100.0, 20.0, 400.0]));
    }

    #[test]
    fn trampoline_ends_with_pop_pc() {
        assert_eq!(*TRAMPOLINE.last().unwrap(), 0xE8BD_8010);
        assert_eq!(*BUILD_EVENT.last().unwrap(), 0xE8BD_8070);
        // both trampolines and the call block never overlap
        assert!(TRAMPOLINE.len() as u32 * 4 <= BUILD_EVENT_AT);
        assert!(BUILD_EVENT_AT + BUILD_EVENT.len() as u32 * 4 <= CALL_BLOCK);
        assert!(ADD_ALLIES_AT >= SCRATCH_AT + 0x400 && ADD_ALLIES_AT + ADD_ALLIES.len() as u32 * 4 <= STACK_LOW);
        assert!(CALL_BLOCK + 44 <= SCRATCH_AT);
    }
}
