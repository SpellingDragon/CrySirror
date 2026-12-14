// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The Pasture logic-port session and its host registration.
//!
//! Pasture is the private engine; this crate reads its format layer and
//! implements one title archive of it (the `Prison` / `cabi` build,
//! [`text::TITLE_PROFILE`]). The engine has no script carrier: the port is one
//! adapter over the recovered native logic, and this module is its composition
//! root. It owns the layers the other leaves built and runs them in the order
//! the native `WM_TIMER` handler reaches them (`docs/native-api/pasture.md`
//! §2.3). Everything below the boot identity is **title-archive scope**: the
//! RVA tables, the day/economy/trust rules, the save layout, the HUD line and
//! the audio schedule are the implemented archive's, not a claim about other
//! Pasture titles.
//!
//! - **text** — the executable digest selects its title archive
//!   ([`text::title_archive`]) and its UTF-16 pool is rebuilt from the user's
//!   own installation at boot; the table never leaves the process.
//! - **input** — [`crate::vm::Machine`] polls the host frame through
//!   [`crate::input::InputMap`]; a click ends a story wait.
//! - **rules** — one admitted tick runs one measured record pass
//!   (`crate::rules::RecordBlock::advance`); the day path and its guarded
//!   autosave stay behind [`PastureVm::begin_day`].
//! - **story** — the wait/resume seam, the menu hit rectangles, and the
//!   `.data` script page the new-game start loads (`0x488a78`): its two lines
//!   are presented whole, a left click advances one line, and the page
//!   boundary hands the next scene record to the named `Open` of
//!   `dialogue-sequencing`.
//! - **title** — the native screen mode (`0xc4bc2ec`) picks the frame a tick
//!   draws: the boot phase's terminal store switches to the title (`0x41341`),
//!   the title frame is `pic\title.tad` plus its five-item menu (`0x44290`,
//!   `0x43f30`–`0x4440dc`), the DATA entry opens the shared save/load screen in
//!   the load direction (`0xc4bde84 = 1`), and the start item either begins a
//!   campaign (day = 1 at `0x4084c6`, week = 1 at `0x4084e4`) or resumes the
//!   autosave record. The exit item yields [`VmYield::Halted`].
//! - **game** — the map screen's six-slot command bar (`0x42a0d0` update,
//!   `0x42bf10` draw) with its `map.tad` highlight and icons; slot 4 opens the
//!   same DATA screen in the save direction (`0x42a2b8`), whose confirmations
//!   write, load or clear one record through the client Save mount (design
//!   08.16); slot 5 opens the settings screen (`0x42a3aa` stores screen state
//!   `0x15`, design 08.19). The bar runs before the dialogue advance and draws
//!   under the native gate (`0xc4bdf78 == 1 && 0xc4bdf58 == 0`, `0x42e230`).
//! - **settings** — the settings body (`0x42ec50` update, `0x42f7a0` draw,
//!   [`crate::settings`]) edits the four `system.dat` words (slot 1 two-state,
//!   slots 2–4 volume 0..=100). The volumes are the native gain words: every
//!   trigger play carries its group's `word / 100` (the port reads them at the
//!   play, like the native creation `0x406fd0`), and a settings change
//!   updates only channels with a live voice (the native's null-object
//!   guard). A confirmed in-game return hands the controller's destination 0
//!   through [`Screens::enter_title`] (the native fade itself is the deferred
//!   transition render). The title's item 3 opens the same screen in menu
//!   state 4 (`0x444095`).
//! - **render** — the `DAY   %d` HUD line through the shared text layout and the
//!   shared scene commands, one submitted frame per admitted tick.
//! - **audio** — the three native channel groups are the port's mixer channels;
//!   a play's gain is the group's live `system.dat` word / 100, so the session
//!   is silent while the installed words are zero (retail slots 2–4 are 0).
//! - **save** — a versioned [`SaveBlob`] carries the `system.dat` blob plus the
//!   port section; the original-save entry admits `system.dat` bytes, and an
//!   original `save.dat` is stored byte-for-byte through
//!   [`save::import_original`](crate::save::import_original), which needs the
//!   client Save mount.
//!
//! [`crate::story::PageScheduler`] drives the script-record state machine
//! (`0x36bd0`–`0x39130`) and evaluates the conditional/computed page-scheduler
//! rows (`schedule::ROWS`), gating the command bar on live `0xC4BDF58` and
//! `0xC4BDF78`. What stays `Open` is named, never silent: unlocated runtime
//! callers (such as the per-screen trigger of the day path) and unimplemented
//! page keys outside `schedule::ROWS`. The examination flow is
//! [`PastureVm::begin_examination`] over [`crate::examination::Examination`],
//! the per-record update at `0x29480` is
//! [`crate::rules::PatientUpdateHook`], and the option menus are the groups
//! [`crate::story::PageScheduler`] captures and answers. The gallery behind
//! title item 2, the commission board's row actions, the network hub's two
//! pages and the skills purchase are wired: their models live in
//! [`crate::gallery`], [`crate::rooms`] and [`crate::game`]. The imported
//! `save.dat` keeps every span the archive does not fix as the named `Open` of
//! [`crate::save::SLOT_SPANS`]. The day-advance trigger lives inside the
//! unrecovered flow, so this module exposes the measured day path instead of
//! inventing a timer or an input binding for it.

use crate::{
    audio::{self, Group},
    data::SystemTable,
    examination::{Examination, ITEM_ROWS},
    game::{
        CommandBar, CommandDispatch, CommissionAction, CommissionScreen, GameScreen, ItemScreen,
        NetworkAction, NetworkScreen, SkillSettlement, SkillsScreen, SKILL_CLOSE_SE_SITE,
    },
    gallery::{GalleryMode, GalleryScreen, VIEWER_ROLL_SITE, VIEWER_VOICE_SITE},
    input::{self, SampledInput},
    rooms::{
        AssignRoom, Assignments, ExecutionRoom, LiveRoom, PersonPool, ShopPurchase, ShopRoom,
    },
    render::{
        FormatArg, NativeDraw, PicTable, Scene, TextStyle, DIALOGUE_COLOR, DIALOGUE_SIZE_PX,
        DIALOGUE_SITE, DIALOGUE_TEXT_BOX, NATIVE_FACE,
    },
    rules::{self, DayChange, GameState, PatientUpdateHook, RecordHook, HUD_DAY_FORMAT},
    save::{self, SaveBlob, Slot},
    settings::{self, Settings, SettingsMode, SettingsOutcome, SettingsUpdate},
    story::{
        choice_rect_for, read_text_by_id, read_text_run, ScriptPage, Story, Style, INTRO_SCENE_RVA,
    },
    text::{self, TextTable},
    title::{DataDirection, DataOutcome, DataPointer, DataScreen, SlotList, TitleItem, TitleScreen},
    vm::{Machine, Tick, TickHooks},
};
use anyhow::{bail, ensure, Context, Result};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{buttons, HostServices, InputFrame},
    state::{ClientId, Color, Rect},
    vm::{VmAdapter, VmYield},
    Error,
};
use serde::Deserialize;
use std::sync::Arc;

/// Adapter factory name and `engine_id` (`docs/native-api/pasture.md`).
pub const ENGINE_ID: &str = "pasture";

/// Logical canvas: the native client extent (`input::CANVAS`, `RECT` at
/// `0x776f0`). The recovered layout is bound to it.
pub const CANVAS: [u32; 2] = [input::CANVAS[0] as u32, input::CANVAS[1] as u32];

/// The `wsprintfW` draw site of the HUD line (`0x24e33`).
const HUD_SITE: u32 = 0x24e33;

/// The HUD box.
///
/// The native window layout is the `fixed-width-wrapping` M row of
/// `docs/native-api/pasture.md` §4.3 and is not measured, so the box is a
/// declared port decision: the line is drawn at the native client origin, one
/// 24 px face height tall, across most of the client width. Nothing else about
/// the window layout is claimed here.
const HUD_BOX: Rect = Rect {
    x: 8,
    y: 8,
    width: 640,
    height: 32,
};
/// Face size of the HUD line, in pixels (same declared box).
const HUD_SIZE_PX: u16 = 24;
/// Straight-alpha white, the D2D brush the native text draw uses.
const HUD_COLOR: Color = Color([255, 255, 255, 255]);

/// Gain arm for a trigger site outside the registered table, in milli-units.
///
/// A play's real gain is its group's `system.dat` word / 100 (see
/// [`trigger_gain`]); a site the profile does not register never plays,
/// because `audio::trigger` rejects it by its RVA before any voice is made, so
/// no submission carries this value.
const DEFAULT_GAIN_MILLI: u16 = 1000;

/// Session configuration, as the launch plan writes it.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Engine ABI profile (`text::PROFILE_ID`). The title archive is selected
    /// from the executable digest at boot, not by configuration.
    pub profile: String,
    /// The native executable inside the game folder (`game.exe`).
    pub executable: String,
    /// Logical canvas; the native client extent.
    pub canvas: [u32; 2],
}

impl Config {
    /// Refuses a configuration this port cannot run, before anything boots.
    ///
    /// The ABI profile fixes the format layer; the executable digest then picks
    /// the title archive, so an unknown digest is a boot refusal rather than a
    /// configuration option.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.profile == text::PROFILE_ID,
            "Pasture profile `{}` is not `{}`: this port reads that ABI profile, and the \
             executable digest selects the title archive at boot",
            self.profile,
            text::PROFILE_ID
        );
        ensure!(
            !self.executable.is_empty()
                && !self.executable.contains(['/', '\\', ':'])
                && !self.executable.contains("..")
                && self.executable.to_ascii_lowercase().ends_with(".exe"),
            "Pasture executable `{}` is not a plain `.exe` file name inside the game folder",
            self.executable
        );
        ensure!(
            self.canvas == CANVAS,
            "Pasture canvas {:?} != the native client extent {CANVAS:?}: the recovered \
             layout is bound to it",
            self.canvas
        );
        Ok(())
    }
}

/// The stage slots one tick runs, over the rules state and the story seam.
#[derive(Debug)]
struct Stage {
    game: GameState<PatientUpdateHook>,
    story: Story,
    sampled: SampledInput,
    /// Set by the session step when a game sub-screen owns the frame.
    ui_owns: bool,
}

impl Stage {
    fn new(system: SystemTable) -> Self {
        Self {
            // The per-record update at `0x29480` is `rules::PatientUpdateHook`:
            // a record that takes the advance path runs the measured gates and
            // draws from the session seed.
            game: GameState::new(system, PatientUpdateHook::default()),
            story: Story::new(story_style()),
            ui_owns: false,
            sampled: SampledInput::default(),
        }
    }

    /// Whether a page, menu or scripted page is waiting for the host's input
    /// edge.
    fn waiting(&self) -> bool {
        self.story.page().is_some()
            || self.story.menu().is_some()
            || self.story.script().is_some()
    }

    /// Swap in a `system.dat` table, keeping the rest of the rules state and
    /// the session-scoped roll stream.
    fn replace_system(&mut self, system: SystemTable) -> Result<()> {
        self.game.replace_system(system);
        Ok(())
    }

    /// Seed the rules roll stream from the host's session-seed service.
    ///
    /// A host without that service is not a boot failure: the pass runs until
    /// a record reaches the random gate, and then the update fails by name
    /// instead of reading a clock.
    fn seed_rules(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if let Err(error) = self.game.hook_mut().seed(host, client) {
            log::debug!("pasture session seed unavailable at boot: {error:#}");
        }
        Ok(())
    }
}

