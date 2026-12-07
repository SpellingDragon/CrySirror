//! The native task layer above the scripts: `GameStart`, `Title` and `Office`.
//!
//! `0x409d32` calls `_AgsTaskAllocChild@20(work, "Title", 0x60, 0x409d74, &out)`
//! and the title images live in that routine's literal pool (`0x469b4`–`0x46b44`),
//! which no script string heap references. This module reproduces the native
//! tasks that a boot needs, in the order the binary starts them:
//!
//! 1. `GameStart` — `0x422ce0` allocates the task and `0x422d72` calls
//!    `0x402334(work, "pro.box", 0, 0)`, so [`game_start`] opens
//!    `pro.box/pro00.txt` through the same mount a script call uses;
//! 2. `Title` — `0x409d51` allocates it and `_AgsTaskChangeNext@4` rewrites the
//!    per-frame entry through four segments (03.11 design gate, §1):
//!    scroll `0x409d92`, background `0x409eaf`, assembly `0x409f11` and poll
//!    `0x40a1a9`. [`TitleTask`] is that chain: one segment step per host frame,
//!    the scroll repainting the same `PutVisual` id with `PointAdjust(0, n*10)`
//!    until `PointGetY >= 0x1e0` (480 px, 48 frames);
//! 3. `Office` — `0x41f175` allocates it after `GameStart`'s third frame; the
//!    init `0x41f1ac` draws the 640×480 territory with `ofc_a00.iph` and binds
//!    the `ofc_b00..b09` panel, and `0x41f74d` opens the numeric slot script
//!    (`pro00`'s `0x4a 0 "ev0000.box"` -> `ev0000.txt`). [`OfficeTask`] is
//!    that task through its second frame.
//!
//! The assembly creates `tit_a01`..`a04`, adds `tit_a02` only when
//! `ground+0x19e == 0` and `tit_a05` only when `ground+0x1a1 != 0`, and skips
//! the seven `<k0s4>*` debug entries because `_AgsDebugIs()` is false in the
//! retail build. Each created sprite becomes a panel entry bound to one poll
//! slot, in the design gate's frozen order (`+0x04`..`+0x14`). The poll
//! segment dispatches the hit entry's action; only `GameStart` and
//! `_AgsexSystemEnd` have a host meaning here, the other three fail by name.

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::path::{Mount as Capability, VfsPath};
use crysirror_core::service::{HostServices, SIMPLE_TEXT_LAYOUT};
use crysirror_core::state::{
    AudioVoice, ClientId, Color, Command, Rect, Sprite, TextRun, Visual, VisualNode,
};

use crate::archive::Mount;
use crate::ui::{Ground, MenuAction, UiPanel};
use crate::vm::{InputState, WAIT_TRG_MASK};

/// Title-task entries, in literal-pool order (`0x469b4`–`0x46b44`).
pub const TITLE_ENTRIES: [&str; 29] = [
    "tit_a00.iph",
    "tit_a01.iph",
    "tit_a02.iph",
    "tit_a03.iph",
    "tit_a04.iph",
    "tit_a05.iph",
    "tit_b00.iph",
    "tit_b01.iph",
    "tit_b02.iph",
    "tit_b03.iph",
    "tit_b04.iph",
    "tit_b05.iph",
    "tit_b06.iph",
    "tit_b07.iph",
    "tit_b08.iph",
    "tit_b09.iph",
    "tit_b10.iph",
    "tit_b11.iph",
    "tit_b12.iph",
    "tit_b13.iph",
    "tit_b14.iph",
    "tit_b15.iph",
    "tit_b16.iph",
    "tit_b17.iph",
    "tit_b18.iph",
    "tit_b19.iph",
    "tit_b20.iph",
    "tit_b21.iph",
    "logoani.iph",
];

/// Container and entry the `GameStart` task opens (`0x422d72`).
pub const BOOT_CONTAINER: &str = "pro.box";
pub const BOOT_ENTRY: &str = "pro00.txt";

/// The territory the scroll segment creates (`_AgsTerritoryCreat(640,1440)`).
pub const TERRITORY_WIDTH: u32 = 640;
pub const TERRITORY_HEIGHT: u32 = 1440;

/// One `_AgsTerritoryPointAdjust(0, n * 10)` per scroll frame.
pub const SCROLL_STEP: i32 = 10;

