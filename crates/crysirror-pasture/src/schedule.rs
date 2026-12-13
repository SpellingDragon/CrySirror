// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The decoded page scheduler (`0x315a0`) of the implemented title archive.
//!
//! GENERATED from a static read of the installed `game.exe` (SHA-256
//! `9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67`);
//! the program is never executed and no game data is stored, only RVAs, control
//! conditions, and immediate operands the case bodies use.
//!
//! The scheduler is one function, two dispatch phases:
//!
//! * phase [`Phase::Page`] is the `cmp edx, <page VA>` spine starting at RVA
//!   `0x315c6` (196 keys). A case body runs from its branch target to the
//!   shared tail `0x35f1a`.
//! * phase [`Phase::Tail`] is the `cmp eax, <page VA>` spine at `0x35f1a`
//!   (67 keys), keyed on the same page base (`[obj+0x0c]`). Phase 1 always
//!   falls through into it, and a page base outside phase 1 still runs its
//!   phase-2 row.
//!
//! All 263 dispatch rows (70 linear + 193 guarded/computed) are decoded and
//! evaluated against live game state via [`evaluate_rows`].

use crate::{
    rules::{RECORD_BASE_OFFSET, RECORD_COUNT, RecordBlock, offset},
    save::{
        SLOT_COMMAND_ALERT_COUNT, SLOT_EVENT_FLAG_COUNT, SLOT_EXAM_ITEM_COUNT,
        SLOT_NETWORK_SLOT_COUNT, SLOT_OUTING_DEST_COUNT, SLOT_ROOM_COUNT, SLOT_SKILL_COUNT,
        WARD_ROOM_STATE_WORDS, WardRoomEntry,
    },
};

/// Which dispatch spine a row belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The `cmp edx` spine at `0x315c6` (presentation effects).
    Page,
    /// The `cmp eax` spine at `0x35f1a` (same key, second layer).
    Tail,
}

/// Comparison operator for recovered scheduler conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Selects a patient slot inside the 13-record block (`0xC4BC60C..0xC4BCE2C`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatientIndex {
    /// 1-based active dialogue patient `[0xC4BDF80]` (index = value - 1).
    Active,
    /// 0-based occupant of ward room `1..=6` (`ward[room].patient_index`).
    RoomOccupant(u8),
    /// 0-based script cursor patient (`[ebx+0x98]` = `0xC4CF420`).
    ScriptSelected,
}

/// Static operand expression evaluated at dispatch time against [`SchedState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Val {
    Const(u32),
    Global(u32),
    GlobalAdd { addr: u32, delta: i32 },
    ActiveMinusOne,
    PatientWord { index: PatientIndex, offset: i32 },
    PatientWordAdd { index: PatientIndex, offset: i32, add: i32 },
    PatientWordScaledAdd { index: PatientIndex, offset: i32, mul: i32, add: i32 },
    RdataEntry { base_rva: u32, stride: u32, index_addr: u32 },
    RandModMulAdd { modulus: u32, mul: i32, add: i32 },
}

/// Condition evaluated by [`Op::Branch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cond {
    GlobalCmp { addr: u32, op: CmpOp, rhs: u32 },
    GlobalCmpGlobal { lhs: u32, op: CmpOp, rhs: u32 },
    PatientCmp { index: PatientIndex, offset: i32, op: CmpOp, rhs: i32 },
    DayIn { lo: i32, hi: i32 },
    RandPercentLt(u32),
    RandPercentGe(u32),
}

/// One measured operation of a case body, in native control order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// A `sound\se|bgm\%d.wav` load/play at `call 0x406e60` RVA `site`.
    Se { site: u32 },
    /// A `0x431120` page load; `page` is the pushed page base VA.
    Load { page: u32, site: u32 },
    /// A `0x407190` effect-object reset; `anchor` is the `ecx` start when static.
    Reset { anchor: Option<u32>, site: u32 },
    /// `mov dword ptr [addr], value` with an immediate 32-bit operand.
    Store { addr: u32, value: u32, site: u32 },
    /// `mov dword ptr [addr], value` where `value` depends on live state.
    StoreVal { addr: u32, value: Val, site: u32 },
    /// Write `value` into a patient record field (`[slot].set_word(offset, value)`).
    PatientStore { index: PatientIndex, offset: i32, value: u32, site: u32 },
    /// Write `value` into a script-object member (`[ebx + offset]`).
    ScriptObjStore { offset: u32, value: u32, site: u32 },
    /// Call `0x407b50(kind, slot, delta)` stat mutator (`cases 0..=9`).
    Stat { kind: u32, slot: Val, delta: Val, site: u32 },
    /// Call `0x4076f0(slot)` patient/ward clear helper.
    ClearPatient { slot: Val, site: u32 },
    /// Call `0x407990()` daily BGM cycle sync (`(day / 3) % 4`).
    SyncDayBgm { site: u32 },
    /// Call `0x43fac0(id)` CG unlock/gallery texture load.
    CgUnlock { id: Val, site: u32 },
    /// `movups [addr], xmm0` 16-byte UI buffer store.
    QuadStore { addr: u32, words: [u32; 4], site: u32 },
    /// Helper call (`0x17da0`, `0x19da0`, `0x1a2f0`, `0x3fac0`, `0x45450`, `0x7b50`).
    Call { target: u32, site: u32, ecx: Option<u32>, args: &'static [u32] },
    /// Structured branch recovered from conditional jump / `cmov` / `sete`.
    Branch { cond: Cond, then_ops: &'static [Op], else_ops: &'static [Op] },
}

/// Legacy open classifier retained for schema compatibility (`Row::open` is always `None`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenKind {
    Guarded,
    ComputedPage,
}

/// One dispatch key of the page scheduler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// Dispatch key: page base VA (`[obj+0x0c]`).
    pub page_rva: u32,
    /// The `cmp <reg>, <key>` RVA that dispatches this key.
    pub case_rva: u32,
    /// The case body entry RVA (the branch target).
    pub body_rva: u32,
    /// Which spine (`Page` or `Tail`).
    pub phase: Phase,
    /// The decoded operation tree, in native execution order.
    pub ops: &'static [Op],
    /// Always `None`; all 263 rows are decoded and evaluated.
    pub open: Option<OpenKind>,
}

