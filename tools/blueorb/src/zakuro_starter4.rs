//! BLUEORB_STARTER4: a fourth Poké Ball in Professor Birch's bag, holding any Pokémon of the National Pokédex.
//!
//! The species is drawn from the trainer id of the new game: it stays the same if the scene is replayed and changes with
//! every new game. Everything happens in memory, when the game loads `DllPoke3Select` with an empty party: the lists of the
//! scene go from three to four Pokémon, and a little ARM code goes in the unused end of its code segment. The Pokémon the
//! story hands over comes from the gift table of `DllField`, where the chosen one replaces the Hoenn starter.
//! Every instruction is checked first: if a single one is not the expected one, the game is left alone.
//! The later choices (Johto, Sinnoh and Unova starters, offered after the credits) keep their three Pokémon.

use std::sync::atomic::{AtomicU16, AtomicU32, Ordering::Relaxed};

use crate::System;
use crate::memory::Memory;

const SELECT: &str = "DllPoke3Select";
const FIELD: &str = "DllField";
const CAVE_AT: u32 = 0x6100;
const BALL_AT: u32 = 0x6380;
const NEW_TABLES_AT: u32 = 0x6398;
const BUFFER_AT: u32 = 0x6580;
const TEXT_AT: u32 = 0x6590;
const CAVE_END: u32 = 0x7000;
/// longest text of the fourth Pokémon, in UTF-16 units
const TEXT_MAX: usize = 120;
/// `DllField`: gifts of the story, 0x24 bytes each; the first three are the Hoenn starters
const GIFTS: u32 = 0xF906C;
const GIFT_SIZE: u32 = 0x24;
const HOENN: [u16; 3] = [252, 255, 258];
const TACKLE: u16 = 33;
/// where the fourth ball is drawn on the touch screen (center, radius)
const BALL_TOUCH: (i32, i32, i32) = (283, 128, 27);

/// the species drawn for this game, 0 without the fourth ball
static SPECIES_DRAWN: AtomicU16 = AtomicU16::new(0);
/// address of the mailbox while the scene is loaded, 0 otherwise
static MAILBOX: AtomicU32 = AtomicU32::new(0);
/// 1 + index of the gift to replace, while a chosen fourth Pokémon has not reached the party
static PENDING: AtomicU32 = AtomicU32::new(0);
static TOUCHING: AtomicU32 = AtomicU32::new(0);
/// forces the species (tests)
pub static FORCED: AtomicU16 = AtomicU16::new(0);