/// `_AgsTerritoryPointGetY(territory) >= 0x1e0` ends the scroll: 480 px in
/// 48 frames of 10 px.
pub const SCROLL_LIMIT: i32 = 0x1e0;

/// The title buttons the assembly creates, in `0x409f11` call order.
///
/// The five poll slots `+0x04`..`+0x14` are bound in this order: the first
/// entry is `GameStart` (the leaf's positive anchor), and the conditional
/// fifth entry is the omake menu, which only a save flag opens. The order of
/// the binding is the adapter's reading of the frozen dispatch table; the
/// native `0x4211c0(entry, i)` jump table itself is not decoded.
pub const TITLE_BUTTONS: [(&str, MenuAction); 5] = [
    ("tit_a01.iph", MenuAction::GameStart),
    ("tit_a02.iph", MenuAction::GameSave),
    ("tit_a03.iph", MenuAction::SystemWnd),
    ("tit_a04.iph", MenuAction::SystemEnd),
    ("tit_a05.iph", MenuAction::OmkMain),
];

/// One drawn title frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitleFrame {
    pub entry: String,
    pub width: u32,
    pub height: u32,
}

/// Which of the four title segments runs next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitlePhase {
    /// `0x409d92` → `0x409e59`: the 640x1440 territory scrolls 48 frames.
    Scroll,
    /// `0x409eaf`: the `tit_b*0.iph` scenery pair.
    Background,
    /// `0x409f11`: `tit_b*1.iph`, the five title buttons and the panel.
    Assemble,
    /// `0x40a1a9`: `_MTaskAgsexButtonRun` and the dispatch table.
    Poll,
}

impl TitlePhase {
    pub fn code(self) -> u8 {
        match self {
            Self::Scroll => 0,
            Self::Background => 1,
            Self::Assemble => 2,
            Self::Poll => 3,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Scroll),
            1 => Some(Self::Background),
            2 => Some(Self::Assemble),
            3 => Some(Self::Poll),
            _ => None,
        }
    }
}

/// One title task frame's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleTick {
    /// The segment advanced or is waiting; the session stays up.
    Waiting,
    /// The poll segment hit an entry whose confirm trigger fired.
    Dispatched(MenuAction),
}

/// The scrolling territory: one scene node re-published under a stable id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Territory {
    /// Scene id the scroll repaints (`SceneState` replaces by id).
    pub id: u32,
    /// Bare archive entry `_AgsTerritoryPaint` named.
    pub entry: String,
    /// Capability path the node publishes (`__aoi/<stem>/<entry>`).
    pub asset: VfsPath,
    pub width: u32,
    pub height: u32,
    /// `_AgsTerritoryPointGetY`: n * 10 after n adjustments, drawn as `-y`.
    pub offset: i32,
}

/// `GameStart`: the script `0x422ce0` allocates the task for.
pub fn game_start(mount: &Mount) -> Result<crate::archive::Script> {
    mount.script(BOOT_CONTAINER, BOOT_ENTRY)
}

/// Scroll segment start: draw the first present title entry.
///
/// The paint call names `tit_a00.iph`; a copy missing it falls back to the
/// next literal-pool entry because the full native draw order inside
/// `0x409d74` is not established. Fails by name when the copy carries none of
/// the literal-pool entries, so a missing title is never reported as drawn.
pub fn boot_title(
    mount: &Mount,
    host: &mut dyn HostServices,
    client: ClientId,
    id: u32,
) -> Result<TitleFrame> {
    let mut missing = Vec::new();
    for entry in TITLE_ENTRIES {
        let bytes = match mount.read(entry) {
            Ok(bytes) => bytes,
            Err(_) => {
                missing.push(entry);
                continue;
            }
        };
        let asset = mount
            .asset_path(entry)
            .with_context(|| format!("title asset path {entry}"))?;
        let surface = crate::media::load_image(entry, &bytes)
            .with_context(|| format!("title entry {entry}"))?;
        let node = VisualNode {
            z: 0,
            visual: Visual::Sprite(Sprite {
                asset,
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: surface.width,
                    height: surface.height,
                },
                tint: Color([255, 255, 255, 255]),
            }),
        };
        host.submit(client, &[Command::PutVisual { id, node }])?;
        return Ok(TitleFrame {
            entry: entry.to_string(),
            width: surface.width,
            height: surface.height,
        });
    }
    bail!(
        "the title task found none of its {} literal-pool entries (first: {})",
        TITLE_ENTRIES.len(),
        missing.first().copied().unwrap_or("none")
    )
}