/// Every decoded key of the page scheduler, phase-1 spine order first.
pub const ROWS: [Row; 263] = [
    // -- phase1 --
    Row { page_rva: 0x488a78, case_rva: 0x315c6, body_rva: 0x315ce, phase: Phase::Page, ops: &[Op::Se { site: 0x315e9 }, Op::Store { addr: 0xc4bdf6c, value: 0x1, site: 0x315fa }, Op::Reset { anchor: Some(0xc4bdfe4), site: 0x31600 }, Op::Store { addr: 0xc4bdffc, value: 0x1, site: 0x31605 }, Op::Store { addr: 0xc4bdfe4, value: 0x43dc0000, site: 0x3160b }, Op::Store { addr: 0xc4bdfe8, value: 0x43ff0000, site: 0x31615 }, Op::Store { addr: 0xc4bdff4, value: 0x3f800000, site: 0x3161f }], open: None },
    Row { page_rva: 0x488e38, case_rva: 0x3162e, body_rva: 0x31636, phase: Phase::Page, ops: &[Op::Load { page: 0x488d18, site: 0x31640 }], open: None },
    Row { page_rva: 0x488d18, case_rva: 0x3164a, body_rva: 0x31652, phase: Phase::Page, ops: &[Op::Se { site: 0x3166d }, Op::Store { addr: 0xc4bdf6c, value: 0x2, site: 0x3167e }, Op::Store { addr: 0xc4bc340, value: 0x2, site: 0x31688 }, Op::Store { addr: 0xc4bdf78, value: 0x1, site: 0x31692 }, Op::Reset { anchor: Some(0xc4be030), site: 0x31698 }, Op::Store { addr: 0xc4be030, value: 0x44200000, site: 0x3169d }, Op::Store { addr: 0xc4be034, value: 0x44290000, site: 0x316a7 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x488538, case_rva: 0x316b6, body_rva: 0x316be, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc31c, value: 0x0, site: 0x316be }, Op::Store { addr: 0xc4bdf5c, value: 0x1, site: 0x316c8 }, Op::Store { addr: 0xc4bdf68, value: 0x2, site: 0x316ce }, Op::Store { addr: 0xc4bdfb8, value: 0xff, site: 0x316d8 }], open: None },
    Row { page_rva: 0x488910, case_rva: 0x316e7, body_rva: 0x316ef, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf78, value: 0x1, site: 0x316f4 }, Op::Store { addr: 0xc4bdf6c, value: 0x3, site: 0x316fa }, Op::Reset { anchor: Some(0xc4be030), site: 0x31704 }, Op::Store { addr: 0xc4be034, value: 0x43590000, site: 0x31709 }, Op::Store { addr: 0xc4be030, value: 0x4496e000, site: 0x31c13 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x488b20, case_rva: 0x31718, body_rva: 0x31720, phase: Phase::Page, ops: &[Op::Call { target: 0x7b50, site: 0x3172b, ecx: Some(0xc4bc2e0), args: &[0x1, 0x0, 0x1] }, Op::Store { addr: 0xc4bdf5c, value: 0x2, site: 0x31737 }, Op::Call { target: 0x45450, site: 0x31741, ecx: Some(0xc4bdf58), args: &[0x4] }, Op::Store { addr: 0xc4bdf6c, value: 0x4, site: 0x3174b }, Op::Reset { anchor: Some(0xc4be030), site: 0x31755 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x4891b0, case_rva: 0x3177f, body_rva: 0x31787, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x8, site: 0x31787 }, Op::Store { addr: 0xc4bdf74, value: 0x5, site: 0x31791 }], open: None },
    Row { page_rva: 0x488220, case_rva: 0x317a0, body_rva: 0x317a8, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x5, site: 0x317ad }, Op::Reset { anchor: Some(0xc4be030), site: 0x317b7 }, Op::Store { addr: 0xc4be034, value: 0x442a4000, site: 0x317bc }, Op::Store { addr: 0xc4be030, value: 0x4496e000, site: 0x31c13 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x4883e8, case_rva: 0x317cb, body_rva: 0x317d3, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x6, site: 0x317d8 }, Op::Store { addr: 0xc4bc340, value: 0x1, site: 0x317e2 }, Op::Reset { anchor: Some(0xc4be030), site: 0x317e8 }, Op::Store { addr: 0xc4be030, value: 0x44200000, site: 0x317ed }, Op::Store { addr: 0xc4be034, value: 0x44290000, site: 0x317f7 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x487cb0, case_rva: 0x31806, body_rva: 0x3180e, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bcf38, value: 0xfffffffe, site: 0x3180e }, Op::Store { addr: 0xc4bcf8c, value: 0x1, site: 0x31818 }], open: None },
    Row { page_rva: 0x487e90, case_rva: 0x31823, body_rva: 0x3182b, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x7, site: 0x31830 }, Op::Reset { anchor: Some(0xc4be030), site: 0x3183a }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x3183f }, Op::Store { addr: 0xc4be030, value: 0x4445c000, site: 0x31845 }, Op::Store { addr: 0xc4be034, value: 0x42e00000, site: 0x3184f }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31859 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31863 }, Op::Store { addr: 0xc4bcf38, value: 0x1, site: 0x3186d }], open: None },
    Row { page_rva: 0x487de8, case_rva: 0x31878, body_rva: 0x31880, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x8, site: 0x31885 }, Op::Reset { anchor: Some(0xc4be030), site: 0x3188f }, Op::Store { addr: 0xc4be030, value: 0x43a70000, site: 0x31894 }, Op::Store { addr: 0xc4be034, value: 0x43ad0000, site: 0x3189e }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x4892d0, case_rva: 0x318ad, body_rva: 0x318b5, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x9, site: 0x318ba }, Op::Reset { anchor: Some(0xc4be030), site: 0x318c4 }, Op::Store { addr: 0xc4be030, value: 0x44940000, site: 0x318c9 }, Op::Store { addr: 0xc4be034, value: 0x43220000, site: 0x318d3 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x487d40, case_rva: 0x318e2, body_rva: 0x318ee, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0xa, site: 0x318ee }, Op::Store { addr: 0xc4bcf94, value: 0x1, site: 0x318fd }, Op::Store { addr: 0xc4bcf3c, value: 0x0, site: 0x31908 }, Op::Store { addr: 0xc4bcfb0, value: 0x0, site: 0x31949 }, Op::Store { addr: 0xc4bcf90, value: 0x0, site: 0x31953 }, Op::Store { addr: 0xc4bcfb8, value: 0x0, site: 0x3195d }, Op::Store { addr: 0xc4bcf38, value: 0x2, site: 0x31967 }, Op::StoreVal { addr: 0xc4bd02c, value: Val::GlobalAdd { addr: 0xc4bcfec, delta: 160 }, site: 0x31986 }, Op::CgUnlock { id: Val::GlobalAdd { addr: 0xc4bcfec, delta: 160 }, site: 0x3198b }], open: None },
    Row { page_rva: 0x488f58, case_rva: 0x3199f, body_rva: 0x319a7, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bcf38, value: 0x4, site: 0x319a7 }], open: None },
    Row { page_rva: 0x489000, case_rva: 0x319b6, body_rva: 0x319be, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0xb, site: 0x319c3 }, Op::Reset { anchor: Some(0xc4be030), site: 0x319cd }, Op::Store { addr: 0xc4be030, value: 0x44940000, site: 0x319d2 }, Op::Store { addr: 0xc4be034, value: 0x438d0000, site: 0x319dc }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x487ed8, case_rva: 0x319eb, body_rva: 0x319f3, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bcf94, value: 0x0, site: 0x319fd }, Op::Store { addr: 0xc4bcf90, value: 0x0, site: 0x31a07 }, Op::Load { page: 0x4894f8, site: 0x31a11 }, Op::Store { addr: 0xc4bdf58, value: 0x2, site: 0x31a16 }], open: None },
    Row { page_rva: 0x4894f8, case_rva: 0x31a25, body_rva: 0x31a2d, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bcf38, value: 0xfffffffe, site: 0x31a2d }, Op::Store { addr: 0xc4bcf8c, value: 0x2, site: 0x31a37 }], open: None },
    Row { page_rva: 0x4880a0, case_rva: 0x31a46, body_rva: 0x31a4e, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0xd, site: 0x31a55 }, Op::Store { addr: 0xc4bdf5c, value: 0x2, site: 0x31a5f }, Op::Call { target: 0x45450, site: 0x31a69, ecx: Some(0xc4bdf58), args: &[0x1] }], open: None },
    Row { page_rva: 0x488d78, case_rva: 0x31a73, body_rva: 0x31a7f, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x1, site: 0x31a84 }, Op::Store { addr: 0xc4bdf68, value: 0x3, site: 0x31a8a }], open: None },
    Row { page_rva: 0x488268, case_rva: 0x31b16, body_rva: 0x31b1e, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x31b1e }, Op::Store { addr: 0xc4bc2f0, value: 0x3, site: 0x31b24 }, Op::Store { addr: 0xc4bc2f4, value: 0xb, site: 0x31b2e }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x489048, case_rva: 0x31b3d, body_rva: 0x31b45, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bcf38, value: 0x1, site: 0x31b4a }, Op::Store { addr: 0xc4bcfc4, value: 0x2, site: 0x31b50 }, Op::Store { addr: 0xc4bcfc0, value: 0x0, site: 0x31b5a }, Op::Store { addr: 0xc4bdf6c, value: 0xe, site: 0x31b64 }, Op::Reset { anchor: Some(0xc4be030), site: 0x31b6e }, Op::Store { addr: 0xc4be030, value: 0x43970000, site: 0x31b73 }, Op::Store { addr: 0xc4be034, value: 0x440a8000, site: 0x31b7d }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x487fc8, case_rva: 0x31b8c, body_rva: 0x31b94, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x2, site: 0x31b94 }, Op::Store { addr: 0xc4bc2f4, value: 0x1, site: 0x31b9e }, Op::Store { addr: 0xc4bc2f0, value: 0x4, site: 0x35f06 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x488340, case_rva: 0x31ba9, body_rva: 0x31bb1, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0xf, site: 0x31bb1 }, Op::Reset { anchor: Some(0xc4be030), site: 0x31c04 }, Op::Store { addr: 0xc4be034, value: 0x43958000, site: 0x31c09 }, Op::Store { addr: 0xc4be030, value: 0x4496e000, site: 0x31c13 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x488ad8, case_rva: 0x31bbd, body_rva: 0x31bc5, phase: Phase::Page, ops: &[Op::Load { page: 0x488ec8, site: 0x31bcf }, Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x31bd4 }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x31bde }], open: None },
    Row { page_rva: 0x488ec8, case_rva: 0x31bed, body_rva: 0x31bf5, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x10, site: 0x31bf5 }, Op::Reset { anchor: Some(0xc4be030), site: 0x31c04 }, Op::Store { addr: 0xc4be034, value: 0x43958000, site: 0x31c09 }, Op::Store { addr: 0xc4be030, value: 0x4496e000, site: 0x31c13 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x48b088, case_rva: 0x31c3c, body_rva: 0x31c48, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x9, site: 0x31c4d }, Op::Store { addr: 0xc4cf098, value: 0x0, site: 0x31c57 }, Op::Store { addr: 0xc4cf09c, value: 0x0, site: 0x31c61 }, Op::Store { addr: 0xc4cf0a0, value: 0x0, site: 0x31c6b }, Op::Store { addr: 0xc4cf100, value: 0x0, site: 0x31c7d }, Op::Store { addr: 0xc4cf104, value: 0x0, site: 0x31c8c }, Op::QuadStore { addr: 0xc4cf0f0, words: [0x0, 0x0, 0x0, 0x0], site: 0x31c96 }, Op::Store { addr: 0xc4cf108, value: 0x0, site: 0x31c9d }, Op::Se { site: 0x31ce6 }, Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Lt, rhs: 1 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Lt, rhs: 21 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Ge, rhs: 41 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Le, rhs: 44 }, then_ops: &[Op::StoreVal { addr: 0xc4cf0a0, value: Val::PatientWordAdd { index: PatientIndex::Active, offset: -60, add: 10 }, site: 0x31d65 }], else_ops: &[] }], else_ops: &[] }], else_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Gt, rhs: 26 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Ge, rhs: 41 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Le, rhs: 44 }, then_ops: &[Op::StoreVal { addr: 0xc4cf0a0, value: Val::PatientWordAdd { index: PatientIndex::Active, offset: -60, add: 10 }, site: 0x31d65 }], else_ops: &[] }], else_ops: &[] }], else_ops: &[Op::StoreVal { addr: 0xc4cf09c, value: Val::PatientWordAdd { index: PatientIndex::Active, offset: -60, add: 160 }, site: 0x31d41 }, Op::CgUnlock { id: Val::PatientWordAdd { index: PatientIndex::Active, offset: -60, add: 160 }, site: 0x31d46 }] }] }], else_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Gt, rhs: 6 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Lt, rhs: 21 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Ge, rhs: 41 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Le, rhs: 44 }, then_ops: &[Op::StoreVal { addr: 0xc4cf0a0, value: Val::PatientWordAdd { index: PatientIndex::Active, offset: -60, add: 10 }, site: 0x31d65 }], else_ops: &[] }], else_ops: &[] }], else_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Gt, rhs: 26 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Ge, rhs: 41 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Le, rhs: 44 }, then_ops: &[Op::StoreVal { addr: 0xc4cf0a0, value: Val::PatientWordAdd { index: PatientIndex::Active, offset: -60, add: 10 }, site: 0x31d65 }], else_ops: &[] }], else_ops: &[] }], else_ops: &[Op::StoreVal { addr: 0xc4cf09c, value: Val::PatientWordAdd { index: PatientIndex::Active, offset: -60, add: 160 }, site: 0x31d41 }, Op::CgUnlock { id: Val::PatientWordAdd { index: PatientIndex::Active, offset: -60, add: 160 }, site: 0x31d46 }] }] }], else_ops: &[Op::StoreVal { addr: 0xc4cf09c, value: Val::PatientWordScaledAdd { index: PatientIndex::Active, offset: -60, mul: 20, add: 18 }, site: 0x31d1d }, Op::CgUnlock { id: Val::PatientWordScaledAdd { index: PatientIndex::Active, offset: -60, mul: 20, add: 18 }, site: 0x31d22 }] }] }], open: None },
    Row { page_rva: 0x489570, case_rva: 0x31d6f, body_rva: 0x31d77, phase: Phase::Page, ops: &[Op::Load { page: 0x48aaa0, site: 0x31d81 }, Op::Store { addr: 0xc4bdf58, value: 0x4, site: 0x31d86 }], open: None },
    Row { page_rva: 0x489540, case_rva: 0x31d95, body_rva: 0x35ef2, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x5, site: 0x35ef2 }, Op::Store { addr: 0xc4bc2f4, value: 0x2, site: 0x35efc }, Op::Store { addr: 0xc4bc2f0, value: 0x4, site: 0x35f06 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x48a2c0, case_rva: 0x31da1, body_rva: 0x35ef2, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x5, site: 0x35ef2 }, Op::Store { addr: 0xc4bc2f4, value: 0x2, site: 0x35efc }, Op::Store { addr: 0xc4bc2f0, value: 0x4, site: 0x35f06 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x489ea0, case_rva: 0x31dad, body_rva: 0x31db5, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4cf098, value: 0x4, site: 0x31dba }, Op::Store { addr: 0xc4cf0bc, value: 0x1, site: 0x31dc4 }, Op::Store { addr: 0xc4cf0d0, value: 0x0, site: 0x31dca }, Op::Store { addr: 0xc4cf0d4, value: 0x0, site: 0x31dd7 }, Op::StoreVal { addr: 0xc4cf0c8, value: Val::RdataEntry { base_rva: 0x7c2ac, stride: 144, index_addr: 0xc4cf09c }, site: 0x31dea }], open: None },
    Row { page_rva: 0x48b5b0, case_rva: 0x31df4, body_rva: 0x31dfc, phase: Phase::Page, ops: &[Op::Load { page: 0x4899c0, site: 0x31e06 }, Op::StoreVal { addr: 0xc4cf3c4, value: Val::RandModMulAdd { modulus: 4, mul: 3, add: 0 }, site: 0x31e20 }, Op::StoreVal { addr: 0xc4cf3b8, value: Val::PatientWord { index: PatientIndex::Active, offset: -60 }, site: 0x31e36 }], open: None },
    Row { page_rva: 0x4899c0, case_rva: 0x31e40, body_rva: 0x31e48, phase: Phase::Page, ops: &[Op::Load { page: 0x48a9f8, site: 0x31e52 }, Op::StoreVal { addr: 0xc4cf3b8, value: Val::PatientWord { index: PatientIndex::Active, offset: -60 }, site: 0x31e69 }, Op::StoreVal { addr: 0xc4cf420, value: Val::ActiveMinusOne, site: 0x31e71 }], open: None },
    Row { page_rva: 0x48a9f8, case_rva: 0x31e7b, body_rva: 0x31e87, phase: Phase::Page, ops: &[Op::Stat { kind: 0x6, slot: Val::GlobalAdd { addr: 0xc4bdf80, delta: -1 }, delta: Val::RandModMulAdd { modulus: 6, mul: 1, add: 5 }, site: 0x31ea8 }, Op::Stat { kind: 0x9, slot: Val::GlobalAdd { addr: 0xc4bdf80, delta: -1 }, delta: Val::RandModMulAdd { modulus: 3, mul: 1, add: 3 }, site: 0x31ec8 }, Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc380, op: CmpOp::Eq, rhs: 0x1 }, then_ops: &[Op::Stat { kind: 0x6, slot: Val::GlobalAdd { addr: 0xc4bdf80, delta: -1 }, delta: Val::Const(0x2), site: 0x31ee5 }, Op::Stat { kind: 0x9, slot: Val::GlobalAdd { addr: 0xc4bdf80, delta: -1 }, delta: Val::Const(0x2), site: 0x31efa }], else_ops: &[] }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48b658, case_rva: 0x31fd7, body_rva: 0x33a12, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x48a218, case_rva: 0x31fe3, body_rva: 0x31fef, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x320e1 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x320eb }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x320f5 }, Op::PatientStore { index: PatientIndex::Active, offset: -56, value: 0x0, site: 0x32105 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48a6b0, case_rva: 0x32114, body_rva: 0x32120, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x321a6 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x321b0 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x321ba }, Op::PatientStore { index: PatientIndex::Active, offset: -56, value: 0x0, site: 0x321ca }], open: None },
    Row { page_rva: 0x48a398, case_rva: 0x321d9, body_rva: 0x321e1, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x3, site: 0x321e1 }, Op::Store { addr: 0xc4beb98, value: 0x0, site: 0x321eb }], open: None },
    Row { page_rva: 0x489b88, case_rva: 0x321fa, body_rva: 0x32202, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x32202 }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x3220c }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32216 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x32220 }], open: None },
    Row { page_rva: 0x48b340, case_rva: 0x3222f, body_rva: 0x35eaf, phase: Phase::Page, ops: &[Op::PatientStore { index: PatientIndex::Active, offset: 44, value: 0x5, site: 0x35eba }, Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x35ec4 }, Op::ScriptObjStore { offset: 0xc, value: 0x48aea8, site: 0x35eca }, Op::ScriptObjStore { offset: 0x3c, value: 0x0, site: 0x35ed1 }, Op::ScriptObjStore { offset: 0x38, value: 0x0, site: 0x35ed8 }, Op::ScriptObjStore { offset: 0x4, value: 0xe, site: 0x35edf }, Op::ScriptObjStore { offset: 0x1e8, value: 0xff, site: 0x35ee6 }], open: None },
    Row { page_rva: 0x48b430, case_rva: 0x3223b, body_rva: 0x35ec4, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x35ec4 }, Op::ScriptObjStore { offset: 0xc, value: 0x48aea8, site: 0x35eca }, Op::ScriptObjStore { offset: 0x3c, value: 0x0, site: 0x35ed1 }, Op::ScriptObjStore { offset: 0x38, value: 0x0, site: 0x35ed8 }, Op::ScriptObjStore { offset: 0x4, value: 0xe, site: 0x35edf }, Op::ScriptObjStore { offset: 0x1e8, value: 0xff, site: 0x35ee6 }], open: None },
    Row { page_rva: 0x48aea8, case_rva: 0x32247, body_rva: 0x32253, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x32265 }, Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -16, op: CmpOp::Eq, rhs: 1 }, then_ops: &[Op::Store { addr: 0xc4bc334, value: 0x1, site: 0x3227d }], else_ops: &[] }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x32288 }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48b8c8, case_rva: 0x32300, body_rva: 0x32528, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x490080, case_rva: 0x3230c, body_rva: 0x32528, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x491c28, case_rva: 0x32318, body_rva: 0x32528, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x48b508, case_rva: 0x32324, body_rva: 0x33a1c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x48aa28, case_rva: 0x32330, body_rva: 0x3233c, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x3), site: 0x32347 }, Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bdf80, op: CmpOp::Ne, rhs: 0xd }, then_ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x1, site: 0x3240f }, Op::StoreVal { addr: 0xc4beb84, value: Val::ActiveMinusOne, site: 0x32415 }, Op::Store { addr: 0xc4bdf68, value: 0x5, site: 0x3241d }, Op::PatientStore { index: PatientIndex::Active, offset: -56, value: 0x2, site: 0x3245a }], else_ops: &[Op::Store { addr: 0xc4bcda4, value: 0x2, site: 0x323e7 }, Op::Stat { kind: 0x7, slot: Val::Const(0xc), delta: Val::Const(0x64), site: 0x323f1 }] }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x4895e8, case_rva: 0x32469, body_rva: 0x32471, phase: Phase::Page, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc344, op: CmpOp::Le, rhs: 0x1 }, then_ops: &[Op::Store { addr: 0xc4bc344, value: 0x0, site: 0x3248d }, Op::Store { addr: 0xc4bc340, value: 0x0, site: 0x32497 }], else_ops: &[Op::Store { addr: 0xc4bc340, value: 0xb, site: 0x3247c }, Op::StoreVal { addr: 0xc4bc344, value: Val::GlobalAdd { addr: 0xc4bc344, delta: -1 }, site: 0x32486 }] }, Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x324a1 }, Op::Store { addr: 0xc4bc2f4, value: 0x0, site: 0x324a7 }, Op::Store { addr: 0xc4bc2f0, value: 0x4, site: 0x35f06 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x48b928, case_rva: 0x324b6, body_rva: 0x35e8b, phase: Phase::Page, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc320, op: CmpOp::Ge, rhs: 0x15 }, then_ops: &[Op::Load { page: 0x4897b0, site: 0x35ea5 }], else_ops: &[Op::Load { page: 0x489720, site: 0x35ea5 }] }], open: None },
    Row { page_rva: 0x48ac08, case_rva: 0x324c2, body_rva: 0x35e8b, phase: Phase::Page, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc320, op: CmpOp::Ge, rhs: 0x15 }, then_ops: &[Op::Load { page: 0x4897b0, site: 0x35ea5 }], else_ops: &[Op::Load { page: 0x489720, site: 0x35ea5 }] }], open: None },
    Row { page_rva: 0x48b988, case_rva: 0x324ce, body_rva: 0x35db4, phase: Phase::Page, ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -24, op: CmpOp::Eq, rhs: 0 }, then_ops: &[Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x35dd7 }], else_ops: &[] }, Op::ClearPatient { slot: Val::GlobalAdd { addr: 0xc4bdf80, delta: -1 }, site: 0x35e6d }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35e72 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35e7c }], open: None },
    Row { page_rva: 0x48b748, case_rva: 0x324da, body_rva: 0x35db4, phase: Phase::Page, ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -24, op: CmpOp::Eq, rhs: 0 }, then_ops: &[Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x35dd7 }], else_ops: &[] }, Op::ClearPatient { slot: Val::GlobalAdd { addr: 0xc4bdf80, delta: -1 }, site: 0x35e6d }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35e72 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35e7c }], open: None },
    Row { page_rva: 0x48b700, case_rva: 0x324e6, body_rva: 0x33a1c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x48ada0, case_rva: 0x324f2, body_rva: 0x33a1c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x48b5f8, case_rva: 0x324fe, body_rva: 0x33a1c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x489c60, case_rva: 0x3250a, body_rva: 0x33a1c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x48a9c8, case_rva: 0x32516, body_rva: 0x3251e, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x5, site: 0x3251e }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x48a620, case_rva: 0x3254b, body_rva: 0x32557, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0xa, site: 0x3255c }, Op::Store { addr: 0xc4cefe8, value: 0x0, site: 0x32566 }, Op::Store { addr: 0xc4cefec, value: 0x0, site: 0x32570 }, Op::Store { addr: 0xc4ceff0, value: 0x0, site: 0x3257a }, Op::StoreVal { addr: 0xc4cefe0, value: Val::ActiveMinusOne, site: 0x32598 }, Op::StoreVal { addr: 0xc4cefe4, value: Val::PatientWord { index: PatientIndex::Active, offset: -60 }, site: 0x325a3 }, Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -16, op: CmpOp::Ne, rhs: 1 }, then_ops: &[Op::Store { addr: 0xc4ceff0, value: 0x0, site: 0x325d2 }, Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Eq, rhs: 4 }, then_ops: &[Op::Branch { cond: Cond::DayIn { lo: 11, hi: 17 }, then_ops: &[Op::Store { addr: 0xc4ceff0, value: 0x1, site: 0x325f2 }], else_ops: &[Op::Store { addr: 0xc4ceff0, value: 0x0, site: 0x325f2 }] }], else_ops: &[] }], else_ops: &[Op::Branch { cond: Cond::RandPercentGe(70), then_ops: &[Op::Store { addr: 0xc4ceff0, value: 0x0, site: 0x325d2 }, Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Eq, rhs: 4 }, then_ops: &[Op::Branch { cond: Cond::DayIn { lo: 11, hi: 17 }, then_ops: &[Op::Store { addr: 0xc4ceff0, value: 0x1, site: 0x325f2 }], else_ops: &[Op::Store { addr: 0xc4ceff0, value: 0x0, site: 0x325f2 }] }], else_ops: &[] }], else_ops: &[Op::Store { addr: 0xc4ceff0, value: 0x1, site: 0x325d2 }, Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::Active, offset: -60, op: CmpOp::Eq, rhs: 4 }, then_ops: &[Op::Store { addr: 0xc4ceff0, value: 0x1, site: 0x325f2 }], else_ops: &[] }] }] }, Op::PatientStore { index: PatientIndex::Active, offset: -40, value: 0x1, site: 0x325f8 }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x325fe }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x32608 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32612 }], open: None },
    Row { page_rva: 0x48a8a8, case_rva: 0x32621, body_rva: 0x32629, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x48a290, case_rva: 0x326a7, body_rva: 0x35d09, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35da5 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48aad0, case_rva: 0x326b3, body_rva: 0x35d15, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35d60 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48ac68, case_rva: 0x326bf, body_rva: 0x35c60, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48ae48, case_rva: 0x326cb, body_rva: 0x35c60, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48acb0, case_rva: 0x326d7, body_rva: 0x35c60, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48b178, case_rva: 0x326e3, body_rva: 0x35c60, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48a980, case_rva: 0x326ef, body_rva: 0x35c60, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48a1d0, case_rva: 0x326fb, body_rva: 0x35c60, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48a770, case_rva: 0x32707, body_rva: 0x35c60, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48b268, case_rva: 0x32713, body_rva: 0x35c60, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48b568, case_rva: 0x3271f, body_rva: 0x35c60, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48ba90, case_rva: 0x3272b, body_rva: 0x32737, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x3), site: 0x32742 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x48a7b8, case_rva: 0x327d3, body_rva: 0x327df, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x327ea }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x327fa }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x328ec }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x328f6 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48b010, case_rva: 0x32905, body_rva: 0x32911, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48a158, case_rva: 0x329d9, body_rva: 0x329e5, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48a320, case_rva: 0x32b5b, body_rva: 0x35cf0, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Call { target: 0x7b50, site: 0x34acc, ecx: Some(0xc4bc2e0), args: &[0x1, 0x0, 0x1] }], open: None },
    Row { page_rva: 0x48ab48, case_rva: 0x32b67, body_rva: 0x35ab7, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x35ac2 }, Op::Stat { kind: 0x0, slot: Val::Const(0x0), delta: Val::Const(0x2710), site: 0x35ad5 }, Op::ClearPatient { slot: Val::GlobalAdd { addr: 0xc4bdf80, delta: -1 }, site: 0x32d48 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32d53 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x32d5d }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x32d67 }], open: None },
    Row { page_rva: 0x48a548, case_rva: 0x32b73, body_rva: 0x35ab7, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x35ac2 }, Op::Stat { kind: 0x0, slot: Val::Const(0x0), delta: Val::Const(0x2710), site: 0x35ad5 }, Op::ClearPatient { slot: Val::GlobalAdd { addr: 0xc4bdf80, delta: -1 }, site: 0x32d48 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32d53 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x32d5d }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x32d67 }], open: None },
    Row { page_rva: 0x48a0c8, case_rva: 0x32b7f, body_rva: 0x32b8b, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x489ca8, case_rva: 0x32c18, body_rva: 0x32c24, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xffffffec), site: 0x32c2f }, Op::ClearPatient { slot: Val::ActiveMinusOne, site: 0x32d48 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32d53 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x32d5d }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x32d67 }], open: None },
    Row { page_rva: 0x484ba8, case_rva: 0x32d74, body_rva: 0x32d80, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x32d80 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffffd), site: 0x32e1c }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x484ea8, case_rva: 0x32e26, body_rva: 0x359a8, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x359b3 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x359c3 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x484e00, case_rva: 0x32e32, body_rva: 0x359a8, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x359b3 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x359c3 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x484cc8, case_rva: 0x32e3e, body_rva: 0x359a8, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x359b3 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x359c3 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x484d10, case_rva: 0x32e4a, body_rva: 0x359a8, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x359b3 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x359c3 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x484c20, case_rva: 0x32e56, body_rva: 0x359a8, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x359b3 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x359c3 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x485028, case_rva: 0x32e62, body_rva: 0x3590b, phase: Phase::Page, ops: &[Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x35916 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x485088, case_rva: 0x32e6e, body_rva: 0x3590b, phase: Phase::Page, ops: &[Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x35916 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x484ae8, case_rva: 0x32e7a, body_rva: 0x357ce, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0xf, site: 0x357ce }, Op::QuadStore { addr: 0xc4bdf14, words: [0x0, 0x1, 0x0, 0x0], site: 0x357ee }, Op::QuadStore { addr: 0xc4bdf24, words: [0x0, 0x0, 0x0, 0x0], site: 0x357f8 }, Op::CgUnlock { id: Val::Const(0x6), site: 0x3580d }], open: None },
    Row { page_rva: 0x484b18, case_rva: 0x32e86, body_rva: 0x357ce, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0xf, site: 0x357ce }, Op::QuadStore { addr: 0xc4bdf14, words: [0x0, 0x3, 0x0, 0x0], site: 0x3582a }, Op::QuadStore { addr: 0xc4bdf24, words: [0x0, 0x0, 0x0, 0x0], site: 0x35834 }, Op::CgUnlock { id: Val::Const(0x7), site: 0x35849 }], open: None },
    Row { page_rva: 0x484a88, case_rva: 0x32e92, body_rva: 0x357ce, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0xf, site: 0x357ce }, Op::QuadStore { addr: 0xc4bdf14, words: [0x0, 0x4, 0x0, 0x0], site: 0x35866 }, Op::QuadStore { addr: 0xc4bdf24, words: [0x0, 0x0, 0x0, 0x0], site: 0x35870 }, Op::CgUnlock { id: Val::Const(0x9), site: 0x35885 }], open: None },
    Row { page_rva: 0x484b48, case_rva: 0x32e9e, body_rva: 0x357ce, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0xf, site: 0x357ce }, Op::QuadStore { addr: 0xc4bdf14, words: [0x0, 0x6, 0x0, 0x0], site: 0x358a2 }, Op::QuadStore { addr: 0xc4bdf24, words: [0x0, 0x0, 0x0, 0x0], site: 0x358ac }, Op::CgUnlock { id: Val::Const(0xa), site: 0x358c1 }], open: None },
    Row { page_rva: 0x484ab8, case_rva: 0x32eaa, body_rva: 0x357ce, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0xf, site: 0x357ce }, Op::QuadStore { addr: 0xc4bdf14, words: [0x0, 0x7, 0x0, 0x0], site: 0x358e2 }, Op::QuadStore { addr: 0xc4bdf24, words: [0x0, 0x0, 0x0, 0x0], site: 0x358ec }, Op::CgUnlock { id: Val::Const(0x8), site: 0x35901 }], open: None },
    Row { page_rva: 0x48e958, case_rva: 0x32eb6, body_rva: 0x354f8, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x354f8 }, Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x354fd }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x3576a }, Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x3577a }], open: None },
    Row { page_rva: 0x48e2c8, case_rva: 0x32ec2, body_rva: 0x354f8, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x354f8 }, Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x354fd }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x3576a }, Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x3577a }], open: None },
    Row { page_rva: 0x48f5d0, case_rva: 0x32ece, body_rva: 0x354f8, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x354f8 }, Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x354fd }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xffffffec), site: 0x3576a }, Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x3577a }, Op::Store { addr: 0xc4bce08, value: 0x4, site: 0x35789 }, Op::Store { addr: 0xc4bc4c8, value: 0x1, site: 0x35793 }], open: None },
    Row { page_rva: 0x48f4e0, case_rva: 0x32eda, body_rva: 0x354f8, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x354f8 }, Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x354fd }, Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x3577a }], open: None },
    Row { page_rva: 0x48d680, case_rva: 0x32ee6, body_rva: 0x354f8, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x354f8 }, Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x354fd }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xffffffec), site: 0x3576a }, Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x3577a }, Op::Store { addr: 0xc4bc4c8, value: 0x2, site: 0x357a5 }], open: None },
    Row { page_rva: 0x48ec70, case_rva: 0x32ef2, body_rva: 0x354fd, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x354fd }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xffffffec), site: 0x3576a }, Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x3577a }, Op::Store { addr: 0xc4bc4c8, value: 0x3, site: 0x357bf }], open: None },
    Row { page_rva: 0x490920, case_rva: 0x32efe, body_rva: 0x3534c, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x3534c }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x354de }, Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x354ee }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x490500, case_rva: 0x32f0a, body_rva: 0x35334, phase: Phase::Page, ops: &[Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x354ee }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48fd68, case_rva: 0x32f16, body_rva: 0x3534c, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x3534c }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x354de }, Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x354ee }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x490308, case_rva: 0x32f22, body_rva: 0x3534c, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x3534c }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x354de }, Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x354ee }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x490ba8, case_rva: 0x32f2e, body_rva: 0x3534c, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x3534c }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x354de }, Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x354ee }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48e7a8, case_rva: 0x32f3a, body_rva: 0x32f46, phase: Phase::Page, ops: &[Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x32fd7 }, Op::Call { target: 0x1a2f0, site: 0x32fe3, ecx: Some(0xc4bc2e0), args: &[0x7] }, Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc360, op: CmpOp::Eq, rhs: 0x1 }, then_ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc5ac, op: CmpOp::Gt, rhs: 0x0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(6), offset: -28, op: CmpOp::Eq, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(6), offset: -8, op: CmpOp::Eq, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(6), offset: 0, op: CmpOp::Gt, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(6), offset: 4, op: CmpOp::Gt, rhs: 0 }, then_ops: &[Op::Store { addr: 0xc4bdffc, value: 0x1, site: 0x33054 }, Op::Store { addr: 0xc4bdfe4, value: 0x43dc0000, site: 0x3305a }, Op::Store { addr: 0xc4bdfe8, value: 0x43ff0000, site: 0x33064 }, Op::Store { addr: 0xc4bdff4, value: 0x3f800000, site: 0x3306e }, Op::Load { page: 0x489810, site: 0x33078 }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], open: None },
    Row { page_rva: 0x48f1c8, case_rva: 0x33082, body_rva: 0x3308e, phase: Phase::Page, ops: &[Op::Stat { kind: 0x6, slot: Val::Const(0xc), delta: Val::Const(0x14), site: 0x33099 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48e148, case_rva: 0x3310c, body_rva: 0x33114, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0xc, site: 0x3311b }, Op::Store { addr: 0xc4bd30c, value: 0x0, site: 0x3312c }], open: None },
    Row { page_rva: 0x48d230, case_rva: 0x3313b, body_rva: 0x33143, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x33143 }, Op::Store { addr: 0xc4be12c, value: 0x2, site: 0x3314d }, Op::Store { addr: 0xc4bcddc, value: 0x0, site: 0x33157 }, Op::Store { addr: 0xc4bcde0, value: 0x0, site: 0x33161 }], open: None },
    Row { page_rva: 0x4900c8, case_rva: 0x33170, body_rva: 0x3317c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x33187 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x33191 }, Op::Stat { kind: 0x9, slot: Val::Const(0xc), delta: Val::Const(0xa), site: 0x331a1 }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x490d58, case_rva: 0x3327c, body_rva: 0x35298, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x3), site: 0x352a3 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x4952e8, case_rva: 0x33288, body_rva: 0x35298, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x3), site: 0x352a3 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x497aa8, case_rva: 0x33294, body_rva: 0x35298, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x3), site: 0x352a3 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x49bf18, case_rva: 0x332a0, body_rva: 0x35298, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x3), site: 0x352a3 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x490860, case_rva: 0x332ac, body_rva: 0x35189, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x35194 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x351a4 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x494700, case_rva: 0x332b8, body_rva: 0x35189, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x35194 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x351a4 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x497b38, case_rva: 0x332c4, body_rva: 0x35189, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x35194 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x351a4 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49a328, case_rva: 0x332d0, body_rva: 0x35189, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x35194 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x351a4 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x48a3f8, case_rva: 0x332dc, body_rva: 0x35189, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x35194 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x351a4 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x4901d0, case_rva: 0x332e8, body_rva: 0x35189, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x35194 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x351a4 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x4932c0, case_rva: 0x332f4, body_rva: 0x35189, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x35194 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x351a4 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x494e98, case_rva: 0x33300, body_rva: 0x35189, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x35194 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x351a4 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x498678, case_rva: 0x3330c, body_rva: 0x35189, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x35194 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x351a4 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49b4c8, case_rva: 0x33318, body_rva: 0x35189, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x35194 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x351a4 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49d208, case_rva: 0x33324, body_rva: 0x35189, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x35194 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x351a4 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x491d18, case_rva: 0x33330, body_rva: 0x35117, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc4f4, value: 0x1, site: 0x35124 }, Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc4f0), delta: Val::Const(0xa), site: 0x3512c }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x492228, case_rva: 0x3333c, body_rva: 0x35108, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc4f4, value: 0xffffffff, site: 0x35108 }, Op::Call { target: 0x7b50, site: 0x34acc, ecx: Some(0xc4bc2e0), args: &[0x1, 0x0, 0x1] }], open: None },
    Row { page_rva: 0x491f40, case_rva: 0x33348, body_rva: 0x35083, phase: Phase::Page, ops: &[Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc4f0), delta: Val::Const(0xa), site: 0x35092 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x492618, case_rva: 0x33354, body_rva: 0x35083, phase: Phase::Page, ops: &[Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc4f0), delta: Val::Const(0xa), site: 0x35092 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x491b80, case_rva: 0x33360, body_rva: 0x34ffc, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x34ffc }, Op::Store { addr: 0xc4bc4f8, value: 0xffffffff, site: 0x35011 }, Op::Store { addr: 0xc4bc518, value: 0xffffffff, site: 0x3501b }, Op::ClearPatient { slot: Val::Global(0xc4bc4f0), site: 0x3505b }, Op::Store { addr: 0xc4bdf8c, value: 0x0, site: 0x35065 }, Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x3506f }, Op::Call { target: 0x17da0, site: 0x35079, ecx: Some(0xc4bdf58), args: &[] }], open: None },
    Row { page_rva: 0x492948, case_rva: 0x3336c, body_rva: 0x34ffc, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x34ffc }, Op::Store { addr: 0xc4bc4f8, value: 0x1, site: 0x35031 }, Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(2), offset: 40, op: CmpOp::Ge, rhs: 100 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(2), offset: 44, op: CmpOp::Eq, rhs: 5 }, then_ops: &[Op::Store { addr: 0xc4bc514, value: 0x2, site: 0x35050 }], else_ops: &[Op::Store { addr: 0xc4bc514, value: 0x1, site: 0x35050 }] }], else_ops: &[] }, Op::ClearPatient { slot: Val::Global(0xc4bc4f0), site: 0x3505b }, Op::Store { addr: 0xc4bdf8c, value: 0x0, site: 0x35065 }, Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x3506f }, Op::Call { target: 0x17da0, site: 0x35079, ecx: Some(0xc4bdf58), args: &[] }], open: None },
    Row { page_rva: 0x491e38, case_rva: 0x33378, body_rva: 0x33384, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x3338f }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x33399 }, Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc4f0), delta: Val::Const(0xa), site: 0x333ad }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x491b08, case_rva: 0x3346f, body_rva: 0x34e2e, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x34e71 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x34fc1 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x34fcb }], open: None },
    Row { page_rva: 0x492ab0, case_rva: 0x3347b, body_rva: 0x34e2e, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x34eec }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34efc }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x34fc1 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x34fcb }, Op::PatientStore { index: PatientIndex::RoomOccupant(2), offset: 44, value: 0x5, site: 0x34fed }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x494c40, case_rva: 0x33487, body_rva: 0x34ce8, phase: Phase::Page, ops: &[Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc520), delta: Val::Const(0xa), site: 0x34cf7 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34d93 }], open: None },
    Row { page_rva: 0x494550, case_rva: 0x33493, body_rva: 0x34ce8, phase: Phase::Page, ops: &[Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc520), delta: Val::Const(0xa), site: 0x34cf7 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34d93 }], open: None },
    Row { page_rva: 0x494058, case_rva: 0x3349f, body_rva: 0x34ce8, phase: Phase::Page, ops: &[Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc520), delta: Val::Const(0xa), site: 0x34cf7 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34d93 }], open: None },
    Row { page_rva: 0x495630, case_rva: 0x334ab, body_rva: 0x34ce8, phase: Phase::Page, ops: &[Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc520), delta: Val::Const(0xa), site: 0x34cf7 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34d93 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34db0 }, Op::PatientStore { index: PatientIndex::RoomOccupant(3), offset: 44, value: 0x5, site: 0x34e19 }, Op::Store { addr: 0xc4bc334, value: 0x1, site: 0x34e23 }], open: None },
    Row { page_rva: 0x4955a0, case_rva: 0x334b7, body_rva: 0x34ccd, phase: Phase::Page, ops: &[Op::Load { page: 0x494550, site: 0x34cd7 }, Op::ScriptObjStore { offset: 0x30, value: 0x3, site: 0x34cdc }], open: None },
    Row { page_rva: 0x4955e8, case_rva: 0x334c3, body_rva: 0x34ccd, phase: Phase::Page, ops: &[Op::Load { page: 0x494550, site: 0x34cd7 }, Op::ScriptObjStore { offset: 0x30, value: 0x3, site: 0x34cdc }], open: None },
    Row { page_rva: 0x494010, case_rva: 0x334cf, body_rva: 0x34ccd, phase: Phase::Page, ops: &[Op::Load { page: 0x494550, site: 0x34cd7 }, Op::ScriptObjStore { offset: 0x30, value: 0x3, site: 0x34cdc }], open: None },
    Row { page_rva: 0x495378, case_rva: 0x334db, body_rva: 0x34bf5, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x34c00 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x4997b8, case_rva: 0x334e7, body_rva: 0x34bf5, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x34c00 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x4a1648, case_rva: 0x334f3, body_rva: 0x34bf5, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x34c00 }, Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc4ec, op: CmpOp::Gt, rhs: 0x0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(2), offset: 44, op: CmpOp::Ne, rhs: 5 }, then_ops: &[Op::PatientStore { index: PatientIndex::RoomOccupant(2), offset: -52, value: 0x3, site: 0x34cbe }], else_ops: &[] }], else_ops: &[] }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x4948c8, case_rva: 0x334ff, body_rva: 0x3350b, phase: Phase::Page, ops: &[Op::Stat { kind: 0x6, slot: Val::Global(0xc4bc520), delta: Val::Const(0x14), site: 0x3351a }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x3352a }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x493b18, case_rva: 0x335f7, body_rva: 0x335ff, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x335ff }, Op::Store { addr: 0xc4cf040, value: 0x2, site: 0x34199 }, Op::Store { addr: 0xc4cf044, value: 0x1, site: 0x341a3 }, Op::Call { target: 0x3fac0, site: 0x341a9, ecx: Some(0xc4bc2e0), args: &[0xa9] }], open: None },
    Row { page_rva: 0x494148, case_rva: 0x3360e, body_rva: 0x33616, phase: Phase::Page, ops: &[Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x493e90, case_rva: 0x3368b, body_rva: 0x33693, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x33693 }, Op::Store { addr: 0xc4bc2f0, value: 0x5, site: 0x33699 }, Op::Store { addr: 0xc4bc2f4, value: 0x0, site: 0x336a3 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x4942c8, case_rva: 0x336b2, body_rva: 0x34ad6, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x34ae1 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34aeb }, Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc520), delta: Val::Const(0xa), site: 0x34aff }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x495c18, case_rva: 0x336be, body_rva: 0x34ad6, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x34ae1 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34aeb }, Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc520), delta: Val::Const(0xa), site: 0x34aff }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x4989a8, case_rva: 0x336ca, body_rva: 0x336d2, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0xa, site: 0x336d7 }, Op::Store { addr: 0xc4cefe8, value: 0x0, site: 0x336e1 }, Op::Store { addr: 0xc4cefec, value: 0x0, site: 0x336eb }, Op::Store { addr: 0xc4ceff0, value: 0x1, site: 0x33700 }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x33706 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33710 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x3371d }, Op::StoreVal { addr: 0xc4cefe0, value: Val::ActiveMinusOne, site: 0x3372a }, Op::StoreVal { addr: 0xc4cefe4, value: Val::PatientWord { index: PatientIndex::Active, offset: -60 }, site: 0x33738 }, Op::PatientStore { index: PatientIndex::Active, offset: -40, value: 0x1, site: 0x3373d }], open: None },
    Row { page_rva: 0x496bf0, case_rva: 0x33748, body_rva: 0x33754, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc554, value: 0x1, site: 0x33760 }, Op::PatientStore { index: PatientIndex::RoomOccupant(4), offset: 52, value: 0x1, site: 0x3376c }, Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc550), delta: Val::Const(0xa), site: 0x3377a }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x4987e0, case_rva: 0x337d9, body_rva: 0x337e1, phase: Phase::Page, ops: &[Op::Call { target: 0x1a2f0, site: 0x337e8, ecx: Some(0xc4bc2e0), args: &[0x6] }], open: None },
    Row { page_rva: 0x4977a8, case_rva: 0x337f2, body_rva: 0x337fa, phase: Phase::Page, ops: &[Op::ClearPatient { slot: Val::Global(0xc4bc550), site: 0x33805 }, Op::Store { addr: 0xc4bc578, value: 0xffffffff, site: 0x3380a }], open: None },
    Row { page_rva: 0x497ca0, case_rva: 0x33819, body_rva: 0x33821, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc578, value: 0xffffffff, site: 0x33821 }, Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x3382b }, Op::Store { addr: 0xc4cf040, value: 0x2, site: 0x34199 }, Op::Store { addr: 0xc4cf044, value: 0x1, site: 0x341a3 }, Op::Call { target: 0x3fac0, site: 0x341a9, ecx: Some(0xc4bc2e0), args: &[0xa9] }], open: None },
    Row { page_rva: 0x495f18, case_rva: 0x3383a, body_rva: 0x33842, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x33848 }, Op::Store { addr: 0xc4bc2f0, value: 0x5, site: 0x3384e }, Op::Store { addr: 0xc4bc2f4, value: 0x3, site: 0x33858 }, Op::StoreVal { addr: 0xc4bdf80, value: Val::GlobalAdd { addr: 0xc4bc550, delta: 1 }, site: 0x33862 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x496338, case_rva: 0x3386c, body_rva: 0x33878, phase: Phase::Page, ops: &[Op::ClearPatient { slot: Val::Global(0xc4cf420), site: 0x33920 }, Op::Store { addr: 0xc4bc578, value: 0xffffffff, site: 0x33925 }], open: None },
    Row { page_rva: 0x496050, case_rva: 0x33934, body_rva: 0x3393c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc55c, value: 0x1, site: 0x33949 }, Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc550), delta: Val::Const(0xa), site: 0x33951 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x495e10, case_rva: 0x339a9, body_rva: 0x339b5, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0xa, site: 0x339ba }, Op::Store { addr: 0xc4cefe8, value: 0x0, site: 0x339c4 }, Op::Store { addr: 0xc4cefec, value: 0x0, site: 0x339ce }, Op::StoreVal { addr: 0xc4cefe0, value: Val::Global(0xc4bc550), site: 0x339e2 }, Op::Store { addr: 0xc4ceff0, value: 0x0, site: 0x339e7 }, Op::StoreVal { addr: 0xc4cefe4, value: Val::PatientWord { index: PatientIndex::RoomOccupant(4), offset: -60 }, site: 0x339fd }, Op::PatientStore { index: PatientIndex::RoomOccupant(4), offset: -40, value: 0x1, site: 0x33a02 }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x33a08 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x496a40, case_rva: 0x33a2b, body_rva: 0x33a37, phase: Phase::Page, ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(4), offset: 40, op: CmpOp::Lt, rhs: 100 }, then_ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc2f8, op: CmpOp::Ne, rhs: 0x8 }, then_ops: &[Op::Store { addr: 0xc4bc2f8, value: 0x8, site: 0x33a78 }, Op::Se { site: 0x33ab6 }], else_ops: &[] }, Op::Load { page: 0x498840, site: 0x33acc }, Op::Store { addr: 0xc4cf3b8, value: 0xffffffed, site: 0x33ad1 }], else_ops: &[Op::Load { page: 0x496ea8, site: 0x33a55 }, Op::Store { addr: 0xc4cf3b8, value: 0x4, site: 0x33a5a }] }], open: None },
    Row { page_rva: 0x496ea8, case_rva: 0x33ae0, body_rva: 0x34a88, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc560, value: 0x1, site: 0x34aac }, Op::Store { addr: 0xc4bc574, value: 0x1, site: 0x34ab7 }, Op::ClearPatient { slot: Val::Global(0xc4bc550), site: 0x34abc }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x498840, case_rva: 0x33aec, body_rva: 0x34a90, phase: Phase::Page, ops: &[Op::SyncDayBgm { site: 0x34a90 }, Op::Store { addr: 0xc4bc560, value: 0x1, site: 0x34aac }, Op::StoreVal { addr: 0xc4bc574, value: Val::Global(0xc4bc574), site: 0x34ab7 }, Op::ClearPatient { slot: Val::Global(0xc4bc550), site: 0x34abc }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49a538, case_rva: 0x33af8, body_rva: 0x33b04, phase: Phase::Page, ops: &[Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc580), delta: Val::Const(0xa), site: 0x33b13 }, Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x33b23 }, Op::PatientStore { index: PatientIndex::RoomOccupant(5), offset: 44, value: 0x5, site: 0x33b3d }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49ac88, case_rva: 0x33c07, body_rva: 0x33c0f, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc584, value: 0x1, site: 0x33c1c }, Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc580), delta: Val::Const(0xa), site: 0x33c24 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x499ad0, case_rva: 0x33c7c, body_rva: 0x34973, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc588, value: 0x1, site: 0x34973 }, Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffd), site: 0x34984 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34994 }, Op::PatientStore { index: PatientIndex::RoomOccupant(5), offset: 12, value: 0x0, site: 0x349ae }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49b708, case_rva: 0x33c88, body_rva: 0x3496b, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc58c, value: 0x1, site: 0x3496b }, Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffd), site: 0x34984 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34994 }, Op::PatientStore { index: PatientIndex::RoomOccupant(5), offset: 12, value: 0x0, site: 0x349ae }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49bf90, case_rva: 0x33c94, body_rva: 0x348e8, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x3), site: 0x348f3 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49c038, case_rva: 0x33ca0, body_rva: 0x348e8, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x3), site: 0x348f3 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x499680, case_rva: 0x33cac, body_rva: 0x34841, phase: Phase::Page, ops: &[Op::ClearPatient { slot: Val::Global(0xc4bc580), site: 0x3485a }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x498dc8, case_rva: 0x33cb8, body_rva: 0x34841, phase: Phase::Page, ops: &[Op::ClearPatient { slot: Val::Global(0xc4bc580), site: 0x3485a }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x498ae0, case_rva: 0x33cc4, body_rva: 0x34849, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc5a4, value: 0x1, site: 0x34849 }, Op::ClearPatient { slot: Val::Global(0xc4bc580), site: 0x3485a }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x4992d8, case_rva: 0x33cd0, body_rva: 0x33a08, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x33a08 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x49a028, case_rva: 0x33cdc, body_rva: 0x33ce8, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x33cf3 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x33cfd }, Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x33d0d }, Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc580), delta: Val::Const(0xa), site: 0x33d21 }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49c968, case_rva: 0x33e5e, body_rva: 0x33e6a, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x33e75 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x33e85 }, Op::PatientStore { index: PatientIndex::RoomOccupant(6), offset: 44, value: 0x5, site: 0x33e9f }, Op::Store { addr: 0xc4bc334, value: 0x1, site: 0x33eae }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x33a08 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x49c5d8, case_rva: 0x33ff4, body_rva: 0x34000, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0x5), site: 0x3400b }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49d640, case_rva: 0x3406c, body_rva: 0x34078, phase: Phase::Page, ops: &[Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc5b0), delta: Val::Const(0xa), site: 0x34087 }, Op::Stat { kind: 0x6, slot: Val::Global(0xc4bc5b0), delta: Val::Const(0x14), site: 0x3409b }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49c128, case_rva: 0x34173, body_rva: 0x3417b, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x34180 }, Op::Call { target: 0x19da0, site: 0x3418a, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x2, site: 0x34199 }, Op::Store { addr: 0xc4cf044, value: 0x1, site: 0x341a3 }, Op::Call { target: 0x3fac0, site: 0x341a9, ecx: Some(0xc4bc2e0), args: &[0xa9] }], open: None },
    Row { page_rva: 0x49c7d0, case_rva: 0x341b3, body_rva: 0x341bf, phase: Phase::Page, ops: &[Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xa), site: 0x341ca }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49d148, case_rva: 0x34240, body_rva: 0x3424c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x34257 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34261 }, Op::Stat { kind: 0x9, slot: Val::Global(0xc4bc5b0), delta: Val::Const(0xa), site: 0x34275 }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x35ce6 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x4a0778, case_rva: 0x3433f, body_rva: 0x3434b, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34356 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34366 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x4a0e80, case_rva: 0x34429, body_rva: 0x3480e, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x34810 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x34816 }, Op::Store { addr: 0xc4bc2f0, value: 0xb, site: 0x34820 }, Op::Store { addr: 0xc4bc2f4, value: 0x2, site: 0x34837 }], open: None },
    Row { page_rva: 0x49fb78, case_rva: 0x34435, body_rva: 0x3480e, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x34810 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x34816 }, Op::Store { addr: 0xc4bc2f0, value: 0xb, site: 0x34820 }, Op::Store { addr: 0xc4bc2f4, value: 0x2, site: 0x34837 }], open: None },
    Row { page_rva: 0x4a1768, case_rva: 0x34441, body_rva: 0x3480e, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x34810 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x34816 }, Op::Store { addr: 0xc4bc2f0, value: 0xb, site: 0x34820 }, Op::Store { addr: 0xc4bc2f4, value: 0x3, site: 0x34837 }], open: None },
    Row { page_rva: 0x4a1108, case_rva: 0x3444d, body_rva: 0x34459, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xa), site: 0x34464 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x4a1930, case_rva: 0x344db, body_rva: 0x344e7, phase: Phase::Page, ops: &[Op::Stat { kind: 0x3, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x344f2 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34502 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x345f9 }, Op::Store { addr: 0xc4bc404, value: 0x1, site: 0x345fe }], open: None },
    Row { page_rva: 0x4a0010, case_rva: 0x34609, body_rva: 0x34611, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x34611 }, Op::Store { addr: 0xc4bc2f0, value: 0xb, site: 0x34617 }, Op::Store { addr: 0xc4bc2f4, value: 0x4, site: 0x34621 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x4a0328, case_rva: 0x34630, body_rva: 0x34638, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x34638 }, Op::Store { addr: 0xc4cf040, value: 0x9, site: 0x34642 }, Op::Store { addr: 0xc4cf044, value: 0x15, site: 0x3464c }], open: None },
    Row { page_rva: 0x49f200, case_rva: 0x3465b, body_rva: 0x347e9, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x12, site: 0x347f0 }, Op::Store { addr: 0xc4bdf5c, value: 0x2, site: 0x347fa }, Op::Call { target: 0x45450, site: 0x34804, ecx: Some(0xc4bdf58), args: &[0x5] }], open: None },
    Row { page_rva: 0x49f950, case_rva: 0x34667, body_rva: 0x347e9, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x12, site: 0x347f0 }, Op::Store { addr: 0xc4bdf5c, value: 0x2, site: 0x347fa }, Op::Call { target: 0x45450, site: 0x34804, ecx: Some(0xc4bdf58), args: &[0x5] }], open: None },
    Row { page_rva: 0x4a0490, case_rva: 0x34673, body_rva: 0x3467b, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc2f0, value: 0x5, site: 0x3467b }, Op::Store { addr: 0xc4bc2f4, value: 0x4, site: 0x34685 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x49e5a0, case_rva: 0x34694, body_rva: 0x3469c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x3469c }, Op::Store { addr: 0xc4be12c, value: 0x2, site: 0x346a6 }], open: None },
    Row { page_rva: 0x4a1270, case_rva: 0x346b5, body_rva: 0x346bd, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x11, site: 0x346bd }, Op::Store { addr: 0xc4bc340, value: 0x3, site: 0x346c7 }], open: None },
    Row { page_rva: 0x49ef30, case_rva: 0x346d6, body_rva: 0x346de, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x346e3 }, Op::Call { target: 0x19da0, site: 0x346ed, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x14, site: 0x346f2 }, Op::Store { addr: 0xc4cf044, value: 0x14, site: 0x346fc }], open: None },
    Row { page_rva: 0x49de50, case_rva: 0x3470b, body_rva: 0x34737, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x34742 }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x3474c }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34756 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49dbe0, case_rva: 0x34713, body_rva: 0x34737, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x34742 }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x3474c }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34756 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49e078, case_rva: 0x3471b, body_rva: 0x34737, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x34742 }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x3474c }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34756 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49d9e8, case_rva: 0x34723, body_rva: 0x34737, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x34742 }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x3474c }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34756 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    Row { page_rva: 0x49e318, case_rva: 0x3472b, body_rva: 0x34737, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x34742 }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x3474c }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x34756 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x34acc }], open: None },
    // -- phase2 --
    Row { page_rva: 0x48be98, case_rva: 0x35f1d, body_rva: 0x35f24, phase: Phase::Tail, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc4ec, op: CmpOp::Gt, rhs: 0x0 }, then_ops: &[Op::PatientStore { index: PatientIndex::RoomOccupant(2), offset: -52, value: 0x2, site: 0x35f3c }], else_ops: &[] }], open: None },
    Row { page_rva: 0x48bdf0, case_rva: 0x35f4d, body_rva: 0x35f54, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bc3d8, value: 0x1, site: 0x35f54 }, Op::Store { addr: 0xc4bc3c4, value: 0x1, site: 0x35f5e }], open: None },
    Row { page_rva: 0x48bd30, case_rva: 0x35f6f, body_rva: 0x35f76, phase: Phase::Tail, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc57c, op: CmpOp::Gt, rhs: 0x0 }, then_ops: &[Op::PatientStore { index: PatientIndex::RoomOccupant(5), offset: -52, value: 0x1, site: 0x35f8e }], else_ops: &[] }], open: None },
    Row { page_rva: 0x48c258, case_rva: 0x35f9f, body_rva: 0x35faa, phase: Phase::Tail, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc51c, op: CmpOp::Gt, rhs: 0x0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(3), offset: -28, op: CmpOp::Eq, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(3), offset: -8, op: CmpOp::Eq, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(3), offset: 0, op: CmpOp::Gt, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(3), offset: 4, op: CmpOp::Gt, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc524, op: CmpOp::Eq, rhs: 0x1 }, then_ops: &[Op::PatientStore { index: PatientIndex::RoomOccupant(3), offset: -52, value: 0x3, site: 0x36003 }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], open: None },
    Row { page_rva: 0x48bd90, case_rva: 0x36014, body_rva: 0x3601f, phase: Phase::Tail, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc51c, op: CmpOp::Gt, rhs: 0x0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(3), offset: -28, op: CmpOp::Eq, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(3), offset: -8, op: CmpOp::Eq, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(3), offset: 0, op: CmpOp::Gt, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(3), offset: 4, op: CmpOp::Gt, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(3), offset: 44, op: CmpOp::Ne, rhs: 5 }, then_ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc528, op: CmpOp::Eq, rhs: 0xffffffff }, then_ops: &[Op::Store { addr: 0xc4bc530, value: 0x1, site: 0x3608f }, Op::Load { page: 0x4948c8, site: 0x36099 }, Op::Store { addr: 0xc4cf3b8, value: 0x3, site: 0x3609e }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], open: None },
    Row { page_rva: 0x48bbb0, case_rva: 0x360af, body_rva: 0x360ba, phase: Phase::Tail, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc4bc, op: CmpOp::Gt, rhs: 0x0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(1), offset: -28, op: CmpOp::Eq, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(1), offset: -8, op: CmpOp::Eq, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(1), offset: 0, op: CmpOp::Gt, rhs: 0 }, then_ops: &[Op::Branch { cond: Cond::PatientCmp { index: PatientIndex::RoomOccupant(1), offset: 4, op: CmpOp::Gt, rhs: 0 }, then_ops: &[Op::PatientStore { index: PatientIndex::RoomOccupant(1), offset: -52, value: 0x3, site: 0x36106 }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], else_ops: &[] }], open: None },
    Row { page_rva: 0x48c828, case_rva: 0x36117, body_rva: 0x36b3d, phase: Phase::Tail, ops: &[Op::Load { page: 0x48ccd8, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48ca20, case_rva: 0x36122, body_rva: 0x36b36, phase: Phase::Tail, ops: &[Op::Load { page: 0x48cc00, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48c738, case_rva: 0x3612d, body_rva: 0x36b2f, phase: Phase::Tail, ops: &[Op::Load { page: 0x48cd68, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48c6c0, case_rva: 0x36138, body_rva: 0x36b28, phase: Phase::Tail, ops: &[Op::Load { page: 0x48d050, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48cac8, case_rva: 0x36143, body_rva: 0x36b21, phase: Phase::Tail, ops: &[Op::Load { page: 0x48d110, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48c918, case_rva: 0x3614e, body_rva: 0x36b1a, phase: Phase::Tail, ops: &[Op::Load { page: 0x48ce58, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48c648, case_rva: 0x36159, body_rva: 0x36b13, phase: Phase::Tail, ops: &[Op::Load { page: 0x48d1d0, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48c9c0, case_rva: 0x36164, body_rva: 0x36b0c, phase: Phase::Tail, ops: &[Op::Load { page: 0x48cb70, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48c7c8, case_rva: 0x3616f, body_rva: 0x36b05, phase: Phase::Tail, ops: &[Op::Load { page: 0x48ced0, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48cb10, case_rva: 0x3617a, body_rva: 0x36afe, phase: Phase::Tail, ops: &[Op::Load { page: 0x48cde0, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48c5d0, case_rva: 0x36185, body_rva: 0x36af7, phase: Phase::Tail, ops: &[Op::Load { page: 0x48d170, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48c888, case_rva: 0x36190, body_rva: 0x36aa8, phase: Phase::Tail, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc560, op: CmpOp::Ne, rhs: 0x1 }, then_ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc560, op: CmpOp::Eq, rhs: 0x0 }, then_ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc360, op: CmpOp::Eq, rhs: 0x1 }, then_ops: &[Op::Load { page: 0x48cfd8, site: 0x36b47 }], else_ops: &[] }], else_ops: &[] }], else_ops: &[Op::Branch { cond: Cond::GlobalCmpGlobal { lhs: 0xc4bc360, op: CmpOp::Ne, rhs: 0xc4bc560 }, then_ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc360, op: CmpOp::Eq, rhs: 0x0 }, then_ops: &[Op::Load { page: 0x48cc60, site: 0x36b47 }], else_ops: &[] }], else_ops: &[Op::Load { page: 0x48cf60, site: 0x36b47 }] }] }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48c960, case_rva: 0x3619b, body_rva: 0x36a9e, phase: Phase::Tail, ops: &[Op::Load { page: 0x48d0b0, site: 0x36b47 }, Op::Store { addr: 0xc4cf430, value: 0x4, site: 0x36b9a }, Op::Store { addr: 0xc4cf458, value: 0xff, site: 0x36ba4 }, Op::CgUnlock { id: Val::Const(0x4), site: 0x36bae }], open: None },
    Row { page_rva: 0x48ccd8, case_rva: 0x361a6, body_rva: 0x36a03, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48cc00, case_rva: 0x361b1, body_rva: 0x36a03, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48cd68, case_rva: 0x361bc, body_rva: 0x36a03, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48d050, case_rva: 0x361c7, body_rva: 0x36a03, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48d110, case_rva: 0x361d2, body_rva: 0x36a03, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48ce58, case_rva: 0x361dd, body_rva: 0x36a03, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48d1d0, case_rva: 0x361e8, body_rva: 0x36a03, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48cb70, case_rva: 0x361f3, body_rva: 0x36a03, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48ced0, case_rva: 0x361fe, body_rva: 0x36a03, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48cde0, case_rva: 0x36209, body_rva: 0x36a03, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48d170, case_rva: 0x36214, body_rva: 0x36a03, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48cf60, case_rva: 0x3621f, body_rva: 0x36a1c, phase: Phase::Tail, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc2f8, op: CmpOp::Ne, rhs: 0xa }, then_ops: &[Op::Store { addr: 0xc4bc2f8, value: 0xa, site: 0x36a2b }, Op::Se { site: 0x36a6d }], else_ops: &[] }, Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48cc60, case_rva: 0x3622a, body_rva: 0x36a1c, phase: Phase::Tail, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc2f8, op: CmpOp::Ne, rhs: 0xa }, then_ops: &[Op::Store { addr: 0xc4bc2f8, value: 0xa, site: 0x36a2b }, Op::Se { site: 0x36a6d }], else_ops: &[] }, Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48cfd8, case_rva: 0x36235, body_rva: 0x36a1c, phase: Phase::Tail, ops: &[Op::Branch { cond: Cond::GlobalCmp { addr: 0xc4bc2f8, op: CmpOp::Ne, rhs: 0xa }, then_ops: &[Op::Store { addr: 0xc4bc2f8, value: 0xa, site: 0x36a2b }, Op::Se { site: 0x36a6d }], else_ops: &[] }, Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x48d0b0, case_rva: 0x36240, body_rva: 0x36a79, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x4854a8, case_rva: 0x3624b, body_rva: 0x36256, phase: Phase::Tail, ops: &[Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x36261 }, Op::Store { addr: 0xc4bdf6c, value: 0x0, site: 0x362f4 }, Op::Store { addr: 0xc4bdf5c, value: 0x8, site: 0x362fe }, Op::Store { addr: 0xc4bdf74, value: 0x4, site: 0x3630d }, Op::Store { addr: 0xc4bc338, value: 0x0, site: 0x3631c }, Op::Store { addr: 0xc4bc324, value: 0x1, site: 0x36326 }, Op::QuadStore { addr: 0xc4bd310, words: [0x0, 0x0, 0x0, 0x0], site: 0x36330 }, Op::Store { addr: 0xc4bd320, value: 0x0, site: 0x36337 }, Op::Store { addr: 0xc4bd324, value: 0x0, site: 0x36341 }, Op::Store { addr: 0xc4bd328, value: 0x0, site: 0x3634b }], open: None },
    Row { page_rva: 0x487908, case_rva: 0x36375, body_rva: 0x368f2, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x368fd }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x36907 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x36911 }, Op::Store { addr: 0xc4bd320, value: 0x0, site: 0x369a4 }, Op::QuadStore { addr: 0xc4bd310, words: [0x0, 0x0, 0x0, 0x0], site: 0x369ae }, Op::Store { addr: 0xc4bd324, value: 0x0, site: 0x369b5 }, Op::Store { addr: 0xc4bd328, value: 0x0, site: 0x369c4 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x369f7 }], open: None },
    Row { page_rva: 0x487c08, case_rva: 0x36380, body_rva: 0x368f2, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x368fd }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x36907 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x36911 }, Op::Store { addr: 0xc4bd320, value: 0x0, site: 0x369a4 }, Op::QuadStore { addr: 0xc4bd310, words: [0x0, 0x0, 0x0, 0x0], site: 0x369ae }, Op::Store { addr: 0xc4bd324, value: 0x0, site: 0x369b5 }, Op::Store { addr: 0xc4bd328, value: 0x0, site: 0x369c4 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x369f7 }], open: None },
    Row { page_rva: 0x485b50, case_rva: 0x3638b, body_rva: 0x368f2, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x368fd }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x36907 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x36911 }, Op::Store { addr: 0xc4bd320, value: 0x0, site: 0x369a4 }, Op::QuadStore { addr: 0xc4bd310, words: [0x0, 0x0, 0x0, 0x0], site: 0x369ae }, Op::Store { addr: 0xc4bd324, value: 0x0, site: 0x369b5 }, Op::Store { addr: 0xc4bd328, value: 0x0, site: 0x369c4 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x369f7 }], open: None },
    Row { page_rva: 0x486918, case_rva: 0x36396, body_rva: 0x368f2, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x368fd }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x36907 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x36911 }, Op::Store { addr: 0xc4bd320, value: 0x0, site: 0x369a4 }, Op::QuadStore { addr: 0xc4bd310, words: [0x0, 0x0, 0x0, 0x0], site: 0x369ae }, Op::Store { addr: 0xc4bd324, value: 0x0, site: 0x369b5 }, Op::Store { addr: 0xc4bd328, value: 0x0, site: 0x369c4 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x369f7 }], open: None },
    Row { page_rva: 0x486090, case_rva: 0x363a1, body_rva: 0x368f2, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x368fd }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x36907 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x36911 }, Op::Store { addr: 0xc4bd320, value: 0x0, site: 0x369a4 }, Op::QuadStore { addr: 0xc4bd310, words: [0x0, 0x0, 0x0, 0x0], site: 0x369ae }, Op::Store { addr: 0xc4bd324, value: 0x0, site: 0x369b5 }, Op::Store { addr: 0xc4bd328, value: 0x0, site: 0x369c4 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x369f7 }], open: None },
    Row { page_rva: 0x4850e8, case_rva: 0x363ac, body_rva: 0x368f2, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x368fd }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x36907 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x36911 }, Op::Store { addr: 0xc4bd320, value: 0x0, site: 0x369a4 }, Op::QuadStore { addr: 0xc4bd310, words: [0x0, 0x0, 0x0, 0x0], site: 0x369ae }, Op::Store { addr: 0xc4bd324, value: 0x0, site: 0x369b5 }, Op::Store { addr: 0xc4bd328, value: 0x0, site: 0x369c4 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x369f7 }], open: None },
    Row { page_rva: 0x486498, case_rva: 0x363b7, body_rva: 0x368f2, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x368fd }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x36907 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x36911 }, Op::Store { addr: 0xc4bd320, value: 0x0, site: 0x369a4 }, Op::QuadStore { addr: 0xc4bd310, words: [0x0, 0x0, 0x0, 0x0], site: 0x369ae }, Op::Store { addr: 0xc4bd324, value: 0x0, site: 0x369b5 }, Op::Store { addr: 0xc4bd328, value: 0x0, site: 0x369c4 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x369f7 }], open: None },
    Row { page_rva: 0x487488, case_rva: 0x363c2, body_rva: 0x368f2, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x368fd }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x36907 }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffff6), site: 0x36911 }, Op::Store { addr: 0xc4bd320, value: 0x0, site: 0x369a4 }, Op::QuadStore { addr: 0xc4bd310, words: [0x0, 0x0, 0x0, 0x0], site: 0x369ae }, Op::Store { addr: 0xc4bd324, value: 0x0, site: 0x369b5 }, Op::Store { addr: 0xc4bd328, value: 0x0, site: 0x369c4 }, Op::Stat { kind: 0x1, slot: Val::Const(0x0), delta: Val::Const(0x1), site: 0x369f7 }], open: None },
    Row { page_rva: 0x48efb8, case_rva: 0x363cd, body_rva: 0x36803, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x36808 }, Op::Call { target: 0x19da0, site: 0x36812, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0xb, site: 0x36827 }, Op::Store { addr: 0xc4cf044, value: 0xb, site: 0x3682c }], open: None },
    Row { page_rva: 0x4918c8, case_rva: 0x363d8, body_rva: 0x36803, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x36808 }, Op::Call { target: 0x19da0, site: 0x36812, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0xc, site: 0x36845 }, Op::Store { addr: 0xc4cf044, value: 0xc, site: 0x3684a }], open: None },
    Row { page_rva: 0x491268, case_rva: 0x363e3, body_rva: 0x36803, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x36808 }, Op::Call { target: 0x19da0, site: 0x36812, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0xd, site: 0x36863 }, Op::Store { addr: 0xc4cf044, value: 0xd, site: 0x36868 }], open: None },
    Row { page_rva: 0x493da0, case_rva: 0x363ee, body_rva: 0x36803, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x36808 }, Op::Call { target: 0x19da0, site: 0x36812, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0xe, site: 0x36881 }, Op::Store { addr: 0xc4cf044, value: 0xe, site: 0x36886 }], open: None },
    Row { page_rva: 0x496758, case_rva: 0x363f9, body_rva: 0x36803, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x36808 }, Op::Call { target: 0x19da0, site: 0x36812, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0xf, site: 0x3689f }, Op::Store { addr: 0xc4cf044, value: 0xf, site: 0x368a4 }], open: None },
    Row { page_rva: 0x499398, case_rva: 0x36404, body_rva: 0x36803, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x36808 }, Op::Call { target: 0x19da0, site: 0x36812, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x10, site: 0x368bd }, Op::Store { addr: 0xc4cf044, value: 0x10, site: 0x368c2 }], open: None },
    Row { page_rva: 0x49c218, case_rva: 0x3640f, body_rva: 0x36803, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x36808 }, Op::Call { target: 0x19da0, site: 0x36812, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x13, site: 0x368e1 }, Op::Store { addr: 0xc4cf044, value: 0x13, site: 0x368e6 }], open: None },
    Row { page_rva: 0x4a2080, case_rva: 0x3641a, body_rva: 0x366f7, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x366fc }, Op::Call { target: 0x19da0, site: 0x36706, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x1, site: 0x3671f }, Op::Store { addr: 0xc4cf044, value: 0x1, site: 0x36729 }, Op::CgUnlock { id: Val::Const(0xa9), site: 0x36733 }], open: None },
    Row { page_rva: 0x4a2a58, case_rva: 0x36425, body_rva: 0x366f7, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x366fc }, Op::Call { target: 0x19da0, site: 0x36706, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x2, site: 0x36750 }, Op::Store { addr: 0xc4cf044, value: 0x2, site: 0x3675a }, Op::CgUnlock { id: Val::Const(0xa9), site: 0x36764 }], open: None },
    Row { page_rva: 0x4a2770, case_rva: 0x36430, body_rva: 0x366f7, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x366fc }, Op::Call { target: 0x19da0, site: 0x36706, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x3, site: 0x36781 }, Op::Store { addr: 0xc4cf044, value: 0x2, site: 0x3678b }, Op::CgUnlock { id: Val::Const(0xa9), site: 0x36795 }], open: None },
    Row { page_rva: 0x4a2548, case_rva: 0x3643b, body_rva: 0x366f7, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x366fc }, Op::Call { target: 0x19da0, site: 0x36706, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x4, site: 0x367b2 }, Op::Store { addr: 0xc4cf044, value: 0x1, site: 0x367bc }, Op::CgUnlock { id: Val::Const(0xa9), site: 0x367c6 }], open: None },
    Row { page_rva: 0x4a1e40, case_rva: 0x36446, body_rva: 0x366f7, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x366fc }, Op::Call { target: 0x19da0, site: 0x36706, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x8, site: 0x367d9 }, Op::Store { addr: 0xc4cf044, value: 0x3, site: 0x367e3 }, Op::CgUnlock { id: Val::Const(0xa9), site: 0x367f7 }], open: None },
    Row { page_rva: 0x4a1db0, case_rva: 0x36451, body_rva: 0x36458, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x3645d }, Op::Call { target: 0x19da0, site: 0x36467, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x11, site: 0x3646c }], open: None },
    Row { page_rva: 0x4a2038, case_rva: 0x3647d, body_rva: 0x36484, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0xa, site: 0x36489 }, Op::Store { addr: 0xc4cefe8, value: 0x0, site: 0x36493 }, Op::Store { addr: 0xc4cefec, value: 0x0, site: 0x3649d }, Op::Store { addr: 0xc4cefe0, value: 0xffffffff, site: 0x364b1 }, Op::Store { addr: 0xc4cefe4, value: 0x0, site: 0x364bb }, Op::StoreVal { addr: 0xc4ceff0, value: Val::Global(0xc4bc334), site: 0x364c5 }], open: None },
    Row { page_rva: 0x4a2b30, case_rva: 0x364d1, body_rva: 0x364dc, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x364dc }, Op::Stat { kind: 0x4, slot: Val::Const(0x0), delta: Val::Const(0xfffffffb), site: 0x36581 }], open: None },
    Row { page_rva: 0x4a20f8, case_rva: 0x3658d, body_rva: 0x36594, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36594 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x3659e }, Op::Store { addr: 0xc4bc2f0, value: 0x0, site: 0x365a8 }], open: None },
    Row { page_rva: 0x4a2920, case_rva: 0x365b9, body_rva: 0x366c8, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x366c8 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x366d2 }, Op::Store { addr: 0xc4bc2f0, value: 0xa, site: 0x366dc }, Op::Store { addr: 0xc4bc2f4, value: 0x1, site: 0x366e6 }], open: None },
    Row { page_rva: 0x4a24b8, case_rva: 0x365c4, body_rva: 0x366c8, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x366c8 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x366d2 }, Op::Store { addr: 0xc4bc2f0, value: 0xa, site: 0x366dc }, Op::Store { addr: 0xc4bc2f4, value: 0x1, site: 0x366e6 }], open: None },
    Row { page_rva: 0x4a2878, case_rva: 0x365cf, body_rva: 0x365d6, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x365db }, Op::Call { target: 0x19da0, site: 0x365e5, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x12, site: 0x365ea }], open: None },
    Row { page_rva: 0x4a2848, case_rva: 0x365fb, body_rva: 0x36602, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x36607 }, Op::Call { target: 0x19da0, site: 0x36611, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x6, site: 0x36616 }], open: None },
    Row { page_rva: 0x4a23b0, case_rva: 0x36627, body_rva: 0x36699, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36699 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x366a3 }, Op::Store { addr: 0xc4bc2f0, value: 0xa, site: 0x366ad }, Op::Store { addr: 0xc4bc2f4, value: 0x3, site: 0x366b7 }], open: None },
    Row { page_rva: 0x4a2668, case_rva: 0x36632, body_rva: 0x36699, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36699 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x366a3 }, Op::Store { addr: 0xc4bc2f0, value: 0xa, site: 0x366ad }, Op::Store { addr: 0xc4bc2f4, value: 0x3, site: 0x366b7 }], open: None },
    Row { page_rva: 0x4a29c8, case_rva: 0x3663d, body_rva: 0x36644, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x13, site: 0x36647 }, Op::Store { addr: 0xc4bbdf4, value: 0x0, site: 0x36658 }], open: None },
    Row { page_rva: 0x4a21e8, case_rva: 0x36669, body_rva: 0x36674, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x36674 }, Op::Store { addr: 0xc4cf040, value: 0x7, site: 0x3667e }, Op::Store { addr: 0xc4cf044, value: 0xa, site: 0x36688 }], open: None },
];

