// SPDX-License-Identifier: MIT
//! Synthetic fixtures for the Bishop start-up sequence and the BSXScript
//! record machine.
//!
//! Everything here is built by the test: a one-entry `embed.bsa` carrying a
//! `boot.lua` whose shape mirrors the shipped one (`math.randomseed`, the key
//! constants, `split`, `CommonData`/`PrivateData`), and a `BSXScript 3.3`
//! container whose payload is a record stream. No game data is stored in the
//! repository, and the retail `data/` is never read.
//!
//! Section one (`bishop_boot_lua_runs_on_shared_lua_vm`) also drives the record
//! machine: after the boot script completes, the packed records reach the
//! machine and fail by name with their program counter.

use crysirror_bishop::script::{CODE_CHUNK, PROFILE, open_script_pack};
use crysirror_bishop::vm::{
    BOOT_ARCHIVE, BOOT_SCRIPT, CANVAS, Config, DIALECT, Machine, SCRIPT_PACK,
};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{FileSystem, HostServices, InputFrame};
use crysirror_core::state::{ClientId, Command};
use crysirror_core::vm::VmYield;
use crysirror_lua::{Dialect, Lua, Value};

const CLIENT: ClientId = ClientId(11);
const NOW: u64 = 7_000;
/// Census record length: 0xC header plus three 0x14-byte slots (E21-7).
const RECORD_LEN: usize = 0x48;

// ---- synthetic boot volume -------------------------------------------------

/// A version 3 `BSA`: 16-byte header, data area, index at the tail, then the
/// name area the index refers to (`ArcBSA.cs`, and `tests/archive.rs`).
fn build_bsa(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let count = entries.len();
    let index_size = count * 12;
    let mut data = Vec::new();
    let mut offsets = Vec::with_capacity(count);
    for (_, body) in entries {
        offsets.push(16 + data.len() as u32);
        data.extend_from_slice(body);
    }
    let index_offset = (16 + data.len()) as u32;
    let names_base = index_offset as usize + index_size;
    let mut names = Vec::new();
    let mut records = Vec::with_capacity(index_size);
    for ((name, body), offset) in entries.iter().zip(&offsets) {
        records.extend_from_slice(&(names.len() as i32).to_le_bytes());
        records.extend_from_slice(&offset.to_le_bytes());
        records.extend_from_slice(&(body.len() as u32).to_le_bytes());
        names.extend_from_slice(name.as_bytes());
        names.push(0);
    }
    let mut volume = Vec::with_capacity(names_base + names.len());
    volume.extend_from_slice(b"BSA");
    volume.push(b'r');
    volume.extend_from_slice(b"c\0");
    volume.extend_from_slice(&[0, 0]);
    volume.extend_from_slice(&3i16.to_le_bytes());
    volume.extend_from_slice(&(count as i16).to_le_bytes());
    volume.extend_from_slice(&index_offset.to_le_bytes());
    volume.extend_from_slice(&data);
    volume.extend_from_slice(&records);
    volume.extend_from_slice(&names);
    volume
}

// ---- synthetic script pack -------------------------------------------------

fn put(value: u32, out: &mut [u8], at: usize) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// A `BSXScript 3.3` container: magic, the table header, the two directory
/// tables ending at 0xA8, then the stream at 0x400.
///
/// Pair 0 carries the stream end and the record count, exactly as the sample
/// records it (`0x169369 = 0x400 + 1,478,505`, count 37,086). The remaining
/// pairs are not decoded by `open_script_pack` and stay zero here.
fn build_pack(version: &[u8], code: &[u8]) -> Vec<u8> {
    let payload_start = 0x400usize;
    let directory_end = 0xA8usize;
    let mut out = vec![0u8; payload_start];
    out[..10].copy_from_slice(b"BSXScript ");
    out[10..10 + version.len()].copy_from_slice(version);
    put(payload_start as u32, &mut out, 0x10);
    put(3, &mut out, 0x14);
    put(0x56, &mut out, 0x18);
    put(1, &mut out, 0x1C);
    put(directory_end as u32, &mut out, 0x20);
    put(0, &mut out, 0x24);
    put(0xA, &mut out, 0x28);
    put(0x100, &mut out, 0x2C);
    put((payload_start + code.len()) as u32, &mut out, 0x30);
    put((code.len() / RECORD_LEN) as u32, &mut out, 0x34);
    out.extend_from_slice(code);
    out
}

/// One record in the census form: `op` @0, `target` @4, `args` @8, then three
/// slots whose `kind` defaults to a continuation marker (0x8F) with width 32.
fn record(op: u32, target: u32, args: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; RECORD_LEN];
    put(op, &mut bytes, 0x00);
    put(target, &mut bytes, 0x04);
    put(args, &mut bytes, 0x08);
    for slot in 0..3 {
        let at = 0x0C + slot * 0x14;
        put(0x8F, &mut bytes, at);
        bytes[at + 0x0D] = 32;
    }
    bytes
}

// ---- recording host --------------------------------------------------------

struct FixtureHost {
    assets: Vec<(String, Vec<u8>)>,
    now: u64,
}

impl FixtureHost {
    fn new(assets: &[(&str, Vec<u8>)]) -> Self {
        Self {
            assets: assets
                .iter()
                .map(|(name, bytes)| ((*name).to_string(), bytes.clone()))
                .collect(),
            now: NOW,
        }
    }
}

impl FileSystem for FixtureHost {
    fn read(&mut self, client: ClientId, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        assert_eq!(client, CLIENT);
        assert_eq!(path.mount(), Mount::Asset);
        self.assets
            .iter()
            .find(|(name, _)| name == path.relative())
            .map(|(_, bytes)| bytes.clone())
            .ok_or(crysirror_core::Error::NotFound)
    }