/// The `Title` task's four-segment chain, one segment step per host frame.
pub struct TitleTask {
    phase: TitlePhase,
    panel: UiPanel,
    territory: Territory,
    /// `PointAdjust` frames executed, 48 when the scroll ends.
    scroll_frames: u32,
    dispatched: Option<MenuAction>,
}

impl TitleTask {
    /// `0x409d92`: BGM, territory, paint, transition and panel init, then the
    /// scroll segment is ready for its first adjustment.
    pub fn start(
        mount: &Mount,
        host: &mut dyn HostServices,
        client: ClientId,
        id: u32,
    ) -> Result<Self> {
        let frame = boot_title(mount, host, client, id)?;
        // `_AgsSoundBgmPlay(2)`, `_AgsTerritoryChangeEffect(0xb,0xffff)` and
        // `_MTaskAgsexButtonInit("se003.wav","se004a.wav",0x80000002)` are
        // recorded without a dispatch: a BGM track has no derivable asset
        // path, the transition catalogue is not modelled, and which entry
        // event plays which panel sound is not established.
        log::warn!(
            "aoi title: BGM track 2, transition 0xb and panel sounds se003.wav/se004a.wav \
             are recorded without a dispatch"
        );
        let asset = mount.asset_path(&frame.entry)?;
        Ok(Self {
            phase: TitlePhase::Scroll,
            panel: UiPanel::default(),
            territory: Territory {
                id,
                entry: frame.entry,
                asset,
                width: frame.width,
                height: frame.height,
                offset: 0,
            },
            scroll_frames: 0,
            dispatched: None,
        })
    }

    pub fn phase(&self) -> TitlePhase {
        self.phase
    }

    pub fn scroll_frames(&self) -> u32 {
        self.scroll_frames
    }

    pub fn panel(&self) -> &UiPanel {
        &self.panel
    }

    pub fn territory(&self) -> &Territory {
        &self.territory
    }

    pub fn dispatched(&self) -> Option<MenuAction> {
        self.dispatched
    }

    /// Rebuild a snapshot's title task; `vm::Machine::restore` validated it.
    pub(crate) fn from_parts(
        phase: TitlePhase,
        scroll_frames: u32,
        territory: Territory,
        panel: UiPanel,
        dispatched: Option<MenuAction>,
    ) -> Self {
        Self {
            phase,
            panel,
            territory,
            scroll_frames,
            dispatched,
        }
    }