/// Look a dispatch key up in one phase (linear search over [`ROWS`]).
pub fn row(page_rva: u32, phase: Phase) -> Option<&'static Row> {
    ROWS.iter()
        .find(|row| row.page_rva == page_rva && row.phase == phase)
}

/// Capacity of [`EvalTrace`]; the longest combined Page + Tail execution path
/// across all 263 rows executes 12 operations.
pub const EVAL_CAPACITY: usize = 24;

/// A concrete operation executed during scheduler evaluation for one state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedOp {
    Se { site: u32 },
    Load { page: u32, site: u32 },
    Reset { anchor: Option<u32>, site: u32 },
    Store { addr: u32, value: u32, site: u32 },
    PatientStore { index: usize, offset: i32, value: u32, site: u32 },
    ScriptObjStore { offset: u32, value: u32, site: u32 },
    Stat { kind: u32, slot: u32, delta: i32, site: u32 },
    ClearPatient { slot: u32, site: u32 },
    SyncDayBgm { site: u32 },
    CgUnlock { id: u32, site: u32 },
    QuadStore { addr: u32, words: [u32; 4], site: u32 },
    Call { target: u32, site: u32, ecx: Option<u32>, args_head: [u32; 4], args_len: u8 },
}

/// Fixed-capacity `Copy` trace of resolved operations emitted by one dispatch.
#[derive(Clone, Copy, Debug)]
pub struct EvalTrace {
    ops: [ResolvedOp; EVAL_CAPACITY],
    len: u8,
}