/// (offset, expected, replacement) of the instructions of the scene
#[rustfmt::skip]
const EDITS: &[(u32, u32, u32)] = &[
    (0x0B34, 0xEB000149, 0xEB001589), // bl 0x6160
    (0x0D2C, 0xE5900084, 0xE59000F4), // ldr r0, [r0, 0xf4]
    (0x0D38, 0xE3540003, 0xE3540004), // cmp r4, #4
    (0x0EF0, 0xE5904084, 0xE59040F4), // ldr r4, [r0, 0xf4]
    (0x1160, 0xE3A000F4, 0xE3A00F41), // mov r0, 0x104
    (0x11A0, 0xE3A000C0, 0xE3A000D8), // mov r0, 0xd8
    (0x149C, 0xE3510003, 0xE3510004), // cmp r1, #4
    (0x14E8, 0xE3500003, 0xE3500004), // cmp r0, #4
    (0x1530, 0xE3500003, 0xE3500004), // cmp r0, #4
    (0x1538, 0xE3500002, 0xE3500003), // cmp r0, #3
    (0x15D8, 0xE5978098, 0xE59780D0), // ldr r8, [r7, 0xd0]
    (0x1620, 0xE597009C, 0xE59700D4), // ldr r0, [r7, 0xd4]
    (0x1674, 0xE590008C, 0xE59000C0), // ldr r0, [r0, 0xc0]
    (0x16A8, 0xE08B6180, 0xEB0012BF), // bl 0x61ac
    (0x16C8, 0xE3540003, 0xE3540004), // cmp r4, #4
    (0x1710, 0xE596008C, 0xE59600C0), // ldr r0, [r6, 0xc0]
    (0x172C, 0xE596008C, 0xE59600C0), // ldr r0, [r6, 0xc0]
    (0x1744, 0xE596008C, 0xE59600C0), // ldr r0, [r6, 0xc0]
    (0x1760, 0xE3540002, 0xE3540003), // cmp r4, #3
    (0x1774, 0xE594008C, 0xE59400C0), // ldr r0, [r4, 0xc0]
    (0x1788, 0xE594008C, 0xE59400C0), // ldr r0, [r4, 0xc0]
    (0x1798, 0xE3560002, 0xE3560003), // cmp r6, #3
    (0x17A4, 0xE594008C, 0xE59400C0), // ldr r0, [r4, 0xc0]
    (0x17B0, 0xE594008C, 0xE59400C0), // ldr r0, [r4, 0xc0]
    (0x17C0, 0xE594008C, 0xE59400C0), // ldr r0, [r4, 0xc0]
    (0x17DC, 0xE594108C, 0xE59410C0), // ldr r1, [r4, 0xc0]
    (0x17F4, 0xE594108C, 0xE59410C0), // ldr r1, [r4, 0xc0]
    (0x1804, 0xE594108C, 0xE59410C0), // ldr r1, [r4, 0xc0]
    (0x181C, 0xE3560005, 0xE3560006), // cmp r6, #6
    (0x1AE4, 0xE594008C, 0xE59400C0), // ldr r0, [r4, 0xc0]
    (0x1AF8, 0xE594008C, 0xE59400C0), // ldr r0, [r4, 0xc0]
    (0x1B1C, 0xEB00034D, 0xEB0011AA), // bl 0x61cc
    (0x1C34, 0xE595108C, 0xE59510C0), // ldr r1, [r5, 0xc0]
    (0x1C44, 0xE595108C, 0xE59510C0), // ldr r1, [r5, 0xc0]
    (0x1C54, 0xE3540005, 0xE3540006), // cmp r4, #6
    (0x1C98, 0xE595008C, 0xE59500C0), // ldr r0, [r5, 0xc0]
    (0x1CB0, 0xE595008C, 0xE59500C0), // ldr r0, [r5, 0xc0]
    (0x1CC8, 0xE585808C, 0xE58580C0), // str r8, [r5, 0xc0]
    (0x1CD0, 0xE3540005, 0xE3540006), // cmp r4, #6
    (0x1EA0, 0xE3540005, 0xE3540006), // cmp r4, #6
    (0x1EA4, 0xE581008C, 0xE58100C0), // str r0, [r1, 0xc0]
    (0x1F74, 0xEBFFF8F4, 0xEB0010CF), // bl 0x62b8
    (0x2168, 0xE3540003, 0xE3540004), // cmp r4, #4
    (0x2348, 0xE3540003, 0xE3540004), // cmp r4, #4
    (0x234C, 0xE5801084, 0xE58010F4), // str r1, [r0, 0xf4]
    (0x2718, 0xEBFFFC47, 0xEB000ED1), // bl 0x6264
    (0x2948, 0xE3550003, 0xE3550004), // cmp r5, #4
    (0x2978, 0xEBFFF6AF, 0xEB000E1F), // bl 0x61fc
    (0x29CC, 0xE596008C, 0xE59600C0), // ldr r0, [r6, 0xc0]
    (0x29E0, 0xE596008C, 0xE59600C0), // ldr r0, [r6, 0xc0]
    (0x2A84, 0xE594008C, 0xE59400C0), // ldr r0, [r4, 0xc0]
    (0x2A98, 0xE594008C, 0xE59400C0), // ldr r0, [r4, 0xc0]
    (0x2ABC, 0xEBFFFF65, 0xEB000DC2), // bl 0x61cc
    (0x2B88, 0xE5984084, 0xE59840F4), // ldr r4, [r8, 0xf4]
    (0x2C3C, 0xE5904084, 0xE59040F4), // ldr r4, [r0, 0xf4]
    (0x2CE0, 0xE3550003, 0xE3550004), // cmp r5, #4
    (0x2D48, 0xEBFFFEC2, 0xEB000D1B), // bl 0x61bc
    (0x2DEC, 0xEBFFF564, 0xEB000D11), // bl 0x6238
    (0x2E10, 0xE3510003, 0xE3510004), // cmp r1, #4
    (0x33CC, 0xE3520003, 0xE3520004), // cmp r2, #4
    (0x3448, 0xE7911104, 0xEB000B63), // bl 0x61dc
    (0x35D0, 0xE5900084, 0xE59000F4), // ldr r0, [r0, 0xf4]
    (0x35E4, 0xE3540003, 0xE3540004), // cmp r4, #4
    (0x3650, 0xE5905084, 0xE59050F4), // ldr r5, [r0, 0xf4]
    (0x36CC, 0xE3540003, 0xE3540004), // cmp r4, #4
    (0x3784, 0xE5950084, 0xE59500F4), // ldr r0, [r5, 0xf4]
    (0x379C, 0xE5858084, 0xE58580F4), // str r8, [r5, 0xf4]
    (0x37A4, 0xE3540003, 0xE3540004), // cmp r4, #4
    (0x3CB8, 0xEBFFF215, 0xEB000981), // bl 0x62c4
    (0x4730, 0xE5904084, 0xE59040F4), // ldr r4, [r0, 0xf4]
    (0x47E4, 0xE3510003, 0xE3510004), // cmp r1, #4
    (0x481C, 0xE3500003, 0xE3500004), // cmp r0, #4
    (0x4864, 0xE3500003, 0xE3500004), // cmp r0, #4
    (0x486C, 0xE3500002, 0xE3500003), // cmp r0, #3
];

