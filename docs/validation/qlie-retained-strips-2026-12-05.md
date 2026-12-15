# QLIE retained-strip playback and choice buttons — 2026-12-05

Implementation: `crates/crysirror-qlie/src/adapter/render.rs` (`retained_time`,
traversal sampling), `crates/crysirror-qlie/README.md` (retained-scene contract
and the `button/<asset>` gap report). Tests live in `adapter::render::
retained_strip_tests`.

Compilation: `cargo build --release -p crysirror-desktop` succeeds (toolchain
1.95.0). The Android package was rebuilt with the pc2android pipeline from the
same sources.

Tests:
- `cargo test --release -p crysirror-qlie --features runtime`: 62 passed.
- `retained_strip_tests`: terminal zero-kind key keeps the previous drawing,
  a zero-kind run keeps the state before the run, a leading zero key retains
  nothing, and the shipped button shape samples back to a drawing kind.

Behaviour (desktop host, headless, `--no-audio`, scripted input track that
clicks LOAD, slot 1, the confirmation and the first option):
- The route-choice save restores the AVG select stop
  (`@@!Avg_SelectOnStopEvent`). The three `SelectButton[0..2]` widgets register
  (`rect=[342,204|264|324,588,44]`) and paint their plates with
  "日高舞夜 / 鵡川流衣 / 静内蛍火" through the retained instant. A scripted click
  on the first row reports `qlie-gbc-click object/256` and the VM advances into
  the route (`avg/imoscripter_custom.s`, then route dialogue).
- Before the change the same session published no strips and no collision: the
  `selectbutton.b` `*Enable` motion ends all three tracks on kind-zero keys, the
  clock clamps at the end, and the rebuilt frame sampled the zero keys.

Device (Android 16 emulator, 1080x2400, package `com.p2a.cui`, APK sha256
`909de86ec59fe498bf04adf127bd687c86fd7f741232b7f8443f75d55fa9b19b`):
- Title LOAD opens the load screen with all five slots painted, including the
  stored scene text ("向凪求助呢？" 2026/12/05 20:44.00). Earlier builds painted
  only the caption and scrollbar.
- Slot 1 opens the confirmation dialog; `qlie-load-host wait=Stop
  @@!Avg_SelectOnStopEvent` restores the choice stop. The three option widgets
  register and paint with the translated labels; clicking the first row reports
  `qlie-gbc-click object/256` and the route scene plays with portrait and
  dialogue.
- The emulator's system UI repaint lagged several seconds behind widget
  registration; clicks were aimed at the registered rects, not the painted
  frame.

Follow-up:
- Retained-state inventory: the remaining native surfaces (hit-mask sources,
  per-track enable overrides, motion jumps, coverage reset) are modelled by the
  recompute path; bundle-backed buttons that stay visible for over a second
  without collision geometry now report `button/<asset>` once in the log and
  `unavailable_capabilities` (pending hit-mask jobs, asset-less buttons and
  buttons parked outside the canvas are not reported). The healthy headless
  sweep (title → load → choice → route) produces no such reports.
- The message layer's bundle/`bound_parent` visibility rule was not changed.
  Option text renders correctly on both hosts through the current path;
  revisit only with original-engine evidence.