impl Default for EvalTrace {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for EvalTrace {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for EvalTrace {}

impl EvalTrace {
    pub const fn new() -> Self {
        Self {
            ops: [ResolvedOp::Se { site: 0 }; EVAL_CAPACITY],
            len: 0,
        }
    }

    pub fn push(&mut self, op: ResolvedOp) {
        let idx = usize::from(self.len);
        if idx < EVAL_CAPACITY {
            self.ops[idx] = op;
            self.len += 1;
        }
    }

    pub fn as_slice(&self) -> &[ResolvedOp] {
        &self.ops[..usize::from(self.len)]
    }
}

/// Native globals and runtime state read and mutated by `0x315a0` (`schedule::ROWS`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchedState {
    // Persistent 0xC4BC318 block scalars (`save::SLOT_SPANS`)
    pub funds: i32,
    pub stage: i32,
    pub day: u32,
    pub week: u32,
    pub security: i32,
    pub outbreak: i32,
    pub outing_story: i32,
    pub prologue_active: i32,
    pub exam_toggle: i32,
    pub day_phase: i32,
    pub saved_day_phase: i32,
    pub story_unlock: i32,
    pub research_points: i32,
    pub skills: [i32; SLOT_SKILL_COUNT],
    pub command_alerts: [i32; SLOT_COMMAND_ALERT_COUNT],
    pub network_alerts: [i32; SLOT_NETWORK_SLOT_COUNT],
    pub network_unlocks: [i32; SLOT_NETWORK_SLOT_COUNT],
    pub exam_items: [i32; SLOT_EXAM_ITEM_COUNT],
    pub outing_destinations: [i32; SLOT_OUTING_DEST_COUNT],
    pub outing_enabled: i32,
    pub event_flags: [i32; SLOT_EVENT_FLAG_COUNT],
    pub rooms: [WardRoomEntry; SLOT_ROOM_COUNT],
    pub records: RecordBlock,
    // Controller & audio globals (`0xC4BC2E4..0xC4BC2F8`)
    pub controller_target: u32,
    pub controller_dest: u32,
    pub controller_sub: u32,
    pub bgm_id: u32,
    // Script & HUD gate globals (`0xC4BDF58..0xC4BDF8C`)
    pub script_state: u32,
    pub screen_state: u32,
    pub transition: u32,
    pub bar_gate: u32,
    pub bar_sub_var: u32,
    pub active_patient: u32,
    pub bar_hover: u32,
    pub script_selected_patient: u32,
    // Side-effect logs & auxiliary UI registers
    pub cg_unlocked: [bool; 256],
    pub commissions_granted: [bool; 16],
    pub script_obj_words: [(u32, u32); 8],
    pub script_obj_len: u8,
    pub scratch: [(u32, u32); 64],
    pub scratch_len: u8,
    pub rng_state: u64,
}

impl Default for SchedState {
    fn default() -> Self {
        Self::new()
    }
}

impl SchedState {
    /// Zeroed BSS state (`0xC4BC318..`), plus default non-zero LCG seed.
    pub const fn new() -> Self {
        Self {
            funds: 0,
            stage: 0,
            day: 0,
            week: 0,
            security: 0,
            outbreak: 0,
            outing_story: 0,
            prologue_active: 0,
            exam_toggle: 0,
            day_phase: 0,
            saved_day_phase: 0,
            story_unlock: 0,
            research_points: 0,
            skills: [0; SLOT_SKILL_COUNT],
            command_alerts: [0; SLOT_COMMAND_ALERT_COUNT],
            network_alerts: [0; SLOT_NETWORK_SLOT_COUNT],
            network_unlocks: [0; SLOT_NETWORK_SLOT_COUNT],
            exam_items: [0; SLOT_EXAM_ITEM_COUNT],
            outing_destinations: [0; SLOT_OUTING_DEST_COUNT],
            outing_enabled: 0,
            event_flags: [0; SLOT_EVENT_FLAG_COUNT],
            rooms: [WardRoomEntry {
                occupied: 0,
                patient_index: 0,
                state: [0; WARD_ROOM_STATE_WORDS],
                button_state: 0,
                status: 0,
            }; SLOT_ROOM_COUNT],
            records: RecordBlock::zeroed(),
            controller_target: 0,
            controller_dest: 0,
            controller_sub: 0,
            bgm_id: 0,
            script_state: 0,
            screen_state: 0,
            transition: 0,
            bar_gate: 0,
            bar_sub_var: 0,
            active_patient: 0,
            bar_hover: 0,
            script_selected_patient: 0,
            cg_unlocked: [false; 256],
            commissions_granted: [false; 16],
            script_obj_words: [(0, 0); 8],
            script_obj_len: 0,
            scratch: [(0, 0); 64],
            scratch_len: 0,
            rng_state: 1,
        }
    }