    /// Run one frame of the segment the chain is in.
    ///
    /// The ground block is the session's (`vm::Machine`), not the task's:
    /// the assembly reads `ground+0x19e`/`+0x1a1` and the background
    /// `ground+0x58`, exactly as `0x409f11`/`0x409eaf` read the shared block.
    pub fn tick(
        &mut self,
        input: &InputState,
        host: &mut dyn HostServices,
        mount: &Mount,
        client: ClientId,
        next_id: &mut u32,
        ground: &mut Ground,
    ) -> Result<TitleTick> {
        match self.phase {
            TitlePhase::Scroll => {
                self.scroll_frames += 1;
                self.territory.offset = self.scroll_frames as i32 * SCROLL_STEP;
                let node = VisualNode {
                    z: 0,
                    visual: Visual::Sprite(Sprite {
                        asset: self.territory.asset.clone(),
                        bounds: Rect {
                            x: 0,
                            y: -self.territory.offset,
                            width: self.territory.width,
                            height: self.territory.height,
                        },
                        tint: Color([255, 255, 255, 255]),
                    }),
                };
                host.submit(
                    client,
                    &[Command::PutVisual {
                        id: self.territory.id,
                        node,
                    }],
                )?;
                if self.territory.offset >= SCROLL_LIMIT {
                    self.phase = TitlePhase::Background;
                }
                Ok(TitleTick::Waiting)
            }
            TitlePhase::Background => {
                // `0x409eaf`: the pair is selected by ground+0x58 (0/1/2).
                let entry = format!("tit_b{}0.iph", ground.scenery());
                submit_entry(host, mount, client, &entry, 0, 0, 1, *next_id)?;
                *next_id += 1;
                self.phase = TitlePhase::Assemble;
                Ok(TitleTick::Waiting)
            }
            TitlePhase::Assemble => {
                // `0x409f11`: scene backdrop, the five buttons, the panel.
                let entry = format!("tit_b{}1.iph", ground.scenery());
                submit_entry(host, mount, client, &entry, 0, 0, 1, *next_id)?;
                *next_id += 1;
                let mut cursor = 0i32;
                for (entry, action) in TITLE_BUTTONS {
                    let enabled = match action {
                        MenuAction::GameSave => ground.second_button_enabled(),
                        MenuAction::OmkMain => ground.omake_button_enabled(),
                        _ => true,
                    };
                    if !enabled {
                        continue;
                    }
                    let (width, height) =
                        submit_entry(host, mount, client, entry, 0, cursor, 2, *next_id)?;
                    *next_id += 1;
                    self.panel.bind(
                        entry.to_string(),
                        action,
                        Rect {
                            x: 0,
                            y: cursor,
                            width,
                            height,
                        },
                    )?;
                    cursor += height as i32;
                }
                // `_AgsDebugIs()` is false in the retail build, so the seven
                // `<k0s4>*` debug entries are not added.
                self.panel.mark_assembled();
                self.phase = TitlePhase::Poll;
                Ok(TitleTick::Waiting)
            }
            TitlePhase::Poll => {
                // `_MTaskAgsexButtonRun(panel, &out)`: the entry under the
                // pointer. The confirm trigger is the wait predicate's trigger
                // mask; which key bit that is stays open (design gate §7).
                let (x, y) = input.mouse();
                let Some(action) = self.panel.hit(x, y) else {
                    return Ok(TitleTick::Waiting);
                };
                if input.trg() & WAIT_TRG_MASK == 0 || self.dispatched.is_some() {
                    return Ok(TitleTick::Waiting);
                }
                self.dispatched = Some(action);
                Ok(TitleTick::Dispatched(action))
            }
        }
    }
}

/// The `Office` task: the in-game main screen `0x41f175` allocates.
///
/// `0x41f175` calls `_AgsTaskAllocChild(init=0x41f1ac, teardown=0x41f19b,
/// 0x240, "Office", &out)`. `0x41f1ac` creates the 640×480 territory, paints
/// `ofc_a00.iph` into it, adds the `ofc_b00..b09` button sprites to the panel
/// (`ofc_b%02d.iph`, `0x448438`) and chains to `0x41f74d`.
///
/// The second frame `0x41f74d` opens `0x402334(..., 0xffff0000, 0, 0)`, the
/// numeric slot name resolved through `0x402472`; `pro00`'s `0x4a 0
/// "ev0000.box"` therefore makes it open `ev0000.box/ev0000.txt`. The HUD and
/// button-poll segments after it stay open (design gate §7): they are named
/// once in the log, not faked.
pub const OFFICE_WIDTH: u32 = 0x280;
pub const OFFICE_HEIGHT: u32 = 0x1e0;
/// Entry the init paints (`_AgsTerritoryPaint(..., "ofc_a00.iph")`).
pub const OFFICE_BACKGROUND: &str = "ofc_a00.iph";
/// `ofc_b%02d.iph` for `i` in `0..=9` (`0x448438`).
pub const OFFICE_PANEL: [&str; 10] = [
    "ofc_b00.iph",
    "ofc_b01.iph",
    "ofc_b02.iph",
    "ofc_b03.iph",
    "ofc_b04.iph",
    "ofc_b05.iph",
    "ofc_b06.iph",
    "ofc_b07.iph",
    "ofc_b08.iph",
    "ofc_b09.iph",
];
/// `_AgsSpritePossoffsetSet(sprite, 0, 0x1e0)` applied to every panel sprite.
pub const OFFICE_PANEL_OFFSET_Y: i32 = 0x1e0;
/// `0x4211c0(sprite, i + 0x28)` binds panel slot `i`.
pub const OFFICE_PANEL_SLOT_BASE: u8 = 0x28;

/// One `ofc_b*` panel entry the init bound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeEntry {
    /// Panel slot `0x4211c0` bound (`i + 0x28`).
    pub slot: u8,
    pub sprite: String,
    /// Decoded surface extent; the only geometry the shared decoder provides.
    pub extent: Rect,
}

/// Which Office frame runs next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficePhase {
    /// `0x41f1ac`: territory, background and panel.
    Init,
    /// `0x41f74d`: economy clamps, the numeric slot script, HUD and poll.
    Second,
    /// The button-poll chain (`0x41fbf9`...) stays open; the session idles.
    Waiting,
}