// The code, in ARM:
//
// @ offsets are module relative: this file is linked at 0x6100
// .syntax unified
// .arm
// .fpu vfpv2
// .text
// .org 0
// lit_entries:  .word 0      @ 0x6100 address of the Hoenn table (4 entries)
// lit_cams:     .word 0      @ 0x6104 address of the camera table (5 cameras)
// lit_mail:     .word 0      @ 0x6108 mailbox: +0 touch, +4 fourth chosen
// lit_print:    .word 0      @ 0x610c exe: UI print, after it read the message
// lit_cam_up:   .word 0      @ 0x6110
// lit_cam_low:  .word 0      @ 0x6114
// lit_ball:     .word 0      @ 0x6118 -> position + rotation of the 4th ball
// lit_work:     .word 0      @ 0x611c value of the story work (0..2)
// lit_buf:      .word 0      @ 0x6120 -> string buffer
// lit_src:      .word 0      @ 0x6124 -> new tables: 84 words of entries, 35 of cameras
// f_menu:       .float 0.55
// f_min:        .float 0.2
// f_max:        .float 1.4
// f_hand_x:     .float 58.0
// f_hand_y:     .float 16.0
// f_one:        .float 1.0
// .org 0x60
// cave_setup:                @ 0x6160 for bl 0x1060
//  push {r0-r5, lr}
//  ldr r0, lit_src
//  ldr r1, lit_entries
//  mov r2, #84
// 1: ldr r3, [r0], #4
//  str r3, [r1], #4
//  subs r2, r2, #1
//  bne 1b
//  ldr r1, lit_cams
//  mov r2, #35
// 2: ldr r3, [r0], #4
//  str r3, [r1], #4
//  subs r2, r2, #1
//  bne 2b
//  ldr r1, lit_mail
//  str r2, [r1]
//  str r2, [r1, #4]
//  pop {r0-r5, lr}
//  b ext_1060
// cave_ball:                 @ for add r6, fp, r0, lsl #3
//  add r6, fp, r0, lsl #3
//  cmp r4, #3
//  ldreq r6, lit_ball
//  bx lr
// cave_cam_up:               @ for bl 0x2858
//  cmp r1, #3
//  ldreq r0, lit_cam_up
//  bxeq lr
//  b ext_2858
// cave_cam_low:              @ for bl 0x2858
//  cmp r1, #7
//  ldreq r0, lit_cam_low
//  bxeq lr
//  b ext_2858
// cave_work:                 @ for ldr r1, [r1, r4, lsl #2]
//  cmp r4, #3
//  ldrne r1, [r1, r4, lsl #2]
//  bxne lr
//  ldr ip, lit_mail
//  mov r1, #1
//  str r1, [ip, #4]
//  ldr r1, lit_work
//  bx lr
// cave_hand:                 @ for bl 0x43c (pane position)
//  cmp r5, #3
//  bne ext_43c
//  push {r0, lr}
//  mov r3, #0xd
//  bl ext_43c
//  pop {r0, lr}
//  vldr s0, [r0]
//  vldr s1, f_hand_x
//  vadd.f32 s0, s0, s1
//  vstr s0, [r0]
//  vldr s0, [r0, #4]
//  vldr s1, f_hand_y
//  vsub.f32 s0, s0, s1
//  vstr s0, [r0, #4]
//  bx lr
// cave_msg:                  @ for bl 0x384 (print message r3)
//  cmp r3, #4
//  bne ext_384
//  push {r4, r5, r6, r7, r8, sb, sl, lr}
//  mov r4, r0
//  mov r7, r1
//  mov r6, r2
//  mov sb, r3
//  ldr r5, [r0, #4]
//  ldr r8, lit_buf
//  ldr r5, [r5, #4]
//  ldr pc, lit_print
// cave_touch:                @ for bl 0x183c
//  push {r4, lr}
//  mov r4, r0
//  bl ext_183c
//  ldr ip, lit_mail
//  ldr r1, [ip]
//  cmp r1, #0
//  popeq {r4, pc}
//  mov r1, #0
//  str r1, [ip]
//  ldrb r1, [r4, #0xbc]
//  cmp r1, #2
//  popne {r4, pc}
//  ldr r2, [r4, #0xb4]
//  mov r0, r4
//  mov r1, #3
//  cmp r2, #3
//  bne 3f
//  bl ext_2a40
//  pop {r4, pc}
// 3: bl ext_28f0
//  pop {r4, pc}
// cave_none:                 @ for bl 0x34c
//  mov ip, #4
//  str ip, [r0, #0xb4]
//  b ext_34c
// cave_scale:                @ for bl 0x514 (r0 model, r4 PokeModel, s0 = 1)
//  ldr ip, [r4, #0x68]
//  cmp ip, #3
//  bne ext_514
//  ldr r1, [r0, #0x3f0]    @ size the title gives the species in its menus
//  cmp r1, #0
//  ldreq r1, f_one
//  vmov s0, r1
//  vldr s1, f_menu
//  vmul.f32 s0, s0, s1
//  vldr s1, f_min
//  vcmpe.f32 s0, s1
//  vmrs apsr_nzcv, fpscr
//  vmovmi.f32 s0, s1
//  vldr s1, f_max
//  vcmpe.f32 s0, s1
//  vmrs apsr_nzcv, fpscr
//  vmovgt.f32 s0, s1
//  vmov.f32 s1, s0
//  vmov.f32 s2, s0
//  add r1, r0, #0x24c      @ scale of the model
//  vstmia r1, {s0-s2}
//  vldr s0, f_one
//  b ext_514
// cave_end:

/// type 1, type 2 (5 bits each), and 0x400 when the species knows no attack at level 5; index = national number - 1
const SPECIES: [u16; 721] = [
    107, 107, 107, 297, 297, 73, 330, 330, 330, 198, 1222, 70, 102, 1126, 102, 64, 64, 64,
    0, 0, 64, 64, 99, 99, 396, 396, 132, 132, 99, 99, 131, 99, 99, 131, 561, 561,
    297, 297, 544, 544, 67, 67, 107, 107, 107, 358, 358, 102, 102, 132, 132, 0, 0, 330,
    330, 33, 33, 297, 297, 330, 330, 42, 1453, 429, 429, 1057, 33, 33, 107, 107, 107, 106,
    106, 133, 133, 133, 297, 297, 426, 426, 268, 268, 64, 64, 64, 330, 458, 99, 99, 330,
    458, 103, 103, 103, 133, 429, 429, 330, 330, 396, 396, 427, 427, 1156, 132, 33, 33, 0,
    99, 99, 164, 164, 0, 363, 0, 330, 330, 330, 330, 330, 426, 557, 70, 430, 396, 297,
    198, 0, 1354, 74, 458, 1024, 0, 330, 396, 297, 0, 325, 325, 325, 325, 69, 0, 78,
    76, 73, 495, 495, 79, 429, 429, 363, 363, 363, 297, 297, 297, 330, 330, 330, 0, 0,
    64, 64, 70, 70, 102, 102, 67, 394, 394, 396, 561, 544, 1585, 1105, 77, 77, 396, 396,
    396, 363, 554, 554, 165, 330, 1099, 75, 75, 0, 363, 363, 70, 138, 138, 429, 528, 80,
    426, 1255, 429, 1453, 416, 198, 262, 0, 68, 136, 561, 561, 106, 262, 166, 38, 464, 0,
    0, 297, 169, 142, 142, 170, 330, 330, 1102, 74, 72, 304, 304, 490, 132, 132, 0, 0,
    1024, 33, 33, 430, 396, 297, 0, 0, 396, 297, 330, 133, 133, 517, 77, 73, 365, 363,
    363, 363, 297, 41, 41, 330, 138, 138, 528, 528, 0, 0, 198, 1222, 70, 1222, 102, 362,
    362, 362, 1387, 523, 523, 64, 64, 74, 74, 557, 557, 557, 326, 70, 363, 43, 0, 0,
    0, 134, 70, 230, 0, 0, 0, 33, 33, 544, 165, 0, 0, 240, 552, 168, 168, 168,
    1441, 417, 396, 396, 396, 396, 198, 198, 107, 99, 99, 522, 522, 1354, 330, 137, 137, 297,
    1453, 429, 0, 132, 484, 484, 363, 523, 64, 79, 0, 99, 421, 421, 138, 138, 330, 522,
    420, 420, 357, 357, 197, 197, 1354, 330, 0, 0, 231, 231, 1255, 231, 75, 429, 528, 1453,
    462, 462, 334, 334, 334, 330, 330, 330, 170, 330, 495, 495, 79, 424, 424, 424, 165, 462,
    264, 1455, 1455, 330, 132, 79, 424, 429, 363, 363, 139, 297, 41, 41, 330, 330, 266, 64,
    64, 64, 0, 320, 1222, 1222, 396, 396, 396, 107, 107, 165, 165, 261, 261, 1222, 358, 70,
    70, 70, 396, 1354, 330, 363, 363, 330, 138, 0, 71, 71, 0, 0, 231, 80, 0, 0,
    429, 515, 515, 424, 424, 1189, 557, 0, 64, 519, 143, 143, 143, 0, 33, 257, 132, 132,
    195, 515, 35, 35, 363, 330, 330, 74, 459, 459, 464, 268, 0, 164, 363, 396, 297, 81,
    70, 363, 462, 68, 142, 0, 45, 261, 231, 238, 236, 429, 429, 429, 488, 490, 265, 0,
    487, 429, 330, 330, 528, 1387, 1024, 301, 363, 363, 363, 297, 41, 41, 330, 330, 330, 0,
    0, 0, 0, 0, 528, 528, 363, 363, 297, 297, 330, 330, 1453, 429, 64, 64, 64, 396,
    396, 165, 165, 165, 77, 77, 132, 260, 0, 33, 33, 33, 330, 138, 138, 33, 33, 358,
    358, 358, 102, 102, 102, 555, 555, 363, 363, 330, 516, 516, 516, 297, 297, 363, 166, 166,
    1072, 48, 77, 231, 231, 170, 170, 69, 69, 99, 99, 528, 528, 0, 0, 429, 429, 429,
    1453, 429, 429, 74, 74, 462, 462, 462, 352, 352, 76, 198, 262, 107, 107, 234, 234, 330,
    390, 390, 267, 267, 264, 264, 264, 396, 396, 396, 429, 429, 295, 295, 295, 495, 495, 495,
    462, 462, 462, 198, 198, 388, 33, 33, 495, 228, 228, 272, 272, 0, 64, 64, 80, 80,
    297, 262, 496, 496, 496, 294, 294, 40, 37, 43, 66, 76, 303, 399, 68, 463, 42, 416,
    262, 363, 363, 43, 297, 297, 425, 330, 330, 522, 0, 128, 64, 73, 73, 198, 1222, 70,
    9, 9, 561, 561, 561, 363, 363, 33, 513, 0, 429, 429, 232, 232, 232, 561, 561, 561,
    561, 432, 432, 325, 325, 323, 483, 330, 330, 12, 12, 485, 485, 453, 453, 561, 65, 556,
    549, 495, 495, 495, 552, 359, 359, 359, 359, 462, 462, 482, 482, 561, 80, 143, 549, 237,
    329,
];
/// type names per game language (1 JP, 2 EN, 3 FR, 4 IT, 5 DE, 7 ES, 8 KO)
const TYPES: [(u8, &str); 7] = [
    (1, "ノーマル,かくとう,ひこう,どく,じめん,いわ,むし,ゴースト,はがね,ほのお,みず,くさ,でんき,エスパー,こおり,ドラゴン,あく,フェアリー"),
    (2, "Normal,Fighting,Flying,Poison,Ground,Rock,Bug,Ghost,Steel,Fire,Water,Grass,Electric,Psychic,Ice,Dragon,Dark,Fairy"),
    (3, "Normal,Combat,Vol,Poison,Sol,Roche,Insecte,Spectre,Acier,Feu,Eau,Plante,Électrik,Psy,Glace,Dragon,Ténèbres,Fée"),
    (4, "Normale,Lotta,Volante,Veleno,Terra,Roccia,Coleottero,Spettro,Acciaio,Fuoco,Acqua,Erba,Elettro,Psico,Ghiaccio,Drago,Buio,Folletto"),
    (5, "Normal,Kampf,Flug,Gift,Boden,Gestein,Käfer,Geist,Stahl,Feuer,Wasser,Pflanze,Elektro,Psycho,Eis,Drache,Unlicht,Fee"),
    (7, "Normal,Lucha,Volador,Veneno,Tierra,Roca,Bicho,Fantasma,Acero,Fuego,Agua,Planta,Eléctrico,Psíquico,Hielo,Dragón,Siniestro,Hada"),
    (8, "노말,격투,비행,독,땅,바위,벌레,고스트,강철,불꽃,물,풀,전기,에스퍼,얼음,드래곤,악,페어리"),
];
/// machine code placed at module + 0x6100, see the listing above; the first ten words are filled in at load
const CAVE: [u32; 136] = [
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x3F0CCCCD, 0x3E4CCCCD, 0x3FB33333, 0x42680000, 0x41800000, 0x3F800000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0xE92D403F, 0xE51F0048, 0xE51F1070, 0xE3A02054, 0xE4903004, 0xE4813004, 0xE2522001, 0x1AFFFFFB,
    0xE51F1084, 0xE3A02023, 0xE4903004, 0xE4813004, 0xE2522001, 0x1AFFFFFB, 0xE51F1098, 0xE5812000,
    0xE5812004, 0xE8BD403F, 0xEAFFEBAC, 0xE08B6180, 0xE3540003, 0x051F60A4, 0xE12FFF1E, 0xE3510003,
    0x051F00B8, 0x012FFF1E, 0xEAFFF1A2, 0xE3510007, 0x051F00C4, 0x012FFF1E, 0xEAFFF19E, 0xE3540003,
    0x17911104, 0x112FFF1E, 0xE51FC0E8, 0xE3A01001, 0xE58C1004, 0xE51F10E0, 0xE12FFF1E, 0xE3550003,
    0x1AFFE88D, 0xE92D4001, 0xE3A0300D, 0xEBFFE88A, 0xE8BD4001, 0xED900A00, 0xED5F0A3B, 0xEE300A20,
    0xED800A00, 0xED900A01, 0xED5F0A3E, 0xEE300A60, 0xED800A01, 0xE12FFF1E, 0xE3530004, 0x1AFFE850,
    0xE92D47F0, 0xE1A04000, 0xE1A07001, 0xE1A06002, 0xE1A09003, 0xE5905004, 0xE51F8140, 0xE5955004,
    0xE51FF15C, 0xE92D4010, 0xE1A04000, 0xEBFFED72, 0xE51FC170, 0xE59C1000, 0xE3510000, 0x08BD8010,
    0xE3A01000, 0xE58C1000, 0xE5D410BC, 0xE3510002, 0x18BD8010, 0xE59420B4, 0xE1A00004, 0xE3A01003,
    0xE3520003, 0x1A000001, 0xEBFFF1E4, 0xE8BD8010, 0xEBFFF18E, 0xE8BD8010, 0xE3A0C004, 0xE580C0B4,
    0xEAFFE821, 0xE594C068, 0xE35C0003, 0x1AFFE890, 0xE59013F0, 0xE3510000, 0x051F11A4, 0xEE001A10,
    0xED5F0A70, 0xEE200A20, 0xED5F0A71, 0xEEB40AE0, 0xEEF1FA10, 0x4EB00A60, 0xED5F0A74, 0xEEB40AE0,
    0xEEF1FA10, 0xCEB00A60, 0xEEF00A40, 0xEEB01A40, 0xE2801F93, 0xEC810A03, 0xED1F0A79, 0xEAFFE87C,
];