    pub fn next_rand(&mut self) -> u32 {
        // MSVC-compatible 15-bit rand() over deterministic state.
        self.rng_state = self.rng_state.wrapping_mul(214_013).wrapping_add(2_531_011);
        ((self.rng_state >> 16) & 0x7fff) as u32
    }

    pub fn read_global(&self, addr: u32) -> u32 {
        if (0x0c4bc_60c..0x0c4bc_e2c).contains(&addr) {
            let rel = (addr - 0x0c4bc_60c) as usize;
            let slot = rel / 0xA0;
            let off = (rel % 0xA0) as i32 - RECORD_BASE_OFFSET;
            return self
                .records
                .get(slot)
                .and_then(|r| r.word(off))
                .unwrap_or(0) as u32;
        }
        if (0x0c4bc_48c..0x0c4bc_60c).contains(&addr) {
            let rel = (addr - 0x0c4bc_48c) as usize;
            let room = rel / 0x30;
            let word = (rel % 0x30) / 4;
            if let Some(r) = self.rooms.get(room) {
                return match word {
                    0 => r.occupied as u32,
                    1 => r.patient_index as u32,
                    2..=9 => r.state[word - 2] as u32,
                    10 => r.button_state as u32,
                    11 => r.status as u32,
                    _ => 0,
                };
            }
        }
        match addr {
            0x0c4bc_2e4 => self.controller_target,
            0x0c4bc_2f0 => self.controller_dest,
            0x0c4bc_2f4 => self.controller_sub,
            0x0c4bc_2f8 => self.bgm_id,
            0x0c4bc_318 => self.funds as u32,
            0x0c4bc_31c => self.stage as u32,
            0x0c4bc_320 => self.day,
            0x0c4bc_324 => self.week,
            0x0c4bc_328 => self.security as u32,
            0x0c4bc_330 => self.outbreak as u32,
            0x0c4bc_334 => self.outing_story as u32,
            0x0c4bc_338 => self.prologue_active as u32,
            0x0c4bc_33c => self.exam_toggle as u32,
            0x0c4bc_340 => self.day_phase as u32,
            0x0c4bc_344 => self.saved_day_phase as u32,
            0x0c4bc_348 => self.story_unlock as u32,
            0x0c4bc_34c => self.research_points as u32,
            0x0c4bc_354..=0x0c4bc_38c if (addr - 0x0c4bc_354) % 4 == 0 => {
                self.skills[((addr - 0x0c4bc_354) / 4) as usize] as u32
            }
            0x0c4bc_3a0..=0x0c4bc_3b4 if (addr - 0x0c4bc_3a0) % 4 == 0 => {
                self.command_alerts[((addr - 0x0c4bc_3a0) / 4) as usize] as u32
            }
            0x0c4bc_3b8..=0x0c4bc_3c8 if (addr - 0x0c4bc_3b8) % 4 == 0 => {
                self.network_alerts[((addr - 0x0c4bc_3b8) / 4) as usize] as u32
            }
            0x0c4bc_3cc..=0x0c4bc_3dc if (addr - 0x0c4bc_3cc) % 4 == 0 => {
                self.network_unlocks[((addr - 0x0c4bc_3cc) / 4) as usize] as u32
            }
            0x0c4bc_3e0..=0x0c4bc_3ec if (addr - 0x0c4bc_3e0) % 4 == 0 => {
                self.exam_items[((addr - 0x0c4bc_3e0) / 4) as usize] as u32
            }
            0x0c4bc_3f0..=0x0c4bc_3fc if (addr - 0x0c4bc_3f0) % 4 == 0 => {
                self.outing_destinations[((addr - 0x0c4bc_3f0) / 4) as usize] as u32
            }
            0x0c4bc_400 => self.outing_enabled as u32,
            0x0c4bc_404..=0x0c4bc_410 if (addr - 0x0c4bc_404) % 4 == 0 => {
                self.event_flags[((addr - 0x0c4bc_404) / 4) as usize] as u32
            }
            0x0c4bd_f58 => self.script_state,
            0x0c4bd_f5c => self.screen_state,
            0x0c4bd_f6c => self.transition,
            0x0c4bd_f78 => self.bar_gate,
            0x0c4bd_f7c => self.bar_sub_var,
            0x0c4bd_f80 => self.active_patient,
            0x0c4bd_f88 => self.bar_hover,
            0x0c4cf_420 => self.script_selected_patient,
            other => self.read_scratch(other),
        }
    }

