# SATD: crysirror-aoi

Deliberate, registered debt under ADR 0105. Each item names what is missing, the
evidence that it is missing, and what would retire it. None of these is a silent
gap: every one fails by name or is recorded at the instruction that needs it.
Terminal M2 adjudication of every row lives in `open-ledger.tsv`.

| # | Item | Evidence | Retire when |
| --- | --- | --- | --- |
| 2 | `dragon.dat`/`dragon.red` payload fields | the containers are read (`save::RecordContainer`/`save::RedSave`: 13-byte header, block stream, `ARead8\0\0` magic, no `0x94` XOR) and import/export round-trips the stored and raw-copy forms atomically; the retail payloads use block sub-codes 1/2 (233 bytes → `0x339c`, 1548 bytes → `0x1b80`), whose bodies are the unported 03.15 gate, so the field layout inside those payloads is still unread and the retail files fail by name | the sub-code bodies are ported (03.15) and a decoded retail payload is validated against a copy |
| 6 | 135 unreached `AGS.dll` exports | only 63 of the 198 exports are reachable from the instruction handlers; the rest have no script path in this profile | a script in this profile reaches one of them |
| 9 | Console hosts | PS Vita and Switch are `not connected` in the README matrix: no host path exists for this adapter | a console host registers the factory and runs a scripted boot |

Ledger verdicts: #2 is `unsupported` (`save::SlotContainer::decode` fails by
name on the retail sub-code 1/2 blocks, and `VmAdapter::export_original_save`/
`import_original_save` refuse via `Error::Unsupported` instead of synthesising
unread fields); #6 is `unreachable` (PE export census: 198 names, 63 reached,
135 with zero reachable call sites); #9 is `unsupported` (console platform
boundary, PS Vita and Switch `not connected`).

Retired in M2 (2026-12-15): #7, the missing `tools/native_api_inventory.py`
`aoi` profile. The generator now carries `TITLES["aoi"]` and `_aoi_catalogue`
and `--engine aoi --check` is clean; `docs/native-api/aoi.md` carries the
generated dispatch projection and `open-ledger.tsv` records `implemented`.

Retired in 03.3/03.4 (2026-12-12): the sprite slot/x-table and transition
catalogue; the tick conversion; every captured opcode; the five-row
`MonsterSucceed`/card/point tables behind the menu family. `0x63`, `0x64` and
`0x65` stay defined but unused by this game, and `0x51` keeps its open operand
meaning; neither is a captured opcode.

Retired in 03.5 (2026-12-12): the cutscene frame gap. `0xe1`
(`_CTaskMoviePlay@16`) now drives shared `HostServices::media_reader` /
`media_info` / `media_frame` / `media_request`, so the picture and its audio
come from the shared media service; `pc2android`'s staging step transcodes each
loose Indeo 5 `.avi` into an Ogg/Theora+Vorbis `<stem>.ogv` companion
(`transcode_aoi_iv50_movies`) and `crysirror-aoi` opens that companion first.
A raw Indeo 5 AVI that bypasses packaging is refused by the shared AVI reader
and the adapter fails by name; no frame is fabricated and the script never
pretends the cutscene ended.