/// position, rotation, position when chosen, rotation when chosen, camera curve, light: the row is wider than the
/// original one and the three starters move with it
#[rustfmt::skip]
const POSES: [[f32; 18]; 4] = [
    [-98.0, 0.0, 0.0, 0.0, 0.087, 0.0, -98.0, 0.0, 40.0, 0.0, 0.559, 0.0, 6.0, 33.0, 69.0, 5.4, 39.0, 38.0],
    [-34.0, 0.0, -1.0, 0.0, -0.1, 0.0, -34.0, 0.0, 50.0, 0.0, -0.248, 0.0, -3.0, 20.0, 70.0, -12.0, 25.0, 119.0],
    [30.0, 0.0, 0.0, 0.0, 0.148, 0.0, 40.0, 0.0, 52.0, 0.0, 0.908, 0.0, -50.0, 50.0, 140.0, 30.0, 29.0, 82.0],
    [94.0, 0.0, 0.0, 0.0, -0.1, 0.0, 104.0, 0.0, 50.0, 0.0, 0.4, 0.0, -50.0, 50.0, 140.0, 30.0, 29.0, 82.0],
];
/// eye, target, angle: the four Pokémon, then the fourth ball
#[rustfmt::skip]
const CAMERAS: [[f32; 7]; 5] = [
    [-125.0, 52.0, 130.0, -98.0, 27.0, 50.0, 64.83],
    [-42.0, 39.8, 150.0, -37.0, 25.0, 48.0, 64.83],
    [62.7, 42.7, 150.0, 40.6, 26.0, 60.5, 64.83],
    [126.7, 42.7, 150.0, 104.6, 26.0, 60.5, 64.83],
    [16.5, 5.5, 23.0, 16.5, 0.2, 5.0, 22.6199],
];
/// position and rotation of the fourth ball
const BALL: [f32; 6] = [16.5, 0.0, 4.0, 0.0, 0.0, 0.0];

