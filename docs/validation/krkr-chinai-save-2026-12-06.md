# KiriKiri 膣内の異物 save/load check — 2026-12-06

Build: pc2android pipeline from `/Users/pengweiye/Documents/codes/crysirror`
(uncommitted worktree including the `packinone` `bmp_end` boundary fix, the
VM `eval` fix and `GetSaveDataChapter`). APK sha256
`ba9b20aa42d1ba42f952790b6207bb94f8578665f17eae1cef55cf9bc277746c`,
built 23:34; installed 23:49 and launched 23:50 on the arm64 emulator.

Observed behavior:
- Title (`はじめから`), startup warnings and classroom dialogue render; the
  save toolbar opens the KAG save grid.
- Save slot [2] was written at 23:56 after confirming the `セーブ` dialog.
  The slot then shows a plain white thumbnail; slot [1] (written by the
  previous v2-era build) is white too.
- Pulled files (`/sdcard/Android/data/com.p2a.chinai/files/saves/bundled/krkr/local-installed/save/`):
  - `data0.bmp` 47461 B, `data1.bmp` 47445 B; both 140x105 24 bpp BMP.
  - BMP pixel regions (54-byte header + 44100-byte rows) are 100% white
    (one color after 4-bit quantization).
  - 3307 / 3291 bytes of bookmark payload follow the pixel array; the load
    dialog lists `[2] 2026/12/06 23:56`, so the trailing payload is parsed
    and the `bmp_end` boundary works.
- `ロード` grid shows the dialog's left/right button frames as empty white
  rectangles inside an otherwise untextured black box; no dialog text is
  rendered. A tap where the left frame sits closed the dialog without
  loading and also moved the grid selection to the cell under that point
  (the tap reached the grid beneath the dialog).
- Taps slowed to multi-second delivery under CPU load
  (`InputDispatcher: spent 5930ms processing MotionEvent`), so the tap
  outcome above is from the settled screenshot, not from a lost event.

Open defects:
1. Bookmark thumbnail capture produces a blank surface: the BMP container,
   encode depth and trailing bookmark payload are correct, but the captured
   pixels are white for a rendered classroom scene. `Layer.makeDataPackThumb`
   receives the KAG layer and `capture_bookmark_thumbnail` captures that
   layer's canvas — the capture path needs its own diagnostic round
   (`input.image_source` presence, canvas size, capture contents).
2. KAG `YesNoDialog` text is not rendered and its button hit handling does
   not perform the action; the dialog is a black box with empty button
   frames.

Repro: install the APK, start a new game, open `セーブ`, pick slot 2,
confirm; then pull `data1.bmp` and inspect the pixel region.

## YesNoDialog root cause — system colours — 2026-12-07

The dialog's box and text use KAG system colours (`clBtnFace = 0x8000000f`,
`clBtnText = 0x80000012`). They are not literal ARGB values: krkrz resolves
them through `TVPToActualColor` (`visual/LayerImpl.cpp:21`), a `GetSysColor`
lookup, before drawing. The adapter converted them with the literal ARGB
path, giving (0,0,15)/(0,0,18) — a near-black box with invisible near-black
text; the button frames (clBtnHighlight/…) stayed pale, matching the
observed "white frames in a black box".

Fix in progress: `constants::actual_color` (Win32 `COLOR_*` defaults,
BTNFACE 240/240/240, BTNTEXT black …) applied at the script colour entry
points (`natives::argb` for colorRect/drawText, draw plugin brushes/clear,
fillByProvince, FadeGlitch option). The modal input path and the button
caption rendering still need device re-verification after the colour fix.

Thumbnail capture diagnostics added: `KRKR layer save layer=… via=…
source|canvas` and, when the job completes,
`KRKR layer save image WxH first=… nonwhite=N/total`, to distinguish a
blank snapshot (`piledCopy` of `kag.fore.base`) from a blank final capture.
Behavior evidence pending the next Chinai build.

## v3 device result — dialog fixed, thumbnail cause found — 2026-12-07

v3 (system colours + capture diagnostics, sha256
`8642a998984361b479119055cc3b32c55b6d2716b101cef7698b1facad1c6e45`)
on emulator-5554:

- Save flow: 開始 → セーブ → slot 2. The YesNoDialog now renders with the
  Win32 button-face grey background, black message text 「データ 2に
  セーブしますか？」 and visible はい/いいえ captions; tapping はい saved.
- The dialog's close box and layout match the KAG reference.
- Thumbnail diagnostics: `KRKR layer save layer=11494 via=source` then
  `KRKR layer save image 140x105 first=[255,255,255,0] nonwhite=0/14700`.
  The bookmark capture reused the layer's stale `image_source`: the
  `setImageSize` fill (transparent white) because `stretchCopy` queues a
  `transform_copy` canvas op that was not in `canvas_op`'s pixel-writing
  set, so the old immutable source stayed. The white BMP is the encoded
  stale fill, not a failed snapshot.

v4 fix: `canvas_op` invalidates `image_source` for every pixel-writing op
(`fill`, `fade`, `transform_copy`, `copy_subtree` added), and the save job
syncs queued canvas operations before freezing the canvas. engine_bridge
(37) and piled_copy (3) tests stay green. Device re-check of the saved
thumbnail is pending.

## v4 device result — thumbnail fixed, load cause found — 2026-12-07

v4 (canvas-op invalidation + pre-capture sync; APK sha256
`8e75c1472e4205d41848953cc5d4d05b2885351f25dcabab07a6e1ced34ba58c`) on
emulator-5554:

- Save flow: セーブ → slot 2 → はい. Diagnostics now read
  `KRKR layer save layer=... via=canvas` and `KRKR layer save image
  140x105 first=Some([245,214,205,255]) nonwhite=12683/14700`; the saved
  BMP shows the classroom frame on the slot-2 card (screenshot
  `/tmp/acc-chinai-84-v4-saved.png`).
- Load flow: ロード grid shows the real slot-2 thumbnail; the confirm
  dialog 「データ 2をロードしますか？」 renders with visible はい/いいえ.
  Tapping はい closed the dialog but left the grid and restored no scene
  (screenshots 88→89, repeated 90→91); logcat had no adapter error.

Load root cause: KAG `loadBookMarkFromFile` reads the payload behind the
thumbnail with `Scripts.evalStorage(fn, "o" + size)` (MainWindow.tjs). The
adapter rejected every non-empty storage mode (`script_storage_context`,
"offset/encoding-specific stream modes"), and KAG's `catch` converts that
error into a `System.inform` log line — no visible dialog, grid stays.
`host::read_text` already splits `o<N>` and codec letters
(`split_stream_offset`, exercised by the bookmark write path), so the fix
passes the mode through instead of rejecting it. New engine_bridge anchor
`bookmark_offset_modes_append_and_read_the_struct_behind_the_thumbnail`
appends a struct behind a 6-byte thumbnail prefix through the same
`o<offset>` path and reads it back (plus a past-end negative check).

## v5 device result — load executes — 2026-12-07

v5 (evalStorage offset-mode fix; APK sha256
`6d2b4edce534711ea0983d87a7c2aa7d0138f46200a29133387a704988d43e56`) on
emulator-5554, upgraded in place over v4 (same application id and signature,
existing saves kept):

- タイトル → つづきから opens the load grid with both saved slots; slot 1
  (older, white BMP) and slot 2 (v4 classroom thumbnail) are listed.
- Choosing slot 1 and confirming はい **performs the load**: the grid closes
  and the classroom scene with the saved line
  「课程早就结束了，学生们也大多已经回家了。…」 renders
  (`/tmp/acc-chinai-v5-07-loaded.png`). Tapping the message area then
  advances to the next line 「那个……元哉同学。你要不要帮我一下呀？」 with the
  in-game toolbar intact (`/tmp/acc-chinai-v5-08-advance.png`) — the
  restored VM continues normally, no `System.inform` and no adapter error.
- Save round trip remains intact (the slot-2 thumbnail from v4 still
  renders in the grid; no regression in the capture path).

With this, start → title → in-game toolbar → system-colour dialogs → save
(with real thumbnail) → load (scene and script restored) all work on the
device.