impl OfficePhase {
    pub fn code(self) -> u8 {
        match self {
            Self::Init => 0,
            Self::Second => 1,
            Self::Waiting => 2,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Init),
            1 => Some(Self::Second),
            2 => Some(Self::Waiting),
            _ => None,
        }
    }
}

/// The `Office` task's model: what its init drew and bound.
pub struct OfficeTask {
    phase: OfficePhase,
    /// Scene id of the 640×480 territory the init created.
    territory: u32,
    entries: Vec<OfficeEntry>,
    /// Panel entries the copy does not carry. The retail `chip.vfs` holds
    /// `ofc_b00..b08` but no `ofc_b09`, so a missing `ofc_b*` is a named
    /// omission, not a failure.
    missing: Vec<String>,
    /// Whether the second frame's numeric slot script opened.
    opened: bool,
}

impl OfficeTask {
    /// `0x41f1ac`: draw the territory and bind the present `ofc_b*` sprites.
    ///
    /// Fails by name when `ofc_a00.iph` is missing or undecodable: the frame
    /// the game opens with must never be an empty session. `ofc_b*` entries
    /// are optional (the retail copy lacks `ofc_b09`).
    pub fn start(
        host: &mut dyn HostServices,
        client: ClientId,
        mount: &Mount,
        next_id: &mut u32,
    ) -> Result<Self> {
        let bytes = mount
            .read(OFFICE_BACKGROUND)
            .with_context(|| format!("Office territory entry {OFFICE_BACKGROUND}"))?;
        let asset = mount
            .asset_path(OFFICE_BACKGROUND)
            .with_context(|| format!("Office territory asset {OFFICE_BACKGROUND}"))?;
        let surface = crate::media::load_image(OFFICE_BACKGROUND, &bytes)
            .with_context(|| format!("Office territory entry {OFFICE_BACKGROUND}"))?;
        ensure!(
            surface.width > 0 && surface.height > 0,
            "Office territory entry {OFFICE_BACKGROUND} decoded to an empty surface"
        );
        let territory = *next_id;
        *next_id += 1;
        let node = VisualNode {
            z: 0,
            visual: Visual::Sprite(Sprite {
                asset,
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: OFFICE_WIDTH,
                    height: OFFICE_HEIGHT,
                },
                tint: Color([255, 255, 255, 255]),
            }),
        };
        host.submit(
            client,
            &[Command::PutVisual {
                id: territory,
                node,
            }],
        )?;
        // `_MTaskAgsexButtonInit("se003.wav","se004a.wav",0x80000002)`,
        // `_AgsTerritoryChangeEffect(0xb,0xffff)` and the conditional
        // `ofc_a01..a03`/`ofc_c00..c08` status sprites are not modelled here;
        // the first game frame does not depend on them (design gate §6).
        log::warn!(
            "aoi office: panel sounds se003.wav/se004a.wav, transition 0xb and the \
             ofc_a*/ofc_c* status sprites are recorded without a dispatch"
        );
        let mut entries = Vec::new();
        let mut missing = Vec::new();
        for (index, entry) in OFFICE_PANEL.iter().enumerate() {
            let bytes = match mount.read(entry) {
                Ok(bytes) => bytes,
                Err(_) => {
                    missing.push(entry.to_string());
                    continue;
                }
            };
            let asset = mount
                .asset_path(entry)
                .with_context(|| format!("Office panel asset {entry}"))?;
            let surface = crate::media::load_image(entry, &bytes)
                .with_context(|| format!("Office panel entry {entry}"))?;
            let id = *next_id;
            *next_id += 1;
            let node = VisualNode {
                z: 1,
                visual: Visual::Sprite(Sprite {
                    asset,
                    bounds: Rect {
                        x: 0,
                        y: OFFICE_PANEL_OFFSET_Y,
                        width: surface.width,
                        height: surface.height,
                    },
                    tint: Color([255, 255, 255, 255]),
                }),
            };
            host.submit(client, &[Command::PutVisual { id, node }])?;
            entries.push(OfficeEntry {
                slot: OFFICE_PANEL_SLOT_BASE.saturating_add(index as u8),
                sprite: entry.to_string(),
                extent: Rect {
                    x: 0,
                    y: OFFICE_PANEL_OFFSET_Y,
                    width: surface.width,
                    height: surface.height,
                },
            });
        }
        if !missing.is_empty() {
            log::warn!(
                "aoi office: the copy does not carry panel entr{} {}; the panel holds {}/{}",
                if missing.len() == 1 { "y" } else { "ies" },
                missing.join(", "),
                entries.len(),
                OFFICE_PANEL.len()
            );
        }
        Ok(Self {
            phase: OfficePhase::Second,
            territory,
            entries,
            missing,
            opened: false,
        })
    }

    pub fn phase(&self) -> OfficePhase {
        self.phase
    }

    pub fn territory(&self) -> u32 {
        self.territory
    }

    pub fn entries(&self) -> &[OfficeEntry] {
        &self.entries
    }

    pub fn missing(&self) -> &[String] {
        &self.missing
    }

    /// Whether `0x41f74d` opened its numeric slot script.
    pub fn opened(&self) -> bool {
        self.opened
    }

    /// `0x41f74d` chained to the button poll: the poll chain's segments are
    /// not decoded (design gate §7), so the task idles instead of faking one.
    pub(crate) fn enter_waiting(&mut self, opened: bool) {
        self.opened = opened;
        self.phase = OfficePhase::Waiting;
        log::warn!(
            "aoi office: the HUD numbers (`0x422e0a`) and the button poll chain \
             (`0x41fbf9` -> `0x41fc92`) are not modelled; the session idles after the \
             second frame"
        );
    }

    /// Rebuild a snapshot's Office task; `vm::Machine::restore` validated it.
    pub(crate) fn from_parts(
        phase: OfficePhase,
        territory: u32,
        entries: Vec<OfficeEntry>,
        missing: Vec<String>,
        opened: bool,
    ) -> Self {
        Self {
            phase,
            territory,
            entries,
            missing,
            opened,
        }
    }
}