fn read32(memory: &mut Memory, address: u32) -> Option<u32> {
    memory.is_readable(address, 4).then(|| {
        let mut bytes = [0; 4];
        memory.read_bytes(address, &mut bytes);
        u32::from_le_bytes(bytes)
    })
}

/// the save data of the game being played
fn save_data(memory: &mut Memory) -> Option<(u32, u32)> {
    let game = read32(memory, 0x62_F7C4)?;
    let data = read32(memory, game.checked_add(0x1C)?)?;
    let save = read32(memory, data)?;
    let party = read32(memory, data.checked_add(0x14)?)?;
    let count = read32(memory, party.checked_add(0x18)?)?;
    Some((save, count))
}

/// 1..=721, the same for the same trainer; never one of the three Pokémon already in the bag
pub fn draw(trainer: u64) -> u16 {
    let mut state = trainer ^ 0x424C_5545_4F52_4234;
    loop {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let species = ((z >> 32) * SPECIES.len() as u64 >> 32) as u16 + 1;
        if !HOENN.contains(&species) {
            return species;
        }
    }
}

/// the Hoenn starter whose place the Pokémon takes in the story, the rival picks their own from it
fn stands_for(species: u16) -> u32 {
    let entry = SPECIES[species as usize - 1];
    let has = |kind: u16| entry & 31 == kind || entry >> 5 & 31 == kind;
    if has(11) {
        0
    } else if has(9) {
        1
    } else if has(10) {
        2
    } else {
        u32::from(species) % 3
    }
}

/// « The Fire/Flying-type Pokémon », then the name the game writes itself
fn label(species: u16, language: u8) -> Vec<u16> {
    let names = TYPES.iter().find(|(id, _)| *id == language).unwrap_or(&TYPES[1]).1;
    let name = |kind: u16| names.split(',').nth(kind as usize).unwrap_or("");
    let entry = SPECIES[species as usize - 1];
    let (first, second) = (entry & 31, entry >> 5 & 31);
    let kind = if first == second { name(first).to_owned() } else { format!("{}/{}", name(first), name(second)) };
    let text = match language {
        1 => format!("{kind}タイプの\u{3000}ポケモン\n\0"),
        3 => format!("Pokémon de type {kind}\n\0"),
        4 => format!("\0\nPokémon di tipo {kind}"),
        5 => format!("Pokémon vom Typ {kind}\n\0"),
        7 => format!("\0\nPokémon de tipo {kind}"),
        8 => format!("{kind}타입 포켓몬\n\0"),
        _ => format!("The {kind}-type Pokémon\n\0"),
    };
    let mut out = Vec::new();
    for unit in text.encode_utf16() {
        if unit == 0 {
            out.extend([0x10, 2, 0x101, 0]); // the name of the Pokémon
        } else {
            out.push(unit);
        }
    }
    out.truncate(TEXT_MAX);
    out.push(0);
    out
}