impl TickHooks for Stage {
    fn poll_input(&mut self, input: &SampledInput) -> Result<()> {
        self.sampled = *input;
        if self.ui_owns {
            // A game sub-screen owns the frame; the native script loop is
            // suspended while one is open.
            return Ok(());
        }
        // The native wait ends on the click the screen tests: a menu answer is
        // the `PtInRect` hit (`0x25bad`), a shown page is any left press. A
        // press outside the menu rectangles consumes nothing, and a press the
        // pointer never carried inside the canvas is not polled at all
        // (`input::InputMap` reports no edges there).
        let edge = input.pressed & buttons::MOUSE_LEFT != 0;
        // The scripted page's confirmation mask (0x38f47-0x38f69): the left
        // press byte (0x4a3ff1) or the Ctrl key-up bytes (0x4a3d8a/8b). The
        // Ctrl release completes the reveal without advancing (0x38f21-
        // 0x38f3f), and a confirm before the reveal completes consumes nothing
        // (the reveal check at 0x38f05 gates the mask). One confirm advances
        // one line; crossing the page boundary runs the page scheduler
        // 0x315a0 on the current page base, which either loads the row's next
        // page or records the row's effect and closes the page.
        let ctrl_released = input.released & buttons::CTRL != 0;
        // A waiting choice group takes the delivery frame's D-pad and ENTER
        // before the line confirm: UP/DOWN move the 1-based hover the native
        // hit loop stores (`obj+0x8c`, 0x38881) and ENTER runs the measured
        // per-page answer arm (0x438a0c/0x438a31/0x438a5a for the tutorial
        // page).
        if self.story.current_choice().is_some() {
            self.story.sched_state_mut().sync_from_records(
                self.game.day().day(),
                self.game.week(),
                self.game.records(),
            );
            if let Some(option) = self
                .story
                .choice_at(input.pointer[0], input.pointer[1])
            {
                // The native hit loop stores the 1-based hover from the
                // pointer; a left press then runs the option's arm.
                self.story.select_choice(option);
                if edge {
                    self.story.answer_choice()?;
                    self.story
                        .sched_state()
                        .sync_to_records(self.game.records_mut());
                    return Ok(());
                }
            }
            if input.pressed & buttons::UP != 0 {
                self.story.move_choice(-1);
            }
            if input.pressed & buttons::DOWN != 0 {
                self.story.move_choice(1);
            }
            if input.pressed & buttons::ENTER != 0 {
                self.story.answer_choice()?;
                self.story
                    .sched_state()
                    .sync_to_records(self.game.records_mut());
            }
            return Ok(());
        }
        if self.story.script().is_some() {
            if ctrl_released {
                // The Ctrl key-up is in the native confirm mask itself
                // (0x38f47 reads 0x4a3d8a/8b): an incomplete reveal is filled
                // and consumed (0x38f21-0x38f3f), a fully revealed line is
                // confirmed and advances.
                if self.story.fill_line() {
                    return Ok(());
                }
                self.story.sched_state_mut().sync_from_records(
                    self.game.day().day(),
                    self.game.week(),
                    self.game.records(),
                );
                self.story.confirm_line()?;
                self.story
                    .sched_state()
                    .sync_to_records(self.game.records_mut());
                return Ok(());
            }
            if edge {
                self.story.sched_state_mut().sync_from_records(
                    self.game.day().day(),
                    self.game.week(),
                    self.game.records(),
                );
                self.story.confirm_line()?;
                self.story
                    .sched_state()
                    .sync_to_records(self.game.records_mut());
                return Ok(());
            }
        }
        let menu = self.story.menu().is_some();
        let answered = menu
            && self
                .story
                .menu()
                .is_some_and(|menu| menu.hit(input.pointer[0], input.pointer[1]).is_some());
        if edge && (answered || (!menu && self.story.page().is_some())) {
            self.story.resume(true);
        }
        Ok(())
    }

    /// One admitted tick runs one measured record pass (`rules`) after polling
    /// the session seed the update draws from.
    fn advance_rules(&mut self, tick: &Tick) -> Result<()> {
        self.game.hook_mut().ready()?;
        TickHooks::advance_rules(&mut self.game, tick)
    }

    /// The story body's per-tick call: the game-mode frame at `0x3b161`
    /// calls `0x436bd0` once per tick while the script state is 0/1, and the
    /// body's line loop adds one revealed unit per call (`0x38f07`). The port
    /// reproduces that ramp; the confirm edge itself is polled earlier in the
    /// same tick.
    fn advance_story(&mut self, _tick: &Tick) -> Result<()> {
        self.story.tick_line();
        // A closed page queues the measured next scene step (the start
        // controller's event page 0x4088f6 or the rest screen's first page
        // 0x41745c); it opens on the tick after the page ended.
        self.story.sched_state_mut().sync_from_records(
            self.game.day().day(),
            self.game.week(),
            self.game.records(),
        );
        self.story.advance_scene()?;
        self.story
            .sched_state()
            .sync_to_records(self.game.records_mut());
        Ok(())
    }

    /// The port section: the day counter, the pass count and the record block.
    fn snapshot(&self) -> Vec<u8> {
        self.game.port_bytes()
    }

    /// Restores the rules section. The presented page or menu is not part of
    /// it: a page's formatted values are call-site arguments that the snapshot
    /// does not carry, so a restored session presents nothing until the scene
    /// flow presents again. The input latch is dropped for the same reason a
    /// press is a host fact, not state.
    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        self.game.restore_port(bytes)?;
        self.story = Story::new(story_style());
        self.story.sched_state_mut().sync_from_records(
            self.game.day().day(),
            self.game.week(),
            self.game.records(),
        );
        self.sampled = SampledInput::default();
        Ok(())
    }
}

/// The story presentation style: the native face at the HUD box.
fn story_style() -> Style {
    Style {
        font: NATIVE_FACE.to_owned(),
        size_px: HUD_SIZE_PX,
        bounds: HUD_BOX,
        color: HUD_COLOR,
    }
}

/// The native screen mode (`0xc4bc2ec`): 0 boot, 1 title, 2 game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Boot (`0x40ed0`, mode 0): the logo fade; the mode's terminal store at
    /// `0x41341` switches it to the title.
    Boot,
    /// Title (`0x44290`, mode 1): the title frame, its menu and the DATA list.
    Title,
    /// Game (`0x42db80`, mode 2): the `DAY   %d` HUD over the live rules state.
    Game,
}

impl Screen {
    /// The word the native mode global holds.
    pub const fn native(self) -> u32 {
        match self {
            Screen::Boot => 0,
            Screen::Title => 1,
            Screen::Game => 2,
        }
    }

    /// The mode's name, for diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            Screen::Boot => "boot",
            Screen::Title => "title",
            Screen::Game => "game",
        }
    }
}

/// The screen machine over the title object, the game screen state and the
/// DATA screen.
///
/// The native mode is the word at `0xc4bc2ec`; the title object (`0xc4cf5a0`)
/// carries the 1-based selection, the script/game object (`0xc4bdf58`) the
/// game screen state (`+4`) and the command-bar hover (`+0x30`), and the DATA
/// object (`0xc4bde84`) the open screen and its direction. This type keeps the
/// same facts and the terminal halt flag, and it performs no host work itself:
/// the adapter routes its returned items through `HostServices`.
#[derive(Clone, Debug)]
pub struct Screens {
    screen: Screen,
    title: TitleScreen,
    game: GameScreen,
    bar: CommandBar,
    data: Option<DataScreen>,
    settings: Option<Settings>,
    item: Option<ItemScreen>,
    commission: Option<CommissionScreen>,
    network: Option<NetworkScreen>,
    skills: Option<SkillsScreen>,
    gallery: Option<GalleryScreen>,
    /// The five-screen examination (`0xb`, [`Examination`]).
    examination: Option<Examination>,
    /// The twelve person records the assignment scan walks (`0xc4bce2c`,
    /// `0xc4bc60c`). Save data: the reader seeds it, a fresh session lists
    /// nobody.
    persons: PersonPool,
    /// The per-commission assignment (`0xc4bc48c`), written by the
    /// destination-3 confirm and read by the commission-7 readiness predicate.
    assignments: Assignments,
    /// The person picker behind commission ids 1..=5.
    assign: Option<AssignRoom>,
    /// The timed execution behind commission 7 (screen state `0xa`).
    execution: Option<ExecutionRoom>,
    /// Network sub-page 1, the shop.
    shop: Option<ShopRoom>,
    /// Network sub-page 2, the live grid.
    live: Option<LiveRoom>,
    /// Native campaign command-bar gate `0xc4bdf78` (`1` active on game entry, `0` in boot/title).
    bar_gate: u32,
    halted: bool,
}

impl Default for Screens {
    fn default() -> Self {
        Self::new()
    }
}

impl Screens {
    /// Boot state: mode 0, nothing selected, no screen open.
    pub const fn new() -> Self {
        Self {
            screen: Screen::Boot,
            title: TitleScreen::new(),
            game: GameScreen::Map,
            bar: CommandBar::new(),
            data: None,
            settings: None,
            item: None,
            commission: None,
            network: None,
            skills: None,
            gallery: None,
            examination: None,
            persons: PersonPool::new(),
            assignments: Assignments::new(),
            assign: None,
            execution: None,
            shop: None,
            live: None,
            bar_gate: 0,
            halted: false,
        }
    }

    /// The current mode.
    pub const fn screen(&self) -> Screen {
        self.screen
    }

    /// The title object.
    pub const fn title(&self) -> &TitleScreen {
        &self.title
    }

    /// Whether a game sub-screen owns the frame (`0x42a3aa` screen states):
    /// the native script loop is suspended while one is open, so pointer
    /// edges reach that screen only - never the dialogue behind it.
    pub fn subscreen_open(&self) -> bool {
        self.data().is_some()
            || self.settings().is_some()
            || self.item().is_some()
            || self.commission().is_some()
            || self.network().is_some()
            || self.skills().is_some()
            || self.gallery().is_some()
            || self.examination().is_some()
            || self.assign().is_some()
            || self.execution().is_some()
            || self.shop().is_some()
            || self.live().is_some()
    }

    /// The open DATA screen, if any.
    pub fn data(&self) -> Option<&DataScreen> {
        self.data.as_ref()
    }

    /// The open DATA screen, for mutation.
    pub fn data_mut(&mut self) -> Option<&mut DataScreen> {
        self.data.as_mut()
    }

    /// The open settings screen, if any.
    pub fn settings(&self) -> Option<&Settings> {
        self.settings.as_ref()
    }

    /// The open settings screen, for mutation.
    pub fn settings_mut(&mut self) -> Option<&mut Settings> {
        self.settings.as_mut()
    }

    /// The open item box, if any.
    pub fn item(&self) -> Option<&ItemScreen> {
        self.item.as_ref()
    }

    /// The open item box, for mutation.
    pub fn item_mut(&mut self) -> Option<&mut ItemScreen> {
        self.item.as_mut()
    }

    /// The open commission board, if any.
    pub fn commission(&self) -> Option<&CommissionScreen> {
        self.commission.as_ref()
    }

    /// The open commission board, for mutation.
    pub fn commission_mut(&mut self) -> Option<&mut CommissionScreen> {
        self.commission.as_mut()
    }

    /// The open network hub, if any.
    pub fn network(&self) -> Option<&NetworkScreen> {
        self.network.as_ref()
    }

    /// The open network hub, for mutation.
    pub fn network_mut(&mut self) -> Option<&mut NetworkScreen> {
        self.network.as_mut()
    }

    /// The open skills page, if any.
    pub fn skills(&self) -> Option<&SkillsScreen> {
        self.skills.as_ref()
    }

    /// The open skills page, for mutation.
    pub fn skills_mut(&mut self) -> Option<&mut SkillsScreen> {
        self.skills.as_mut()
    }

    /// The open gallery behind title item 2, if any.
    pub fn gallery(&self) -> Option<&GalleryScreen> {
        self.gallery.as_ref()
    }

    /// The open gallery, for mutation.
    pub fn gallery_mut(&mut self) -> Option<&mut GalleryScreen> {
        self.gallery.as_mut()
    }

    /// The open examination, if any.
    pub fn examination(&self) -> Option<&Examination> {
        self.examination.as_ref()
    }

    /// The open examination, for mutation.
    pub fn examination_mut(&mut self) -> Option<&mut Examination> {
        self.examination.as_mut()
    }

    /// Open the examination and store game screen state `0xb` (`0xc4bcf38`).
    pub fn open_examination(&mut self, examination: Examination) {
        self.game = GameScreen::Examination;
        self.examination = Some(examination);
    }

    /// Leave the examination, store game screen state 0 and clear the bar
    /// hover. No record is written here; only [`Examination::finish`] writes.
    pub fn close_examination(&mut self) -> bool {
        let open = self.examination.take().is_some();
        self.game = GameScreen::Map;
        self.bar.clear();
        open
    }

    /// The twelve person records the assignment scan reads.
    pub fn persons(&self) -> &PersonPool {
        &self.persons
    }

    /// The person records, the seam the save reader seeds.
    pub fn persons_mut(&mut self) -> &mut PersonPool {
        &mut self.persons
    }

    /// The per-commission assignment table.
    pub fn assignments(&self) -> &Assignments {
        &self.assignments
    }

    /// The assignment table, for mutation.
    pub fn assignments_mut(&mut self) -> &mut Assignments {
        &mut self.assignments
    }

    /// The open person picker, if any.
    pub fn assign(&self) -> Option<&AssignRoom> {
        self.assign.as_ref()
    }