/// `MessageWnd` confirmation masks (`0x407dd0`): `_AgsKeyTrg & 0x1403` or
/// `_AgsKeyCnt & 0x1002` closes the window (03.13 design gate §5).
pub const MESSAGE_TRG_MASK: u64 = 0x1403;
pub const MESSAGE_CNT_MASK: u64 = 0x1002;

/// `interp+0x118 >= 0x0a` (`0x403ff1`): the choice table holds ten entries.
pub const CHOICE_LIMIT: usize = 10;

/// AGS rasterizes text through GDI (`CreateFontA`/`ExtTextOutA`) with the
/// 「黑体/宋体」 table at `AGS.dll:0x10027bf8/0x10027c08`; the game ships no
/// font asset. The adapter hands the native face name to the shared text
/// service, which resolves it against the host catalogue — no GDI port. An
/// unbound alias draws with the host default after a logged substitution
/// ([`resolve_message_face`]). Which of the two faces a draw picks is not
/// decoded (03.13 design gate §7).
pub const MESSAGE_FACE: &str = "SimHei";
pub const MESSAGE_FONT_SIZE: u16 = 16;

/// Model geometry for the undecoded `MessageWnd` rectangle (03.13 design gate
/// §7 leaves the five sprites and their extents open): a bottom strip of the
/// 640×480 screen, one 24 px row per buffered line. This is the adapter's
/// model, not the native rectangle.
pub const MESSAGE_LEFT: i32 = 16;
pub const MESSAGE_WIDTH: u32 = 608;
pub const MESSAGE_FIRST_LINE_Y: i32 = 336;
pub const MESSAGE_LINE_HEIGHT: i32 = 24;

/// `OfficeTarget` status strip (`0x420259`/`0x420290`), modelled the same way:
/// the native `_AgsSpriteCreatText` rectangle is not decoded.
pub const STATUS_LEFT: i32 = 16;
pub const STATUS_TOP: i32 = 456;
pub const STATUS_WIDTH: u32 = 608;
pub const STATUS_HEIGHT: u32 = 24;

/// Resolve [`MESSAGE_FACE`] against the host catalogue. The game ships no
/// font asset, so an unbound face draws with the host default after a logged
/// substitution; every advance still comes from the shared layout.
fn resolve_message_face(host: &mut dyn HostServices, client: ClientId) -> Result<String> {
    let library = host.font_library(client)?;
    if let Some(alias) = library.resolve_alias(MESSAGE_FACE)? {
        return Ok(alias);
    }
    host.append_log(
        client,
        &format!(
            "Aoi face {MESSAGE_FACE} has no published alias; text draws with the host default face"
        ),
    )?;
    Ok("default".to_string())
}

