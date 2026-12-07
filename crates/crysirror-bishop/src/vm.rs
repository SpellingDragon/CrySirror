// SPDX-License-Identifier: MIT
//! Bishop script execution: the `boot.lua` start-up sequence on the shared
//! `crysirror_lua` VM, then the native BSXScript record machine.
//!
//! ## Start-up order (census E21-5, E27-6)
//!
//! 1. `data/embed.bsa` is mounted and its one entry, `boot.lua` (1,237 B of
//!    UTF-8 Lua source), runs. It seeds `math.randomseed( os.time() )`,
//!    declares the key constants, `split`, and the `CommonData`/`PrivateData`
//!    store/restore helpers, and asks the engine to load six system units
//!    through `LoadExScript`.
//! 2. `data/bsxx.dat` supplies the scene flow (`bishop-bsx-3.3`). The stream is
//!    native bytecode, so it is executed here and never by a Lua chunk loader.
//!
//! The Lua half is not a second interpreter: it is the shared
//! [`crysirror_lua::Lua`] VM, opened in the dialect the profile constant names
//! ([`DIALECT`], `Dialect::Lua51`: `boot.lua` is Lua 5.1 source). The native
//! half stays here because BSXScript is not a Lua format at all — none of the
//! shared front ends (`lua51`, `luajit`, `chunk`, `compile`) accepts it, and a
//! Lua chunk loader is never asked to.
//!
//! ## Record form (census E21-7, and design §02.10.5)
//!
//! | Offset | Field |
//! | --- | --- |
//! | 0x00 | `u32` opcode |
//! | 0x04 | `u32` flag-mask for the arithmetic family (`ADD`/`SUB`/`CMP` 0x9F, `INC`/`DEC` 0x9E, `AND`/`OR`/`XOR` 0x811A); native target for op `0x231` |
//! | 0x08 | `u32` argument pointer; byte 0 is the string prefix (0xF2/0xF3), byte 1 the 0x49 SEH sub-form of later leaves |
//! | 0x0C, 0x20, 0x34 | three 0x14-byte slots: `kind` @+0 (0 = nil, 0x8C register, 0x8D memory, 0x8F/0x91 relocated immediate, 0x90 immediate), `ref_a` @+4, `ref_b` @+8, `reloc` @+0xC, `width` @+0xD (8/16/32/64; 64 reads and writes as 32), `u8` @+0xE (observed 0x20, no read path), `stride` @+0xF (0 acts as 1), `addend` @+0x10 |
//!
//! A `0x8C` slot names a register through the engine's 53-entry accessor
//! table (getter 0x752AE2, setter 0x752E04): 0 is nil, 1–4 are AL/CL/DL/BL,
//! 5–8 AH/CH/DH/BH, 9–20 the low bytes of dwords 4–15, 21–36 the low words of
//! dwords 0–15 and 37–52 the full dwords 0–15. The register file is sixteen
//! dwords at ctx+0x00..0x3C; the string instructions keep their source and
//! target cursors in dwords 10 and 11 (r10/r11), not in ESI/EDI.
//!
//! ## Dispatch census and the decoded range
//!
//! The engine dispatches `0x00..=0x39` through the table at 0x753B90 (58
//! entries), `0x3A` and `0x3B..=0x4F` through 0x753C96 (21), `0x50` and
//! `0x51..=0x5A` plus the chained `0x5B` through 0x753D08 (10), `0x5C..=0x5F`,
//! `0x60`, `0x61`, `0x65`, `0x66` and `0x232` through the comparison chain,
//! and `0x231` inline. `0x233` has no handler.
//!
//! This module evaluates the control-and-basics range `0x00..=0x39` exactly as
//! the design gate froze it (§02.10.5): DEC/INC/NOP/SHLD/SHRD/BSWAP/IDIV/DIV/
//! IMUL/MUL/NEG/NOT, the string family `0x0D..=0x1B` with its REP prefixes,
//! STC/CLC/STD/CLD/CDQ/CMC, the shifts and rotates `0x22..=0x29`, LOOP,
//! JMP and Jcc `0x2C..=0x39`. The arithmetic family updates the virtual EFLAGS
//! word at ctx+0x50 through the engine's mask grammar (select bits
//! 0x1/0x2/0x4/0x8/0x10/0x80, force-clear 0x100..0x8000, force-set
//! 0x10000..0x800000; helpers 0x75358C, 0x7539A8, 0x753538/0x753544).
//!
//! Everything else still fails by name with its program counter:
//!
//! - `0x00` redispatches in place and has no observed effect model;
//! - BSWAP with a 16-bit operand returns 0 in the engine (original gap), so
//!   the width is refused instead of guessed;
//! - 32-bit IDIV/DIV goes through the engine's signed 64÷64 helpers
//!   (0x74D128/0x74D1A4) whose sign contract is unresolved;
//! - a `0x2B` record through a non-immediate slot exits to the host, and the
//!   host continuation contract is not decoded;
//! - slots that carry `reloc` need the engine's materialisation base
//!   ([0x7D98B0]) and are refused until the data-segment leaf binds it;
//! - `0x3A..=0x5F`, `0x60`, `0x61`, `0x65`, `0x66`, `0x231` and `0x232`
//!   belong to the following leaves and stay dispatched-but-undecoded.
//!
//! `SATD-bishop-opcodes` and `SATD-bishop-native-calls` track the gap;
//! `SATD-bishop-script-registry` tracks the `LoadExScript` units, whose bodies
//! are not in the shipped `data/` at all.

use crate::script::{CODE_CHUNK, open_script_pack};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AssetReader, HostServices, InputFrame, MemoryAssetReader},
    state::ClientId,
    vm::VmYield,
};
use crysirror_lua::{Dialect, Lua, Value};
use crysirror_resource::{DecodeContext, FormatRegistry, read_all};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The script container profile this machine executes.
pub const PROFILE: &str = "bishop-bsx-3.3";
/// Lua dialect of `boot.lua` (profile constant, `docs/native-api/bishop.md`:
/// Lua 5.1 source, `string.gmatch`/`#`/`math.randomseed` usage).
pub const DIALECT: Dialect = Dialect::Lua51;
/// The boot volume, asset-root relative: `data/embed.bsa` holds `boot.lua`.
pub const BOOT_ARCHIVE: &str = "data/embed.bsa";
/// The one entry of the boot volume.
pub const BOOT_SCRIPT: &str = "boot.lua";
/// The compiled scene flow.
pub const SCRIPT_PACK: &str = "data/bsxx.dat";
/// Native canvas extent (`bsxx.cfg`: `width = 1024`, `height = 768`).
pub const CANVAS: [u32; 2] = [1024, 768];

/// A frame boundary between the boot script and the scene flow.
const FRAME_MS: u64 = 16;
const LOAD_EXSCRIPT: u32 = 0;
const OUTPUT_DATA: u32 = 1;
const INPUT_DATA: u32 = 2;
/// The shared VM reports exhausted instruction budget as an error; the adapter
/// turns it into [`VmYield::BudgetExhausted`] so the host keeps the tick.
const BUDGET_ERROR: &str = "instruction budget exhausted";