    /// The open person picker, for mutation.
    pub fn assign_mut(&mut self) -> Option<&mut AssignRoom> {
        self.assign.as_mut()
    }

    /// The open execution, if any.
    pub fn execution(&self) -> Option<&ExecutionRoom> {
        self.execution.as_ref()
    }

    /// The open execution, for mutation.
    pub fn execution_mut(&mut self) -> Option<&mut ExecutionRoom> {
        self.execution.as_mut()
    }

    /// The open network shop, if any.
    pub fn shop(&self) -> Option<&ShopRoom> {
        self.shop.as_ref()
    }

    /// The open network shop, for mutation.
    pub fn shop_mut(&mut self) -> Option<&mut ShopRoom> {
        self.shop.as_mut()
    }

    /// The open live grid, if any.
    pub fn live(&self) -> Option<&LiveRoom> {
        self.live.as_ref()
    }

    /// The open live grid, for mutation.
    pub fn live_mut(&mut self) -> Option<&mut LiveRoom> {
        self.live.as_mut()
    }

    /// The game screen-state word (`0xc4bdf5c`).
    pub const fn game_screen(&self) -> GameScreen {
        self.game
    }

    /// The scheduler row's game screen-state store (`0xc4bdf5c`).
    ///
    /// The measured rows store `0` (the map screen); another word has no
    /// measured scheduler writer (the DATA/settings words are stored by their
    /// own paths, `0x42b50a` dispatch) and fails by name instead of guessing a
    /// screen.
    pub fn store_game_screen(&mut self, word: u32) -> Result<()> {
        match word {
            0 => {
                self.game = GameScreen::Map;
                Ok(())
            }
            other => bail!(
                "the page scheduler stored game screen state {other:#x}: the measured rows \
                 store 0 (map) and 0x42b50a dispatches 4/5/0x14/0x15 through their own paths"
            ),
        }
    }

    /// Live campaign command-bar gate word `0xc4bdf78` (`1` active, `0` inactive).
    pub const fn bar_gate(&self) -> u32 {
        self.bar_gate
    }

    /// Update the live campaign command-bar gate word `0xc4bdf78`.
    pub fn set_bar_gate(&mut self, value: u32) {
        self.bar_gate = value;
    }

    /// The native command-bar gate `0xc4bdf78 == 1 && 0xc4bdf58 == 0`
    /// (draw body `0x42e230`/`0x42e23d`/`0x42e244`).
    ///
    /// The campaign word `0xc4bdf78` is set to `1` by the new-game/continue stores
    /// (`0x83bb`, `0x85b2`) and updated by boundary rows; the script-state word
    /// `0xc4bdf58` is `1` while the page loader `0x431120` holds a scripted page,
    /// `0` after the page scheduler `0x315a0` clears it, or explicit `2`/`4`/`5`
    /// stored by a scheduler row.
    pub const fn command_bar_gate(&self, script_state: u32) -> bool {
        matches!(self.screen, Screen::Game) && self.bar_gate == 1 && script_state == 0
    }

    /// The command-bar object (`0xc4bdf88` hover).
    pub const fn bar(&self) -> &CommandBar {
        &self.bar
    }

    /// The command-bar object, for the hover update.
    pub fn bar_mut(&mut self) -> &mut CommandBar {
        &mut self.bar
    }

    /// Whether the exit item has halted the session.
    pub const fn halted(&self) -> bool {
        self.halted
    }

    /// The boot mode's terminal store: `mov dword ptr [0xc4bc2ec], 1` at
    /// `0x41341`, followed by clearing the title object with `0x407190`
    /// (`0x4134b`). The controller's destination-0 switch reaches the same
    /// state after its fade (`0x40818f`–`0x408206`), which is the in-game
    /// return-to-title path (design 08.19); both leave the DATA, settings,
    /// commission, network and skills screens.
    pub fn enter_title(&mut self) {
        self.screen = Screen::Title;
        self.bar_gate = 0;
        self.title.clear();
        self.data = None;
        self.settings = None;
        self.commission = None;
        self.network = None;
        self.skills = None;
        self.gallery = None;
        self.examination = None;
        self.assign = None;
        self.execution = None;
        self.shop = None;
        self.live = None;
    }

    /// The game stores (`0x408381`, `0x408578`): enter the game with the map
    /// screen (`0xc4bdf5c = 0`), set the command-bar gate word (`0xc4bdf78 = 1`),
    /// and leave the sub-screens closed.
    pub fn enter_game(&mut self) {
        self.screen = Screen::Game;
        self.game = GameScreen::Map;
        self.bar_gate = 1;
        self.bar.clear();
        self.data = None;
        self.settings = None;
        self.commission = None;
        self.network = None;
        self.skills = None;
        self.gallery = None;
        self.examination = None;
        self.assign = None;
        self.execution = None;
        self.shop = None;
        self.live = None;
    }

    /// The exit item (`0x4440fe`: `exit(0)`).
    pub fn halt(&mut self) {
        self.halted = true;
    }

    /// Hover and click routing of the title menu (`0x43f30`–`0x4440dc`).
    ///
    /// Hover stores the 1-based selection even without a press; a click on an
    /// item returns it for the adapter to carry out. Only the title mode runs
    /// the menu (`0x408142` calls the update from the controller's title
    /// branch); while the DATA list is open the title menu is not updated
    /// either (`0x43f05` branches to the DATA input), so both report nothing.
    pub fn title_pointer(&mut self, pointer: [i32; 2], pressed: bool) -> Result<Option<TitleItem>> {
        if self.screen != Screen::Title || self.data.is_some() || self.gallery.is_some() {
            return Ok(None);
        }
        self.title.hover(pointer[0], pointer[1]);
        if pressed {
            self.title.click(pointer[0], pointer[1])
        } else {
            Ok(None)
        }
    }

    /// The title menu's D-pad move (port binding; the native menu is
    /// pointer-only, `input::DELIVERY_KEYS`).
    ///
    /// The key writes the same selection word the hover arm stores
    /// (`0xc4cf5a0`), so no second cursor exists. It is applied after the hover
    /// of the same tick: a pointer resting on a bar re-stores its own bar on the
    /// next frame, which is the native hover arm's precedence. The DATA and
    /// settings screens keep the menu unupdated (`0x43f05`), so both report
    /// nothing here as well.
    pub fn title_navigate(&mut self, pressed: u64) {
        if self.screen != Screen::Title
            || self.data.is_some()
            || self.settings.is_some()
            || self.gallery.is_some()
        {
            return;
        }
        let forward = pressed & (buttons::DOWN | buttons::RIGHT) != 0;
        let backward = pressed & (buttons::UP | buttons::LEFT) != 0;
        self.title.navigate(i32::from(forward) - i32::from(backward));
    }

    /// Item 1 (`0x444004`–`0x444076`): open the DATA screen in load mode
    /// (`0xc4bde84 = 1`) with every screen state cleared. The title object's
    /// selection is left as it is; the return button clears it
    /// (`0x444256`).
    pub fn open_data(&mut self, data: DataScreen) {
        self.data = Some(data);
    }

    /// The game entry (`0x42a2b8`): open the DATA screen in save mode
    /// (`0xc4bde84 = 0`) and store screen state `0x14` (`0xc4bdf5c`).
    pub fn open_game_data(&mut self, data: DataScreen) {
        self.game = GameScreen::Data;
        self.data = Some(data);
    }

    /// The settings entries (`0x42a3aa` for the game, `0x444095` for the title
    /// menu state 4): open the settings screen on the live words.
    pub fn open_settings(&mut self, settings: Settings) {
        self.settings = Some(settings);
    }

    /// The settings close path (`0x2f67b`/`0x2f726`/`0x2f707`): leave the
    /// screen. In the game the native stores screen state 0 and clears the bar
    /// hover; on the title side it clears the title object (menu state back to
    /// the menu).
    pub fn close_settings(&mut self) -> bool {
        let open = self.settings.take().is_some();
        if self.screen == Screen::Game {
            self.game = GameScreen::Map;
            self.bar.clear();
        } else {
            self.title.clear();
        }
        open
    }

    /// The item-box entry (`0x42a1d1`): store screen state 5 and open the box.
    /// The native entry also clears the two hover words (`0x42a1d8`), which
    /// [`ItemScreen::new`] starts with.
    pub fn open_item(&mut self, item: ItemScreen) {
        self.game = GameScreen::Item;
        self.item = Some(item);
    }

    /// The item-box close path (`0x41551c`/`0x415526`): leave the screen, store
    /// game screen state 0 and clear the bar hover.
    pub fn close_item(&mut self) -> bool {
        let open = self.item.take().is_some();
        self.game = GameScreen::Map;
        self.bar.clear();
        open
    }

    /// The commission entry (`0x42a19f`): store screen state 4 and open the
    /// board. The same arm clears the two hover words the board reads
    /// (`0xc4bde78` row hover, `0xc4bde80` close hover), which
    /// [`CommissionScreen::new`] starts with; it also clears `0xc4bde7c` and
    /// the slot-0 alert badge (`0xc4bc3a0` + 4 * slot), neither of which the
    /// port models.
    pub fn open_commission(&mut self, commission: CommissionScreen) {
        self.game = GameScreen::Commission;
        self.commission = Some(commission);
    }

    /// The commission close paths (`0x41a6fe`/`0x41a708`): leave the board,
    /// store game screen state 0 and clear the bar hover.
    pub fn close_commission(&mut self) -> bool {
        let open = self.commission.take().is_some();
        self.game = GameScreen::Map;
        self.bar.clear();
        open
    }

    /// The network entry (`0x42a22c`): store screen state 6 and open the hub.
    /// The same arm clears the hover, the sub-page word and the close hover
    /// (`0xc4bde6c`, `0xc4bde70`, `0xc4bde74`), which [`NetworkScreen::new`]
    /// starts with.
    pub fn open_network(&mut self, network: NetworkScreen) {
        self.game = GameScreen::Network;
        self.network = Some(network);
    }

    /// The network close path (`0x41948d`–`0x41949c`): leave the hub, store
    /// game screen state 0 and clear the bar hover.
    pub fn close_network(&mut self) -> bool {
        let open = self.network.take().is_some();
        self.game = GameScreen::Map;
        self.bar.clear();
        open
    }

    /// The skills entry (`0x42a266`): store screen state 7 and open the page.
    /// The same arm clears the icon hover and the close hover (`0xc4bdf34`,
    /// `0xc4bdf38`) and the slot-3 alert badge (`0xc4bc3a0` + 12), which
    /// [`SkillsScreen::new`] starts with.
    pub fn open_skills(&mut self, skills: SkillsScreen) {
        self.game = GameScreen::Skills;
        self.skills = Some(skills);
    }

    /// The skills close path (`0x41f8ea`–`0x41f8f4`): leave the page, store
    /// game screen state 0 and clear the bar hover.
    pub fn close_skills(&mut self) -> bool {
        let open = self.skills.take().is_some();
        self.game = GameScreen::Map;
        self.bar.clear();
        open
    }

    /// Title item 2 (`0x444078`: controller destination 1, target 2; the
    /// controller's target-2 branch `0x82d6` initialises the gallery object and
    /// stores title sub-state 3). The title menu stops updating while the
    /// gallery owns the frame.
    pub fn open_gallery(&mut self, gallery: GalleryScreen) {
        self.gallery = Some(gallery);
    }

    /// The gallery's menu close path: back to the title menu. The viewer's own
    /// close returns to the menu inside [`GalleryScreen::update`], not here.
    pub fn close_gallery(&mut self) -> bool {
        let open = self.gallery.take().is_some();
        self.title.clear();
        open
    }

    /// The assignment entry (`0x41a41f`–`0x41a52d`): the destination-3 arm
    /// opens the picker over the free-person scan. The commission board stays
    /// behind it.
    pub fn open_assign(&mut self, assign: AssignRoom) {
        self.assign = Some(assign);
    }

    /// The assignment close path: back to the commission board.
    pub fn close_assign(&mut self) -> bool {
        self.assign.take().is_some()
    }

    /// The execution entry (screen state `0xa`, `0x9d30`): the board leaves
    /// and the timed execution owns the frame.
    pub fn open_execution(&mut self, execution: ExecutionRoom) {
        self.game = GameScreen::Execution;
        self.execution = Some(execution);
    }

    /// The execution's terminal store (`0x9f9e`): leave for the map and clear
    /// the bar hover.
    pub fn close_execution(&mut self) -> bool {
        let open = self.execution.take().is_some();
        self.game = GameScreen::Map;
        self.bar.clear();
        open
    }