/// One `0x33` option: the restore address and the two tagged values stored in
/// `interp+0xf0`/`+0x11c`/`+0x144` (three parallel arrays, bound 10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// The u32 operand: the code address the option resumes at.
    pub address: u32,
    /// `interp+0x11c`, absent → 0.
    pub v2: i32,
    /// `interp+0x144`, absent → 1.
    pub v3: i32,
    /// Option text; `0x33` appends it to the shared buffer with `<u>` markers.
    pub text: String,
}

/// The `MessageWnd` task `0x31` allocates: `0x407af0` with init `0x407d14`,
/// teardown `0x407ca4`, size `0xe4`.
///
/// The window takes the accumulated text buffer, the speaker and voice
/// strings and the `0x33` choice table when it opens; the confirmation masks
/// close it and the script continues at the `0x31` instruction's follower.
pub struct MessageTask {
    /// `code_base + cursor - 1` (`0x403df3`): the interpreter cursor is
    /// already past the opcode, so this is the `0x31` offset. The retail
    /// `pro00` has the `0x31` at `0x18d`, the first option target at `0x18e`
    /// and the fall-through at `0x18e` too, so resuming at the follower is
    /// the frozen "按恢复地址续跑".
    restore: u32,
    /// `ground+0x47601`, "the text is displayed": the adapter renders the
    /// whole buffer at open (no typewriter timing is established), so the
    /// first confirmation closes the window.
    displayed: bool,
    /// Scene ids of the published rows, removed at teardown.
    visuals: Vec<u32>,
    /// Buffer markup, `<u>`+line+`</u>` segments in native order.
    markup: String,
    /// Display rows (the `<u>` wrappers stripped), for the shared text service.
    lines: Vec<String>,
    speaker: Option<String>,
    voice: Option<String>,
    choices: Vec<Choice>,
}

impl MessageTask {
    /// `0x31`/`0x407af0`: publish the buffered rows through the shared text
    /// service and play the `0x32` voice.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        host: &mut dyn HostServices,
        client: ClientId,
        mount: &Mount,
        restore: u32,
        markup: String,
        lines: Vec<String>,
        speaker: Option<String>,
        voice: Option<String>,
        choices: Vec<Choice>,
        next_visual: &mut u32,
    ) -> Result<Self> {
        let mut rows: Vec<&str> = Vec::with_capacity(lines.len() + 1);
        if let Some(speaker) = &speaker {
            rows.push(speaker);
        }
        rows.extend(lines.iter().map(String::as_str));
        let face = resolve_message_face(host, client)?;
        let mut visuals = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let id = *next_visual;
            *next_visual += 1;
            let y = MESSAGE_FIRST_LINE_Y
                .saturating_add((index as i32).saturating_mul(MESSAGE_LINE_HEIGHT));
            let node = VisualNode {
                z: 10,
                visual: Visual::Text(TextRun {
                    text: (*row).to_string(),
                    font: face.clone(),
                    size_px: MESSAGE_FONT_SIZE,
                    bounds: Rect {
                        x: MESSAGE_LEFT,
                        y,
                        width: MESSAGE_WIDTH,
                        height: MESSAGE_LINE_HEIGHT as u32,
                    },
                    color: Color([255, 255, 255, 255]),
                    layout_profile: SIMPLE_TEXT_LAYOUT.to_string(),
                }),
            };
            host.submit(client, &[Command::PutVisual { id, node }])?;
            visuals.push(id);
        }
        if let Some(voice) = &voice {
            match mount.voice_path(voice) {
                Ok(asset) => host.submit(
                    client,
                    &[Command::PlayAudio {
                        channel: 1,
                        voice: AudioVoice {
                            asset,
                            looping: false,
                            gain_milli: 1000,
                        },
                    }],
                )?,
                Err(error) => log::warn!(
                    "aoi message: voice {voice} does not resolve ({error:#}); the window opens \
                     without it"
                ),
            }
        }
        Ok(Self {
            restore,
            displayed: true,
            visuals,
            markup,
            lines,
            speaker,
            voice,
            choices,
        })
    }

    /// The `0x31` instruction offset the window resumes from.
    pub fn restore(&self) -> u32 {
        self.restore
    }

    /// `ground+0x47601`: the text is fully displayed.
    pub fn displayed(&self) -> bool {
        self.displayed
    }

    /// Buffer markup in native order (`<u>`+line+`</u>` per `0x30`/`0x33`).
    pub fn markup(&self) -> &str {
        &self.markup
    }

    /// Display rows the shared text service received.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn speaker(&self) -> Option<&str> {
        self.speaker.as_deref()
    }

    pub fn voice(&self) -> Option<&str> {
        self.voice.as_deref()
    }

    /// The `0x33` table (three parallel native arrays, model in one row each).
    pub fn choices(&self) -> &[Choice] {
        &self.choices
    }

    pub(crate) fn visuals(&self) -> &[u32] {
        &self.visuals
    }

    /// `0x407dd0`: `_AgsKeyTrg & 0x1403` / `_AgsKeyCnt & 0x1002` confirms;
    /// the `+0x14` gate lock swallows both readings through [`InputState`].
    pub fn confirmed(&self, input: &InputState) -> bool {
        self.displayed
            && (input.trg() & MESSAGE_TRG_MASK != 0 || input.cnt() & MESSAGE_CNT_MASK != 0)
    }

    /// Teardown `0x407ca4`: the window's rows leave the scene.
    pub fn close(self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.visuals.is_empty() {
            return Ok(());
        }
        let batch: Vec<Command> = self
            .visuals
            .iter()
            .map(|id| Command::RemoveVisual { id: *id })
            .collect();
        Ok(host.submit(client, &batch)?)
    }

    /// Rebuild a snapshot's window; `vm::Machine::restore` validated it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        restore: u32,
        displayed: bool,
        visuals: Vec<u32>,
        markup: String,
        lines: Vec<String>,
        speaker: Option<String>,
        voice: Option<String>,
        choices: Vec<Choice>,
    ) -> Self {
        Self {
            restore,
            displayed,
            visuals,
            markup,
            lines,
            speaker,
            voice,
            choices,
        }
    }
}

