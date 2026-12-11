# SATD: crysirror-aoi

Deliberate, registered debt under ADR 0105. Each item names what is missing, the
evidence that it is missing, and what would retire it. None of these is a silent
gap: every one fails by name or is recorded at the instruction that needs it.

| # | Item | Evidence | Retire when |
| --- | --- | --- | --- |
| 1 | Indeo 5 (`iv50`) movie frames | `0xe1` reaches `_CTaskMoviePlay@16(name,0x1002,0,0)` (`0x40514f`); the crate has no `iv50` decoder. 2026-12-09: the dispatch no longer refuses — the instruction degrades to "movie ended instantly", records the name once in `Machine::degraded()` and the script continues; the decoder gap itself is unchanged | a shared video decoder can produce frames from the `.avi` payloads (`dragon.avi`, `dragon2.avi`, `dragon3.avi`) |
| 2 | `dragon.dat`/`dragon.red` payload fields | the containers are read (`save::RecordContainer`/`save::RedSave`: 13-byte header, block stream, `ARead8\0\0` magic, no `0x94` XOR) and import/export round-trips the stored and raw-copy forms atomically; the retail payloads use block sub-codes 1/2 (233 bytes → `0x339c`, 1548 bytes → `0x1b80`), whose bodies are the unported 03.15 gate, so the field layout inside those payloads is still unread and the retail files fail by name | the sub-code bodies are ported (03.15) and a decoded retail payload is validated against a copy |
| 6 | 135 unreached `AGS.dll` exports | only 63 of the 198 exports are reachable from the instruction handlers; the rest have no script path in this profile | a script in this profile reaches one of them |
| 7 | `tools/native_api_inventory.py` has no `aoi` profile | the dispatch tables in `docs/native-api/aoi.md` are maintained by hand and cross-checked by `tests/adapter.rs::test_syscall_inventory_covers_all_profile_entries` | the generator gains an `aoi` profile |
| 9 | Console hosts | PS Vita and Switch are `not connected` in the README matrix: no host path exists for this adapter | a console host registers the factory and runs a scripted boot |

Retired in 03.3/03.4 (2026-12-12): the sprite slot/x-table and transition
catalogue; the tick conversion; every captured opcode; the five-row
`MonsterSucceed`/card/point tables behind the menu family. `0x63`, `0x64` and
`0x65` stay defined but unused by this game, and `0x51` keeps its open operand
meaning; neither is a captured opcode.