    /// Network cell 1 (`0x4192c4` stores sub-page 1 and opens the shop body
    /// `0x41b290`). The hub stays behind the page with its stored sub-page,
    /// which is why its own update returns early (`0x4191f6`).
    pub fn open_shop(&mut self, shop: ShopRoom) {
        self.shop = Some(shop);
    }

    /// The shop's close path (`0x16904`): clear the hub's sub-page and return
    /// to the hub.
    pub fn close_shop(&mut self) -> bool {
        let open = self.shop.take().is_some();
        if open {
            if let Some(network) = self.network.as_mut() {
                network.clear_subpage();
            }
        }
        open
    }

    /// Network cell 2 (`0x419370` stores sub-page 2 and opens the live body
    /// `0x416380`).
    pub fn open_live(&mut self, live: LiveRoom) {
        self.live = Some(live);
    }

    /// The live page's close path (`0x1ba6e`): clear the hub's sub-page and
    /// return to the hub.
    pub fn close_live(&mut self) -> bool {
        let open = self.live.take().is_some();
        if open {
            if let Some(network) = self.network.as_mut() {
                network.clear_subpage();
            }
        }
        open
    }

    /// The DATA screen's close path (`0x424232`/`0x42424d`): leave the screen,
    /// store game screen state 0 and clear the bar hover. The title object is
    /// cleared by the title arm's caller (`0x424232`).
    pub fn close_data(&mut self) -> bool {
        let open = self.data.take().is_some();
        self.game = GameScreen::Map;
        self.bar.clear();
        self.title.clear();
        open
    }
}

/// One booted session.
#[derive(Debug)]
struct Session {
    machine: Machine<Stage>,
    /// The pool rebuilt from the user's executable; ids are segment RVAs.
    text: TextTable,
    /// The executable bytes the pool and the `.data` script records are read
    /// from, kept so a campaign start rebuilds its page from the same bytes and
    /// a scheduler row's `NextPage` reopens its page from them as well.
    image: Arc<[u8]>,
    scene: Scene,
    /// The screen mode and the title/DATA screens (`0xc4bc2ec`).
    screens: Screens,
    /// Title archive the executable digest selected (`text::title_archive`).
    title: &'static str,
    /// SHA-256 of the executable this session booted from.
    digest: String,
    /// `pic\*.tad` literals the executable stores.
    pictures: usize,
}

/// The Pasture adapter.
#[derive(Debug)]
pub struct PastureVm {
    client: ClientId,
    config: Config,
    session: Option<Session>,
    /// Validated `system.dat` bytes an import staged before boot.
    pending_system: Option<SystemTable>,
    error: Option<String>,
}

impl PastureVm {
    /// A session that has not booted yet; nothing is read until the first
    /// admitted step, because a factory call has no host.
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            client,
            config,
            session: None,
            pending_system: None,
            error: None,
        })
    }

    /// Reads the installation through the client's asset mount and boots.
    ///
    /// Identity first: the executable digest selects the title archive whose
    /// pool, `pic\*.tad` table and RVAs this port implements, so a build
    /// outside [`text::TITLE_ARCHIVES`] fails by name before any of its bytes
    /// are read as a table. The session then speaks the selected archive's
    /// rules; nothing is run under another archive's offsets.
    fn boot(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let executable = VfsPath::new(Mount::Asset, &self.config.executable)
            .with_context(|| format!("Pasture executable {:?}", self.config.executable))?;
        // The scheduler's `NextPage` dispatch reopens a page from the same
        // bytes the boot read, so the image is shared rather than copied.
        let image: Arc<[u8]> = host
            .read(self.client, &executable)
            .with_context(|| format!("read {}", self.config.executable))?
            .into();
        let digest = text::exe_sha256(&image);
        let title = text::title_archive(&digest)?;
        let table = text::scan_pool(&image).context("rebuild the text pool")?;
        let pics = PicTable::scan(&image).context("scan the pic\\*.tad table")?;
        let pictures = pics.entries().len();
        let system = match self.pending_system.take() {
            Some(staged) => staged,
            None => {
                let path = VfsPath::new(Mount::Asset, "system/system.dat")?;
                let blob = host.read(self.client, &path).context("read system/system.dat")?;
                SystemTable::parse(&blob)?
            }
        };
        // The session starts with the three native groups silent: the shared
        // mixer carries no voice until a trigger site plays one.
        for group in Group::ALL {
            audio::stop(host, self.client, group)?;
        }
        let mut stage = Stage::new(system);
        stage.seed_rules(host, self.client)?;
        self.session = Some(Session {
            machine: Machine::new(stage),
            text: table,
            image,
            scene: Scene::new(self.client, pics),
            // Boot starts in the native boot mode; the first admitted tick
            // reaches the title (`0x41341`).
            screens: Screens::new(),
            title,
            digest,
            pictures,
        });
        Ok(())
    }

    /// One native tick: input poll, rules, story, then the frame the current
    /// screen mode draws.
    ///
    /// The mode machine is the native `0xc4bc2ec` dispatch (`0x25b20`):
    /// mode 0 runs the boot update and its terminal store switches to the
    /// title (`0x41341`); mode 1 draws the title frame (`0x44290`) or, with the
    /// DATA list open, its background and the list routing; mode 2 draws the
    /// `DAY   %d` HUD. A session halted by the title's exit item keeps yielding
    /// [`VmYield::Halted`] without advancing.
    fn step_inner(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        if self.session.is_none() {
            self.boot(host)?;
        }
        let session = self
            .session
            .as_mut()
            .expect("a session that just booted is present");
        let Session {
            machine,
            scene,
            screens,
            text,
            image,
            ..
        } = session;
        if screens.halted() {
            return Ok(VmYield::Halted);
        }
        if budget == 0 {
            return Ok(VmYield::BudgetExhausted);
        }
        // Input priority: the game's command bar, the shared DATA screen and
        // the settings screen run before the dialogue advance, so a click that
        // hits their rectangles does not also consume a script line (design
        // 08.16 section 4).
        let mut input = input;
        match screens.screen() {
            Screen::Game => route_game_ui(host, self.client, machine, screens, &mut input)?,
            Screen::Title if screens.gallery().is_some() => {
                route_title_gallery(host, self.client, machine, screens, &mut input)?
            }
            Screen::Title if screens.settings().is_some() => {
                route_title_settings(host, self.client, machine, screens, &mut input)?
            }
            Screen::Title if screens.data().is_some() => {
                route_title_data(host, self.client, machine, screens, &mut input)?
            }
            _ => {}
        }
        machine.hooks_mut().ui_owns = screens.subscreen_open();
        let outcome = machine.step(host, input, budget)?;
        if outcome == VmYield::BudgetExhausted {
            return Ok(outcome);
        }
        // The examination's test-page ramp runs once per admitted tick; the
        // native gate 0xc4bc320 > 5 picks the 4% step (0x40d061-0x40d084).
        if screens.examination().is_some() {
            let fast = machine.hooks().game.day().day() > 5;
            let update = screens
                .examination_mut()
                .expect("the examination is open")
                .tick(fast);
            if let Some(site) = update.se_site {
                play_exam_site(
                    host,
                    self.client,
                    machine.hooks().game.system(),
                    site,
                    update.se_index,
                )?;
            }
        }
        // A page-boundary dispatch records its scheduler row's effect on the
        // story; the adapter applies it right after the tick, exactly where the
        // native boundary call runs the scheduler and writes the same globals.
        apply_story_effect(host, self.client, machine, screens)?;
        let sampled = machine.hooks().sampled;
        let pressed = sampled.pressed & buttons::MOUSE_LEFT != 0;
        match screens.screen() {
            // Mode 0's terminal store; the title frame starts next tick.
            Screen::Boot => screens.enter_title(),
            Screen::Title => {
                if screens.data().is_some()
                    || screens.settings().is_some()
                    || screens.gallery().is_some()
                {
                    // The DATA and settings screens' input ran before the tick;
                    // a present screen owns the frame and the title menu is not
                    // updated (`0x43f05` branches to the screen input).
                } else {
                    let clicked = screens.title_pointer(sampled.pointer, pressed)?;
                    // The D-pad moves the selection after the hover arm, so the
                    // press is a move on the frame it arrives.
                    screens.title_navigate(sampled.pressed);
                    if let Some(item) = clicked {
                        match item {
                            // Item 0 goes through the controller `0x408100`
                            // (state 2 / target 1 / destination 0): an empty
                            // autosave record starts a campaign, an occupied one
                            // resumes it.
                            TitleItem::Start => {
                                start_or_continue(host, self.client, machine, screens, &*image)?;
                            }
                            // Item 1: the DATA screen in load mode (`0xc4bde84 = 1`).
                            TitleItem::Data => {
                                let list = SlotList::scan(host, self.client)?;
                                screens.open_data(DataScreen::new(list, DataDirection::Load));
                            }
                            // Item 2: controller destination 2 (`0x4082d6`
                            // stores `0xc4bc2e4 = 2`); the controller's
                            // target-2 branch initialises the gallery object
                            // and the title sub-state runs its menu.
                            TitleItem::Gallery => {
                                screens.open_gallery(GalleryScreen::new());
                            }
                            // Item 3: menu state 4 (`0x444095`) opens the settings
                            // screen on the live `system.dat` words (design 08.19).
                            // The entry applies no gain: the native stores the
                            // words and every voice creation reads them
                            // (`0x406fd0`), so there is no audio channel to touch
                            // here.
                            TitleItem::Settings => {
                                let settings =
                                    Settings::from_table(machine.hooks().game.system())?;
                                screens.open_settings(settings);
                            }
                            // Item 4: `exit(0)` (`0x4440fe`).
                            TitleItem::Quit => screens.halt(),
                        }
                    }
                }
            }
            Screen::Game => {}
        }
        if screens.halted() {
            return Ok(VmYield::Halted);
        }
        match screens.screen() {
            Screen::Boot => unreachable!("the boot mode switched to the title above"),
            Screen::Title => {
                if screens.gallery().is_some() {
                    // Title sub-state 3 (`0xc4cf5a4`): the gallery owns the
                    // frame over the title art.
                    screens.title().draw_background(scene, host)?;
                    if let Some(gallery) = screens.gallery() {
                        gallery.draw(scene, host, text, &**image)?;
                    }
                } else if screens.settings().is_some() {
                    screens.title().draw_background(scene, host)?;
                    if let Some(settings) = screens.settings() {
                        settings.draw(scene, host, SettingsMode::Title, text, &**image)?;
                    }
                } else if screens.data().is_some() {
                    // The DATA screen's containers (sys/ward/item art) are the
                    // known difference of this leaf; the title art stays
                    // behind the rows.
                    screens.title().draw_background(scene, host)?;
                    if let Some(data) = screens.data() {
                        data.draw(scene, host, text)?;
                    }
                } else {
                    screens.title().draw(scene, host)?;
                }
                scene.finish(host)?;
            }
            Screen::Game => draw_hud(machine.hooks(), screens, text, &**image, scene, host)?,
        }
        if machine.hooks().waiting() {
            return Ok(VmYield::WaitForInput);
        }
        Ok(outcome)
    }

    /// One native day advance (`0x27b17`) with the autosave the deadline at
    /// `0x27cfb` guards.
    ///
    /// The measured day path is exposed directly rather than behind an invented
    /// timer or input binding; the autosave slot it writes is the ordinary
    /// `SaveBlob`. The hook sees the live week word before the day body clears
    /// it (`rules::GameState::advance_day`).
    pub fn begin_day(&mut self, host: &mut dyn HostServices) -> Result<DayChange> {
        if self.session.is_none() {
            self.boot(host)?;
        }
        let session = self
            .session
            .as_mut()
            .expect("a session that just booted is present");
        ensure!(
            session.screens.screen() == Screen::Game,
            "Pasture day path 0x27b17 runs in game mode (0xc4bc2ec = 2); the screen \
             is {} ({})",
            session.screens.screen().name(),
            session.screens.screen().native()
        );
        let (change, _slot) = session
            .machine
            .hooks_mut()
            .game
            .advance_day(host, self.client)?;
        Ok(change)
    }

    /// Start the per-patient examination (`0xb`, update `0xc060`).
    ///
    /// The native entry is the controller's `0xb` arm (`0xe2e0`); the screen
    /// then runs [`Examination`] on the session's roll stream. The day's item
    /// availability (`0xC4BC3E0`..`0xC4BC3EC`) and patient list (`0x40bfc0`)
    /// are written by the day/ward flow, which is not recovered, so the caller
    /// supplies the same two facts rather than this method inventing them. The
    /// flow draws only from the session seed; a host without one fails here by
    /// name.
    pub fn begin_examination(
        &mut self,
        host: &mut dyn HostServices,
        available: [bool; ITEM_ROWS],
        patients: Vec<usize>,
    ) -> Result<()> {
        if self.session.is_none() {
            self.boot(host)?;
        }
        let session = self
            .session
            .as_mut()
            .expect("a session that just booted is present");
        ensure!(
            session.screens.screen() == Screen::Game,
            "the examination screen 0xb runs in game mode (0xc4bc2ec = 2); the screen is {} ({})",
            session.screens.screen().name(),
            session.screens.screen().native()
        );
        ensure!(
            !session.screens.subscreen_open(),
            "another game sub-screen owns the frame; the examination opens over the map"
        );
        ensure!(
            session.machine.hooks().story.script().is_none(),
            "the examination opens from the map; a scripted page is still waiting \
             (the native controller 0xe2e0 enters 0xb from game screen state 0)"
        );
        {
            let game = &mut session.machine.hooks_mut().game;
            game.hook_mut().ready()?;
            let rolls = game
                .hook_mut()
                .rolls_mut()
                .context(
                    "the examination needs the session roll stream (srand at RVA 0x41017): \
                     the host exposes no session-seed service",
                )?;
            let examination = Examination::begin(rolls, available, patients)?;
            session.screens.open_examination(examination);
        }
        Ok(())
    }

    /// Leave the examination without writing a patient record.
    ///
    /// The native bodies have no cancel arm (their right-press sites confirm
    /// the identity and test pages); the delivery frame's ESC is the port's
    /// cancel binding, like the item box's. [`Examination::finish`] is the only
    /// writer, so a cancelled flow leaves `GameState` untouched.
    pub fn cancel_examination(&mut self) -> bool {
        match self.session.as_mut() {
            Some(session) => session.screens.close_examination(),
            None => false,
        }
    }

    /// The open examination, if any.
    pub fn examination(&self) -> Option<&Examination> {
        self.session.as_ref()?.screens.examination()
    }
}