// Register-file dword indices (ctx+0x00..0x3C). The string instructions use
// r10/r11 as their ESI/EDI cursors (design §02.10.5, handler 0x754950).
const EAX: usize = 0;
const ECX: usize = 1;
const EDX: usize = 2;
const STRING_SOURCE: usize = 10;
const STRING_TARGET: usize = 11;
const REGISTER_FILE: usize = 16;

// x86 EFLAGS bits the record machine models (ctx+0x50).
const FLAG_CF: u32 = 0x1;
const FLAG_PF: u32 = 0x4;
const FLAG_AF: u32 = 0x10;
const FLAG_ZF: u32 = 0x40;
const FLAG_SF: u32 = 0x80;
const FLAG_DF: u32 = 0x400;
const FLAG_OF: u32 = 0x800;

/// Machine configuration. Serialised from a client spec, so unknown keys are
/// refused rather than ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// BSA volumes in mount order, asset-root relative. The boot volume
    /// `data/embed.bsa` must be listed: it carries `boot.lua`.
    pub archives: Vec<String>,
    /// Native canvas extent.
    pub canvas: [u32; 2],
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.archives.is_empty(), "Bishop archive list is empty");
        for archive in &self.archives {
            let path = VfsPath::new(Mount::Asset, archive)?;
            ensure!(
                path.relative() == archive,
                "Bishop archive path `{archive}` is not canonical"
            );
        }
        ensure!(
            self.archives.iter().any(|archive| archive == BOOT_ARCHIVE),
            "Bishop archive list must carry the boot volume `{BOOT_ARCHIVE}`"
        );
        ensure!(
            self.canvas.iter().all(|axis| (1..=8192).contains(axis)),
            "Bishop canvas dimensions {:?} are out of range",
            self.canvas
        );
        Ok(())
    }
}

/// The native record machine over the shared Lua VM.
///
/// Nothing runs in [`Machine::new`]: the first [`Machine::step`] mounts the boot
/// volume through the shared `FormatRegistry`, runs `boot.lua` in [`DIALECT`],
/// and opens the script pack, so two boots of the same inputs reach the same
/// state.
pub struct Machine {
    client: ClientId,
    config: Config,
    lua: Lua,
    /// `LoadExScript` requests in call order.
    chain: Vec<String>,
    pack: Option<Arc<crate::script::ScriptPack>>,
    pc: usize,
    booted: bool,
    halted: bool,
    core: Core,
    /// A REP-prefixed string record stopped between iterations (budget or
    /// frame boundary); the cursors, the count and the condition live in the
    /// record machine, so the same record continues at the same pc.
    rep_pending: bool,
}

impl Machine {
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        let mut lua = Lua::with_dialect(DIALECT);
        for (id, name) in [
            (LOAD_EXSCRIPT, "LoadExScript"),
            (OUTPUT_DATA, "OutputData"),
            (INPUT_DATA, "InputData"),
        ] {
            let function = lua.host_function(id);
            lua.set_global(name, function)?;
        }
        Ok(Self {
            client,
            config,
            lua,
            chain: Vec::new(),
            pack: None,
            pc: 0,
            booted: false,
            halted: false,
            core: Core::default(),
            rep_pending: false,
        })
    }

    /// The dialect the scripts ran in.
    pub fn dialect(&self) -> Dialect {
        self.lua.dialect
    }

    /// A global of the running VM, for evidence and diagnostics.
    pub fn global(&self, name: &str) -> Value {
        self.lua.global(name)
    }

    /// The `LoadExScript` unit requests the boot script made, in call order.
    pub fn boot_chain(&self) -> &[String] {
        &self.chain
    }

    /// Byte offset of the next scene record inside the pack's `code` region.
    pub fn pc(&self) -> usize {
        self.pc
    }

    pub fn halted(&self) -> bool {
        self.halted
    }

    /// The sixteen-dword register file, for evidence and diagnostics.
    pub fn registers(&self) -> [u32; REGISTER_FILE] {
        self.core.registers
    }

    /// The virtual EFLAGS word (ctx+0x50), for evidence and diagnostics.
    pub fn flags(&self) -> u32 {
        self.core.flags
    }

    /// The configuration in force.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Advances one owner tick.
    ///
    /// `budget` is the instruction allowance: it becomes the shared VM's
    /// per-call instruction budget for `boot.lua`, and admission for the scene
    /// records. One record, or one iteration of a REP-prefixed string record,
    /// consumes one unit. Exhaustion is a yield, not an error.
    pub fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        // Input reaches the record machine with its input instructions (02.5).
        let _ = input;
        if self.halted {
            return Ok(VmYield::Halted);
        }
        let budget = u64::from(budget);
        if !self.booted {
            if let Some(yielded) = self.boot(host, budget)? {
                return Ok(yielded);
            }
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        let Some(pack) = self.pack.clone() else {
            self.halted = true;
            return Ok(VmYield::Halted);
        };
        let code = pack.chunk(CODE_CHUNK).unwrap_or(&[]);
        let records = code.len() / RECORD_LEN;
        if self.pc >= code.len() {
            self.halted = true;
            return Ok(VmYield::Halted);
        }
        if budget == 0 {
            return Ok(VmYield::BudgetExhausted);
        }
        let mut spent = 0u64;
        while spent < budget {
            if self.pc >= code.len() {
                self.halted = true;
                return Ok(VmYield::Halted);
            }
            let record = Record::decode(code, self.pc)?;
            match record.execute(&mut self.core, self.pc, &mut self.rep_pending)? {
                Flow::Next => {
                    self.pc += RECORD_LEN;
                    self.rep_pending = false;
                }
                Flow::Again => {}
                Flow::Jump(index) => {
                    ensure!(
                        (index as usize) < records,
                        "Bishop script pc 0x{:x}: jump target record {index} leaves the {records}-record stream",
                        self.pc
                    );
                    self.pc = index as usize * RECORD_LEN;
                    self.rep_pending = false;
                }
            }
            spent += 1;
        }
        Ok(VmYield::BudgetExhausted)
    }

    /// Mounts the boot volume and runs the start-up script, then opens the
    /// script pack. `Some` reports a yield raised while booting.
    fn boot(&mut self, host: &mut dyn HostServices, budget: u64) -> Result<Option<VmYield>> {
        let volume = self.read_asset(host, BOOT_ARCHIVE)?;
        let script = open_boot_script(self.client, volume)?;
        let name = format!("{BOOT_ARCHIVE}:{BOOT_SCRIPT}");
        let chunk = self.lua.load_any(&script, &name).with_context(|| {
            format!("Bishop boot script `{name}` is not a {PROFILE} Lua chunk")
        })?;
        let run = {
            let Machine { lua, chain, .. } = self;
            lua.budget = budget;
            let mut bridge = Bridge { chain };
            lua.call(&chunk, Vec::new(), &mut bridge)
        };
        if let Err(error) = run {
            if exhausted(&error) {
                return Ok(Some(VmYield::BudgetExhausted));
            }
            return Err(error.context(format!("Bishop boot script `{name}`")));
        }
        let pack = self.read_asset(host, SCRIPT_PACK)?;
        let pack = open_script_pack(&pack)
            .with_context(|| format!("Bishop script pack `{SCRIPT_PACK}`"))?;
        self.pack = Some(Arc::new(pack));
        self.pc = 0;
        self.booted = true;
        Ok(None)
    }

    fn read_asset(&self, host: &mut dyn HostServices, name: &str) -> Result<Vec<u8>> {
        let path = VfsPath::new(Mount::Asset, name)?;
        host.read(self.client, &path)
            .with_context(|| format!("Bishop asset `{name}`"))
    }
}

