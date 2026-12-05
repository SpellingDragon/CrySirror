# Bishop adapter self-admitted technical debt

ADR 0105 records. Each entry names the current code location, the behaviour
still missing and the evidence needed to close it. Report every incomplete
native contract here rather than returning nil or a sample-sized subset.

## SATD-bishop-pack-directory

**Scope and current location.** [`script::open_script_pack`](src/script.rs)
reads the magic, the table header and the scenario stream of a `BSXScript 3.3`
container. The two directory tables (10 pairs at 0x30, 5 at 0x80, ending at the
header's 0xA8) and the name tables are **not** decoded.

**Remaining work.** Decode the directory. In the retail `data/bsxx.dat` the
first pair is `(0x169369, 0x90DE)` — the stream end and the 37,086 instruction
offsets of the table at 0x205AC0 — while the last pair `(0x229E40, 0x2E73E6)`
leaves the 4,573,162-byte file, so the pairs are not all `(offset, size)` spans.
Assign a meaning to each of the 15 pairs and to the header fields 0x14/0x18/
0x1C/0x24/0x28/0x2C. Link the 2,010 label names (pairs at 0x169470, UTF-16 pool
at 0x16D340) and the 18,209 object-name offsets (0x17CC80) to stream ranges.

**Closure evidence.** A test that resolves a label name to its stream range in a
synthetic container, and the same resolution reproduced on the retail container
read-only with a recorded command and date.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 exposed the scenario stream (`code`) and refused every other profile by name; the stream end is taken from the first directory pair, which measures 1,478,505 bytes on the retail container. | The directory, header-field and name-table meanings above. |

## SATD-bishop-opcodes

**Scope and current location.** [`vm::Record::execute`](src/vm.rs) decodes the
materialised record form (0xC header plus three 0x14-byte slots) and refuses
every opcode with its program counter. The engine's four jump tables and the
comparison chain (census E21-6) prove which opcodes reach a handler; not one
handler effect is decoded.

**Remaining work.** Decode the effect and operand use of the dispatched opcodes
(0x00..0x39, 0x3A, 0x3B..0x4F, 0x50, 0x51..0x5A, 0x5C..0x5F, 0x60, 0x61,
0x65, 0x66, 0x231..0x233), including the `reloc` flag (relocation delta
0x7D98B0), the operand widths (8/16/32/64 bits) and the 53-entry kind table at
0x752AE2. The static stream is a compact form the engine's loader expands into
0x48 records; that expansion is also undecoded, so the retail
`data/bsxx.dat` cannot run until it lands.

**Closure evidence.** A synthetic stream that advances the program counter
through each decoded class, with the retail container's first scene reaching a
wait through the normal entry point.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 added the record decoder, the census dispatch table and pc-carrying refusals; no instruction effect is guessed. | Every opcode effect, the loader expansion and the operand-kind table. |

## SATD-bishop-native-calls

**Scope and current location.** [`vm::Record::execute`](src/vm.rs) recognises
both native-call forms — op 0x231 (`target = [rec+4] + base`, `args = rec+8`)
and op 0x60 (`slot0.kind = 0x90`, `target = slot0.addend + base`) — and fails by
name with the target. The 580 distinct targets the census enumerated are engine
image addresses, not adapter bindings.

**Remaining work.** Map the denoted native procedures onto `system::call_native`
entries and bind the dynamic form (slot kinds 0x8C/0x8D, 53 of 3,382 records)
through the variable store. The image base that the runtime tables add is not
part of a container, so the binding table must name procedures, not addresses.

**Closure evidence.** Each bound target reaches a listed `system::API` entry in a
test, and an unlisted one still fails by name.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 decoded both call forms and refused them with target and pc. | Binding every target, including the dynamic form, to the 02.5 inventory. |

## SATD-bishop-script-registry

**Scope and current location.** [`vm::Bridge`](src/vm.rs) dispatches the boot
script's `LoadExScript` binding. The retail `boot.lua` requests `ScrollBar`,
`CHInfoWindow`, `territory`, `training`, `day_result` and `check_achievement`;
none of those unit bodies exist in the shipped `data/` (no entry in any `.bsa`,
no occurrence in `data/bsxx.dat` in ASCII or UTF-16LE), so only the engine's own
registry could supply them and the packed engine never exposes it.

**Remaining work.** Locate the unit bodies (engine image, an undiscovered
container, or an ARX/hook the census has not reached) or establish that the
retail build injects them at run time. Until then `LoadExScript` fails by name
and the start-up script stops at its call site instead of defining the two save
tables.

**Closure evidence.** A boot of `data/embed.bsa` that reaches the end of
`boot.lua` with all six units loaded, plus the same through the normal entry
point.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 ran the retail `boot.lua` on the shared Lua VM: the script reaches line 30 and fails on `LoadExScript( "ScrollBar" )` with the unit named. | Unit bodies and the registry that owns them. |

## SATD-bishop-save

**Scope and current location.** [`vm::Bridge`](src/vm.rs) dispatches the boot
script's `OutputData`/`InputData` bindings and fails by name. The native save
container (`save/common.dat`, `save/no000`…`no026`) is described in
`docs/native-api/bishop.md` but not implemented.

**Remaining work.** Implement the native container and the two bindings on the
client Save mount only, with the transactional commit the storage contract
requires. The 32-byte ASCII hex prefix is a title constant, not a body hash.

**Closure evidence.** A save written and restored through the boot script's own
`StoreCommonData`/`RestoreCommonData` path, with the original file untouched.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-05 | 02.4 refused both bindings by name instead of writing a partial file. | The container format, both bindings and the commit path. |