/// What the title's start item found on the autosave record.
#[derive(Debug)]
pub enum StartOutcome {
    /// The autosave record was empty (day 0): a new campaign started.
    NewCampaign,
    /// The autosave record carried a day: it was loaded, and its `system.dat`
    /// still has to replace the live table.
    Resumed(SaveBlob),
}

/// The start item's policy (`0x40828e` reads `0xc4becb0`, record 0's day, i.e.
/// the autosave record): empty means new game (`0x408369`: day = 1 at
/// `0x4084c6`, week = 1 at `0x4084e4`), occupied means continue (`0x40856a`
/// copies the selected record over the live block).
///
/// The design's §08.14 item 6 leaves the exact branch condition unproven and
/// requires this declaration: empty means new game, occupied means continue.
pub fn start_game<H: RecordHook>(
    host: &mut dyn HostServices,
    client: ClientId,
    game: &mut GameState<H>,
) -> Result<StartOutcome> {
    match save::read_slot(host, client, Slot::Autosave)? {
        Some(blob) if saved_day(&blob)? > 0 => {
            game.restore_port(&blob.port)?;
            Ok(StartOutcome::Resumed(blob))
        }
        _ => {
            game.start_campaign();
            Ok(StartOutcome::NewCampaign)
        }
    }
}

/// The start arm on the live session: `start_game`, the resumed table and the
/// new campaign's intro script page.
fn start_or_continue(
    host: &mut dyn HostServices,
    client: ClientId,
    machine: &mut Machine<Stage>,
    screens: &mut Screens,
    image: &Arc<[u8]>,
) -> Result<()> {
    match start_game(host, client, &mut machine.hooks_mut().game)? {
        StartOutcome::Resumed(blob) => machine.hooks_mut().replace_system(blob.system)?,
        // The new-game arm loads the intro script table (`0x82b4` pushes the
        // VA `0x488a78`, `0x431120` stores it as `[obj+0x0c]` and sets
        // `0xc4bc338 = 1`); the page is rebuilt from the user's own
        // executable bytes, never embedded, and the scheduler keeps them so a
        // page-boundary row can load its next page from the same file.
        StartOutcome::NewCampaign => {
            let page = ScriptPage::rebuild(image, INTRO_SCENE_RVA)
                .context("rebuild the intro script page from game.exe .data")?;
            let stage = machine.hooks_mut();
            stage.story.sched_state_mut().sync_from_records(
                stage.game.day().day(),
                stage.game.week(),
                stage.game.records(),
            );
            stage.story.open_intro(Arc::clone(image), page)?;
        }
    }
    screens.enter_game();
    machine.hooks_mut().story.sched_state_mut().bar_gate = screens.bar_gate();
    Ok(())
}

/// The day word of one saved slot; the slot blob carries the rules port
/// section, whose first word is the day counter (`GameState::port_bytes`).
fn saved_day(blob: &SaveBlob) -> Result<u32> {
    rules::port_day(&blob.port)
}

/// The dialogue line style: the native 28 px white pass on its measured box.
fn dialogue_style() -> TextStyle {
    TextStyle {
        bounds: DIALOGUE_TEXT_BOX,
        size_px: DIALOGUE_SIZE_PX,
        color: DIALOGUE_COLOR,
    }
}

/// Apply the effect a page-boundary dispatch recorded on the story.
///
/// The native scheduler runs inside the boundary call and writes the same
/// globals, in case-body order: the rows' `se`/`bgm` loads (`0x431120` loads a
/// page first where a row does both, the intro row plays se 7 at `0x315e9`),
/// the game screen-state word (`0xc4bdf5c`) and the command-bar hover word
/// (`0xc4bdf88`). Every other write on the effect stays recorded and is not
/// applied: the transition words (`0xc4bdf6c`) and overlay quads are the
/// delivery table's deferred render, the game screen words `1/2/3/5/8/0xc/
/// 0x11/0x12/0x13` select screens this crate has not ported (ward/record
/// screens of other rows), and the remaining words belong to those screens'
/// own state. The screen word `0` is the map and is applied.
fn apply_story_effect(
    host: &mut dyn HostServices,
    client: ClientId,
    machine: &mut Machine<Stage>,
    screens: &mut Screens,
) -> Result<()> {
    let Some(effect) = machine.hooks_mut().story.take_effect() else {
        return Ok(());
    };
    {
        let stage = machine.hooks_mut();
        stage.story.sched_state().sync_to_records(stage.game.records_mut());
    }
    for site in effect.se_sites() {
        let gain = trigger_gain(machine.hooks().game.system(), site)?;
        audio::trigger(host, client, site, false, gain)
            .with_context(|| format!("page scheduler se trigger {site:#06x}"))?;
    }
    match effect.screen_state() {
        Some(0) => screens.store_game_screen(0)?,
        // The measured non-map words select unported screens; the effect keeps
        // them so a later row can consume the same record.
        Some(_) | None => {}
    }
    if let Some(gate) = effect.bar_gate() {
        screens.set_bar_gate(gate);
    }
    if let Some(word) = effect.bar_hover() {
        ensure!(
            word == 0,
            "the measured page scheduler rows store command-bar hover 0 (0xc4bdf88); a row \
             storing {word:#x} is unrecovered"
        );
        screens.bar_mut().clear();
    }
    Ok(())
}

/// The game frame for one admitted tick: the HUD, the script page line with
/// its speaker name, then the screen the game state word (`0xc4bdf5c`)
/// selects.
///
/// The HUD is the native `DAY   %d` draw, formatted by the recorded
/// `wsprintfW` site semantics; the dialogue line follows it, because the
/// native mode-2 frame draws the script page over its HUD. The command bar is
/// the map screen's UI; with the DATA screen open it is replaced by the DATA
/// frame (`0x42e93d`/`0x42e947`). Everything is one command batch, which is
/// what the native tick does.
///
/// The bar follows the native gate (`0xc4bdf78 == 1 && 0xc4bdf58 == 0`, draw
/// body `0x42e230`–`0x42e244`). A line whose id is outside the pool (a one-unit
/// run) is read from the executable's text sections by the same predicate
/// instead of failing.
fn draw_hud(
    stage: &Stage,
    screens: &Screens,
    text: &TextTable,
    image: &[u8],
    scene: &mut Scene,
    host: &mut dyn HostServices,
) -> Result<()> {
    const MAP_BG_SITE: u32 = 0x76380;
    const BLACK_SITE: u32 = 0x523b8;
    const BG_SITES: [u32; 5] = [0x5096c, 0x50988, 0x509a4, 0x509c0, 0x509dc];
    const STAND_SITE: u32 = 0x76364;
    const TALK_SITE: u32 = 0x763e0;
    const CHOICE_TEXT_SITE: u32 = 0x43d3bf;
    const FULLSCREEN: Rect = Rect {
        x: 0,
        y: 0,
        width: 1280,
        height: 720,
    };
    const TALK_BOX: Rect = Rect {
        x: 170,
        y: 459,
        width: 940,
        height: 234,
    };
    const TALK_TEXT_BOX: Rect = Rect {
        x: 210,
        y: 548,
        width: 860,
        height: 100,
    };
    const TINT_WHITE: Color = Color([255, 255, 255, 255]);
    const SHADOW_BLACK: Color = Color([0, 0, 0, 255]);

    // 1. Base background: explicit story bg (`pic\bg\1..5.tad`), explicit black (`bg_slot == -1`),
    // or the native map background (`pic\map.tad` segment `[0xc4bc31c]`, draw body `0x42d890`).
    let sobj = stage.story.script_obj();
    if sobj.bg_slot == u32::MAX {
        if scene.has_site(BLACK_SITE) {
            scene.draw(
                host,
                &NativeDraw::Frame {
                    site: BLACK_SITE,
                    segment: 0,
                    dest: FULLSCREEN,
                    tint: TINT_WHITE,
                },
            )?;
        }
    } else if (1..=5).contains(&sobj.bg_slot) {
        let bg_site = BG_SITES[(sobj.bg_slot - 1) as usize];
        if scene.has_site(bg_site) {
            scene.draw(
                host,
                &NativeDraw::Frame {
                    site: bg_site,
                    segment: 0,
                    dest: FULLSCREEN,
                    tint: TINT_WHITE,
                },
            )?;
        }
    } else if scene.has_site(MAP_BG_SITE) {
        let raw_seg = stage.story.sched_state().read_global(0x0c4bc_31c) as usize;
        let map_seg = if raw_seg < 6 { raw_seg } else { 0 };
        scene.draw(
            host,
            &NativeDraw::Frame {
                site: MAP_BG_SITE,
                segment: map_seg,
                dest: FULLSCREEN,
                tint: TINT_WHITE,
            },
        )?;
    }

    // 2. Story CG (`pic\hframe\{cg}.tad`) or standing portrait (`pic\stand.tad` seg `arg0`).
    let mut drew_cg = false;
    if sobj.cg_slot > 0 {
        let path = format!("pic\\hframe\\{}.tad", sobj.cg_slot);
        if let Some(cg_site) = scene.site_by_path(&path) {
            scene.draw(
                host,
                &NativeDraw::Frame {
                    site: cg_site,
                    segment: 0,
                    dest: FULLSCREEN,
                    tint: TINT_WHITE,
                },
            )?;
            drew_cg = true;
        }
    }
    if !drew_cg && (1..=76).contains(&sobj.arg0) && scene.has_site(STAND_SITE) {
        let (w, h) = read_stand_dimensions(image, sobj.arg0).unwrap_or((360, 720));
        let dest = Rect {
            x: (1280 - w as i32) / 2,
            y: 720 - h as i32,
            width: w,
            height: h,
        };
        scene.draw(
            host,
            &NativeDraw::Frame {
                site: STAND_SITE,
                segment: sobj.arg0 as usize,
                dest,
                tint: TINT_WHITE,
            },
        )?;
    }

    let day = i32::try_from(stage.game.day().day()).context("day counter")?;
    let style = TextStyle {
        bounds: HUD_BOX,
        size_px: HUD_SIZE_PX,
        color: HUD_COLOR,
    };
    scene.draw(
        host,
        &NativeDraw::Text {
            site: HUD_SITE,
            format: HUD_DAY_FORMAT,
            args: &[FormatArg::Int(day)],
            style: &style,
        },
    )?;

    if let Some(line) = stage.story.current_line() {
        let has_talk = scene.has_site(TALK_SITE);
        if has_talk {
            scene.draw(
                host,
                &NativeDraw::Frame {
                    site: TALK_SITE,
                    segment: 0,
                    dest: TALK_BOX,
                    tint: TINT_WHITE,
                },
            )?;
        }
        let direct;
        let drawn = match text.get(line.segment) {
            Some(segment) => segment.text(),
            None => {
                direct = read_text_by_id(image, line.segment).with_context(|| {
                    format!(
                        "dialogue segment {:#010x} is outside the rebuilt pool",
                        line.segment
                    )
                })?;
                &direct
            }
        };
        let speaker = stage
            .story
            .current_speaker()
            .map(|va| read_text_run(image, va))
            .transpose()?;
        let line_style = if has_talk {
            TextStyle {
                bounds: TALK_TEXT_BOX,
                size_px: DIALOGUE_SIZE_PX,
                color: DIALOGUE_COLOR,
            }
        } else {
            dialogue_style()
        };
        scene.draw(
            host,
            &NativeDraw::DialogueLine {
                site: DIALOGUE_SITE,
                text: drawn,
                speaker: speaker.as_deref(),
                style: &line_style,
            },
        )?;
    }

    // 3. Choice menu boxes (`pic\menu\talk.tad` seg 2/3) and option labels (`0x43d2ac`–`0x43db90`).
    if let Some(choice) = stage.story.current_choice() {
        let count = choice.labels.len();
        let hover = stage.story.choice_hover();
        let has_talk = scene.has_site(TALK_SITE);
        for (index, &label_rva) in choice.labels.iter().enumerate() {
            let rect = choice_rect_for(count, index);
            if has_talk {
                let seg = if hover == index as u32 + 1 { 3 } else { 2 };
                scene.draw(
                    host,
                    &NativeDraw::Frame {
                        site: TALK_SITE,
                        segment: seg,
                        dest: rect,
                        tint: TINT_WHITE,
                    },
                )?;
            }
            let direct;
            let label_text = match text.get(label_rva) {
                Some(segment) => segment.text(),
                None => {
                    direct = read_text_run(image, label_rva)
                        .or_else(|_| read_text_by_id(image, label_rva))
                        .unwrap_or_default();
                    &direct
                }
            };
            if !label_text.is_empty() {
                let text_box = Rect {
                    x: rect.x + 36,
                    y: rect.y + 20,
                    width: rect.width.saturating_sub(72),
                    height: 36,
                };
                scene.draw(
                    host,
                    &NativeDraw::DataText {
                        site: CHOICE_TEXT_SITE,
                        text: label_text,
                        style: &TextStyle {
                            bounds: Rect {
                                x: text_box.x + 2,
                                y: text_box.y + 2,
                                width: text_box.width,
                                height: text_box.height,
                            },
                            size_px: 24,
                            color: SHADOW_BLACK,
                        },
                    },
                )?;
                scene.draw(
                    host,
                    &NativeDraw::DataText {
                        site: CHOICE_TEXT_SITE,
                        text: label_text,
                        style: &TextStyle {
                            bounds: text_box,
                            size_px: 24,
                            color: TINT_WHITE,
                        },
                    },
                )?;
            }
        }
    }

    let script_state = stage.story.script_state();
    if let Some(examination) = screens.examination() {
        let style = TextStyle {
            bounds: HUD_BOX,
            size_px: HUD_SIZE_PX,
            color: HUD_COLOR,
        };
        examination.draw(scene, host, &style)?;
    } else if let Some(settings) = screens.settings() {
        settings.draw(scene, host, SettingsMode::Game, text, image)?;
    } else if let Some(item) = screens.item() {
        item.draw(scene, host, text)?;
    } else if let Some(assign) = screens.assign() {
        // Destination 3 (`0x870f`): the person picker over the board.
        assign.draw(scene, host, text, image)?;
    } else if let Some(execution) = screens.execution() {
        // State `0xa` (`0x9d30`): the timed execution.
        execution.draw(scene, host, text, image)?;
    } else if let Some(commission) = screens.commission() {
        // The board owns the game frame (`0x42b50a` dispatches state 4 to
        // `0x41a370`; the draw dispatch reaches `0x41a720`).
        commission.draw(scene, host, text, image)?;
    } else if let Some(shop) = screens.shop() {
        // Network sub-page 1 (`0x41baa0`).
        shop.draw(scene, host, text, image)?;
    } else if let Some(live) = screens.live() {
        // Network sub-page 2 (`0x416a90`).
        live.draw(scene, host, text, image)?;
    } else if let Some(network) = screens.network() {
        // State 6 (`0x4191f0` update, `0x419520` draw).
        network.draw(scene, host, text, image)?;
    } else if let Some(skills) = screens.skills() {
        // State 7 (`0x41f5f0` update, `0x41f910` draw).
        skills.draw(scene, host, text, image)?;
    } else if let Some(data) = screens.data() {
        data.draw(scene, host, text)?;
    } else if screens.command_bar_gate(script_state) {
        screens.bar().draw(scene, host)?;
    }
    scene.finish(host)
}