/// Opens the boot volume through the shared format registry and reads its
/// `boot.lua` entry. The volume is small (1,274 B in the sample); large volumes
/// stay with ranged readers.
fn open_boot_script(client: ClientId, volume: Vec<u8>) -> Result<Vec<u8>> {
    let mut registry = FormatRegistry::default();
    crate::archive::register_formats(&mut registry)?;
    let context = DecodeContext::new(client);
    let source: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(volume)));
    let (_, archive) = registry.open(source, Some(crate::archive::FORMAT_ID), &context)?;
    let entry = archive.resolve(BOOT_SCRIPT).with_context(|| {
        format!("Bishop boot volume `{BOOT_ARCHIVE}` has no `{BOOT_SCRIPT}` entry")
    })?;
    let reader = archive.open(entry, &context)?;
    read_all(reader.as_ref(), context.limits.max_entry_size)
}

/// The shared VM's budget error, mapped to a yield.
fn exhausted(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.to_string().contains(BUDGET_ERROR))
}

/// Lua host bindings the boot script reaches.
struct Bridge<'a> {
    chain: &'a mut Vec<String>,
}

impl crysirror_lua::Host for Bridge<'_> {
    fn call(&mut self, _lua: &mut Lua, id: u32, args: Vec<Value>) -> Result<Vec<Value>> {
        match id {
            LOAD_EXSCRIPT => {
                let Some(Value::Str(name)) = args.first() else {
                    bail!("Bishop LoadExScript expects a unit name string");
                };
                let name = String::from_utf8_lossy(name).into_owned();
                self.chain.push(name.clone());
                // `boot.lua` requests ScrollBar, CHInfoWindow, territory,
                // training, day_result and check_achievement; none of those unit
                // bodies are in the shipped `data/` (not in any `.bsa`, not in
                // `data/bsxx.dat`), so the engine's own registry is the only
                // source and it is not readable. Returning nil would report a
                // load that never happened.
                bail!(
                    "Bishop LoadExScript unit `{name}` has no readable body: the engine registry is not in `data/` (SATD-bishop-script-registry)"
                )
            }
            OUTPUT_DATA => bail!("Bishop OutputData has no native contract yet (SATD-bishop-save)"),
            INPUT_DATA => bail!("Bishop InputData has no native contract yet (SATD-bishop-save)"),
            other => bail!("unknown Bishop Lua host function id {other}"),
        }
    }
}

/// The record machine's mutable state: the sixteen-dword register file, the
/// virtual EFLAGS word and the guest memory the `0x8D` slot form addresses.
#[derive(Clone, Debug, Default)]
pub(crate) struct Core {
    registers: [u32; REGISTER_FILE],
    flags: u32,
    memory: Memory,
}

/// A sparse guest address space. The engine's loader materialises objects in
/// its own heap; this side has no loader yet, so an address exists once a
/// record wrote it. Reads of unwritten addresses fail by name instead of
/// returning a fabricated zero.
#[derive(Clone, Debug, Default)]
pub(crate) struct Memory {
    bytes: BTreeMap<u32, u8>,
}

impl Memory {
    fn read(&self, address: u32, bytes: u8, pc: usize) -> Result<u32> {
        let mut value = 0u32;
        for index in 0..u32::from(bytes) {
            let at = address.wrapping_add(index);
            let byte = self.bytes.get(&at).copied().with_context(|| {
                format!(
                    "Bishop script pc 0x{pc:x}: VM memory read at 0x{at:x} \
                     ({bytes} byte{} at address 0x{address:x}) is unmapped \
                     (SATD-bishop-opcodes)",
                    if bytes == 1 { "" } else { "s" }
                )
            })?;
            value |= u32::from(byte) << (index * 8);
        }
        Ok(value)
    }

    fn write(&mut self, address: u32, bytes: u8, value: u32) {
        for index in 0..u32::from(bytes) {
            let at = address.wrapping_add(index);
            self.bytes.insert(at, (value >> (index * 8)) as u8);
        }
    }
}

/// The record form's slot kinds (design §02.10.5). Kind 0 is the absent slot
/// the handler branch checks (`cmp [ebx+0xc], 0`): it reads as nil and writes
/// are discarded.
const KIND_NIL: u32 = 0;
const KIND_REGISTER: u32 = 0x8C;
const KIND_MEMORY: u32 = 0x8D;
const KIND_IMMEDIATE_RELOC: u32 = 0x8F;
const KIND_IMMEDIATE: u32 = 0x90;
const KIND_IMMEDIATE_RELOC_ALT: u32 = 0x91;

/// How the flag helper combines its two operands (the 0/1 stack argument of
/// 0x75358C): 0 is a subtraction (DEC/SUB/CMP/SBB, SHRD, SHR, SAR), 1 an
/// addition (INC/ADD/ADC, SHLD, SHL).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Sub,
    Add,
}

/// What the next program counter is.
enum Flow {
    /// The next record in the stream.
    Next,
    /// Repeat the same record (one REP string iteration completed).
    Again,
    /// The record index named by the record's slot 0 (`esi = slot0.addend`).
    Jump(u32),
}