/// a module was just loaded at `base` and nothing of it ran yet
pub fn on_load(system: &mut System, name: &str, base: u32) {
    if name == SELECT {
        MAILBOX.store(0, Relaxed);
        SPECIES_DRAWN.store(0, Relaxed);
        PENDING.store(0, Relaxed);
        match install(&mut system.memory, base) {
            Ok(species) => log::info!("starter4: a fourth ball, species {species}"),
            Err(why) => log::info!("starter4: three balls, {why}"),
        }
    } else if name == FIELD && PENDING.load(Relaxed) != 0 {
        if save_data(&mut system.memory).is_some_and(|(_, party)| party == 0) {
            set_gifts(&mut system.memory, base);
        } else {
            PENDING.store(0, Relaxed);
        }
    }
}

/// a module is about to go
pub fn on_unload(system: &mut System, name: &str) {
    if name != SELECT {
        return;
    }
    let mailbox = MAILBOX.swap(0, Relaxed);
    if mailbox == 0 {
        return;
    }
    let species = SPECIES_DRAWN.load(Relaxed);
    let chosen = read32(&mut system.memory, mailbox + 4) == Some(1);
    PENDING.store(if chosen { 1 + stands_for(species) } else { 0 }, Relaxed);
    log::info!("starter4: the fourth Pokémon was {}chosen", if chosen { "" } else { "not " });
    let fields: Vec<u32> = system.cro.modules.iter().filter(|m| m.name == FIELD).map(|m| m.base).collect();
    for base in fields {
        set_gifts(&mut system.memory, base);
        if let Some(buffer) = system.cro.copies.get(&base).map(|copy| copy.buffer) {
            set_gifts(&mut system.memory, buffer);
        }
    }
}

/// puts the chosen Pokémon (or the original ones) in the gift table of `DllField`
fn set_gifts(memory: &mut Memory, base: u32) -> bool {
    let pending = PENDING.load(Relaxed);
    let drawn = SPECIES_DRAWN.load(Relaxed);
    let at = |i: u32| base.wrapping_add(GIFTS + i * GIFT_SIZE);
    for (i, starter) in (0..3).zip(HOENN) {
        let found = read32(memory, at(i)).unwrap_or(0);
        // level 5, any nature; the rest of the table is checked through these
        if read32(memory, at(i) + 4) != Some(0xFF00_0500) || (found != u32::from(starter) && found != u32::from(drawn)) {
            log::warn!("starter4: unexpected gift table");
            return false;
        }
    }
    for (i, starter) in (0..3).zip(HOENN) {
        let chosen = pending == i + 1 && drawn != 0;
        let species = if chosen { drawn } else { starter };
        memory.write32_privileged(at(i), u32::from(species));
        // one attack for those who know none, the first battle has to be won
        let harmless = chosen && SPECIES[species as usize - 1] & 0x400 != 0;
        let after = read32(memory, at(i) + 0x14).unwrap_or(0) & 0xFFFF_0000;
        memory.write32_privileged(at(i) + 0x14, after | if harmless { u32::from(TACKLE) } else { 0 });
    }
    true
}