/// Look up the native standing-portrait pixel extent from the `.data` table at
/// VA `0x4a3528` (`0x43e73d`: 12 bytes per segment — id, width f32, height f32).
fn read_stand_dimensions(image: &[u8], seg: u32) -> Option<(u32, u32)> {
    let pe = text::PeImage::parse(image).ok()?;
    let base_rva = 0x0a3528u32.checked_add(seg.checked_mul(12)?)?;
    let w = f32::from_bits(pe.read_u32(image, base_rva.checked_add(4)?)?);
    let h = f32::from_bits(pe.read_u32(image, base_rva.checked_add(8)?)?);
    if (1.0..=1280.0).contains(&w) && (1.0..=720.0).contains(&h) {
        Some((w.round() as u32, h.round() as u32))
    } else {
        None
    }
}

/// One host frame reduced to what the DATA screen's update reads.
///
/// `right_pressed` carries the port's ESC key as well (`input::back_pressed`):
/// ESC has no native poll site, and the screens' cancel path is the right press
/// byte, so the port feeds that byte from the delivery frame's ESCAPE bit
/// rather than adding a second cancel state.
fn data_pointer(input: &InputFrame) -> DataPointer {
    DataPointer {
        x: input.pointer_x,
        y: input.pointer_y,
        left_down: input.buttons_down & buttons::MOUSE_LEFT != 0,
        left_pressed: input.buttons_pressed & buttons::MOUSE_LEFT != 0,
        right_pressed: input::back_pressed(input),
        wheel_up: input.buttons_pressed & buttons::WHEEL_UP != 0,
        wheel_down: input.buttons_pressed & buttons::WHEEL_DOWN != 0,
    }
}

/// Drop the pointer edges a screen consumed, so the story poll in the same
/// tick cannot read them as a dialogue advance.
fn consume_pointer(input: &mut InputFrame) {
    input.buttons_pressed &= !(buttons::MOUSE_LEFT
        | buttons::MOUSE_RIGHT
        | buttons::WHEEL_UP
        | buttons::WHEEL_DOWN);
}