    pub fn write_global(&mut self, addr: u32, value: u32) {
        if (0x0c4bc_60c..0x0c4bc_e2c).contains(&addr) {
            let rel = (addr - 0x0c4bc_60c) as usize;
            let slot = rel / 0xA0;
            let off = (rel % 0xA0) as i32 - RECORD_BASE_OFFSET;
            if let Ok(rec) = self.records.get_mut(slot) {
                let _ = rec.set_word(off, value as i32);
            }
            return;
        }
        if (0x0c4bc_48c..0x0c4bc_60c).contains(&addr) {
            let rel = (addr - 0x0c4bc_48c) as usize;
            let room = rel / 0x30;
            let word = (rel % 0x30) / 4;
            if let Some(r) = self.rooms.get_mut(room) {
                match word {
                    0 => r.occupied = value as i32,
                    1 => r.patient_index = value as i32,
                    2..=9 => r.state[word - 2] = value as i32,
                    10 => r.button_state = value as i32,
                    11 => r.status = value as i32,
                    _ => {}
                }
            }
            return;
        }
        match addr {
            0x0c4bc_2e4 => self.controller_target = value,
            0x0c4bc_2f0 => self.controller_dest = value,
            0x0c4bc_2f4 => self.controller_sub = value,
            0x0c4bc_2f8 => self.bgm_id = value,
            0x0c4bc_318 => self.funds = value as i32,
            0x0c4bc_31c => self.stage = value as i32,
            0x0c4bc_320 => self.day = value,
            0x0c4bc_324 => self.week = value,
            0x0c4bc_328 => self.security = value as i32,
            0x0c4bc_330 => self.outbreak = value as i32,
            0x0c4bc_334 => self.outing_story = value as i32,
            0x0c4bc_338 => self.prologue_active = value as i32,
            0x0c4bc_33c => self.exam_toggle = value as i32,
            0x0c4bc_340 => self.day_phase = value as i32,
            0x0c4bc_344 => self.saved_day_phase = value as i32,
            0x0c4bc_348 => self.story_unlock = value as i32,
            0x0c4bc_34c => self.research_points = value as i32,
            0x0c4bc_354..=0x0c4bc_38c if (addr - 0x0c4bc_354) % 4 == 0 => {
                self.skills[((addr - 0x0c4bc_354) / 4) as usize] = value as i32;
            }
            0x0c4bc_3a0..=0x0c4bc_3b4 if (addr - 0x0c4bc_3a0) % 4 == 0 => {
                self.command_alerts[((addr - 0x0c4bc_3a0) / 4) as usize] = value as i32;
            }
            0x0c4bc_3b8..=0x0c4bc_3c8 if (addr - 0x0c4bc_3b8) % 4 == 0 => {
                self.network_alerts[((addr - 0x0c4bc_3b8) / 4) as usize] = value as i32;
            }
            0x0c4bc_3cc..=0x0c4bc_3dc if (addr - 0x0c4bc_3cc) % 4 == 0 => {
                self.network_unlocks[((addr - 0x0c4bc_3cc) / 4) as usize] = value as i32;
            }
            0x0c4bc_3e0..=0x0c4bc_3ec if (addr - 0x0c4bc_3e0) % 4 == 0 => {
                self.exam_items[((addr - 0x0c4bc_3e0) / 4) as usize] = value as i32;
            }
            0x0c4bc_3f0..=0x0c4bc_3fc if (addr - 0x0c4bc_3f0) % 4 == 0 => {
                self.outing_destinations[((addr - 0x0c4bc_3f0) / 4) as usize] = value as i32;
            }
            0x0c4bc_400 => self.outing_enabled = value as i32,
            0x0c4bc_404..=0x0c4bc_410 if (addr - 0x0c4bc_404) % 4 == 0 => {
                self.event_flags[((addr - 0x0c4bc_404) / 4) as usize] = value as i32;
            }
            0x0c4bd_f58 => self.script_state = value,
            0x0c4bd_f5c => self.screen_state = value,
            0x0c4bd_f6c => self.transition = value,
            0x0c4bd_f78 => self.bar_gate = value,
            0x0c4bd_f7c => self.bar_sub_var = value,
            0x0c4bd_f80 => self.active_patient = value,
            0x0c4bd_f88 => self.bar_hover = value,
            0x0c4cf_420 => self.script_selected_patient = value,
            other => self.write_scratch(other, value),
        }
    }