    fn write_atomic(
        &mut self,
        _: ClientId,
        _: &VfsPath,
        _: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for FixtureHost {
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        self.now
    }
}

fn config() -> Config {
    Config {
        archives: vec![BOOT_ARCHIVE.to_string()],
        canvas: CANVAS,
    }
}

/// A machine whose boot volume carries `boot` and whose pack carries `code`.
fn machine_with(boot: &str, code: &[u8]) -> (Machine, FixtureHost) {
    machine_with_pack(boot, build_pack(b"3.3", code))
}

fn machine_with_pack(boot: &str, pack: Vec<u8>) -> (Machine, FixtureHost) {
    let host = FixtureHost::new(&[
        (
            BOOT_ARCHIVE,
            build_bsa(&[(BOOT_SCRIPT, boot.as_bytes())]),
        ),
        (SCRIPT_PACK, pack),
    ]);
    let machine = Machine::new(CLIENT, config()).expect("synthetic config validates");
    (machine, host)
}

/// The shipped `boot.lua` shape: random seed, key constants, `split`, the two
/// save tables, plus observations this suite pins.
const BOOT: &str = r#"
math.randomseed( 0 );
KEY_A	= 0x41;
KEY_B	= 0x42;
function split( s, delim )
	delim	= delim or ",";
	if string.find( s, delim ) == nil then
		return { s };
	end
	local	result	= {};
	local	pattern	= "(.-)" .. delim .. "()";
	local	last;
	for token, pos in string.gmatch( s, pattern ) do
		result[#result + 1]	= token;
		last	= pos;
	end
	result[#result + 1]	= string.sub( s, last );
	return result;
end
CommonData	= CommonData or {};
PrivateData	= PrivateData or {};
boot_seen	= "shared-lua";
boot_tokens	= #split( "a,b,c" );
boot_number	= math.type( 1 );
"#;

fn error_text(error: &anyhow::Error) -> String {
    format!("{error:#}")
}

/// The dialect control needs a host that never runs: a pure Lua chunk reaches
/// no binding.
struct Silent;

impl crysirror_lua::Host for Silent {
    fn call(
        &mut self,
        _: &mut Lua,
        id: u32,
        _: Vec<Value>,
    ) -> anyhow::Result<Vec<Value>> {
        panic!("the dialect control calls no host binding, got id {id}")
    }
}

// ---- the five frozen anchors ----------------------------------------------

/// The boot script runs on the shared Lua VM in the profile dialect, then the
/// packed records reach the BSXScript machine and fail with their pc.
#[test]
fn bishop_boot_lua_runs_on_shared_lua_vm() {
    // One record in the engine's dispatch census (0x5B is in no table) is
    // enough to prove the machine reads the pack: it must name the opcode and
    // the program counter, never decode it as something else.
    // The fixture hands the test the concrete machine the adapter boots, not a
    // test double: the annotation is the check.
    let (mut machine, mut host): (Machine, FixtureHost) = machine_with(BOOT, &record(0x5B, 0, 0));
    let yielded = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the synthetic boot script runs on the shared VM");
    assert!(
        matches!(yielded, VmYield::WaitUntil(deadline) if deadline == NOW + 16),
        "the boot tick yields one frame boundary, got {yielded:?}"
    );
    assert!(machine.boot_chain().is_empty(), "the fixture loads no unit");
    // Globals the script defines are visible to the host: this is a Lua VM, not
    // a reimplementation, and the real `split` body works unchanged.
    assert!(machine.global("boot_seen").raw_eq(&Value::str("shared-lua")));
    assert!(machine.global("boot_tokens").raw_eq(&Value::Int(3)));
    assert!(matches!(machine.global("split"), Value::Function(_)));
    assert!(matches!(machine.global("CommonData"), Value::Table(_)));
    assert!(machine.global("KEY_A").raw_eq(&Value::Int(0x41)));

    // The scene stream then fails by name with its pc.
    let error = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect_err("an opcode outside every census table is never executed");
    let text = error_text(&error);
    assert!(text.contains("pc 0x0"), "{text}");
    assert!(text.contains("0x5b"), "{text}");
    assert_eq!(machine.pc(), 0, "a refused record does not advance the pc");

    // The census native-call form names its target instead.
    let (mut machine, mut host) = machine_with(BOOT, &record(0x231, 0x7D98A8, 0x10));
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("boot");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("an unbound native call is refused"),
    );
    assert!(text.contains("pc 0x0"), "{text}");
    assert!(text.contains("native call 0x007d98a8"), "{text}");
}

/// An exhausted instruction budget is a yield, not an error: the host keeps the
/// tick and decides when to resume.
#[test]
fn bishop_budget_exhaustion_yields() {
    let (mut machine, mut host) = machine_with("while true do end\n", &[]);
    let yielded = machine
        .step(&mut host, InputFrame::default(), 200)
        .expect("budget exhaustion is reported as a yield");
    assert_eq!(yielded, VmYield::BudgetExhausted);
    assert!(!machine.halted());
    assert_eq!(machine.pc(), 0, "the scene stream was never admitted");
    // Deterministic: the same allowance reports the same yield again.
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 200)
            .expect("repeat"),
        VmYield::BudgetExhausted
    );
}

/// The dialect comes from the profile constant, and that constant has an
/// observable effect: Lua 5.3 compiles `1` as an integer, Lua 5.1 as a float.
#[test]
fn bishop_dialect_comes_from_profile_constant() {
    assert_eq!(DIALECT, Dialect::Lua51);
    let (mut machine, mut host) = machine_with(BOOT, &[]);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("boot");
    assert_eq!(machine.dialect(), DIALECT);
    assert!(
        machine.global("boot_number").raw_eq(&Value::str("float")),
        "a Lua 5.1 literal is a float, got {:?}",
        machine.global("boot_number")
    );
    // Control: the same source under the default 5.3 dialect reports an integer,
    // so the observation above really distinguishes the two.
    let mut lua53 = Lua::with_dialect(Dialect::Lua53);
    let chunk = lua53
        .compile(b"return math.type( 1 )", "dialect control")
        .expect("control chunk compiles");
    let values = lua53
        .call(&chunk, Vec::new(), &mut Silent)
        .expect("control chunk runs");
    assert!(values[0].raw_eq(&Value::str("integer")));
}