/// The game's pre-tick input routing: the settings screen, the item box, the
/// commission board or the DATA screen when one is open, else the command
/// bar's hover and click (`0x42ec50`, `0x415280`, `0x41a370`, `0x423890`,
/// `0x42a0d0`).
fn route_game_ui(
    host: &mut dyn HostServices,
    client: ClientId,
    machine: &mut Machine<Stage>,
    screens: &mut Screens,
    input: &mut InputFrame,
) -> Result<()> {
    if screens.examination().is_some() {
        // The native bodies read the right press as a confirm on the identity
        // and test pages (0x40cf09/0x40d1bf/0x40d3fb) and have no cancel arm;
        // the delivery frame's ESC is the port's cancel, as in the item box.
        if input::escape_pressed(input) {
            screens.close_examination();
            consume_pointer(input);
            return Ok(());
        }
        let pointer = data_pointer(input);
        let update = screens
            .examination_mut()
            .expect("the examination is open")
            .update(&pointer);
        if let Some(site) = update.se_site {
            play_exam_site(
                host,
                client,
                machine.hooks().game.system(),
                site,
                update.se_index,
            )?;
        }
        if let Some(outcome) = update.outcome {
            let site = crate::examination::SE_OUTCOME[(outcome - 1) as usize];
            play_exam_site(host, client, machine.hooks().game.system(), site, None)?;
        }
        if update.help_opened {
            log::debug!(
                "examination help button loads script page 0x48b100; the page waits on the \
                 story seam"
            );
        }
        if update.finished {
            let report = screens
                .examination_mut()
                .expect("the examination is open")
                .finish(&mut machine.hooks_mut().game)?;
            log::debug!(
                "examination record {} outcome {} wrote duty {}",
                report.patient,
                report.outcome,
                report.wrote_duty
            );
            screens.close_examination();
        }
        if update.left_hit {
            consume_pointer(input);
        }
        return Ok(());
    }
    if screens.settings().is_some() {
        let pointer = data_pointer(input);
        let update = screens
            .settings_mut()
            .expect("the settings screen is open")
            .update(&pointer, SettingsMode::Game);
        apply_settings_update(host, client, machine, screens, update)?;
        if update.left_hit || update.outcome.is_some() {
            consume_pointer(input);
        }
        return Ok(());
    }
    if screens.item().is_some() {
        let pointer = data_pointer(input);
        // The item box takes the delivery frame's back binding as a flag
        // (`game::ItemScreen::update`): the ESC key alone, because the right
        // button keeps its measured hover guard (`0x4154db`) inside the body.
        let update = screens
            .item_mut()
            .expect("the item box is open")
            .update(&pointer, input::escape_pressed(input));
        if update.close {
            screens.close_item();
        }
        if update.hit || update.close {
            consume_pointer(input);
        }
        return Ok(());
    }
    if screens.assign().is_some() {
        let pointer = data_pointer(input);
        // The picker is the destination-3 body (`0x870f`): the free-slot hover,
        // the confirm and the cancel binding.
        let update = screens
            .assign_mut()
            .expect("the assignment room is open")
            .update(&pointer);
        if let Some(slot) = update.confirm {
            let commission = screens
                .assign()
                .expect("the assignment room is open")
                .commission();
            // The readiness predicate `0x7690` gates the confirm: a record
            // that fails it leaves the room open (the native failure se).
            if screens.persons().executable(slot) {
                screens.assignments_mut().set(commission, slot)?;
                screens.close_assign();
            }
        }
        if update.close {
            screens.close_assign();
        }
        if update.hit {
            consume_pointer(input);
        }
        return Ok(());
    }
    if screens.execution().is_some() {
        let pointer = data_pointer(input);
        // Screen state `0xa` (`0x9d30`): the progress body and the port's
        // ESC/right cancel, because the native body has no cancel of its own.
        let update = screens
            .execution_mut()
            .expect("the execution room is open")
            .update(&pointer);
        if update.cancel || update.done == Some(true) {
            screens.close_execution();
        }
        if update.hit {
            consume_pointer(input);
        }
        return Ok(());
    }
    if screens.commission().is_some() {
        let pointer = data_pointer(input);
        // The board reads the live day counter (`0xc4bc320`) for its expiry
        // pass (`0x426e19`) and takes the ESC binding through the same
        // right-press byte, which is its own close path (`0x41a6f5`).
        let day = machine.hooks().game.day().day();
        let update = screens
            .commission_mut()
            .expect("the commission board is open")
            .update(&pointer, day);
        if let Some(action) = update.action {
            match action {
                // Commission ids 1..=5 (`0x41a4ac`–`0x41a52d`): the
                // destination-3 branch runs the 12-slot free-person scan and
                // opens the picker. When the pool lists nobody, keep the board open.
                CommissionAction::Assign { target, .. } => {
                    let id = target.saturating_sub(1);
                    match AssignRoom::new(id, screens.persons()) {
                        Ok(room) => screens.open_assign(room),
                        Err(error) => {
                            log::debug!("commission {id} has no assignable record: {error:#}");
                        }
                    }
                }
                // Commission 6 (`0x41a537`): store screen state 7, the skills
                // page, and leave the board.
                CommissionAction::Skills { .. } => {
                    screens.close_commission();
                    screens.open_skills(SkillsScreen::new());
                }
                // Commission 7 (`0x41a593`–`0x41a658`): the confirm over the
                // assigned person leads to screen state `0xa`, the timed
                // execution. With no assigned record that passes `0x7690` the
                // native arm cannot leave the board.
                CommissionAction::Special { .. } => {
                    let slot = (1u32..=5)
                        .filter_map(|id| screens.assignments().get(id))
                        .find(|slot| screens.persons().executable(*slot));
                    if let Some(slot) = slot {
                        screens.close_commission();
                        screens.open_execution(ExecutionRoom::new(slot)?);
                    }
                }
            }
        }
        if update.close {
            screens.close_commission();
        }
        if update.hit || update.close {
            consume_pointer(input);
        }
        return Ok(());
    }
    if screens.shop().is_some() {
        let pointer = data_pointer(input);
        // The shop body `0x1b2d2`–`0x1ba82`: six rows, the selected row's four
        // buttons and the close paths. A confirmed buy spends the funds word
        // and hands the picked quantities over (`0x1b77f`).
        let update = screens
            .shop_mut()
            .expect("the shop is open")
            .update(&pointer);
        if update.buy {
            let receipt = screens
                .shop_mut()
                .expect("the shop is open")
                .purchase();
            match receipt {
                ShopPurchase::Bought { items, total } => {
                    // The item box's cell array (`0xc4bce58 + 12 item`) is save
                    // data the reader seeds (04.4); the buy is settled on the
                    // live funds word here and the cells land with that model.
                    log::debug!("shop bought {items:?} for {total}");
                }
                // `0x1b77f` refusal arm: the row totals stay picked and the
                // screen keeps the frame.
                ShopPurchase::Short { total, funds } => {
                    log::debug!("shop buy refused: {total} above {funds}");
                }
            }
        }
        if update.close {
            screens.close_shop();
        }
        if update.hit {
            consume_pointer(input);
        }
        return Ok(());
    }
    if screens.live().is_some() {
        let pointer = data_pointer(input);
        // The live body `0x416380`: the record grid, the hover and the close
        // paths. A cell click reports the script page VA (`0x4854a8` and siblings);
        // page execution runs when the live caller hands that VA to `PageScheduler`.
        let update = screens
            .live_mut()
            .expect("the live grid is open")
            .update(&pointer);
        if let Some(page) = update.page {
            log::debug!("live grid selected page {page:#x}");
        }
        if update.close {
            screens.close_live();
        }
        if update.hit {
            consume_pointer(input);
        }
        return Ok(());
    }
    if screens.network().is_some() {
        let pointer = data_pointer(input);
        // The hub reads the two in-game cell boxes and the close paths
        // (`0x4191f0`); its sub-pages (page 1/2/4/5) are not recovered.
        let update = screens
            .network_mut()
            .expect("the network hub is open")
            .update(&pointer);
        if let Some(action) = update.action {
            // The click stores the sub-page word (`0x4192c4` / `0x419370`) and
            // the page body runs as its own screen; the hub keeps the word
            // until the page's close path clears it.
            let page = match action {
                NetworkAction::Shop { page } => page,
                NetworkAction::Live { page } => page,
            };
            if let Some(network) = screens.network_mut() {
                network.set_subpage(page);
            }
            match action {
                NetworkAction::Shop { .. } => screens.open_shop(ShopRoom::new()),
                NetworkAction::Live { .. } => screens.open_live(LiveRoom::with_catalog()),
            }
        }
        if update.close {
            screens.close_network();
        }
        if update.hit || update.close {
            consume_pointer(input);
        }
        return Ok(());
    }
    if screens.skills().is_some() {
        let pointer = data_pointer(input);
        // The page reads the nine icon boxes, the two counters and the close
        // paths (`0x41f5f0`); the purchase path spends counters the port does
        // not model and mutates the commission board and a network unlock.
        let update = screens
            .skills_mut()
            .expect("the skills page is open")
            .update(&pointer);
        if let Some(action) = update.action {
            // The purchase path (`0x41f6bd`–`0x41f7a5`): settle spends the two
            // counters and stores the learned word (or refuses), then the two
            // side effects that live outside the page are applied: the
            // commission-6 removal (`0x41f7c0`) and the network slot-5 unlock
            // (`0x41f81b`).
            let settlement = screens
                .skills_mut()
                .expect("the skills page is open")
                .settle(action);
            let site = match settlement {
                SkillSettlement::Learned { site, .. }
                | SkillSettlement::Exchanged { site, .. }
                | SkillSettlement::Refused { site } => site,
            };
            let gain = trigger_gain(machine.hooks().game.system(), site)?;
            audio::trigger(host, client, site, false, gain)
                .with_context(|| format!("skills se trigger {site:#06x}"))?;
            if let SkillSettlement::Learned {
                removes_commission: Some(id),
                unlocks_service,
                ..
            } = settlement
            {
                if let Some(board) = screens.commission_mut() {
                    board.remove_id(id)?;
                }
                if let Some(slot) = unlocks_service {
                    if let Some(network) = screens.network_mut() {
                        network.unlock(slot, 0)?;
                    }
                }
            }
        }
        if update.close {
            // The close button's own se (`push 2` @ `0x1f8c3`, call
            // `0x1f8de`).
            let gain = trigger_gain(machine.hooks().game.system(), SKILL_CLOSE_SE_SITE)?;
            audio::trigger(host, client, SKILL_CLOSE_SE_SITE, false, gain)
                .with_context(|| format!("skills close se {SKILL_CLOSE_SE_SITE:#06x}"))?;
            screens.close_skills();
        }
        if update.hit || update.close {
            consume_pointer(input);
        }
        return Ok(());
    }
    if screens.data().is_some() {
        let pointer = data_pointer(input);
        let update = screens
            .data_mut()
            .expect("the DATA screen is open")
            .update(&pointer)?;
        match update.outcome {
            Some(DataOutcome::Close) => {
                screens.close_data();
            }
            Some(DataOutcome::Save(slot)) => save_live_slot(host, client, machine, screens, slot)?,
            Some(DataOutcome::Load(slot)) => {
                load_into_game(host, client, machine, screens, slot)?
            }
            Some(DataOutcome::Delete(slot)) => {
                delete_slot(host, client, machine, screens, slot)?
            }
            None => {}
        }
        if update.left_hit || update.outcome.is_some() {
            consume_pointer(input);
        }
        return Ok(());
    }
    let script_state = machine.hooks().story.script_state();
    if screens.command_bar_gate(script_state) {
        // The command bar's hover and clicks are active only when 0xc4bdf78 == 1
        // and 0xc4bdf58 == 0 (`0x42e230`–`0x42e244`).
        let hit = screens
            .bar_mut()
            .pointer(input.pointer_x, input.pointer_y);
        if hit.is_some() && input.buttons_pressed & buttons::MOUSE_LEFT != 0 {
            if let Some(item) = screens.bar().click(input.pointer_x, input.pointer_y)? {
                match item.dispatch()? {
                    Some(CommandDispatch::Commission) => {
                        // `0x42a19f`: screen state 4 with the two hover words
                        // cleared. The record writer is unlocated, so the board
                        // opens empty.
                        screens.open_commission(CommissionScreen::new());
                    }
                    Some(CommandDispatch::Item) => {
                        // `0x42a1d1`: screen state 5 with both hover words cleared.
                        screens.open_item(ItemScreen::new());
                    }
                    Some(CommandDispatch::Network) => {
                        // `0x42a22c`: screen state 6 with the hover, the sub-page
                        // word and the close hover cleared. The unlock and badge
                        // arrays belong to the save reader, so the hub opens empty.
                        screens.open_network(NetworkScreen::new());
                    }
                    Some(CommandDispatch::Skills) => {
                        // `0x42a266`: screen state 7 with the two hover words
                        // cleared. The learned array belongs to the save reader, so
                        // the page opens with every skill unlearned.
                        screens.open_skills(SkillsScreen::new());
                    }
                    Some(CommandDispatch::Data) => {
                        let list = SlotList::scan(host, client)?;
                        screens.open_game_data(DataScreen::new(list, DataDirection::Save));
                    }
                    Some(CommandDispatch::Settings) => {
                        // `0x42a3aa`: screen state 0x15 with the settings object
                        // cleared and the live `system.dat` words loaded. Like the
                        // title entry, the native applies no gain here; the words
                        // are read at each voice creation.
                        let settings = Settings::from_table(machine.hooks().game.system())?;
                        screens.open_settings(settings);
                    }
                    None => {}
                }
            }
            input.buttons_pressed &= !buttons::MOUSE_LEFT;
        }
    }
    Ok(())
}

/// The title's pre-tick DATA routing (load direction). The title-side return
/// button (`0x4441d8`) closes the screen; a confirmed load starts the game
/// through the controller's target-2 branch (`0x40856a`); a confirmed delete
/// follows the same clear the game side uses (delete is direction-independent,
/// `0x42399e`).
fn route_title_data(
    host: &mut dyn HostServices,
    client: ClientId,
    machine: &mut Machine<Stage>,
    screens: &mut Screens,
    input: &mut InputFrame,
) -> Result<()> {
    let pointer = data_pointer(input);
    if pointer.left_pressed && SlotList::return_hit(pointer.x, pointer.y) {
        screens.close_data();
        consume_pointer(input);
        return Ok(());
    }
    let update = screens
        .data_mut()
        .expect("the DATA screen is open")
        .update(&pointer)?;
    match update.outcome {
        Some(DataOutcome::Close) => {
            screens.close_data();
        }
        Some(DataOutcome::Load(slot)) => load_into_game(host, client, machine, screens, slot)?,
        Some(DataOutcome::Delete(slot)) => {
            delete_slot(host, client, machine, screens, slot)?
        }
        Some(DataOutcome::Save(_)) => bail!(
            "the title-side DATA screen opens in the load direction (0xc4bde84 = 1, \
             store @ 0x44400e) and enables no save action; a save confirmation here \
             would contradict the measured dispatch"
        ),
        None => {}
    }
    if update.left_hit {
        input.buttons_pressed &= !buttons::MOUSE_LEFT;
    }
    Ok(())
}

/// The title's pre-tick gallery routing (title sub-state 3, `0x444078` ->
/// `0x82d6` init -> `0x1af0` update).
///
/// The menu and the viewer run their own update; a viewer close returns to the
/// menu inside the screen, and only a menu close leaves for the title. The
/// viewer's open-case cues are the two dynamic sites its init reads: the
/// per-case roll (`0x1731`) and the case-word voice bank (`0x1ac1`), dispatched
/// with the words their blocks read.
fn route_title_gallery(
    host: &mut dyn HostServices,
    client: ClientId,
    machine: &mut Machine<Stage>,
    screens: &mut Screens,
    input: &mut InputFrame,
) -> Result<()> {
    let pointer = data_pointer(input);
    let mode = screens.gallery().expect("the gallery is open").mode();
    let update = screens
        .gallery_mut()
        .expect("the gallery is open")
        .update(&pointer);
    if let Some(site) = update.se_site {
        let gain = trigger_gain(machine.hooks().game.system(), site)?;
        audio::trigger(host, client, site, false, gain)
            .with_context(|| format!("gallery se trigger {site:#06x}"))?;
    }
    if let Some(case) = update.open_case {
        let context = audio::TriggerContext {
            gallery_page: case,
            roll: u32::try_from(machine.ticks()).unwrap_or(u32::MAX),
            ..audio::TriggerContext::default()
        };
        for site in [VIEWER_VOICE_SITE, VIEWER_ROLL_SITE] {
            let gain = trigger_gain(machine.hooks().game.system(), site)?;
            audio::play_cue(host, client, site, &context, gain)
                .with_context(|| format!("gallery viewer cue {site:#06x}"))?;
        }
    }
    if update.close && mode == GalleryMode::Menu {
        screens.close_gallery();
    }
    if update.hit {
        consume_pointer(input);
    }
    Ok(())
}

/// The title's pre-tick settings routing (menu state 4, `0x444095`). A close
/// drops the screen back to the title menu; the game-mode return cannot occur
/// here because the body skips the bottom-right button outside mode 2
/// (`cmpl $2, 0xc4bc2ec` @ RVA `0x2f2ee`).
fn route_title_settings(
    host: &mut dyn HostServices,
    client: ClientId,
    machine: &mut Machine<Stage>,
    screens: &mut Screens,
    input: &mut InputFrame,
) -> Result<()> {
    let pointer = data_pointer(input);
    let update = screens
        .settings_mut()
        .expect("the settings screen is open")
        .update(&pointer, SettingsMode::Title);
    apply_settings_update(host, client, machine, screens, update)?;
    if update.left_hit || update.outcome.is_some() {
        consume_pointer(input);
    }
    Ok(())
}