    pub fn read_scratch(&self, addr: u32) -> u32 {
        self.scratch[..usize::from(self.scratch_len)]
            .iter()
            .find_map(|&(a, v)| (a == addr).then_some(v))
            .unwrap_or(0)
    }

    fn write_scratch(&mut self, addr: u32, value: u32) {
        let len = usize::from(self.scratch_len);
        for pair in &mut self.scratch[..len] {
            if pair.0 == addr {
                pair.1 = value;
                return;
            }
        }
        if len < self.scratch.len() {
            self.scratch[len] = (addr, value);
            self.scratch_len += 1;
        }
    }

    pub fn write_script_obj(&mut self, offset: u32, value: u32) {
        let len = usize::from(self.script_obj_len);
        for pair in &mut self.script_obj_words[..len] {
            if pair.0 == offset {
                pair.1 = value;
                return;
            }
        }
        if len < self.script_obj_words.len() {
            self.script_obj_words[len] = (offset, value);
            self.script_obj_len += 1;
        }
    }

    pub fn read_script_obj(&self, offset: u32) -> Option<u32> {
        self.script_obj_words[..usize::from(self.script_obj_len)]
            .iter()
            .find_map(|&(o, v)| (o == offset).then_some(v))
    }

    fn resolve_patient_slot(&self, index: PatientIndex) -> Option<usize> {
        let idx = match index {
            PatientIndex::Active => self.active_patient.checked_sub(1)? as usize,
            PatientIndex::RoomOccupant(room) => {
                let r = self.rooms.get(usize::from(room))?;
                usize::try_from(r.patient_index).ok()?
            }
            PatientIndex::ScriptSelected => self.script_selected_patient as usize,
        };
        (idx < RECORD_COUNT).then_some(idx)
    }

