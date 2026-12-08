# QLIE 催眠游戏 rebuild for reported save/loop/panic issues — 2026-12-06

Reported by the user against the previous APK (`909de86e…`, built from the
retired shared tunnel tree):
1. after a choice, reaching a later line loops back to the post-choice phase
   (2→1→2);
2. loading the same save from the title does nothing;
3. long runs after the first OP eventually die with `Native host panicked`.

Findings:
- The previous APK was built from a source tree that no longer exists and whose
  engine predates the current workspace QLIE changes. On a fresh install it
  cannot even start on the emulator: `VM game: I/O: ... system="fullscreen" is
  Open: the host publishes no fullscreen observation`. That message does not
  exist in the current workspace sources.
- The translated override `GameData/data8.pack` in the old APK and in the new
  build are byte-identical (sha256 `58ee1beb…`): the localization output is
  deterministic from `文本对照.xlsx`; the old/new builds differ only in engine
  code.
- The workspace QLIE changes address exactly the affected machinery:
  `Wait::MessageHeld` keeps native mode 8 as hold-until-click instead of
  auto-ending (old code collapsed modes 7|8 into `Wait::Message`), Escape and
  UI cancellation clear pending clicks (`clear_pending_clicks`), `\garr` on an
  undeclared array answers an empty extent (the quick-load script relies on
  that), and save/restore gained host-wait logging.

Behaviour (desktop host, headless, `--no-audio`, the user's
`SaveData2.svd` installed under a per-run data dir, in-game LOAD → No.3 →
confirm):
- Load completes (`qlie-load-begin`→`qlie-load-end`, ~2 s) and restores the
  saved scene with the saved line 「要不要我来扮演一下？」.
- Continuing with in-message clicks (avoiding the in-game menu bar) advances
  through new scenes without returning to the post-choice phase over 30 000
  frames; no panic and no `qlie-load-failed` in the logs.
- The same runs on the original (untranslated) game directory also load and
  advance, so the behaviour does not depend on the data8 override.

Packaging: rebuilt with pc2android from the workspace tree at
`/Users/pengweiye/Documents/codes/crysirror`
(`CRYSIRROR_SOURCE`), `--source .../上老王论坛当老王-催眠游戏/解压/zzvc/01/08/08`,
app id `com.p2a.cui`; remediation log: original executable staged,
`wrote 103 localized script files into GameData/data8.pack`. Two builds were
produced:
- `fd41f3ebedff91f85daa9b7eb9aed2fcdc7fa279c2973ee5abe6916f44a03f0a`
  (1 988 206 236 bytes) — workspace engine before the story-loop fix;
  superseded.
- `2a830257bee31008832d905638ae634d4ffecb61a32a14fd829d0530f623f0ff`
  (1 988 206 224 bytes) — final, contains the `SelfFileName` fix and the
  QLIE suite regression tests; delivered to
  `~/Downloads/催眠游戏-CrySirror.apk`.

Limits of this evidence:
- The final APK was silently reinstalled onto the shared emulator (streamed
  install, other sessions kept their foreground app), but its on-device
  LOAD/advance could not be exercised because the emulator stayed occupied by
  other sessions. The on-device story-loop replay still needs a clean device
  run; the loop fix itself was verified on the desktop host via the save trace
  below.