/// Two boots of the same inputs reach the same state: nothing runs in
/// `Machine::new`, so a reboot cannot inherit a previous run.
#[test]
fn bishop_machine_reboot_reaches_same_boot_state() {
    let (mut first, mut first_host) = machine_with(BOOT, &[]);
    let (mut second, mut second_host) = machine_with(BOOT, &[]);
    let before = (first.dialect(), first.boot_chain().to_vec(), first.pc(), first.halted());
    assert_eq!(first.pc(), 0);
    let first_yield = first
        .step(&mut first_host, InputFrame::default(), 4_096)
        .expect("first boot");
    let second_yield = second
        .step(&mut second_host, InputFrame::default(), 4_096)
        .expect("second boot");
    assert_eq!(first_yield, second_yield);
    for name in ["boot_seen", "boot_tokens", "boot_number", "KEY_A"] {
        assert!(
            first.global(name).raw_eq(&second.global(name)),
            "global {name} differs across boots"
        );
    }
    assert_eq!(first.boot_chain(), second.boot_chain());
    assert_eq!(first.pc(), second.pc());
    assert_eq!(first.halted(), second.halted());
    // The reboot started clean: a fresh machine before its first step carries
    // no boot state at all.
    let (fresh, _host) = machine_with(BOOT, &[]);
    assert_eq!(
        (fresh.dialect(), fresh.boot_chain().to_vec(), fresh.pc(), fresh.halted()),
        before
    );
    // With no records the scene stream reports the end of the script.
    let ended = first
        .step(&mut first_host, InputFrame::default(), 4_096)
        .expect("an empty scene stream ends the script");
    assert_eq!(ended, VmYield::Halted);
}

/// Only `bishop-bsx-3.3` opens; every other container fails by name, both at the
/// container entry point and through a machine boot.
#[test]
fn bishop_unsupported_bsx_profile_fails() {
    let pack = open_script_pack(&build_pack(b"3.3", &[])).expect("the supported profile opens");
    assert_eq!(pack.profile, PROFILE);
    assert_eq!(pack.chunk(CODE_CHUNK), Some(&[][..]));

    let error = open_script_pack(&build_pack(b"3.2", &[]))
        .expect_err("an unclassified BSXScript version is refused");
    let text = error_text(&error);
    assert!(text.contains("unsupported BSXScript profile 3.2"), "{text}");

    let error = open_script_pack(b"BSA-not-a-script-pack")
        .expect_err("a foreign container is refused");
    assert!(
        error_text(&error).contains("BSXScript signature mismatch"),
        "{error:#}"
    );

    let (mut machine, mut host) = machine_with_pack(BOOT, build_pack(b"3.2", &[]));
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("the machine refuses a 3.2 pack"),
    );
    assert!(text.contains("unsupported BSXScript profile 3.2"), "{text}");
    assert!(text.contains(SCRIPT_PACK), "{text}");
}

// ---- record machine fixtures (design §02.10.5) -----------------------------
//
// Each record below is built in the materialised 0x48 form the engine's loader
// produces: op @0, flag mask or native target @4, argument word @8, then three
// 0x14-byte slots (kind @+0, refA @+4, refB @+8, reloc @+0xC, width @+0xD,
// observed byte @+0xE, stride @+0xF, addend @+0x10). The handler RVAs in the
// comments are the dispatch entries of design §02.10.5.

/// The dword accessors of the 53-entry register table.
const EAX_FULL: u32 = 37;
const ECX_FULL: u32 = 38;
const EDX_FULL: u32 = 39;
/// AL: byte 0 of dword 0.
const AL: u32 = 1;
/// r10/r11, the string cursors (dwords 10 and 11).
const STRING_SOURCE_REG: u32 = 47;
const STRING_TARGET_REG: u32 = 48;

const CF: u32 = 0x1;
const PF: u32 = 0x4;
const AF: u32 = 0x10;
const ZF: u32 = 0x40;
const SF: u32 = 0x80;
const DF: u32 = 0x400;
const OF: u32 = 0x800;

#[derive(Clone, Copy)]
struct Operand {
    kind: u32,
    ref_a: u32,
    ref_b: u32,
    reloc: bool,
    width: u8,
    stride: u8,
    addend: u32,
}

impl Operand {
    fn nil(width: u8) -> Self {
        Self {
            kind: 0,
            ref_a: 0,
            ref_b: 0,
            reloc: false,
            width,
            stride: 0,
            addend: 0,
        }
    }

    fn reg(accessor: u32, width: u8) -> Self {
        Self {
            kind: 0x8C,
            ref_a: accessor,
            ..Self::nil(width)
        }
    }

    fn imm(value: u32, width: u8) -> Self {
        Self {
            kind: 0x8F,
            addend: value,
            ..Self::nil(width)
        }
    }

    /// Kind 0x90 immediate: the `0x2B`/`0x60` jump-and-call form.
    fn immediate(value: u32, width: u8) -> Self {
        Self {
            kind: 0x90,
            addend: value,
            ..Self::nil(width)
        }
    }

    fn mem(ref_a: u32, ref_b: u32, stride: u8, addend: u32, width: u8) -> Self {
        Self {
            kind: 0x8D,
            ref_a,
            ref_b,
            reloc: false,
            width,
            stride,
            addend,
        }
    }
}

const NIL: Operand = Operand {
    kind: 0,
    ref_a: 0,
    ref_b: 0,
    reloc: false,
    width: 32,
    stride: 0,
    addend: 0,
};

fn ins(op: u32, target: u32, args: u32, slots: [Operand; 3]) -> Vec<u8> {
    let mut bytes = vec![0u8; RECORD_LEN];
    put(op, &mut bytes, 0x00);
    put(target, &mut bytes, 0x04);
    put(args, &mut bytes, 0x08);
    for (index, operand) in slots.iter().enumerate() {
        let at = 0x0C + index * 0x14;
        put(operand.kind, &mut bytes, at);
        put(operand.ref_a, &mut bytes, at + 4);
        put(operand.ref_b, &mut bytes, at + 8);
        bytes[at + 0x0C] = u8::from(operand.reloc);
        bytes[at + 0x0D] = operand.width;
        bytes[at + 0x0E] = 0x20;
        bytes[at + 0x0F] = operand.stride;
        put(operand.addend, &mut bytes, at + 0x10);
    }
    bytes
}