fn install(memory: &mut Memory, base: u32) -> Result<u16, &'static str> {
    let (save, party) = save_data(memory).ok_or("no save data")?;
    if party != 0 {
        return Err("the story already started");
    }
    for &(offset, expected, _) in EDITS {
        if read32(memory, base + offset) != Some(expected) {
            return Err("unknown version of the scene");
        }
    }
    for offset in (CAVE_AT..CAVE_END).step_by(4) {
        if read32(memory, base + offset) != Some(0) {
            return Err("no room for the code");
        }
    }
    // the veneer of « print message » gives its address in the title, the code joins it once the text was fetched
    let print = read32(memory, base + 0x388).ok_or("no print function")?.wrapping_add(0x6C);
    if read32(memory, print) != Some(0xE594_0030) || read32(memory, print.wrapping_add(4)) != Some(0xE1A0_2008) {
        return Err("unknown print function");
    }
    let literal = |memory: &mut Memory, offset: u32| read32(memory, base + offset).ok_or("no table");
    let entries = literal(memory, 0x3518)?;
    let cameras = literal(memory, 0x28DC)?;
    let mailbox = literal(memory, 0x353C)?;
    if literal(memory, 0x28E0)? != cameras + 0x54 || mailbox != entries + 0x2F4 {
        return Err("unknown tables");
    }

    let forced = FORCED.load(Relaxed);
    let trainer = u64::from(read32(memory, save + 0x129A8).ok_or("no trainer")?)
        | u64::from(read32(memory, save + 0x129AC).ok_or("no trainer")?) << 32;
    let species = if (1..=721).contains(&forced) { forced } else { draw(trainer) };
    let language = (read32(memory, save + 0x129D4).unwrap_or(0) >> 8) as u8;

    let mut put = |offset: u32, value: u32| {
        memory.write32_privileged(base + offset, value);
    };
    for (i, word) in CAVE.iter().enumerate() {
        put(CAVE_AT + 4 * i as u32, *word);
    }
    #[rustfmt::skip]
    let literals = [
        entries, cameras, mailbox, print, cameras + 3 * 0x1C, cameras + 4 * 0x1C,
        base + BALL_AT, stands_for(species), base + BUFFER_AT, base + NEW_TABLES_AT,
    ];
    for (i, word) in literals.iter().enumerate() {
        put(CAVE_AT + 4 * i as u32, *word);
    }
    for (i, value) in BALL.iter().enumerate() {
        put(BALL_AT + 4 * i as u32, value.to_bits());
    }
    let mut at = NEW_TABLES_AT;
    for (pose, who) in POSES.iter().zip([HOENN[0], HOENN[1], HOENN[2], species]) {
        for word in [u32::from(who), 0, 0].into_iter().chain(pose.iter().map(|v| v.to_bits())) {
            put(at, word);
            at += 4;
        }
    }
    for value in CAMERAS.iter().flatten() {
        put(at, value.to_bits());
        at += 4;
    }
    let text = label(species, language);
    // a string of the game: characters, capacity and length
    for (i, word) in [0, base + TEXT_AT, (text.len() as u32 - 1) << 16 | TEXT_MAX as u32, 1].into_iter().enumerate() {
        put(BUFFER_AT + 4 * i as u32, word);
    }
    for (i, pair) in text.chunks(2).enumerate() {
        put(TEXT_AT + 4 * i as u32, u32::from(pair[0]) | u32::from(pair.get(1).copied().unwrap_or(0)) << 16);
    }
    for &(offset, _, replacement) in EDITS {
        put(offset, replacement);
    }
    SPECIES_DRAWN.store(species, Relaxed);
    MAILBOX.store(mailbox, Relaxed);
    Ok(species)
}

/// a tap on the fourth ball (the game knows three buttons there)
pub fn on_touch(memory: &mut Memory, touch: Option<(u16, u16)>) {
    let mailbox = MAILBOX.load(Relaxed);
    if mailbox == 0 {
        return;
    }
    let began = TOUCHING.swap(u32::from(touch.is_some()), Relaxed) == 0;
    let Some((x, y)) = touch.filter(|_| began) else { return };
    let (cx, cy, radius) = BALL_TOUCH;
    let (dx, dy) = (i32::from(x) - cx, i32::from(y) - cy);
    if dx * dx + dy * dy <= radius * radius && memory.is_writable(mailbox, 4) {
        memory.write_bytes(mailbox, &1u32.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_species_can_be_drawn_and_a_game_keeps_its_own() {
        let mut seen = [0u32; 722];
        for trainer in 0..200_000u64 {
            let species = draw(trainer * 0x1_0003);
            assert_eq!(species, draw(trainer * 0x1_0003));
            seen[species as usize] += 1;
        }
        for species in 1..=721u16 {
            assert_eq!(seen[species as usize] == 0, HOENN.contains(&species), "{species}");
        }
        assert!(seen.iter().max() < Some(&400));
    }

    #[test]
    fn labels_fit_in_every_language() {
        for species in 1..=721 {
            assert!(stands_for(species) < 3);
            for language in 0..=9 {
                let text = label(species, language);
                assert!(text.len() < TEXT_MAX && text.windows(4).any(|w| w == [0x10, 2, 0x101, 0]));
            }
        }
        assert!(String::from_utf16_lossy(&label(6, 3)).starts_with("Pokémon de type Feu/Vol\n"));
        assert!(String::from_utf16_lossy(&label(25, 2)).starts_with("The Electric-type Pokémon\n"));
        assert_eq!([stands_for(1), stands_for(4), stands_for(7)], [0, 1, 2]);
    }

    #[test]
    fn the_injected_parts_do_not_overlap() {
        assert!(CAVE_AT + 4 * CAVE.len() as u32 <= BALL_AT);
        assert!(BALL_AT + 24 <= NEW_TABLES_AT);
        assert!(NEW_TABLES_AT + 4 * (4 * 21 + 5 * 7) <= BUFFER_AT);
        assert!(TEXT_AT + 2 * (TEXT_MAX as u32 + 2) <= CAVE_END);
        assert!(EDITS.windows(2).all(|w| w[0].0 < w[1].0) && EDITS.iter().all(|e| e.0 < CAVE_AT && e.1 != e.2));
    }
}