/// Apply one settings tick's result: the words, the audio gains, the `se` and
/// voice feedback sites, and the screen outcome.
fn apply_settings_update(
    host: &mut dyn HostServices,
    client: ClientId,
    machine: &mut Machine<Stage>,
    screens: &mut Screens,
    update: SettingsUpdate,
) -> Result<()> {
    // The native `se` sample of the reset button (`0x2f39e`) plays before the
    // 0x50 stores (`0x2f3c2`), so it keeps the pre-change se word; the row
    // (`0x2ef56`) and track (`0x2f175`) samples follow their word step. The
    // voice samples are always after the step (`0x2ef2f` -> `0x2ef9e`,
    // `0x2f14f` -> `0x2f1d7`).
    let pre_se_gain = update
        .changed
        .then(|| settings::gain_milli(machine.hooks().game.system(), 1))
        .transpose()?;
    if update.changed {
        if let Some(settings) = screens.settings() {
            settings.write_words(machine.hooks_mut().game.system_mut())?;
        }
        apply_settings_gains(host, client, screens)?;
    }
    if let Some(site) = update.se_site {
        let gain = match pre_se_gain {
            Some(gain)
                if site != settings::SLIDER_ROW_SE_SITE && site != settings::TRACK_SE_SITE =>
            {
                gain
            }
            _ => trigger_gain(machine.hooks().game.system(), site)?,
        };
        audio::trigger(host, client, site, false, gain)
            .with_context(|| format!("settings se trigger {site:#06x}"))?;
    }
    if let Some(site) = update.voice_site {
        let gain = trigger_gain(machine.hooks().game.system(), site)?;
        audio::trigger(host, client, site, false, gain)
            .with_context(|| format!("settings voice sample {site:#06x}"))?;
    }
    match update.outcome {
        Some(SettingsOutcome::Close) => {
            screens.close_settings();
        }
        Some(SettingsOutcome::ReturnTitle) => {
            // Destination 0 (`0xc4bc2f0` @ `0x2f4f9`): the controller's
            // post-fade switch stores screen mode 1 and clears the script state
            // and the title object (`0x40818f`–`0x408206`). The native fade is
            // the deferred transition render (design 08.19); the navigation is
            // what this leaf carries.
            machine.hooks_mut().story = Story::new(story_style());
            screens.enter_title();
        }
        None => {}
    }
    Ok(())
}

/// The gain a trigger play carries: the native applies it at voice creation,
/// reading the group's live `system.dat` word and dividing by 100
/// (`0x406fd0`: objects 0/2/4 read slots 2/3/4 at `0x4070a0`–`0x4070e2`). The
/// row's own group selects the word, so e.g. a settings sample replays at the
/// volume the screen just wrote.
fn trigger_gain(table: &SystemTable, site: u32) -> Result<u16> {
    let Some(row) = audio::trigger_row(site) else {
        // `audio::trigger` rejects a site outside its table by RVA before a
        // voice is made; this value never reaches a submission.
        return Ok(DEFAULT_GAIN_MILLI);
    };
    let group = match row.group {
        Group::Bgm => 0,
        Group::Se => 1,
        Group::Voice => 2,
    };
    settings::gain_milli(table, group)
}

/// One examination trigger: the registered site, or the site's own file index
/// when its block picks between files (test page 1 pushes se 10/9).
fn play_exam_site(
    host: &mut dyn HostServices,
    client: ClientId,
    table: &SystemTable,
    site: u32,
    index: Option<u32>,
) -> Result<()> {
    let gain = trigger_gain(table, site)?;
    match index {
        Some(index) => {
            audio::play(
                host,
                client,
                &audio::Play {
                    site,
                    group: Group::Se,
                    index,
                    looping: false,
                    gain_milli: gain,
                },
            )
            .with_context(|| format!("examination se trigger {site:#06x} (file {index})"))?;
        }
        None => {
            audio::trigger(host, client, site, false, gain)
                .with_context(|| format!("examination se trigger {site:#06x}"))?;
        }
    }
    Ok(())
}

/// Apply the three volume words as shared-mixer gains (native: the changed
/// word goes to both of the group's source-voice objects as `value / 100` —
/// `divss` @ `0x2f008`/`0x2f02e`, `+0x30` calls @ `0x2f01b`/`0x2f041` — under
/// the object-pointer guard at `0x42f004`/`0x42f02a`).
///
/// A group with no live voice has no native object to carry the change; its
/// word is what the next voice creation reads (`0x406fd0`). The shared model
/// states the same fact from the other side: `Command::SetAudioGain` fails
/// `NotFound` for a channel with no voice, so only live channels are
/// submitted.
fn apply_settings_gains(
    host: &mut dyn HostServices,
    client: ClientId,
    screens: &Screens,
) -> Result<()> {
    let Some(settings) = screens.settings() else {
        return Ok(());
    };
    for (index, group) in Group::ALL.into_iter().enumerate() {
        if !host.audio_playing(client, group.channel())? {
            continue;
        }
        audio::set_gain(host, client, group, settings.gain_milli(index))
            .with_context(|| format!("settings volume {} gain", group.dir()))?;
    }
    Ok(())
}

/// The slot write the DATA screen's confirmed save runs (`0x430a90`): the live
/// block and the table's last-slot word (`0x430b07`) go into the record. The
/// screen is re-read afterwards so the written day shows on the next frame.
fn save_live_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    machine: &mut Machine<Stage>,
    screens: &mut Screens,
    slot: Slot,
) -> Result<()> {
    let game = &mut machine.hooks_mut().game;
    save::record_last_slot(game.system_mut(), slot)?;
    let blob = SaveBlob::new(game.system().clone(), game.port_bytes());
    save::write_slot(host, client, slot, &blob)?;
    if let Some(data) = screens.data_mut() {
        data.refresh(host, client)?;
    }
    Ok(())
}

/// The confirmed load (`0x40856a`): the record replaces the live rules block
/// and its `system.dat` section. A record does not carry the presented script
/// page, so the page is dropped (port decision, README).
fn load_into_game(
    host: &mut dyn HostServices,
    client: ClientId,
    machine: &mut Machine<Stage>,
    screens: &mut Screens,
    slot: Slot,
) -> Result<()> {
    let Some(table) = save::load_slot(host, client, slot, &mut machine.hooks_mut().game)? else {
        bail!(
            "the DATA screen confirmed a load of empty record {slot:?}; the load action \
             is only enabled on occupied rows (0x423ade)"
        );
    };
    machine.hooks_mut().replace_system(table)?;
    machine.hooks_mut().story = Story::new(story_style());
    screens.enter_game();
    let gate = screens.bar_gate();
    let stage = machine.hooks_mut();
    stage.story.sched_state_mut().bar_gate = gate;
    stage.story.sched_state_mut().sync_from_records(
        stage.game.day().day(),
        stage.game.week(),
        stage.game.records(),
    );
    Ok(())
}

/// The confirmed delete (`0x430b60`): the record is cleared and the tracked
/// last-slot word released when it names this slot (`0x4310be`).
fn delete_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    machine: &mut Machine<Stage>,
    screens: &mut Screens,
    slot: Slot,
) -> Result<()> {
    let game = &mut machine.hooks_mut().game;
    save::clear_slot(host, client, slot, game.system_mut())?;
    if let Some(data) = screens.data_mut() {
        data.refresh(host, client)?;
    }
    Ok(())
}

/// Wrap an adapter error for the host boundary, keeping the full cause chain.
fn host_error(error: anyhow::Error) -> Error {
    Error::Io(format!("{error:#}"))
}

impl VmAdapter for PastureVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn snapshot_schema(&self) -> u32 {
        save::snapshot_schema()
    }

    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        match self.step_inner(host, input, instruction_budget) {
            Ok(yielded) => Ok(yielded),
            Err(error) => {
                let message = format!("{error:#}");
                self.error = Some(message.clone());
                Err(Error::Io(message))
            }
        }
    }

    /// The `system.dat` blob plus the machine section: tick ordinal, day
    /// counter, week word, pass count and the record block. Host-side resources
    /// (uploaded images, glyph caches, audio voices) and the screen mode are
    /// never part of it.
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        let Some(session) = &self.session else {
            return Err(Error::Unsupported(
                "Pasture snapshot before boot: the session holds no state yet",
            ));
        };
        let port = session.machine.snapshot().map_err(host_error)?;
        let blob = SaveBlob::new(session.machine.hooks().game.system().clone(), port);
        Ok(blob.snapshot())
    }

    /// Validates the whole blob before replacing anything: a foreign, truncated
    /// or malformed snapshot leaves the live session exactly as it was. The
    /// screen mode is presentation state the native records do not carry
    /// (`0xc4bc2ec` lies outside the saveable block at `0xc4bc318`), so the
    /// restored session returns to the boot mode and reaches the title on its
    /// next admitted tick.
    fn restore(&mut self, bytes: &[u8]) -> crysirror_core::Result<()> {
        let blob = SaveBlob::restore(bytes).map_err(host_error)?;
        let Some(session) = &mut self.session else {
            return Err(Error::Unsupported(
                "Pasture snapshot restore before boot: there is no session to restore into",
            ));
        };
        session.machine.restore(&blob.port).map_err(host_error)?;
        session
            .machine
            .hooks_mut()
            .replace_system(blob.system)
            .map_err(host_error)?;
        session.screens = Screens::new();
        Ok(())
    }

    fn export_original_save(&mut self) -> crysirror_core::Result<Vec<u8>> {
        match (&self.session, &self.pending_system) {
            (Some(session), _) => Ok(save::export_original_save(
                session.machine.hooks().game.system(),
            )),
            (None, Some(staged)) => Ok(save::export_original_save(staged)),
            (None, None) => Err(Error::Unsupported(
                "Pasture original save export before boot: system.dat is read from the \
                 installation at boot and no import is staged",
            )),
        }
    }

    /// `system.dat` bytes only. An original `save.dat` needs the client Save
    /// mount, so it goes through `save::import_original` with a host; this
    /// `VmAdapter` entry carries no host and refuses the 65,016-byte image by
    /// name instead of pretending to import it.
    fn import_original_save(&mut self, bytes: &[u8]) -> crysirror_core::Result<()> {
        let table = save::import_original_save(bytes).map_err(host_error)?;
        match &mut self.session {
            // The native read at `0x40f1b` would have been replaced before the
            // state block was used, so the staged table is what boots.
            Some(session) => session
                .machine
                .hooks_mut()
                .replace_system(table)
                .map_err(host_error),
            None => {
                self.pending_system = Some(table);
                Ok(())
            }
        }
    }

    fn original_save_import_is_transactional(&self) -> bool {
        // `import_original_save` parses the whole blob before the table is
        // swapped, so a rejected import changes neither the rules state nor a
        // queued host request.
        true
    }

    fn diagnostics(&self) -> Vec<u8> {
        let groups: Vec<u32> = Group::ALL.iter().map(|group| group.channel()).collect();
        let value = match &self.session {
            Some(session) => serde_json::json!({
                "engine": ENGINE_ID,
                "profile": text::PROFILE_ID,
                "title": session.title,
                "executable": self.config.executable,
                "digest": session.digest,
                "canvas": self.config.canvas,
                "booted": true,
                "tick": session.machine.ticks(),
                "screen": session.screens.screen().name(),
                "day": session.machine.hooks().game.day().day(),
                "week": session.machine.hooks().game.week(),
                "passes": session.machine.hooks().game.passes(),
                "records": rules::RECORD_COUNT,
                "pool_segments": session.text.len(),
                "pool_chars": session.text.total_chars(),
                "pictures": session.pictures,
                "examination": session.screens.examination().is_some(),
                "story": if session.machine.hooks().story.script().is_some() {
                    "line"
                } else if session.machine.hooks().story.page().is_some() {
                    "page"
                } else if session.machine.hooks().story.menu().is_some() {
                    "menu"
                } else {
                    "idle"
                },
                "audio_groups": groups,
                "audio_trigger_sites": audio::TRIGGERS.len(),
                "audio_dynamic_sites": audio::dynamic_sites().count(),
                "audio_files": audio::INSTALLED_WAVS,
                "error": self.error,
            }),
            None => serde_json::json!({
                "engine": ENGINE_ID,
                "profile": text::PROFILE_ID,
                "executable": self.config.executable,
                "canvas": self.config.canvas,
                "booted": false,
                "pending_import": self.pending_system.is_some(),
                "error": self.error,
            }),
        };
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

/// Creates one [`PastureVm`] per client from a project's client spec.
///
/// Public so a host can build a session without going through a registry, and so
/// the factory path can be pinned by a test.
pub struct Factory;

impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(
        &self,
        client: ClientId,
        spec: &crysirror_runtime::model::ClientSpec,
    ) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "Pasture executes its native logic; a data-VM program has nothing to run"
        );
        let config: Config = serde_json::from_value(spec.config.clone()).context("Pasture config")?;
        Ok(Box::new(PastureVm::new(client, config)?))
    }
}

/// Register the Pasture factory. Called once per process by the launch host.
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))?;
    Ok(())
}