/// `0x420290` (`OfficeTarget`): the `0x81` status message becomes a text
/// sprite. AGS creates it through `_AgsSpriteCreatText` (GDI), which adopt
/// must not port; the adapter publishes a shared-text node under one scene id
/// instead, so a second `0x81` replaces the first.
pub fn publish_status(
    host: &mut dyn HostServices,
    client: ClientId,
    text: &str,
    id: u32,
) -> Result<()> {
    let face = resolve_message_face(host, client)?;
    let node = VisualNode {
        z: 11,
        visual: Visual::Text(TextRun {
            text: text.to_string(),
            font: face,
            size_px: MESSAGE_FONT_SIZE,
            bounds: Rect {
                x: STATUS_LEFT,
                y: STATUS_TOP,
                width: STATUS_WIDTH,
                height: STATUS_HEIGHT,
            },
            color: Color([255, 255, 255, 255]),
            layout_profile: SIMPLE_TEXT_LAYOUT.to_string(),
        }),
    };
    Ok(host.submit(client, &[Command::PutVisual { id, node }])?)
}

/// Decode one title entry through the shared decoder and submit its node.
fn submit_entry(
    host: &mut dyn HostServices,
    mount: &Mount,
    client: ClientId,
    entry: &str,
    x: i32,
    y: i32,
    z: i32,
    id: u32,
) -> Result<(u32, u32)> {
    let bytes = mount
        .read(entry)
        .with_context(|| format!("title entry {entry}"))?;
    let asset = mount
        .asset_path(entry)
        .with_context(|| format!("title asset path {entry}"))?;
    let surface =
        crate::media::load_image(entry, &bytes).with_context(|| format!("title entry {entry}"))?;
    let node = VisualNode {
        z,
        visual: Visual::Sprite(Sprite {
            asset,
            bounds: Rect {
                x,
                y,
                width: surface.width,
                height: surface.height,
            },
            tint: Color([255, 255, 255, 255]),
        }),
    };
    host.submit(client, &[Command::PutVisual { id, node }])?;
    Ok((surface.width, surface.height))
}

/// Capability path from a snapshot's relative spelling (`AOIVMS2` restore).
pub(crate) fn asset_from_relative(relative: &str) -> Result<VfsPath> {
    VfsPath::new(Capability::Asset, relative).with_context(|| format!("asset path {relative}"))
}