- The previous APK's engine throws `VM game: I/O: ... system="fullscreen" is
  Open: the host publishes no fullscreen observation (handler 0x178380)` as
  soon as a title button transition refreshes the screen, so its LOAD/START
  buttons appear dead on a fresh install.
- The user's exact choice path before the save was not replayed; the loop was
  not reproduced on either build here. The identical-script comparison shows
  the difference is engine-only, and the new engine contains the targeted
  wait/click fixes above.
- Two minor visual gaps observed in the localized build: restored speaker-name
  layers and some translated characters render `▢` (glyph coverage of the
  game font for characters such as 蛍/哪/覺/呢). This is font-coverage, not VM
  state.

## Story-loop root cause and fix (later analysis, 2026-12-06)

The loop is a VM semantics defect shared by the old and current engines, not a
translation or save problem. The user's save (`savedata2.svd`) decodes to
`scenario/本編/04kei_030e.s` mid-message with this stack:

- depth 0: `scenario/本編/04kei_030.s`, pc 3247 (the `^select,脱がせる,やめておく`
  call site), non-inline;
- depth 1: `scenario/本編/04kei_030e.s`, inline, the branch file entered after
  the choice.

Every story file ends with `@@@AVG\footer.s`:
`\sub,@@!FilejumpName,self,SelfFileName`, which extracts the current script
name, strips the extension and jumps to `@@<name>_end` in `Scenario\Root.s`.
`SelfFileName` was implemented as "the nearest non-inline frame's reader path".
With the branch file executing inline over the stale `04kei_030.s` frame it
reported `...\04KEI_030.s`, so FilejumpName built `@@04KEI_030_end` instead of
`@@04KEI_030e_end`. `Root.s`'s `@@04KEI_030_end` falls through to
`@@04KEI_030_sel1_1`, whose jump re-enters `04KEI_030e.s` — the observed
2→1→2 story loop. Because the save captures this stack, loading resumes the
same loop (the user's "load does nothing to escape it").

Fix (`crates/crysirror-qlie/src/machine.rs`): `SelfFileName`/`SelfFilepath`
report the current frame's reader, which is the script the executing code
belongs to for both inline story branches and generated temp modules
(`reader_path` is set when such frames are pushed). Regression test:
`machine::selffilename_tests`. Verified end-to-end by replaying the user's save
with `QLIE_TRACE=1`: after `04kei_030e.s:1583` the run lands on `Root.s:835`
(`@@04KEI_030e_end`) and jumps to `04KEI_040.s`, which executes normally; the
former loop landed on `Root.s:817` (`@@04KEI_030_end`) and re-entered
`04kei_030e.s`.

## Choice dialog fix — `\sub` file slot and `^select` — 2026-12-07

Reported: during play the first option dialog of a session picks its first
choice without waiting; loading a save placed shortly before it waits
normally.

Root cause found while reproducing: `^select,a,b` expands through the
replacement table to `\sub,@@!Avg_SelectExcute,a,b`. The adapter treated the
second `\sub` slot as a script file and evaluated it strictly. An option
caption is not a variable, so the call aborted the VM with
`undefined QLIE variable 脱がせる` (desktop probe, frame 43123,
`01com_040.s:11`). All 17 `^select` sites in this corpus place captions in
that slot, so the native reader cannot be treating an unresolved name as a
file selector.

Native semantics applied in the fix (`crates/crysirror-qlie/src/machine.rs`):
- `\sub/\subp/\subr/\jmp/\go` evaluate the second slot with the plain-string
  rule (`call_parameter`): an undefined name stays its own text, a defined
  variable still evaluates.
- The slot is a file selector only when it is empty, `self` or a loaded
  script; otherwise it is the first call parameter and label lookup falls
  back to the current reader and caller chain (labels are global through
  `@@@` includes).
- `jump` no longer fails on an unresolvable file name; it keeps the current
  reader (debug log only).

Regression: `machine::case_fold_tests::sub_option_captions_do_not_need_a_script_file`
asserts the captions arrive as `ParamStr[0]`/`ParamStr[1]` and not as a
script.

Desktop evidence (a choice probe inserted at `01com_040.s` top of a cloned
game tree, calling `\sub,@@!Avg_SelectExcute,脱がせる,やめておく`):
- before the fix: the run failed at frame 43123 with the undefined-variable
  error above;
- after the fix: both option buttons register
  (`object/3087` [342,234,588,44], `object/3088` [342,294,588,44]), the
  dialog stays on screen indefinitely with no click, and no
  `qlie-gbc-click` is recorded (`/tmp/cui-track-h.png`).

The 12-06 APK shipped from the same worktree, so this abort also applied to
its choice sites — that build raises the VM error instead of showing the
dialog. The reported auto-pick therefore cannot be reproduced from the 12-06
tree as-is; it is consistent with an earlier install whose `\sub` handling
predates the workspace rewrite (an inference, not measured). With this fix
the desktop probe shows the dialog waiting. Device re-check of the rebuilt
APK is the remaining step; the fixed APK is
`/tmp/p2a-cui-v3/催眠游戏-CrySirror.apk` pending packaging and install.