    fn read_patient_word(&self, index: PatientIndex, word_off: i32) -> i32 {
        let Some(slot) = self.resolve_patient_slot(index) else {
            return 0;
        };
        self.records
            .get(slot)
            .and_then(|r| r.word(word_off))
            .unwrap_or(0)
    }

    pub fn eval_val(&mut self, val: Val, image: Option<&[u8]>) -> u32 {
        match val {
            Val::Const(v) => v,
            Val::Global(addr) => self.read_global(addr),
            Val::GlobalAdd { addr, delta } => {
                (self.read_global(addr) as i32).wrapping_add(delta) as u32
            }
            Val::ActiveMinusOne => self.active_patient.wrapping_sub(1),
            Val::PatientWord { index, offset } => {
                self.read_patient_word(index, offset) as u32
            }
            Val::PatientWordAdd { index, offset, add } => {
                self.read_patient_word(index, offset).wrapping_add(add) as u32
            }
            Val::PatientWordScaledAdd {
                index,
                offset,
                mul,
                add,
            } => self
                .read_patient_word(index, offset)
                .wrapping_mul(mul)
                .wrapping_add(add) as u32,
            Val::RdataEntry {
                base_rva,
                stride,
                index_addr,
            } => {
                let idx = self.read_global(index_addr);
                let Some(bytes) = image else {
                    return 0;
                };
                read_pe_u32(bytes, base_rva.saturating_add(idx.saturating_mul(stride)))
                    .unwrap_or(0)
            }
            Val::RandModMulAdd { modulus, mul, add } => {
                let r = (self.next_rand() % modulus) as i32;
                r.wrapping_mul(mul).wrapping_add(add) as u32
            }
        }
    }

    pub fn eval_cond(&mut self, cond: Cond) -> bool {
        let cmp = |lhs: i32, op: CmpOp, rhs: i32| match op {
            CmpOp::Eq => lhs == rhs,
            CmpOp::Ne => lhs != rhs,
            CmpOp::Lt => lhs < rhs,
            CmpOp::Le => lhs <= rhs,
            CmpOp::Gt => lhs > rhs,
            CmpOp::Ge => lhs >= rhs,
        };
        match cond {
            Cond::GlobalCmp { addr, op, rhs } => {
                cmp(self.read_global(addr) as i32, op, rhs as i32)
            }
            Cond::GlobalCmpGlobal { lhs, op, rhs } => {
                cmp(self.read_global(lhs) as i32, op, self.read_global(rhs) as i32)
            }
            Cond::PatientCmp {
                index,
                offset,
                op,
                rhs,
            } => cmp(self.read_patient_word(index, offset), op, rhs),
            Cond::DayIn { lo, hi } => {
                let d = self.day as i32;
                d >= lo && d <= hi
            }
            Cond::RandPercentLt(pct) => (self.next_rand() % 100) < pct,
            Cond::RandPercentGe(pct) => (self.next_rand() % 100) >= pct,
        }
    }

    /// Reproduce `0x4076f0(slot)`: release the patient's assigned ward room (`1..=6`)
    /// and zero all patient words except [`offset::COOLDOWN`] (`+0x24`).
    pub fn clear_patient(&mut self, slot: usize) {
        let Ok(rec) = self.records.get_mut(slot) else {
            return;
        };
        let ward = rec.word(-0x3C).unwrap_or(0);
        if (1..=6).contains(&ward) {
            if let Some(r) = self.rooms.get_mut(ward as usize) {
                r.occupied = 0;
                r.patient_index = -1;
            }
        }
        let mut word_off = -RECORD_BASE_OFFSET;
        while word_off < 0x50 {
            if word_off != offset::COOLDOWN {
                let _ = rec.set_word(word_off, 0);
            }
            word_off += 4;
        }
    }

    /// Reproduce `0x407b50(kind, slot, delta)` (`cases 0..=9`).
    pub fn apply_stat(&mut self, kind: u32, slot: u32, delta: i32) {
        match kind {
            0 => self.funds = self.funds.saturating_add(delta).clamp(0, 999_999_999),
            1 => {
                self.week = self.week.saturating_add_signed(delta);
            }
            2 => {
                self.research_points = self.research_points.saturating_add(delta).max(0);
                if self.research_points >= 10 {
                    self.command_alerts[3] = 1;
                }
            }
            3 => self.security = self.security.saturating_add(delta).clamp(0, 100),
            4 => self.outbreak = self.outbreak.saturating_add(delta).clamp(0, 100),
            5 | 6 => {
                let off = if kind == 5 { 0x00 } else { 0x04 };
                let idx = slot as usize;
                let Ok(rec) = self.records.get_mut(idx) else {
                    return;
                };
                let next = rec.word(off).unwrap_or(0).saturating_add(delta).clamp(0, 100);
                let _ = rec.set_word(off, next);
                if next <= 0 {
                    let ward = rec.word(-0x3C).unwrap_or(0);
                    let _ = rec.set_word(offset::KIND, 0);
                    let _ = rec.set_word(offset::SLOT, 0);
                    let _ = rec.set_word(offset::RESET, 0);
                    if (1..=6).contains(&ward) {
                        if let Some(r) = self.rooms.get_mut(ward as usize) {
                            r.status = -1;
                        }
                    }
                }
            }
            7 | 8 => {
                let off = if kind == 7 { 0x08 } else { 0x0C };
                if let Ok(rec) = self.records.get_mut(slot as usize) {
                    let next = rec.word(off).unwrap_or(0).saturating_add(delta).clamp(0, 100);
                    let _ = rec.set_word(off, next);
                }
            }
            9 => {
                let Ok(rec) = self.records.get_mut(slot as usize) else {
                    return;
                };
                let trust = rec.word(0x28).unwrap_or(0).saturating_add(delta).min(100);
                let _ = rec.set_word(0x28, trust);
                let rank = rec.word(0x2C).unwrap_or(0);
                if rank <= 3 {
                    let next_rank = if (20..=39).contains(&trust) {
                        rank.max(1)
                    } else if (40..=59).contains(&trust) {
                        rank.max(2)
                    } else if (60..=100).contains(&trust) {
                        rank.max(3)
                    } else {
                        rank
                    };
                    if next_rank != rank {
                        let _ = rec.set_word(0x2C, next_rank);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn unlock_cg(&mut self, id: u32) {
        if let Some(slot) = self.cg_unlocked.get_mut(id as usize) {
            *slot = true;
        }
    }

    pub fn grant_commission(&mut self, id: u32) {
        if let Some(slot) = self.commissions_granted.get_mut(id as usize) {
            *slot = true;
        }
    }

    /// Copy live day/week counters and the 13-record patient block from `GameState`.
    pub fn sync_from_records(&mut self, day: u32, week: u32, records: &RecordBlock) {
        self.day = day;
        self.week = week;
        self.records = records.clone();
    }

    /// Write the 13-record patient block back after scheduler or story-command evaluation.
    pub fn sync_to_records(&self, records: &mut RecordBlock) {
        *records = self.records.clone();
    }
}

fn read_pe_u32(image: &[u8], rva: u32) -> Option<u32> {
    if image.len() < 0x40 || &image[0..2] != b"MZ" {
        return None;
    }
    let pe_off = u32::from_le_bytes(image[0x3c..0x40].try_into().ok()?) as usize;
    if image.len() < pe_off + 24 || &image[pe_off..pe_off + 4] != b"PE\0\0" {
        return None;
    }
    let sections = u16::from_le_bytes(image[pe_off + 6..pe_off + 8].try_into().ok()?) as usize;
    let opt_size = u16::from_le_bytes(image[pe_off + 20..pe_off + 22].try_into().ok()?) as usize;
    let sec_base = pe_off + 24 + opt_size;
    for i in 0..sections {
        let hdr = sec_base + i * 40;
        let slice = image.get(hdr..hdr + 40)?;
        let v_size = u32::from_le_bytes(slice[8..12].try_into().ok()?);
        let v_addr = u32::from_le_bytes(slice[12..16].try_into().ok()?);
        let r_size = u32::from_le_bytes(slice[16..20].try_into().ok()?);
        let r_ptr = u32::from_le_bytes(slice[20..24].try_into().ok()?);
        let span = v_size.max(r_size);
        if rva >= v_addr && rva.saturating_add(4) <= v_addr.saturating_add(span) {
            let off = r_ptr.checked_add(rva - v_addr)? as usize;
            let raw = image.get(off..off + 4)?;
            return Some(u32::from_le_bytes(raw.try_into().ok()?));
        }
    }
    None
}

/// Execute `rows` (`Phase::Page` then `Phase::Tail`) against `state`, following
/// the entry store `[0xC4BDF58] = 0` (`0x315a9`) and returning every resolved
/// operation along the taken branch path.
pub fn evaluate_rows(
    rows: &[Option<&'static Row>],
    state: &mut SchedState,
    image: Option<&[u8]>,
) -> EvalTrace {
    state.script_state = 0;
    let mut trace = EvalTrace::new();
    for row in rows.iter().flatten() {
        evaluate_ops(row.ops, state, image, &mut trace);
    }
    trace
}

pub fn evaluate_ops(
    ops: &[Op],
    state: &mut SchedState,
    image: Option<&[u8]>,
    trace: &mut EvalTrace,
) {
    for &op in ops {
        match op {
            Op::Se { site } => trace.push(ResolvedOp::Se { site }),
            Op::Load { page, site } => {
                state.script_state = 1;
                trace.push(ResolvedOp::Load { page, site });
            }
            Op::Reset { anchor, site } => trace.push(ResolvedOp::Reset { anchor, site }),
            Op::Store { addr, value, site } => {
                state.write_global(addr, value);
                trace.push(ResolvedOp::Store { addr, value, site });
            }
            Op::StoreVal { addr, value, site } => {
                let v = state.eval_val(value, image);
                state.write_global(addr, v);
                trace.push(ResolvedOp::Store {
                    addr,
                    value: v,
                    site,
                });
            }
            Op::PatientStore {
                index,
                offset: off,
                value,
                site,
            } => {
                if let Some(slot) = state.resolve_patient_slot(index) {
                    if let Ok(rec) = state.records.get_mut(slot) {
                        let _ = rec.set_word(off, value as i32);
                    }
                    trace.push(ResolvedOp::PatientStore {
                        index: slot,
                        offset: off,
                        value,
                        site,
                    });
                }
            }
            Op::ScriptObjStore {
                offset: off,
                value,
                site,
            } => {
                state.write_script_obj(off, value);
                trace.push(ResolvedOp::ScriptObjStore {
                    offset: off,
                    value,
                    site,
                });
            }
            Op::Stat {
                kind,
                slot,
                delta,
                site,
            } => {
                let s = state.eval_val(slot, image);
                let d = state.eval_val(delta, image) as i32;
                state.apply_stat(kind, s, d);
                trace.push(ResolvedOp::Stat {
                    kind,
                    slot: s,
                    delta: d,
                    site,
                });
            }
            Op::ClearPatient { slot, site } => {
                let s = state.eval_val(slot, image);
                state.clear_patient(s as usize);
                trace.push(ResolvedOp::ClearPatient { slot: s, site });
            }
            Op::SyncDayBgm { site } => {
                let q = (state.day as i32) / 3;
                if (0..=19).contains(&q) {
                    let target = match q % 4 {
                        0 => 1,
                        1 => 3,
                        2 => 4,
                        _ => 5,
                    };
                    if state.bgm_id != target {
                        state.bgm_id = target;
                    }
                }
                trace.push(ResolvedOp::SyncDayBgm { site });
            }
            Op::CgUnlock { id, site } => {
                let cg = state.eval_val(id, image);
                state.unlock_cg(cg);
                trace.push(ResolvedOp::CgUnlock { id: cg, site });
            }
            Op::QuadStore { addr, words, site } => {
                for (i, &w) in words.iter().enumerate() {
                    state.write_global(addr + (i as u32) * 4, w);
                }
                trace.push(ResolvedOp::QuadStore { addr, words, site });
            }
            Op::Call {
                target,
                site,
                ecx,
                args,
            } => {
                let mut head = [0u32; 4];
                let n = args.len().min(4);
                head[..n].copy_from_slice(&args[..n]);
                match target {
                    0x7b50 if args.len() == 3 => {
                        state.apply_stat(args[0], args[1], args[2] as i32);
                    }
                    0x3fac0 if !args.is_empty() => state.unlock_cg(args[0]),
                    0x1a2f0 if !args.is_empty() => state.grant_commission(args[0]),
                    0x19da0 => {
                        if let Some(base) = ecx {
                            state.write_global(base, 0);
                            state.write_global(base + 4, 0);
                            state.write_global(base + 8, 0);
                        }
                    }
                    0x17da0 => {
                        state.screen_state = 0x11;
                    }
                    0x45450 if !args.is_empty() => {
                        state.write_global(0x0c4ce_b48, args[0]);
                        state.write_global(0x0c4ce_b4c, u32::MAX);
                        state.bar_sub_var = 0;
                        state.active_patient = 0;
                    }
                    _ => {}
                }
                trace.push(ResolvedOp::Call {
                    target,
                    site,
                    ecx,
                    args_head: head,
                    args_len: n as u8,
                });
            }
            Op::Branch {
                cond,
                then_ops,
                else_ops,
            } => {
                let branch = if state.eval_cond(cond) {
                    then_ops
                } else {
                    else_ops
                };
                evaluate_ops(branch, state, image, trace);
            }
        }
    }
}