fn program(records: &[Vec<u8>]) -> Vec<u8> {
    records.concat()
}

/// INC dword EAX without a flag mask.
fn inc_eax() -> Vec<u8> {
    ins(0x02, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL])
}

fn inc_ecx() -> Vec<u8> {
    ins(0x02, 0, 0, [Operand::reg(ECX_FULL, 32), NIL, NIL])
}

fn inc_edx() -> Vec<u8> {
    ins(0x02, 0, 0, [Operand::reg(EDX_FULL, 32), NIL, NIL])
}

fn inc_al() -> Vec<u8> {
    ins(0x02, 0, 0, [Operand::reg(AL, 8), NIL, NIL])
}

fn dec_al() -> Vec<u8> {
    ins(0x01, 0, 0, [Operand::reg(AL, 8), NIL, NIL])
}

fn dec_cursor(accessor: u32) -> Vec<u8> {
    ins(0x01, 0, 0, [Operand::reg(accessor, 32), NIL, NIL])
}

fn inc_cursor(accessor: u32) -> Vec<u8> {
    ins(0x02, 0, 0, [Operand::reg(accessor, 32), NIL, NIL])
}

fn nop() -> Vec<u8> {
    ins(0x03, 0, 0, [NIL, NIL, NIL])
}

fn booted(code: &[u8]) -> (Machine, FixtureHost) {
    let (mut machine, mut host) = machine_with(BOOT, code);
    let yielded = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the boot tick runs");
    assert_eq!(yielded, VmYield::WaitUntil(NOW + 16));
    (machine, host)
}

/// Boots and runs the record stream to its end.
fn run(code: &[u8]) -> Machine {
    let (mut machine, mut host) = booted(code);
    let yielded = machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the fixture records execute");
    assert_eq!(yielded, VmYield::Halted, "the fixture program ends");
    machine
}

/// Boots and returns the named refusal of the record stream.
fn refused(code: &[u8]) -> String {
    let (mut machine, mut host) = booted(code);
    let error = machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect_err("the record stream is refused");
    error_text(&error)
}

/// Runs one Jcc and reports whether the fall-through marker executed: `true`
/// means the branch was not taken. The jump marker (EDX) proves the taken
/// target was reachable; the fall-through marker is dword 12, which none of the
/// flag setups touch.
fn jcc_case(op: u32, setup: Vec<Vec<u8>>) -> bool {
    let index = setup.len() as u32;
    let mut records = setup;
    records.push(ins(
        op,
        0,
        0,
        [Operand::immediate(index + 2, 32), NIL, NIL],
    ));
    records.push(ins(0x02, 0, 0, [Operand::reg(49, 32), NIL, NIL])); // r12
    records.push(inc_edx()); // jump-target marker
    let machine = run(&program(&records));
    assert_eq!(
        machine.registers()[2], 1,
        "opcode 0x{op:02x}: the jump-target record is always reachable"
    );
    machine.registers()[12] == 1
}

/// NEG of 0x80000000 sets OF: build EAX = 0x80000000 with BSWAP, then negate.
fn negated_int_min() -> Vec<Vec<u8>> {
    let mut records = Vec::new();
    for _ in 0..128 {
        records.push(inc_al());
    }
    records.push(ins(0x06, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]));
    records.push(ins(0x0B, 0x9F, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]));
    records
}

// ---- anchor: the positive opcode map ---------------------------------------