impl Core {
    fn set_flag(&mut self, flag: u32, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    /// The engine's flag grammar (0x75358C): force-clear bits 0x100..0x8000,
    /// force-set bits 0x10000..0x800000, then the select bits 0x1 CF, 0x2 PF,
    /// 0x4 AF, 0x8 ZF, 0x10 SF and 0x80 OF. The operands are `a`, `b` and the
    /// result, at the record's operand width.
    fn update_flags(&mut self, mask: u32, width: u8, mode: Mode, a: u32, b: u32, result: u32) {
        const FLAGS: [u32; 8] = [
            FLAG_CF, FLAG_PF, FLAG_AF, FLAG_ZF, FLAG_SF, 0x100, FLAG_DF, FLAG_OF,
        ];
        for (index, flag) in FLAGS.iter().enumerate() {
            if mask & (0x100 << index) != 0 {
                self.flags &= !flag;
            }
        }
        for (index, flag) in FLAGS.iter().enumerate() {
            if mask & (0x10000 << index) != 0 {
                self.flags |= flag;
            }
        }
        let width = effective_width(width);
        let value_mask = width_mask(width);
        let sign = sign_bit(width);
        let (a, b, result) = (a & value_mask, b & value_mask, result & value_mask);
        if mask & 0x1 != 0 {
            let carry = match mode {
                Mode::Sub => result > a,
                Mode::Add => result < a,
            };
            self.set_flag(FLAG_CF, carry);
        }
        if mask & 0x2 != 0 {
            self.set_flag(FLAG_PF, (result as u8).count_ones() % 2 == 0);
        }
        if mask & 0x4 != 0 {
            self.set_flag(FLAG_AF, (a ^ b ^ result) & 0x10 != 0);
        }
        if mask & 0x8 != 0 {
            self.set_flag(FLAG_ZF, result == 0);
        }
        if mask & 0x10 != 0 {
            self.set_flag(FLAG_SF, result & sign != 0);
        }
        if mask & 0x80 != 0 {
            let overflow = match mode {
                Mode::Sub => (a ^ b) & (a ^ result) & sign != 0,
                Mode::Add => (a ^ b ^ sign) & (result ^ b) & sign != 0,
            };
            self.set_flag(FLAG_OF, overflow);
        }
    }

    /// One register through the 53-entry accessor table (getter 0x752AE2).
    fn accessor_get(&self, accessor: u32, pc: usize) -> Result<u32> {
        let value = match accessor {
            0 => 0,
            1..=4 => self.registers[(accessor - 1) as usize] & 0xff,
            5..=8 => (self.registers[(accessor - 5) as usize] >> 8) & 0xff,
            9..=20 => self.registers[(accessor - 5) as usize] & 0xff,
            21..=36 => self.registers[(accessor - 21) as usize] & 0xffff,
            37..=52 => self.registers[(accessor - 37) as usize],
            other => bail!(
                "Bishop script pc 0x{pc:x}: register accessor {other} is outside the 53-entry table (SATD-bishop-opcodes)"
            ),
        };
        Ok(value)
    }

    /// One register write through the 53-entry setter table (0x752E04); byte,
    /// word and dword accessors replace their part of the dword.
    fn accessor_set(&mut self, accessor: u32, value: u32, pc: usize) -> Result<()> {
        match accessor {
            0 => {}
            1..=4 => {
                let register = &mut self.registers[(accessor - 1) as usize];
                *register = (*register & !0xff) | (value & 0xff);
            }
            5..=8 => {
                let register = &mut self.registers[(accessor - 5) as usize];
                *register = (*register & !0xff00) | ((value & 0xff) << 8);
            }
            9..=20 => {
                let register = &mut self.registers[(accessor - 5) as usize];
                *register = (*register & !0xff) | (value & 0xff);
            }
            21..=36 => {
                let register = &mut self.registers[(accessor - 21) as usize];
                *register = (*register & !0xffff) | (value & 0xffff);
            }
            37..=52 => self.registers[(accessor - 37) as usize] = value,
            other => bail!(
                "Bishop script pc 0x{pc:x}: register accessor {other} is outside the 53-entry table (SATD-bishop-opcodes)"
            ),
        }
        Ok(())
    }

    /// The address of a `0x8D` slot: `accessor(refA) + accessor(refB) * stride
    /// + addend`, with a zero stride acting as one. Relocation needs the
    /// engine's materialisation base and is refused until it is bound.
    fn slot_address(&self, slot: Slot, pc: usize) -> Result<u32> {
        let base = self.accessor_get(slot.ref_a, pc)?;
        let index = self.accessor_get(slot.ref_b, pc)?;
        let stride = u32::from(slot.stride.max(1));
        ensure!(
            !slot.reloc,
            "Bishop script pc 0x{pc:x}: operand slot reloc needs the VM image base at 0x7D98B0, which is not bound (SATD-bishop-opcodes)"
        );
        Ok(base
            .wrapping_add(index.wrapping_mul(stride))
            .wrapping_add(slot.addend))
    }

    /// The value of one operand slot (resolver 0x753244).
    fn slot_value(&self, slot: Slot, pc: usize) -> Result<u32> {
        match slot.kind {
            KIND_NIL => Ok(0),
            KIND_REGISTER => self.accessor_get(slot.ref_a, pc),
            KIND_IMMEDIATE => Ok(slot.addend),
            KIND_IMMEDIATE_RELOC | KIND_IMMEDIATE_RELOC_ALT => {
                ensure!(
                    !slot.reloc,
                    "Bishop script pc 0x{pc:x}: operand slot reloc needs the VM image base at 0x7D98B0, which is not bound (SATD-bishop-opcodes)"
                );
                Ok(slot.addend)
            }
            KIND_MEMORY => {
                let address = self.slot_address(slot, pc)?;
                self.memory
                    .read(address, bytes_for_width(slot.width), pc)
            }
            other => bail!(
                "Bishop script pc 0x{pc:x}: operand slot kind 0x{other:x} is not a record form (nil, 0x8c, 0x8d, 0x8f, 0x90, 0x91) (SATD-bishop-opcodes)"
            ),
        }
    }

    /// Writes one operand slot (helper 0x7533EC): only register and memory
    /// slots are writable; nil and immediate slots discard the value.
    fn slot_write(&mut self, slot: Slot, value: u32, pc: usize) -> Result<()> {
        match slot.kind {
            KIND_REGISTER => self.accessor_set(slot.ref_a, value, pc),
            KIND_MEMORY => {
                let address = self.slot_address(slot, pc)?;
                self.memory
                    .write(address, bytes_for_width(slot.width), value);
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

fn effective_width(width: u8) -> u8 {
    match width {
        8 => 8,
        16 => 16,
        _ => 32,
    }
}

fn width_mask(width: u8) -> u32 {
    match width {
        8 => 0xff,
        16 => 0xffff,
        _ => 0xffff_ffff,
    }
}

fn sign_bit(width: u8) -> u32 {
    match width {
        8 => 0x80,
        16 => 0x8000,
        _ => 0x8000_0000,
    }
}

fn bytes_for_width(width: u8) -> u8 {
    match width {
        8 => 1,
        16 => 2,
        _ => 4,
    }
}

fn rotate_left(value: u32, count: u32, width: u8) -> u32 {
    let mask = width_mask(width);
    let count = count % u32::from(width);
    if count == 0 {
        value & mask
    } else {
        ((value << count) | (value >> (u32::from(width) - count))) & mask
    }
}

fn rotate_right(value: u32, count: u32, width: u8) -> u32 {
    let mask = width_mask(width);
    let count = count % u32::from(width);
    if count == 0 {
        value & mask
    } else {
        ((value >> count) | (value << (u32::from(width) - count))) & mask
    }
}

/// A materialised BSXScript record, in the census form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Record {
    pub op: u32,
    /// `u32` @0x04: flag mask for the arithmetic family, native target for op
    /// `0x231`.
    pub target: u32,
    /// `u32` @0x08: argument word (string prefix in byte 0).
    pub args: u32,
    pub slots: [Slot; 3],
}

/// One 0x14-byte operand slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Slot {
    pub kind: u32,
    pub ref_a: u32,
    pub ref_b: u32,
    pub reloc: bool,
    /// 8, 16, 32 or 64 bits; 64 reads and writes as 32.
    pub width: u8,
    /// `ref_b` element step; 0 acts as 1.
    pub stride: u8,
    pub addend: u32,
}

pub(crate) const RECORD_LEN: usize = 0x48;
const SLOT_LEN: usize = 0x14;
const SLOT_AT: usize = 0x0C;
const NATIVE_CALL: u32 = 0x231;
const NATIVE_CALL_IMMEDIATE: u32 = 0x60;
const KIND_VARIABLE: [u32; 2] = [0x8C, 0x8D];

impl Record {
    /// Decodes one record at `pc`. Truncated records and operand widths outside
    /// 8/16/32/64 bits fail by name.
    pub(crate) fn decode(code: &[u8], pc: usize) -> Result<Self> {
        let rest = code.get(pc..).context("Bishop record offset")?;
        ensure!(
            rest.len() >= RECORD_LEN,
            "Bishop script pc 0x{pc:x}: truncated record (0x{:x} of 0x{RECORD_LEN:x} bytes)",
            rest.len()
        );
        let mut slots = [Slot::default(); 3];
        for (index, slot) in slots.iter_mut().enumerate() {
            let at = SLOT_AT + index * SLOT_LEN;
            let width = rest[at + 0x0D];
            ensure!(
                matches!(width, 8 | 16 | 32 | 64),
                "Bishop script pc 0x{pc:x}: slot {index} operand width {width} is not 8, 16, 32 or 64 bits"
            );
            *slot = Slot {
                kind: u32::from_le_bytes(rest[at..at + 4].try_into()?),
                ref_a: u32::from_le_bytes(rest[at + 4..at + 8].try_into()?),
                ref_b: u32::from_le_bytes(rest[at + 8..at + 0x0C].try_into()?),
                reloc: rest[at + 0x0C] != 0,
                width,
                stride: rest[at + 0x0F],
                addend: u32::from_le_bytes(rest[at + 0x10..at + 0x14].try_into()?),
            };
        }
        Ok(Self {
            op: u32::from_le_bytes(rest[..4].try_into()?),
            target: u32::from_le_bytes(rest[4..8].try_into()?),
            args: u32::from_le_bytes(rest[8..0x0C].try_into()?),
            slots,
        })
    }

    /// Evaluates one record against the machine core.
    ///
    /// The decoded `0x00..=0x39` range follows design §02.10.5; every other
    /// form fails by name with its program counter instead of guessing an
    /// effect.
    fn execute(&self, core: &mut Core, pc: usize, rep_pending: &mut bool) -> Result<Flow> {
        match self.op {
            0x00 => bail!(
                "Bishop script pc 0x{pc:x}: opcode 0x00 redispatches in place with no observed effect model (design §02.10.5) (SATD-bishop-opcodes)"
            ),
            0x01 | 0x02 => self.step_inc_dec(core, pc),
            0x03 => Ok(Flow::Next),
            0x04 => self.step_shld(core, pc),
            0x05 => self.step_shrd(core, pc),
            0x06 => self.step_bswap(core, pc),
            0x07 => self.step_divide(core, pc, true),
            0x08 => self.step_divide(core, pc, false),
            0x09 => self.step_multiply(core, pc, true),
            0x0A => self.step_multiply(core, pc, false),
            0x0B => self.step_neg(core, pc),
            0x0C => self.step_not(core, pc),
            0x0D..=0x1B => self.step_string(core, pc, rep_pending),
            0x1C => {
                core.flags |= FLAG_CF;
                Ok(Flow::Next)
            }
            0x1D => {
                core.flags &= !FLAG_CF;
                Ok(Flow::Next)
            }
            0x1E => {
                core.flags |= FLAG_DF;
                Ok(Flow::Next)
            }
            0x1F => {
                core.flags &= !FLAG_DF;
                Ok(Flow::Next)
            }
            0x20 => {
                core.registers[EDX] = if core.registers[EAX] & 0x8000_0000 != 0 {
                    u32::MAX
                } else {
                    0
                };
                Ok(Flow::Next)
            }
            0x21 => {
                core.flags ^= FLAG_CF;
                Ok(Flow::Next)
            }
            0x22..=0x29 => self.step_rotate_shift(core, pc),
            0x2A => {
                // LOOP (0x756136): ECX-1, jump when it is not zero.
                let counter = core.registers[ECX].wrapping_sub(1);
                core.registers[ECX] = counter;
                if counter != 0 {
                    Ok(Flow::Jump(self.slots[0].addend))
                } else {
                    Ok(Flow::Next)
                }
            }
            0x2B => {
                // JMP (0x756153): kind 0x90 jumps to its record index; any
                // other slot exits to the host, and that continuation contract
                // is not decoded.
                if self.slots[0].kind == KIND_IMMEDIATE {
                    Ok(Flow::Jump(self.slots[0].addend))
                } else {
                    bail!(
                        "Bishop script pc 0x{pc:x}: opcode 0x2b exits to the host through slot kind 0x{:x}; the host continuation contract is not decoded (SATD-bishop-opcodes)",
                        self.slots[0].kind
                    )
                }
            }
            0x2C..=0x39 => self.step_jcc(core),
            NATIVE_CALL => bail!(
                "Bishop script pc 0x{pc:x}: native call 0x{:08x} (args @0x{:x}) is not bound (SATD-bishop-native-calls)",
                self.target,
                self.args
            ),
            NATIVE_CALL_IMMEDIATE => {
                let slot = self.slots[0];
                if slot.kind == KIND_IMMEDIATE {
                    bail!(
                        "Bishop script pc 0x{pc:x}: native call 0x{:08x} is not bound (SATD-bishop-native-calls)",
                        slot.addend
                    )
                }
                if KIND_VARIABLE.contains(&slot.kind) {
                    bail!(
                        "Bishop script pc 0x{pc:x}: native call through variable slot 0x{:x} has no static target (SATD-bishop-native-calls)",
                        slot.ref_a
                    )
                }
                bail!(
                    "Bishop script pc 0x{pc:x}: native call slot kind 0x{:x} is not a census form (SATD-bishop-native-calls)",
                    slot.kind
                )
            }
            op if dispatched(op) => bail!(
                "Bishop script pc 0x{pc:x}: instruction 0x{op:02x} reaches an engine handler (census E21-6) but has no decoded semantics (SATD-bishop-opcodes)"
            ),
            op => bail!("Bishop script pc 0x{pc:x}: unknown BSXScript instruction 0x{op:x}"),
        }
    }

    fn slots3(&self, core: &Core, pc: usize) -> Result<[u32; 3]> {
        Ok([
            core.slot_value(self.slots[0], pc)?,
            core.slot_value(self.slots[1], pc)?,
            core.slot_value(self.slots[2], pc)?,
        ])
    }

    /// DEC (0x01, 0x756D1B) and INC (0x02, 0x756C71): slot 0 -/+ 1, written
    /// back with the record's flag mask.
    fn step_inc_dec(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [value, _, _] = self.slots3(core, pc)?;
        let width = effective_width(self.slots[0].width);
        let mask = width_mask(width);
        let (result, mode) = if self.op == 0x01 {
            (value.wrapping_sub(1) & mask, Mode::Sub)
        } else {
            (value.wrapping_add(1) & mask, Mode::Add)
        };
        core.slot_write(self.slots[0], result, pc)?;
        core.update_flags(self.target, self.slots[0].width, mode, value, 1, result);
        Ok(Flow::Next)
    }

    /// SHLD (0x04, 0x753D8D): the (v1:v0) pair shifted left by `v2 & 0x1F`;
    /// the low half goes back to slot 0. Helper 0x753AA4 uses 16-bit halves
    /// only for a 16-bit slot and dword halves otherwise. Flags combine the
    /// original slot 0 and slot 1 values with the shifted result in the
    /// handler's addition mode.
    fn step_shld(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [low_value, high_value, count] = self.slots3(core, pc)?;
        let width = effective_width(self.slots[0].width);
        let pair_width = if width == 16 { 16 } else { 32 };
        let mask = width_mask(pair_width);
        let mut low = low_value & mask;
        let mut high = high_value & mask;
        for _ in 0..(count & 0x1f) {
            low = ((low << 1) | (high >> (u32::from(pair_width) - 1))) & mask;
            high = (high << 1) & mask;
        }
        core.slot_write(self.slots[0], low, pc)?;
        core.update_flags(
            self.target,
            self.slots[0].width,
            Mode::Add,
            low_value,
            high_value,
            low,
        );
        Ok(Flow::Next)
    }

    /// SHRD (0x05, 0x753E15): the (v1:v0) pair shifted right by `v2 & 0x1F`;
    /// the low half goes back to slot 0 (helper 0x753A20); the flag helper
    /// combines the original slot values in the handler's subtraction mode.
    fn step_shrd(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [low_value, high_value, count] = self.slots3(core, pc)?;
        let width = effective_width(self.slots[0].width);
        let pair_width = if width == 16 { 16 } else { 32 };
        let mask = width_mask(pair_width);
        let mut low = low_value & mask;
        let mut high = high_value & mask;
        for _ in 0..(count & 0x1f) {
            low = ((low >> 1) | ((high & 1) << (u32::from(pair_width) - 1))) & mask;
            high = (high >> 1) & mask;
        }
        core.slot_write(self.slots[0], low, pc)?;
        core.update_flags(
            self.target,
            self.slots[0].width,
            Mode::Sub,
            low_value,
            high_value,
            low,
        );
        Ok(Flow::Next)
    }

    /// BSWAP (0x06, 0x753E9D): byte-swaps the 32-bit slot value. The engine's
    /// helper (0x7539CC) returns 0 for a 16-bit operand, an original gap the
    /// design table leaves open, so that width is refused.
    fn step_bswap(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        ensure!(
            self.slots[0].width != 16,
            "Bishop script pc 0x{pc:x}: BSWAP with a 16-bit operand returns 0 in the engine (original gap, design §02.10.5); the width is not modelled (SATD-bishop-opcodes)"
        );
        let [value, _, _] = self.slots3(core, pc)?;
        core.slot_write(self.slots[0], value.swap_bytes(), pc)?;
        Ok(Flow::Next)
    }

    /// IDIV (0x07, 0x753EFF) and DIV (0x08, 0x754098). The 8- and 16-bit
    /// widths divide a 16- or 32-bit dividend implicitly (AX, DX:AX) and store
    /// quotient and remainder in AX/EAX and AH/DX; the 32-bit width goes
    /// through the engine's signed 64÷64 helpers and is refused.
    fn step_divide(&self, core: &mut Core, pc: usize, signed: bool) -> Result<Flow> {
        let [divisor, _, _] = self.slots3(core, pc)?;
        match effective_width(self.slots[0].width) {
            8 => {
                let dividend = core.accessor_get(21, pc)?; // AX
                let divisor = divisor & 0xff;
                ensure!(
                    divisor != 0,
                    "Bishop script pc 0x{pc:x}: {} divides by zero",
                    if signed { "IDIV" } else { "DIV" }
                );
                let (quotient, remainder) = if signed {
                    let dividend = dividend as u16 as i16 as i32;
                    let divisor = divisor as u8 as i8 as i32;
                    let quotient = dividend.checked_div(divisor).with_context(|| {
                        format!("Bishop script pc 0x{pc:x}: IDIV quotient overflows")
                    })?;
                    (quotient as u32, (dividend % divisor) as u32)
                } else {
                    let dividend = dividend & 0xffff;
                    (dividend / divisor, dividend % divisor)
                };
                core.accessor_set(1, quotient & 0xff, pc)?; // AL
                core.accessor_set(5, remainder & 0xff, pc)?; // AH
            }
            16 => {
                let high = core.accessor_get(23, pc)?; // DX (low word)
                let low = core.accessor_get(21, pc)?; // AX
                let dividend = ((high & 0xffff) << 16) | (low & 0xffff);
                let divisor = divisor & 0xffff;
                ensure!(
                    divisor != 0,
                    "Bishop script pc 0x{pc:x}: {} divides by zero",
                    if signed { "IDIV" } else { "DIV" }
                );
                let (quotient, remainder) = if signed {
                    let dividend = dividend as i32;
                    let divisor = divisor as u16 as i16 as i32;
                    let quotient = dividend.checked_div(divisor).with_context(|| {
                        format!("Bishop script pc 0x{pc:x}: IDIV quotient overflows")
                    })?;
                    (quotient as u32, (dividend % divisor) as u32)
                } else {
                    (dividend / divisor, dividend % divisor)
                };
                core.accessor_set(21, quotient & 0xffff, pc)?; // AX
                core.accessor_set(23, remainder & 0xffff, pc)?; // DX
            }
            _ => bail!(
                "Bishop script pc 0x{pc:x}: {} with a 32-bit operand divides through 0x74D128/0x74D1A4 (signed 64÷64); the sign contract is unresolved (SATD-bishop-opcodes)",
                if signed { "IDIV" } else { "DIV" }
            ),
        }
        Ok(Flow::Next)
    }

    /// IMUL (0x09, 0x754239) and MUL (0x0A, 0x7545D8), one operand: the
    /// implicit AL/AX/EAX times slot 0, stored to AX / DX:AX / EDX:EAX with
    /// the high half non-zero (MUL) or not sign-extending the low half (IMUL)
    /// setting CF and OF. The two- and three-operand IMUL handler branches are
    /// outside the frozen one-operand catalogue and fail by name.
    fn step_multiply(&self, core: &mut Core, pc: usize, signed: bool) -> Result<Flow> {
        let [operand, _, _] = self.slots3(core, pc)?;
        let width = effective_width(self.slots[0].width);
        if signed && width != 8 {
            ensure!(
                self.slots[0].kind != KIND_NIL,
                "Bishop script pc 0x{pc:x}: IMUL without a destination slot leaves the handler's product cell undefined (SATD-bishop-opcodes)"
            );
            ensure!(
                self.slots[1].kind == KIND_NIL && self.slots[2].kind == KIND_NIL,
                "Bishop script pc 0x{pc:x}: IMUL with slots 1/2 populated selects the two/three-operand handler branch, outside the frozen one-operand catalogue (SATD-bishop-opcodes)"
            );
        }
        let overflow = match width {
            8 => {
                let accumulator = core.accessor_get(1, pc)?; // AL
                if signed {
                    let product =
                        (accumulator as u8 as i8 as i16) * (operand as u8 as i8 as i16);
                    core.accessor_set(21, product as u16 as u32, pc)?; // AX
                    product != (product as u8 as i8 as i16)
                } else {
                    let product = (accumulator as u8 as u16) * (operand as u8 as u16);
                    core.accessor_set(21, u32::from(product), pc)?;
                    product > 0xff
                }
            }
            16 => {
                let accumulator = core.accessor_get(21, pc)?; // AX
                if signed {
                    let product = (accumulator as u16 as i16 as i32)
                        * (operand as u16 as i16 as i32);
                    core.accessor_set(21, (product as u32) & 0xffff, pc)?; // AX
                    core.accessor_set(23, ((product as u32) >> 16) & 0xffff, pc)?; // DX
                    product != (product as i16 as i32)
                } else {
                    let product = (accumulator & 0xffff) * (operand & 0xffff);
                    core.accessor_set(21, product & 0xffff, pc)?;
                    core.accessor_set(23, product >> 16, pc)?;
                    product >> 16 != 0
                }
            }
            _ => {
                let accumulator = core.accessor_get(37, pc)?; // EAX
                if signed {
                    let product = (accumulator as i32 as i64) * (operand as i32 as i64);
                    core.accessor_set(37, product as u32, pc)?; // EAX
                    core.accessor_set(39, (product >> 32) as u32, pc)?; // EDX
                    product != (product as i32 as i64)
                } else {
                    let product = u64::from(accumulator) * u64::from(operand);
                    core.accessor_set(37, product as u32, pc)?;
                    core.accessor_set(39, (product >> 32) as u32, pc)?;
                    product >> 32 != 0
                }
            }
        };
        core.set_flag(FLAG_CF, overflow);
        core.set_flag(FLAG_OF, overflow);
        Ok(Flow::Next)
    }

    /// NEG (0x0B, 0x754829): 0 - slot 0 written back, flags as a subtraction.
    fn step_neg(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [value, _, _] = self.slots3(core, pc)?;
        let mask = width_mask(effective_width(self.slots[0].width));
        let result = 0u32.wrapping_sub(value) & mask;
        core.slot_write(self.slots[0], result, pc)?;
        core.update_flags(self.target, self.slots[0].width, Mode::Sub, 0, value, result);
        Ok(Flow::Next)
    }

    /// NOT (0x0C, 0x7548D0): bitwise complement written back, no flags.
    fn step_not(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [value, _, _] = self.slots3(core, pc)?;
        let mask = width_mask(effective_width(self.slots[0].width));
        core.slot_write(self.slots[0], !value & mask, pc)?;
        Ok(Flow::Next)
    }

    /// The string family 0x0D..=0x1B (handler 0x754950): MOVS, STOS, LODS,
    /// CMPS and SCAS at byte/word/dword width, cursors in r10/r11, REP
    /// prefixes 0xF2/0xF3 counted by ECX. A prefixed record performs one
    /// iteration per budget unit; the cursors, count and ZF condition in the
    /// core make the same record a faithful continuation.
    fn step_string(&self, core: &mut Core, pc: usize, rep_pending: &mut bool) -> Result<Flow> {
        let bytes = match self.op {
            0x0D | 0x10 | 0x13 | 0x16 | 0x19 => 1,
            0x0E | 0x11 | 0x14 | 0x17 | 0x1A => 2,
            _ => 4,
        };
        let bits = bytes * 8;
        let mask = width_mask(bits);
        let prefix = (self.args & 0xff) as u8;
        let repeat = matches!(prefix, 0xF2 | 0xF3);
        if repeat && core.registers[ECX] == 0 {
            return Ok(Flow::Next);
        }
        match self.op {
            0x0D..=0x0F => {
                let value = core
                    .memory
                    .read(core.registers[STRING_SOURCE], bytes, pc)?;
                core.memory
                    .write(core.registers[STRING_TARGET], bytes, value);
            }
            0x10..=0x12 => {
                let value = core.accessor_get(accumulator_accessor(bytes), pc)?;
                core.memory
                    .write(core.registers[STRING_TARGET], bytes, value);
            }
            0x13..=0x15 => {
                let value = core
                    .memory
                    .read(core.registers[STRING_SOURCE], bytes, pc)?;
                core.accessor_set(accumulator_accessor(bytes), value, pc)?;
            }
            0x16..=0x18 => {
                let source = core
                    .memory
                    .read(core.registers[STRING_SOURCE], bytes, pc)?;
                let target = core
                    .memory
                    .read(core.registers[STRING_TARGET], bytes, pc)?;
                core.update_flags(0x9F, bits, Mode::Sub, source, target, source.wrapping_sub(target) & mask);
            }
            0x19..=0x1B => {
                let accumulator = core.accessor_get(accumulator_accessor(bytes), pc)?;
                let target = core
                    .memory
                    .read(core.registers[STRING_TARGET], bytes, pc)?;
                core.update_flags(0x9F, bits, Mode::Sub, accumulator, target, accumulator.wrapping_sub(target) & mask);
            }
            _ => unreachable!("string opcode range"),
        }
        let delta = if core.flags & FLAG_DF != 0 {
            0u32.wrapping_sub(u32::from(bytes))
        } else {
            u32::from(bytes)
        };
        let (update_source, update_target) = match self.op {
            0x0D..=0x0F | 0x16..=0x18 => (true, true),
            0x10..=0x12 | 0x19..=0x1B => (false, true),
            _ => (true, false),
        };
        if update_source {
            core.registers[STRING_SOURCE] = core.registers[STRING_SOURCE].wrapping_add(delta);
        }
        if update_target {
            core.registers[STRING_TARGET] = core.registers[STRING_TARGET].wrapping_add(delta);
        }
        if repeat {
            let remaining = core.registers[ECX].wrapping_sub(1);
            core.registers[ECX] = remaining;
            let continued = match self.op {
                0x16..=0x1B => {
                    let zero = core.flags & FLAG_ZF != 0;
                    if prefix == 0xF3 { zero } else { !zero }
                }
                _ => true,
            };
            if continued && remaining > 0 {
                *rep_pending = true;
                return Ok(Flow::Again);
            }
        }
        *rep_pending = false;
        Ok(Flow::Next)
    }

    /// RCR/RCL/SHL/SAR/ROL/ROR/SHR (0x22..=0x29; 0x28 aliases SHL). Rotates
    /// move through CF and set CF/OF in the loop; SHL/SHR/SAR finish with the
    /// record's flag mask through the generic helper. The count is
    /// `(v1 & 0xFF) % 32`.
    fn step_rotate_shift(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [value, raw_count, _] = self.slots3(core, pc)?;
        let width = effective_width(self.slots[0].width);
        let mask = width_mask(width);
        let count = (raw_count & 0xff) % 32;
        let value = value & mask;
        // The handler feeds the count to x86 shifts (SHL/SHR/SAR) whose
        // pre-shift is undefined above the operand width; the mask is %32, so
        // a narrow slot can carry such a count. Counts up to the width are
        // well defined by the handler's two shifts and are evaluated below.
        if matches!(self.op, 0x24 | 0x25 | 0x28 | 0x29) && count > u32::from(width) {
            bail!(
                "Bishop script pc 0x{pc:x}: shift count {count} exceeds the {width}-bit operand; the handler's pre-shift is undefined at that count (SATD-bishop-opcodes)"
            );
        }
        match self.op {
            0x22 => {
                // RCR (0x754EDC): rotate right through CF.
                let mut result = value;
                for _ in 0..count {
                    let carry_in = core.flags & FLAG_CF != 0;
                    let carry_out = result & 1 != 0;
                    result = (result >> 1)
                        | if carry_in { sign_bit(width) } else { 0 };
                    core.set_flag(FLAG_CF, carry_out);
                }
                if count == 1 {
                    core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                }
                core.slot_write(self.slots[0], result, pc)?;
            }
            0x23 => {
                // RCL (0x755167): rotate left through CF.
                let mut result = value;
                for _ in 0..count {
                    let carry_in = core.flags & FLAG_CF != 0;
                    let carry_out = result & sign_bit(width) != 0;
                    result = ((result << 1) & mask) | u32::from(carry_in);
                    core.set_flag(FLAG_CF, carry_out);
                }
                if count == 1 {
                    core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                }
                core.slot_write(self.slots[0], result, pc)?;
            }
            0x24 | 0x28 => {
                // SHL (0x7553DE, aliased by 0x28).
                if count == 0 {
                    let helper_mask = self.target & !(0x2 | 0x8 | 0x10);
                    core.slot_write(self.slots[0], value, pc)?;
                    core.update_flags(helper_mask, self.slots[0].width, Mode::Add, value, raw_count, value);
                } else {
                    let result = if count >= u32::from(width) {
                        0
                    } else {
                        (value << count) & mask
                    };
                    let carry = count <= u32::from(width)
                        && (value >> (u32::from(width) - count)) & 1 != 0;
                    core.set_flag(FLAG_CF, carry);
                    if count == 1 {
                        core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                    }
                    core.slot_write(self.slots[0], result, pc)?;
                    core.update_flags(self.target, self.slots[0].width, Mode::Add, value, raw_count, result);
                }
            }
            0x25 => {
                // SAR (0x755657): arithmetic right shift with sign fill.
                if count == 0 {
                    let helper_mask = self.target & !(0x2 | 0x8 | 0x10);
                    core.slot_write(self.slots[0], value, pc)?;
                    core.update_flags(helper_mask, self.slots[0].width, Mode::Sub, value, raw_count, value);
                } else {
                    let signed = match width {
                        8 => (value as u8 as i8) as i32,
                        16 => (value as u16 as i16) as i32,
                        _ => value as i32,
                    };
                    let result = ((signed >> count.min(31)) as u32) & mask;
                    let carry = ((signed as u32) >> (count - 1)) & 1 != 0;
                    core.set_flag(FLAG_CF, carry);
                    if count == 1 {
                        core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                    }
                    core.slot_write(self.slots[0], result, pc)?;
                    core.update_flags(self.target, self.slots[0].width, Mode::Sub, value, raw_count, result);
                }
            }
            0x26 => {
                // ROL (0x75592F): the handler pre-rotates by (count-1) mod
                // width, takes CF from the pre-rotated top bit, then rotates
                // once more.
                let mut result = value;
                if count != 0 {
                    let pre = rotate_left(value, (count - 1) & (u32::from(width) - 1), width);
                    let carry = pre & sign_bit(width) != 0;
                    result = rotate_left(pre, 1, width);
                    core.set_flag(FLAG_CF, carry);
                    if count == 1 {
                        core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                    }
                }
                core.slot_write(self.slots[0], result, pc)?;
            }
            0x27 => {
                // ROR (0x755BF1): mirror of ROL.
                let mut result = value;
                if count != 0 {
                    let pre = rotate_right(value, (count - 1) & (u32::from(width) - 1), width);
                    let carry = pre & 1 != 0;
                    result = rotate_right(pre, 1, width);
                    core.set_flag(FLAG_CF, carry);
                    if count == 1 {
                        core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                    }
                }
                core.slot_write(self.slots[0], result, pc)?;
            }
            _ => {
                // SHR (0x755EB2).
                if count == 0 {
                    let helper_mask = self.target & !(0x2 | 0x8 | 0x10);
                    core.slot_write(self.slots[0], value, pc)?;
                    core.update_flags(helper_mask, self.slots[0].width, Mode::Sub, value, raw_count, value);
                } else {
                    let result = if count >= u32::from(width) {
                        0
                    } else {
                        value >> count
                    };
                    let carry = count <= u32::from(width)
                        && (value >> (count - 1)) & 1 != 0;
                    core.set_flag(FLAG_CF, carry);
                    if count == 1 {
                        core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                    }
                    core.slot_write(self.slots[0], result, pc)?;
                    core.update_flags(self.target, self.slots[0].width, Mode::Sub, value, raw_count, result);
                }
            }
        }
        Ok(Flow::Next)
    }

    /// Jcc 0x2C..=0x39, one handler per condition (0x7561D8..0x756402). The
    /// target is the record index in slot 0's addend.
    fn step_jcc(&self, core: &Core) -> Result<Flow> {
        let zf = core.flags & FLAG_ZF != 0;
        let sf = core.flags & FLAG_SF != 0;
        let cf = core.flags & FLAG_CF != 0;
        let pf = core.flags & FLAG_PF != 0;
        let of = core.flags & FLAG_OF != 0;
        let taken = match self.op {
            0x2C => zf,             // JZ
            0x2D => !zf,            // JNZ
            0x2E => sf,             // JS
            0x2F => !sf,            // JNS
            0x30 => pf,             // JP
            0x31 => !pf,            // JNP
            0x32 => of,             // JO
            0x33 => !of,            // JNO
            0x34 => sf != of,       // JL
            0x35 => sf == of,       // JGE
            0x36 => zf || sf != of, // JLE
            0x37 => !zf && sf == of, // JG
            0x38 => cf,             // JB
            0x39 => !cf,            // JAE
            _ => unreachable!("jcc opcode range"),
        };
        Ok(if taken {
            Flow::Jump(self.slots[0].addend)
        } else {
            Flow::Next
        })
    }
}

fn accumulator_accessor(bytes: u8) -> u32 {
    match bytes {
        1 => 1,  // AL
        2 => 21, // AX
        _ => 37, // EAX
    }
}

/// The opcode ranges the engine dispatches (census E21-6: tables at 0x753B90,
/// 0x753C96, 0x753D08 plus the comparison chain; 0x60/0x232 from the record
/// census E27-3/E27-4).
const DISPATCH: &[(u32, u32)] = &[
    (0x00, 0x39),
    (0x3A, 0x3A),
    (0x3B, 0x4F),
    (0x50, 0x50),
    (0x51, 0x5A),
    (0x5C, 0x5F),
    (0x60, 0x61),
    (0x65, 0x66),
    (0x231, 0x233),
];

fn dispatched(op: u32) -> bool {
    DISPATCH
        .iter()
        .any(|(low, high)| (*low..=*high).contains(&op))
}