/// The control-and-basics range 0x00..=0x39 evaluates exactly as design
/// §02.10.5 froze it. Each block names the opcode and its handler RVA; the
/// whole dispatch table at 0x753B90 (58 entries) is covered by the arithmetic,
/// string, flag, shift and branch cases below.
#[test]
fn bishop_opcode_map_covers_basics() {
    // 0x01 DEC (0x756D1B), 0x02 INC (0x756C71), 0x03 NOP (0x753D87). Mask
    // 0x9E selects PF/AF/ZF/SF/OF (INC/DEC keep CF).
    let machine = run(&program(&[
        ins(0x02, 0x9E, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        ins(0x02, 0x9E, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        ins(0x01, 0x9E, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        nop(),
    ]));
    assert_eq!(machine.registers()[0], 1, "INC, INC, DEC, NOP");
    assert_eq!(machine.flags(), 0, "DEC 2 -> 1 clears every selected flag");
    let machine = run(&program(&[ins(
        0x01,
        0x9E,
        0,
        [Operand::reg(EAX_FULL, 32), NIL, NIL],
    )]));
    assert_eq!(machine.registers()[0], 0xFFFF_FFFF, "DEC 0 wraps");
    assert_eq!(
        machine.flags(),
        PF | AF | SF,
        "DEC 0: even parity, borrow, sign"
    );

    // 0x06 BSWAP (0x753E9D): byte order of the 32-bit slot value.
    let machine = run(&program(&[
        inc_eax(),
        ins(0x06, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[0], 0x0100_0000);

    // 0x04 SHLD (0x753D8D) and 0x05 SHRD (0x753E15): the (v1:v0) pair shifted
    // by v2 & 0x1F, low half back to slot 0. A 16-bit slot uses 16-bit halves.
    let machine = run(&program(&[
        inc_eax(),
        inc_ecx(),
        ins(
            0x04,
            0,
            0,
            [
                Operand::reg(EAX_FULL, 16),
                Operand::reg(ECX_FULL, 16),
                Operand::imm(15, 16),
            ],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0x8000, "SHLD 1:1 by 15");
    let machine = run(&program(&[
        inc_eax(),
        inc_eax(),
        inc_ecx(),
        ins(
            0x05,
            0,
            0,
            [
                Operand::reg(EAX_FULL, 16),
                Operand::reg(ECX_FULL, 16),
                Operand::imm(1, 16),
            ],
        ),
    ]));
    assert_eq!(machine.registers()[0] & 0xffff, 0x8001, "SHRD 2:1 by 1");

    // 0x09 IMUL (0x754239), one operand: AL x v0 -> AX, overflow sets CF/OF.
    let mut records = vec![inc_al(), inc_al(), inc_al()];
    records.push(ins(0x09, 0, 0, [Operand::imm(5, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xffff, 15, "3 x 5 fits AX");
    assert_eq!(machine.flags() & (CF | OF), 0);
    let mut records = Vec::new();
    for _ in 0..128 {
        records.push(inc_al());
    }
    records.push(ins(0x09, 0, 0, [Operand::imm(2, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(
        machine.registers()[0] & 0xffff,
        0xFF00,
        "-128 x 2 = -256 in AX"
    );
    assert_eq!(machine.flags(), CF | OF, "IMUL overflow sets CF and OF");

    // 0x0A MUL (0x7545D8): high half non-zero sets CF/OF.
    let mut records = vec![inc_al(), inc_al(), inc_al()];
    records.push(ins(0x0A, 0, 0, [Operand::imm(5, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xffff, 15);
    assert_eq!(machine.flags(), 0);
    let mut records = Vec::new();
    for _ in 0..128 {
        records.push(inc_al());
    }
    records.push(ins(0x0A, 0, 0, [Operand::imm(2, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xffff, 256);
    assert_eq!(machine.flags(), CF | OF);

    // 0x07 IDIV (0x753EFF) and 0x08 DIV (0x754098), 8-bit: AX implicit
    // dividend, quotient -> AL, remainder -> AH.
    let mut records = Vec::new();
    for _ in 0..100 {
        records.push(inc_eax());
    }
    records.push(ins(0x08, 0, 0, [Operand::imm(7, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0], 0x020E, "100 / 7 = 14 r 2");
    let mut records = Vec::new();
    for _ in 0..7 {
        records.push(inc_eax());
    }
    records.push(ins(0x07, 0, 0, [Operand::imm(0xFE, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(
        machine.registers()[0],
        0x01FD,
        "7 idiv -2 = -3 r 1 (AL = 0xFD, AH = 0x01)"
    );

    // 16-bit divisions: DX:AX implicit dividend, quotient -> AX, remainder -> DX.
    let mut records = Vec::new();
    for _ in 0..100 {
        records.push(inc_eax());
    }
    records.push(ins(0x08, 0, 0, [Operand::imm(7, 16), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0], 14, "quotient in AX");
    assert_eq!(machine.registers()[2], 2, "remainder in DX");

    // 32-bit MUL: EAX x v0 -> EDX:EAX; 2^16 x 2^16 overflows the low dword.
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x24,
            0x9F,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(16, 32), NIL],
        ),
        ins(0x0A, 0, 0, [Operand::imm(0x1_0000, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[0], 0);
    assert_eq!(machine.registers()[2], 1);
    assert_eq!(machine.flags() & (CF | OF), CF | OF);

    // 32-bit IMUL: 1 x -1 = -1 fits EAX, so no overflow.
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x09,
            0,
            0,
            [Operand::imm(0xFFFF_FFFF, 32), NIL, NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0xFFFF_FFFF);
    assert_eq!(machine.registers()[2], 0xFFFF_FFFF);
    assert_eq!(machine.flags() & (CF | OF), 0);

    // 0x0B NEG (0x754829) and 0x0C NOT (0x7548D0).
    let machine = run(&program(&[
        inc_eax(),
        inc_eax(),
        ins(0x0B, 0x9F, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[0], 0xFFFF_FFFE);
    assert_eq!(machine.flags(), CF | AF | SF, "0 - 2");
    let machine = run(&program(&[
        inc_eax(),
        inc_eax(),
        ins(0x0C, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[0], 0xFFFF_FFFD);
    assert_eq!(machine.flags(), 0, "NOT touches no flag");

    // 0x1C..=0x1F STC/CLC/STD/CLD (0x754E2E/46/5E/76), 0x21 CMC (0x754EB1),
    // 0x20 CDQ (0x754E8E).
    assert_eq!(run(&program(&[ins(0x1C, 0, 0, [NIL, NIL, NIL])])).flags(), CF);
    assert_eq!(run(&program(&[ins(0x1E, 0, 0, [NIL, NIL, NIL])])).flags(), DF);
    assert_eq!(
        run(&program(&[
            ins(0x1C, 0, 0, [NIL, NIL, NIL]),
            ins(0x21, 0, 0, [NIL, NIL, NIL]),
        ]))
        .flags(),
        0,
        "CMC flips CF"
    );
    assert_eq!(
        run(&program(&[
            ins(0x1E, 0, 0, [NIL, NIL, NIL]),
            ins(0x1F, 0, 0, [NIL, NIL, NIL]),
        ]))
        .flags(),
        0,
        "CLD clears DF"
    );
    assert_eq!(
        run(&program(&[
            ins(0x1C, 0, 0, [NIL, NIL, NIL]),
            ins(0x1D, 0, 0, [NIL, NIL, NIL]),
        ]))
        .flags(),
        0,
        "CLC clears CF"
    );
    let machine = run(&program(&[
        ins(0x01, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        ins(0x20, 0, 0, [NIL, NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[2], 0xFFFF_FFFF, "CDQ sign-fills EDX");

    // 0x0D..=0x1B string family (0x754950): STOS/LODS at byte width, then
    // CMPSB and SCASB at the same addresses.
    let mut records = vec![inc_al(), inc_al(), inc_al()];
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [0] = 3, EDI = 1
    records.push(inc_al()); // AL = 4
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [1] = 4, EDI = 2
    records.push(ins(0x13, 0, 0, [NIL, NIL, NIL])); // AL = [0], ESI = 1
    records.push(ins(0x13, 0, 0, [NIL, NIL, NIL])); // AL = [1], ESI = 2
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xff, 4);
    assert_eq!(machine.registers()[10], 2, "string ESI");
    assert_eq!(machine.registers()[11], 2, "string EDI");
    records.push(dec_cursor(STRING_SOURCE_REG)); // 2 -> 1
    records.push(dec_cursor(STRING_SOURCE_REG)); // 1 -> 0
    records.push(dec_cursor(STRING_TARGET_REG)); // 2 -> 1
    records.push(ins(0x16, 0, 0, [NIL, NIL, NIL])); // CMPSB [0]-[1] = 3-4
    let machine = run(&program(&records));
    assert_eq!(machine.flags(), CF | PF | AF | SF, "3 - 4");
    assert_eq!(machine.registers()[10], 1);
    assert_eq!(machine.registers()[11], 2);
    records.push(dec_cursor(STRING_TARGET_REG)); // 2 -> 1
    records.push(ins(0x19, 0, 0, [NIL, NIL, NIL])); // SCASB AL(4)-[1](4)
    let machine = run(&program(&records));
    assert_eq!(machine.flags(), PF | ZF, "equal operands");
    assert_eq!(machine.registers()[11], 2);

    // 0x22..=0x29 rotates and shifts (0x754EDC/0x755167/0x7553DE/0x755657/
    // 0x75592F/0x755BF1/0x755EB2). In-loop CF/OF are observable even with a
    // zero mask.
    let machine = run(&program(&[
        inc_eax(),
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        ins(
            0x22,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(1, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0x8000_0000, "RCR 1 through CF");
    assert_eq!(machine.flags(), CF | OF);
    let machine = run(&program(&[
        inc_eax(),
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        ins(
            0x23,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(1, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 3, "RCL 1 through CF");
    assert_eq!(machine.flags(), 0);
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x24,
            0x9F,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(4, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0x10, "SHL by 4");
    assert_eq!(machine.flags(), AF);
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x24,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(4, 32), NIL],
        ),
        ins(
            0x29,
            0x9F,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(4, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 1, "SHR by 4");
    assert_eq!(machine.flags(), AF);
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x24,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(31, 32), NIL],
        ),
        ins(
            0x25,
            0x9F,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(4, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0xF800_0000, "SAR by 4 sign-fills");
    assert_eq!(machine.flags(), CF | PF | SF);
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x24,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(31, 32), NIL],
        ),
        inc_eax(),
        ins(
            0x26,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(1, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 3, "ROL 0x80000001 by 1");
    assert_eq!(machine.flags(), CF | OF);
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x27,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(1, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0x8000_0000, "ROR 1 by 1");
    assert_eq!(machine.flags(), CF | OF);

    // 0x2A LOOP (0x756136) and 0x2B JMP (0x756153): slot 0's addend is the
    // target record index (the native esi).
    let machine = run(&program(&[
        inc_ecx(),
        ins(0x2A, 0, 0, [Operand::immediate(0, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[1], 0, "LOOP falls through at zero");
    let machine = run(&program(&[
        inc_ecx(),
        inc_ecx(),
        ins(0x2A, 0, 0, [Operand::immediate(3, 32), NIL, NIL]),
        inc_edx(),
    ]));
    assert_eq!(machine.registers()[1], 1, "LOOP decremented ECX");
    assert_eq!(machine.registers()[2], 1, "LOOP jumped to record 3");
    let machine = run(&program(&[
        ins(0x2B, 0, 0, [Operand::immediate(2, 32), NIL, NIL]),
        inc_ecx(),
        inc_edx(),
    ]));
    assert_eq!(machine.registers()[1], 0, "JMP skipped record 1");
    assert_eq!(machine.registers()[2], 1);

    // 0x2C..=0x39 Jcc: every condition is exercised on a flag word built by
    // the records above (0x7561D8..0x756402). The setup records leave the flag
    // word the condition reads; `jcc_case` returns whether the fall-through
    // marker ran (branch not taken).
    let zero_flags: Vec<Vec<u8>> = vec![];
    let zf_set: Vec<Vec<u8>> = vec![
        inc_ecx(),
        ins(0x01, 0x9E, 0, [Operand::reg(ECX_FULL, 32), NIL, NIL]),
    ];
    let even_parity: Vec<Vec<u8>> = vec![
        inc_ecx(),
        inc_ecx(),
        inc_ecx(),
        inc_ecx(),
        ins(0x01, 0x9E, 0, [Operand::reg(ECX_FULL, 32), NIL, NIL]),
    ];
    let sign_set: Vec<Vec<u8>> = vec![ins(
        0x01,
        0x9E,
        0,
        [Operand::reg(ECX_FULL, 32), NIL, NIL],
    )];
    let carry_set: Vec<Vec<u8>> = vec![
        inc_eax(),
        ins(0x0B, 0x9F, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
    ];
    assert!(jcc_case(0x2C, zero_flags.clone()), "JZ falls through on ZF=0");
    assert!(!jcc_case(0x2C, zf_set.clone()), "JZ taken on ZF=1");
    assert!(!jcc_case(0x2D, zero_flags.clone()), "JNZ taken on ZF=0");
    assert!(jcc_case(0x2D, zf_set.clone()), "JNZ falls through on ZF=1");
    assert!(jcc_case(0x2E, zero_flags.clone()), "JS falls through on SF=0");
    assert!(!jcc_case(0x2E, sign_set.clone()), "JS taken on SF=1");
    assert!(!jcc_case(0x2F, zero_flags.clone()), "JNS taken on SF=0");
    assert!(
        !jcc_case(0x30, even_parity.clone()),
        "JP taken on even parity (3 has two bits)"
    );
    assert!(!jcc_case(0x31, zero_flags.clone()), "JNP taken on odd parity");
    assert!(
        jcc_case(0x31, even_parity.clone()),
        "JNP falls through on even parity"
    );
    assert!(!jcc_case(0x32, negated_int_min()), "JO taken on NEG INT_MIN");
    assert!(!jcc_case(0x33, zero_flags.clone()), "JNO taken on OF=0");
    assert!(!jcc_case(0x34, sign_set.clone()), "JL taken on SF != OF");
    assert!(!jcc_case(0x35, zero_flags.clone()), "JGE taken on SF == OF");
    assert!(
        jcc_case(0x35, sign_set.clone()),
        "JGE falls through on SF != OF"
    );
    assert!(!jcc_case(0x36, sign_set.clone()), "JLE taken on SF != OF");
    assert!(
        !jcc_case(0x37, negated_int_min()),
        "JG taken on SF == OF with ZF=0"
    );
    assert!(!jcc_case(0x38, carry_set.clone()), "JB taken on CF=1");
    assert!(jcc_case(0x38, zero_flags.clone()), "JB falls through on CF=0");
    assert!(!jcc_case(0x39, zero_flags.clone()), "JAE taken on CF=0");
    assert!(jcc_case(0x39, carry_set), "JAE falls through on CF=1");
}

// ---- anchor: the negative opcode surface -----------------------------------

/// Everything the decoded range does not cover still fails by name: unknown
/// opcodes, dispatched-but-undecoded opcodes, the frozen open items, and the
/// malformed slot, accessor, memory and division shapes.
#[test]
fn bishop_unknown_opcode_is_refused() {
    let text = refused(&program(&[ins(0x62, 0, 0, [NIL, NIL, NIL])]));
    assert!(text.contains("pc 0x0"), "{text}");
    assert!(text.contains("unknown BSXScript instruction 0x62"), "{text}");

    // 0x3A and up are dispatched by the engine but belong to 02.11b/02.11c.
    let text = refused(&program(&[ins(0x3A, 0, 0, [NIL, NIL, NIL])]));
    assert!(text.contains("reaches an engine handler"), "{text}");
    assert!(text.contains("0x3a"), "{text}");

    // The table's open items: the 0x00 placeholder, BSWAP-16 and the 32-bit
    // signed divides.
    let text = refused(&program(&[ins(0x00, 0, 0, [NIL, NIL, NIL])]));
    assert!(text.contains("opcode 0x00"), "{text}");
    let text = refused(&program(&[ins(
        0x06,
        0,
        0,
        [Operand::reg(EAX_FULL, 16), NIL, NIL],
    )]));
    assert!(text.contains("BSWAP"), "{text}");
    assert!(text.contains("16-bit"), "{text}");
    let text = refused(&program(&[ins(
        0x07,
        0,
        0,
        [Operand::imm(2, 32), NIL, NIL],
    )]));
    assert!(text.contains("IDIV"), "{text}");
    assert!(text.contains("32-bit"), "{text}");
    let text = refused(&program(&[ins(
        0x08,
        0,
        0,
        [Operand::imm(2, 64), NIL, NIL],
    )]));
    assert!(text.contains("DIV"), "{text}");
    assert!(text.contains("32-bit"), "width 64 reads as 32: {text}");

    // A shift count past the operand width reaches an x86 pre-shift the
    // handler leaves undefined; it is refused rather than zero-filled.
    let text = refused(&program(&[ins(
        0x28,
        0,
        0,
        [Operand::reg(EAX_FULL, 8), Operand::imm(9, 8), NIL],
    )]));
    assert!(text.contains("shift count 9"), "{text}");
    assert!(text.contains("8-bit"), "{text}");

    // A relocated slot needs the materialisation base at 0x7D98B0.
    let mut slot = Operand::mem(0, 0, 0, 0x100, 32);
    slot.reloc = true;
    let text = refused(&program(&[ins(0x02, 0, 0, [slot, NIL, NIL])]));
    assert!(text.contains("reloc"), "{text}");
    assert!(text.contains("0x7D98B0"), "{text}");

    // Malformed slots and accessors never resolve to a silent nil.
    let mut unknown = Operand::reg(EAX_FULL, 32);
    unknown.kind = 0x7E;
    let text = refused(&program(&[ins(0x02, 0, 0, [unknown, NIL, NIL])]));
    assert!(text.contains("slot kind 0x7e"), "{text}");
    let text = refused(&program(&[ins(
        0x02,
        0,
        0,
        [Operand::reg(60, 32), NIL, NIL],
    )]));
    assert!(text.contains("accessor 60"), "{text}");

    // Unwritten guest memory fails with its address.
    let text = refused(&program(&[ins(
        0x02,
        0,
        0,
        [Operand::mem(0, 0, 0, 0x1000, 32), NIL, NIL],
    )]));
    assert!(text.contains("0x1000"), "{text}");
    assert!(text.contains("unmapped"), "{text}");

    // Divide by zero and the host-exit continuation stay named.
    let text = refused(&program(&[ins(
        0x08,
        0,
        0,
        [Operand::imm(0, 8), NIL, NIL],
    )]));
    assert!(text.contains("divides by zero"), "{text}");
    let text = refused(&program(&[ins(
        0x2B,
        0,
        0,
        [Operand::reg(EAX_FULL, 32), NIL, NIL],
    )]));
    assert!(text.contains("exits to the host"), "{text}");

    // A jump outside the record stream is refused with both indices.
    let text = refused(&program(&[ins(
        0x2B,
        0,
        0,
        [Operand::immediate(9, 32), NIL, NIL],
    )]));
    assert!(text.contains("jump target record 9"), "{text}");
    assert!(text.contains("1-record stream"), "{text}");

    // IMUL forms outside the frozen one-operand catalogue.
    let text = refused(&program(&[ins(
        0x09,
        0,
        0,
        [Operand::nil(16), NIL, NIL],
    )]));
    assert!(text.contains("destination slot"), "{text}");
    let text = refused(&program(&[ins(
        0x09,
        0,
        0,
        [Operand::reg(EAX_FULL, 16), Operand::reg(ECX_FULL, 16), NIL],
    )]));
    assert!(text.contains("two/three-operand"), "{text}");
}

// ---- anchor: record decoding is stable -------------------------------------

/// `vm.rs#Record::decode` reads the same bytes into the same fields on every
/// step and every boot: two machines driven one record at a time stay
/// identical, a changed mask byte changes the flag effect, and a truncated
/// record or an out-of-range operand width fails by name instead of decoding.
#[test]
fn bishop_record_decode_is_stable() {
    let records = vec![
        inc_eax(),
        ins(0x02, 0x9E, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        nop(),
        ins(0x01, 0x9E, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
    ];
    let code = program(&records);
    let (mut first, mut first_host) = booted(&code);
    let (mut second, mut second_host) = booted(&code);
    for step in 0..records.len() {
        let one = first
            .step(&mut first_host, InputFrame::default(), 1)
            .expect("first machine decodes");
        let two = second
            .step(&mut second_host, InputFrame::default(), 1)
            .expect("second machine decodes");
        assert_eq!(one, two, "step {step}");
        assert_eq!(first.pc(), (step + 1) * RECORD_LEN, "step {step}");
        assert_eq!(first.registers(), second.registers(), "step {step}");
        assert_eq!(first.flags(), second.flags(), "step {step}");
    }
    assert_eq!(
        first
            .step(&mut first_host, InputFrame::default(), 1)
            .expect("the stream ends"),
        VmYield::Halted
    );
    assert_eq!(first.registers(), second.registers());
    assert_eq!(
        first.flags(),
        0,
        "INC, then DEC, then INC, then DEC 2 -> 1 clears the selected flags"
    );

    // One byte of the record changes the decoded field: the mask 0x9F also
    // selects CF, 0x9E does not.
    let without_carry = run(&program(&[ins(
        0x01,
        0x9E,
        0,
        [Operand::reg(EAX_FULL, 32), NIL, NIL],
    )]));
    let with_carry = run(&program(&[ins(
        0x01,
        0x9F,
        0,
        [Operand::reg(EAX_FULL, 32), NIL, NIL],
    )]));
    assert_eq!(without_carry.flags(), PF | AF | SF);
    assert_eq!(with_carry.flags(), CF | PF | AF | SF);

    let mut short = inc_eax();
    short.truncate(RECORD_LEN - 1);
    let text = refused(&short);
    assert!(text.contains("truncated record"), "{text}");
    assert!(text.contains("pc 0x0"), "{text}");

    let mut wide = inc_eax();
    wide[0x0C + 0x0D] = 10;
    let text = refused(&wide);
    assert!(text.contains("operand width 10"), "{text}");
}

// ---- string REP continuations ----------------------------------------------

/// The REP prefixes 0xF2/0xF3 run one iteration per budget unit, decrement
/// ECX, move the r10/r11 cursors by DF and stop on the CMPS/SCAS condition.
#[test]
fn bishop_string_family_repeats_and_stops() {
    // REP MOVSB: [0] = 3 copied over [1] and [2].
    let mut records = vec![inc_al(), inc_al(), inc_al()];
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [0] = 3, EDI = 1
    records.push(inc_ecx());
    records.push(inc_ecx());
    records.push(ins(0x0D, 0, 0xF3, [NIL, NIL, NIL])); // MOVSB REP
    records.push(ins(0x13, 0, 0, [NIL, NIL, NIL])); // LODSB from [2]
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xff, 3, "the copy reached [2]");
    assert_eq!(machine.registers()[1], 0, "REP counted ECX down");
    assert_eq!(machine.registers()[10], 3, "source cursor advanced twice");
    assert_eq!(machine.registers()[11], 3, "target cursor advanced twice");

    // REPE CMPSB stops on the first unequal pair: [0] = 3, [1] = 5.
    let mut records = vec![inc_al(), inc_al(), inc_al()];
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL]));
    records.push(inc_al());
    records.push(inc_al());
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [1] = 5, EDI = 2
    records.push(dec_cursor(STRING_TARGET_REG)); // EDI = 1
    records.push(inc_ecx());
    records.push(inc_ecx());
    records.push(ins(0x16, 0, 0xF3, [NIL, NIL, NIL])); // CMPSB REPE
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[1], 1, "the REP stopped after one CMPSB");
    assert_eq!(machine.registers()[10], 1);
    assert_eq!(machine.registers()[11], 2);
    assert_eq!(machine.flags(), CF | AF | SF, "3 - 5 = 0xFE");

    // REPNE SCASB continues while ZF=0 and stops on [2] = AL = 3.
    let mut records = vec![];
    for _ in 0..5 {
        records.push(inc_al());
    }
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [0] = 5, EDI = 1
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [1] = 5, EDI = 2
    records.push(dec_al());
    records.push(dec_al()); // AL = 3
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [2] = 3, EDI = 3
    records.push(dec_cursor(STRING_TARGET_REG)); // EDI = 2
    records.push(dec_cursor(STRING_TARGET_REG)); // EDI = 1
    records.push(inc_ecx());
    records.push(inc_ecx());
    records.push(ins(0x19, 0, 0xF2, [NIL, NIL, NIL])); // SCASB REPNE
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[1], 0, "the REP ran both iterations");
    assert_eq!(machine.registers()[11], 3);
    assert_eq!(machine.flags(), PF | ZF, "the second SCASB matched");

    // DF moves the cursors backwards, CLD restores forward movement.
    let records = vec![
        inc_cursor(STRING_TARGET_REG), // EDI = 1
        ins(0x1E, 0, 0, [NIL, NIL, NIL]), // STD
        inc_al(),
        inc_al(), // AL = 2
        ins(0x10, 0, 0, [NIL, NIL, NIL]), // [1] = 2, EDI = 0
        ins(0x1F, 0, 0, [NIL, NIL, NIL]), // CLD
        inc_cursor(STRING_SOURCE_REG), // ESI = 1
        ins(0x13, 0, 0, [NIL, NIL, NIL]), // AL = [1] = 2, ESI = 2
    ];
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xff, 2);
    assert_eq!(machine.registers()[10], 2);
    assert_eq!(machine.registers()[11], 0);
    assert_eq!(machine.flags(), 0, "CLD cleared DF");
}
