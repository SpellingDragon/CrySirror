//! The Artemis native VM: the `.iet`/`.asb` tag stream, the tag queue and the
//! Lua 5.1 framework, executed through shared `crysirror-lua`.
//!
//! Two layers run under one dispatcher, as the native engine does:
//!
//! * the native tag stream: labels, `[calllua]`, `[jump]`/`[call]`/`[return]`,
//!   `[stop]` and the capability tags; `[lua]` blocks and `[calllua]` run the
//!   game's own Lua 5.1 source unchanged on the shared VM;
//! * the tag queue: `e:tag`/`e:enqueueTag` push command tables from Lua through
//!   [`crate::bindings::Bindings`], the crate's one `CLua` host, and every
//!   queued tag is dispatched exactly like a stream tag.
//!
//! `[wt]` is the native wait: while the queue still holds work the step yields
//! `WaitUntil(now)` and the next step drains it before the stream resumes; a
//! `[wt]` with an empty queue is satisfied and the stream continues. The
//! framework builds that wait from `tags.wt` → `syswait()` → `wait{time=0}`
//! (`system/adv/func.lua`), whose observable effect at time 0 is one frame
//! boundary; whether the original drains the `eq` deferral before or after that
//! frame is still Open, so the queue-conditional yield is the frozen model here.
//! A `[wait]` tag that needs the player yields `WaitForInput`.
//!
//! Stream tags and queued tags dispatch differently, which is what settles the
//! six names both tables own. A **stream** tag whose name the framework hands
//! to its own `tags.<name>` handler runs that handler first: the game's
//! executor rewrites such a command into `calllua tags.<name>`
//! (`system/adv/mainloop.lua:186-191`) and the handlers return `1` to consume
//! the command or `0` to let the native handler continue
//! (`system/adv/system.lua:248-304`, `system/adv/func.lua:466`). A **queued**
//! tag (`e:tag`/`e:enqueueTag`) is a native request: `syswait` queues
//! `{"wait"}` from inside `tags.wait`, so routing the queue through the same
//! filter would re-enter the handler forever. [`crate::host_map::DUAL_PRECEDENCE`]
//! records the six names, their native handler entry and their Lua definition.
//!
//! Dispatched names carry their contract in [`crate::host_map`]: an entry that
//! is `Open` or deliberately `Unsupported` fails visibly with its source file,
//! label and item index, a name that is neither native nor a `tags.<name>`
//! function fails the same way, and a Handled row without an implementation is
//! a contract/dispatcher disagreement, never a silent success. The `tags.<name>`
//! side is read from the handler table the framework installs with
//! `e:setTagFilter` (`system/adv/var.lua:31-32` installs the table it then
//! fills); before that install the Lua side has no handlers, as it has none in
//! the original.

use crate::bindings::{Bindings, EventSlot, MagicPath, ScriptSource};
use crate::host_map::{self, Route, State};
use crate::pfs::Pack;
use crate::save;
use crate::script::{self, Item, ItemKind, Script};
use anyhow::{bail, ensure, Context, Result};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    AudioParameters, AudioPreparePhase, AudioRequest, ClientStorage, EncodedAudio, FontJob,
    FontLoadSource, FontLoadSpec, HostServices, InputFrame,
};
use crysirror_core::state::{ClientId, Color, Command, Rect, Sprite, Visual, VisualNode};
use crysirror_core::vm::VmYield;
use crysirror_lua::value::Key;
use crysirror_lua::{Dialect, Lua, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Music channel.
pub const BGM_CHANNEL: u32 = 0;
/// Sound-effect channel.
pub const SFX_CHANNEL: u32 = 1;
/// Voice channel.
pub const VOICE_CHANNEL: u32 = 2;

/// Boot configuration read from the pack's `system.ini`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Boot {
    /// `BOOT` start-up script, pack-relative.
    pub script: String,
    /// `WIDTH`/`HEIGHT` stage extent.
    pub canvas: [u32; 2],
    /// `FPS` start-up frame rate; 60 when the ini omits the key.
    pub fps: u32,
    /// `SAVEPATH` write scope.
    pub save_path: String,
}

impl Boot {
    /// Reads `system.ini` from the mounted pack.
    pub fn read(pack: &Pack) -> Result<Self> {
        let bytes = pack
            .open("system.ini")
            .context("pack has no `system.ini` start-up contract")?;
        let text = std::str::from_utf8(&bytes).context("system.ini is not UTF-8")?;
        let mut width = None;
        let mut height = None;
        let mut fps = None;
        let mut boot = None;
        let mut save_path = None;
        let mut section = String::new();
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line).trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with("//") {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.trim().to_ascii_uppercase();
                continue;
            }
            // The `[ANDROID]` override section keeps its own stage and boot key;
            // this build is the desktop profile, so only the base section counts.
            if section == "ANDROID" {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                bail!("system.ini: line `{line}` is not `KEY = VALUE`");
            };
            let value = value.trim().trim_matches('"').to_string();
            match key.trim().to_ascii_uppercase().as_str() {
                "WIDTH" => width = Some(number(&value, "WIDTH")?),
                "HEIGHT" => height = Some(number(&value, "HEIGHT")?),
                "FPS" => fps = Some(number(&value, "FPS")?),
                "BOOT" => boot = Some(value),
                "SAVEPATH" => save_path = Some(value),
                _ => {}
            }
        }
        // The start-up contract is required in full: a missing stage or write
        // scope would otherwise be replaced by a value this adapter invented.
        let script = boot.context("system.ini has no `BOOT` entry")?;
        let width = width.context("system.ini has no `WIDTH` entry")?;
        let height = height.context("system.ini has no `HEIGHT` entry")?;
        let save_path = save_path.context("system.ini has no `SAVEPATH` entry")?;
        Ok(Self {
            script,
            canvas: [width, height],
            fps: fps.unwrap_or(60),
            save_path,
        })
    }
}

fn number(value: &str, key: &str) -> Result<u32> {
    value
        .parse()
        .with_context(|| format!("system.ini: `{key}` is not a number: `{value}`"))
}

/// One running tag-stream frame: the items, the label map and the cursor.
#[derive(Clone, Debug)]
struct Frame {
    items: Arc<Vec<Item>>,
    labels: BTreeMap<String, usize>,
    at: usize,
    source: String,
}

/// Source location of one script item, without its payload.
#[derive(Clone, Debug)]
struct Located {
    source: String,
    line: Option<u32>,
}

/// A tag on its way to the dispatcher, with its origin.
#[derive(Clone, Debug)]
struct Tag {
    name: String,
    /// Attribute values as the bytes the script passed. Values are not text:
    /// `var data=` carries Pluto streams, and the native handler reads the
    /// stored bytes back out unchanged.
    attrs: Vec<(String, Option<Vec<u8>>)>,
    source: String,
    line: Option<u32>,
    index: usize,
    label: String,
}

impl Tag {
    fn located(&self) -> String {
        match self.line {
            Some(line) => format!("{}:{line}", self.source),
            None => self.source.clone(),
        }
    }

    fn origin(&self) -> String {
        format!(
            "{} (label `{}`, item {})",
            self.located(),
            self.label,
            self.index
        )
    }

    /// Text view of one attribute; lossy only for names and literals that are
    /// known ASCII (`file`, `label`, `mode`, …). Byte-valued consumers use
    /// [`Tag::attr_bytes`].
    fn attr(&self, key: &str) -> Option<std::borrow::Cow<'_, str>> {
        self.attrs
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| value.as_deref())
            .map(String::from_utf8_lossy)
    }

    fn attr_bytes(&self, key: &str) -> Option<&[u8]> {
        self.attrs
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| value.as_deref())
    }

    fn int(&self, key: &str) -> Result<Option<i64>> {
        let Some(raw) = self.attr(key) else {
            return Ok(None);
        };
        let value = raw.parse::<i64>().with_context(|| {
            format!(
                "{}: tag `{}`: `{key}` is not an integer: `{raw}`",
                self.origin(),
                self.name
            )
        })?;
        Ok(Some(value))
    }

    fn required_int(&self, key: &str) -> Result<i64> {
        self.int(key)?
            .with_context(|| format!("{}: tag `{}` requires `{key}`", self.origin(), self.name))
    }

    fn required_attr(&self, key: &str) -> Result<std::borrow::Cow<'_, str>> {
        self.attr(key)
            .with_context(|| format!("{}: tag `{}` requires `{key}`", self.origin(), self.name))
    }

    /// Rejects every attribute outside the accepted vocabulary.
    ///
    /// A handled tag may not silently ignore a native field: an attribute this
    /// leaf has not established fails visibly instead of being dropped.
    fn only(&self, allowed: &[&str]) -> Result<()> {
        for (name, value) in &self.attrs {
            if !allowed.contains(&name.as_str()) {
                let written = match value {
                    Some(value) => format!("{name}=\"{}\"", String::from_utf8_lossy(value)),
                    None => format!("`{name}`"),
                };
                bail!(
                    "{}: tag `{}`: attribute {written} is outside the accepted vocabulary {allowed:?}",
                    self.origin(),
                    self.name
                );
            }
        }
        Ok(())
    }
}

/// One retained layer.
#[derive(Clone, Copy, Debug)]
struct Layer {
    z: i32,
}

/// Worker preparation stage of one audio request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Resource,
    Voice,
}

/// Where a dispatched tag came from.
///
/// The two streams answer the six dual names differently: a stream tag is the
/// game framework's own command and passes the `tags.<name>` filter first, a
/// queued tag is a native request the Lua side already decided to issue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    Stream,
    Queue,
}

#[derive(Clone, Debug)]
struct PendingAudio {
    channel: u32,
    ticket: u64,
    stage: Stage,
    parameters: AudioParameters,
}

/// One `scetween` transition track (`mode="add"`).
///
/// The native handler parses the spec and stores it in the list selected by
/// `type`; the draw path that plays it is not established, so these parsed
/// fields are the whole contract ([`host_map::SCETWEEN_HANDLER`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneTween {
    /// `param` slot (handler comparisons at RVA 0x15e9b2..0x15ef87).
    pub param: SceneTweenParam,
    /// `entire` prefix of `param`: the whole message window instead of one
    /// layer (`entireleft` 0x7de574 .. `entirerotate` 0x7d8050).
    pub entire: bool,
    /// `ease` name in [`host_map::SCETWEEN_EASES`] order.
    pub ease: &'static str,
    /// `diff` (`atof` 0x6c879f) normalized as the handler does: `alpha`
    /// divides by 255.0, `xscale`/`yscale` by 100.0 (0x85be00/0x85bde4).
    pub diff: f32,
    /// `time` milliseconds, falling back to `msec` (`atoi` 0x6cbcef);
    /// absent parses 0.
    pub time: i32,
    /// `delay` milliseconds; absent parses 0.
    pub delay: i32,
    /// `randomdelay`: false when absent or `"0"`, true otherwise.
    pub random_delay: bool,
}

/// `param` slot of one [`SceneTween`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneTweenParam {
    /// `param="left"` (0x7d8008).
    Left,
    /// `param="top"` (0x7d8010).
    Top,
    /// `param="alpha"` (0x7d8060).
    Alpha,
    /// `param="xscale"` (0x7d8110).
    XScale,
    /// `param="yscale"` (0x7d8118).
    YScale,
    /// `param="rotate"` (0x7d8068).
    Rotate,
    /// An unlisted `param` (or none): the handler keeps its default slot 6.
    Unknown,
}

/// Transition tracks of one message container: the native maps at
/// `[engine+0x3550]`..`[engine+0x3568]`, keyed by the container id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MessageTransitions {
    /// `type="in"` (`[engine+0x3550]`).
    pub enter: Vec<SceneTween>,
    /// `type="out"` (`[engine+0x3558]`).
    pub exit: Vec<SceneTween>,
    /// `type="show"` (`[engine+0x3560]`).
    pub show: Vec<SceneTween>,
    /// `type="hide"` (`[engine+0x3568]`).
    pub hide: Vec<SceneTween>,
}

/// Backlog transition tracks the handler keeps on the renderer
/// (`[[engine+0x6c]+0x2bc]`..`+0x2e0`), outside the per-container maps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BacklogTransitions {
    /// `type="backlog_down_in"`.
    pub down_in: Vec<SceneTween>,
    /// `type="backlog_down_out"`.
    pub down_out: Vec<SceneTween>,
    /// `type="backlog_up_in"`.
    pub up_in: Vec<SceneTween>,
    /// `type="backlog_up_out"`.
    pub up_out: Vec<SceneTween>,
}

/// The list one `scetween` tag selects by its `type` (`mode="init"` clears it,
/// `mode="add"` appends to it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransitionList {
    Enter,
    Exit,
    Show,
    Hide,
    DownIn,
    DownOut,
    UpIn,
    UpOut,
}

impl TransitionList {
    /// The eight `type` names the handler compares (0x15e3dc..0x15e878 for the
    /// container lists, 0x1600ce..0x1604f9 for the renderer lists).
    fn from_type(name: &str) -> Option<Self> {
        Some(match name {
            "in" => Self::Enter,
            "out" => Self::Exit,
            "show" => Self::Show,
            "hide" => Self::Hide,
            "backlog_down_in" => Self::DownIn,
            "backlog_down_out" => Self::DownOut,
            "backlog_up_in" => Self::UpIn,
            "backlog_up_out" => Self::UpOut,
            _ => return None,
        })
    }
}

/// Splits the `entire` prefix off one `param` and maps the base name
/// (`left` 0x7d8008 .. `rotate` 0x7d8068; `entireleft` 0x7de574 ..
/// `entirerotate` 0x7d8050).
fn scene_tween_param(raw: &str) -> (SceneTweenParam, bool) {
    const BASE: [&str; 6] = ["left", "top", "alpha", "xscale", "yscale", "rotate"];
    let (name, entire) = match raw.strip_prefix("entire") {
        Some(rest) if BASE.contains(&rest) => (rest, true),
        _ => (raw, false),
    };
    let param = match name {
        "left" => SceneTweenParam::Left,
        "top" => SceneTweenParam::Top,
        "alpha" => SceneTweenParam::Alpha,
        "xscale" => SceneTweenParam::XScale,
        "yscale" => SceneTweenParam::YScale,
        "rotate" => SceneTweenParam::Rotate,
        _ => SceneTweenParam::Unknown,
    };
    (param, entire)
}

/// `atoi` (0x6cbcef): leading whitespace and sign, then decimal digits; no
/// digits yields 0 and trailing bytes are ignored.
fn atoi(raw: &str) -> i32 {
    let raw = raw.trim_start();
    let (negative, digits) = match raw.as_bytes().first() {
        Some(b'-') => (true, &raw[1..]),
        Some(b'+') => (false, &raw[1..]),
        _ => (false, raw),
    };
    let end = digits
        .bytes()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(digits.len());
    let value = digits[..end].parse::<i64>().unwrap_or(0);
    let value = if negative { -value } else { value };
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// `atof` (0x6c879f): the longest leading decimal prefix, else 0.
fn atof(raw: &str) -> f32 {
    let raw = raw.trim_start();
    let mut end = raw.len();
    while end > 0 {
        if raw.is_char_boundary(end)
            && let Ok(value) = raw[..end].parse::<f64>()
        {
            return value as f32;
        }
        end -= 1;
    }
    0.0
}

/// The native Artemis machine.
///
/// The Lua side is [`Bindings`], the crate's one `CLua` host: Lua host calls
/// never reach the device services directly; they read the step's input and
/// clock, or enqueue tags, and every capability effect happens here in `step`,
/// where the caller's `HostServices` is borrowed.
pub struct Machine {
    pack: Arc<Pack>,
    client: ClientId,
    boot: Boot,
    lua: Lua,
    bindings: Bindings,
    frames: Vec<Frame>,
    layers: BTreeMap<u32, Layer>,
    /// The current native message-container id (`[engine+0x3450]`) and the
    /// stack `chgmsg`/`/chgmsg` keep at `[engine+0x3468]`..`[engine+0x3478]`.
    /// The id is also published as the native variable
    /// `s.current_message_layer`; the two are separate in the original too,
    /// since a script can write the variable without moving the selection.
    message_layer: Option<String>,
    message_layers: Vec<String>,
    /// Per-container draw mode the native `layered` attribute adjusts
    /// (`0x5dca30`: `layered="0"` -> -1, any other value -> +1, absent -> 0).
    message_layer_modes: BTreeMap<String, i32>,
    /// `scetween` tracks per message-container id (`[engine+0x3550]`..`+0x3568`).
    message_transitions: BTreeMap<String, MessageTransitions>,
    /// Renderer backlog `scetween` tracks (`[[engine+0x6c]+0x2bc]`..`+0x2e0`).
    backlog_transitions: BacklogTransitions,
    pending_audio: Vec<PendingAudio>,
    pending_fonts: Vec<(FontJob, String)>,
    fonts: BTreeMap<String, String>,
    /// Label of the executing item, used in failure locations.
    label: String,
    item_index: usize,
    /// Monotonic index of dispatched queued tags, for their failure locations.
    queued_index: usize,
    /// Host clock of the running step.
    now: u64,
    /// Frames advanced by this machine.
    frame: u64,
    /// Input of the running step.
    input: InputFrame,
    /// A `[wt]` yielded for queued work; the next step drains it first.
    waiting: bool,
    /// A click wait (`[wait]`/`[@]`) yielded `WaitForInput`; the next step
    /// leaves status 1 before the stream resumes.
    click_wait: bool,
    halted: bool,
}

impl Machine {
    /// Boots from the pack's own `system.ini`.
    pub fn boot(client: ClientId, pack: Pack) -> Result<Self> {
        let boot = Boot::read(&pack)?;
        Self::boot_with(client, pack, boot)
    }

    /// Boots with an explicit configuration (the adapter's `Config`).
    ///
    /// Nothing runs here: the first [`Machine::step`] executes the stream, so
    /// two boots of the same pack yield the same first wait.
    pub fn boot_with(client: ClientId, pack: Pack, boot: Boot) -> Result<Self> {
        let bytes = pack
            .open(&boot.script)
            .with_context(|| format!("BOOT script `{}` is missing from the pack", boot.script))?;
        let frame = Self::frame(&boot.script, &bytes)?;
        let mut lua = Lua::with_dialect(Dialect::Lua51);
        let pack = Arc::new(pack);
        let source: Arc<dyn ScriptSource> = pack.clone();
        let mut bindings = Bindings::new(source)?;
        bindings.set_canvas(boot.canvas);
        // The engine seeds two identity variables of its own table: the
        // framework reads `s.engineversion` (`system/init.lua:507`) and never
        // writes it, and both appear as the first two records of the shipped
        // `savedata/system.dat` with the values the identity strings carry
        // (`Rev.3083`, container version 1003). `s.savepath`/`s.datapath` hold
        // host directory names in the sample and are not seeded here.
        bindings.set_variable("s.engineversion", "3083");
        bindings.set_variable("s.savedataversion", "1003");
        // The engine registers `pluto` as a static module next to the `CLua`
        // class (module table VA 0x89411c); the framework calls it from
        // `system/adv/fileio.lua` and boot stops at the first call without it.
        crate::pluto::install(&mut lua)?;
        Ok(Self {
            pack,
            client,
            boot,
            lua,
            bindings,
            frames: vec![frame],
            layers: BTreeMap::new(),
            message_layer: None,
            message_layers: Vec::new(),
            message_layer_modes: BTreeMap::new(),
            message_transitions: BTreeMap::new(),
            backlog_transitions: BacklogTransitions::default(),
            pending_audio: Vec::new(),
            pending_fonts: Vec::new(),
            fonts: BTreeMap::new(),
            label: "first".to_string(),
            item_index: 0,
            queued_index: 0,
            now: 0,
            frame: 0,
            input: InputFrame::default(),
            waiting: false,
            click_wait: false,
            halted: false,
        })
    }

    fn frame(name: &str, bytes: &[u8]) -> Result<Frame> {
        let script = script::parse(name, bytes)?;
        let items = match script {
            Script::Tags(items) | Script::Asb(items) => items,
            Script::Lua { .. } => bail!("{name}: a tag stream is required, this is Lua source"),
        };
        let labels = items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match &item.kind {
                ItemKind::Label(name) => Some((name.clone(), index)),
                _ => None,
            })
            .collect();
        Ok(Frame {
            items: Arc::new(items),
            labels,
            at: 0,
            source: name.to_string(),
        })
    }

    /// Stage extent from `system.ini`.
    pub fn canvas(&self) -> [u32; 2] {
        self.boot.canvas
    }

    /// Boot configuration in force.
    pub fn boot_config(&self) -> &Boot {
        &self.boot
    }

    /// A Lua global of the running machine, for evidence and diagnostics.
    pub fn global(&self, name: &str) -> Value {
        self.lua.global(name)
    }

    /// The handler registered for one `e:setEventHandler` slot, if any, for
    /// evidence and diagnostics.
    pub fn event_handler(&self, slot: EventSlot) -> Option<&str> {
        self.bindings.event_handler(slot)
    }

    /// The native script status cell (`[engine+0xb60]`).
    pub fn script_status(&self) -> i64 {
        self.bindings.script_status()
    }

    /// `scetween` tracks per message-container id, as the native maps at
    /// `[engine+0x3550]`..`[engine+0x3568]` hold them. The key is the
    /// container id current when the tag ran (`[engine+0x3450]`, empty before
    /// any `chgmsg`).
    pub fn message_transitions(&self) -> &BTreeMap<String, MessageTransitions> {
        &self.message_transitions
    }

    /// Renderer backlog `scetween` tracks (`[[engine+0x6c]+0x2bc]`..`+0x2e0`).
    pub fn backlog_transitions(&self) -> &BacklogTransitions {
        &self.backlog_transitions
    }

    /// True once a `[stop]`/`[exit]` or script end was reached.
    pub fn halted(&self) -> bool {
        self.halted
    }

    /// Where the stream stands: the current label and the items consumed so
    /// far. A `[wt]` yield is reported at the position of that item.
    pub fn position(&self) -> (&str, usize) {
        (&self.label, self.item_index)
    }

    /// Advances the tag stream and the tag queue.
    pub fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        if self.halted {
            return Ok(VmYield::Halted);
        }
        self.input = input;
        self.now = host.now_ms();
        self.frame = self.frame.wrapping_add(1);
        self.bindings.advance(input, self.now, self.frame);
        // The engine's frame tick fires the registered `onEnterFrame`
        // callback once per tick (`0x14f68c`); `step` is that tick here, so
        // the fire sits between sampling the frame and driving the stream.
        self.fire_event(EventSlot::EnterFrame)?;
        self.drain_host_requests()?;
        // A click wait that yielded `WaitForInput` on the previous step leaves
        // status 1 when the stream resumes; the native status writer 0x1558a0
        // fires `onClickWaitOut` on that transition.
        if self.click_wait {
            self.click_wait = false;
            self.set_script_status(0)?;
        }
        self.poll_audio(host)?;
        self.poll_fonts(host)?;
        let mut used = 0u32;
        loop {
            if self.waiting {
                // A `[wt]` yielded for queued work: drain the queue before the
                // stream resumes.
                if !self.bindings.queue_empty() {
                    if used >= budget {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    let queued = self
                        .bindings
                        .take_tag()
                        .context("the tag queue reported work but yielded nothing")?;
                    let tag = Tag {
                        name: queued.name,
                        attrs: queued.attrs,
                        source: "queued tag".to_string(),
                        line: None,
                        index: self.queued_index,
                        label: self.label.clone(),
                    };
                    self.queued_index += 1;
                    used += 1;
                    if let Some(yielded) = self.run_tag(host, tag, Origin::Queue)? {
                        return Ok(yielded);
                    }
                    continue;
                }
                self.waiting = false;
            }
            if self.halted {
                return Ok(VmYield::Halted);
            }
            if used >= budget {
                return Ok(VmYield::BudgetExhausted);
            }
            let Some(item) = self.next_item() else {
                self.halted = true;
                return Ok(VmYield::Halted);
            };
            used += 1;
            match item.kind {
                ItemKind::Label(name) => {
                    self.label = name.clone();
                }
                ItemKind::Lua(bytes) => {
                    let located = Located {
                        source: item.source.clone(),
                        line: item.line,
                    };
                    self.run_lua_block(&located, &bytes)?;
                }
                ItemKind::Tag { name, attrs } => {
                    let tag = Tag {
                        name,
                        attrs: attrs
                            .into_iter()
                            .map(|(name, value)| (name, value.map(String::into_bytes)))
                            .collect(),
                        source: item.source.clone(),
                        line: item.line,
                        index: self.item_index,
                        label: self.label.clone(),
                    };
                    if tag.name == "wt" {
                        tag.only(&[])?;
                        if !self.bindings.queue_empty() {
                            self.waiting = true;
                            return Ok(VmYield::WaitUntil(self.now));
                        }
                        continue;
                    }
                    if let Some(yielded) = self.run_tag(host, tag, Origin::Stream)? {
                        return Ok(yielded);
                    }
                }
            }
        }
    }

    fn next_item(&mut self) -> Option<Item> {
        let frame = self.frames.last_mut()?;
        let item = frame.items.get(frame.at)?.clone();
        frame.at += 1;
        self.item_index += 1;
        Some(item)
    }

    /// Fires one registered event handler at its real engine seam.
    ///
    /// The native trigger looks the registered name up as a Lua global and
    /// calls it with `(e, argument table)` (`0x146940` builds the table via
    /// `0x1bc7a0`) and clears the slot only after a successful call
    /// (`0x14f6d8` for `onEnterFrame`), so one registration fires at most
    /// once. A missing or non-function global is the native error
    /// 「指定されたfunctionが見つかりません」(`0x1bc9a6`), which the engine
    /// logs while keeping the slot; this port fails the step by name instead
    /// (fail-visible) and likewise keeps the registration — recovery is a
    /// script fix or a re-registration.
    ///
    /// Fires one registered event handler with an empty argument table.
    fn fire_event(&mut self, slot: EventSlot) -> Result<()> {
        self.fire_event_with(slot, None)
    }

    /// Fires one registered event handler with an optional `file` argument.
    ///
    /// The native triggers are connected per face: `onEnterFrame` at the step
    /// seam (`0x14f68c`), `onClickWaitIn`/`onClickWaitOut` on the script-status
    /// transitions into and out of 1 (`0x1558a0` cases, fired by this
    /// machine's wait paths), `onSave` before the `save` tag writes
    /// (`0x1cd42a`, `{file=…}`) and `onDebugSkipOut` after a `debugSkip`
    /// fast-forward (`0x150f00`). `onLoad` stays unwired because the native
    /// `load` handler is a deliberate refusal here, and `onInputEvent` has no
    /// trigger site in `.text` (SATD-artemis-event-callbacks).
    fn fire_event_with(&mut self, slot: EventSlot, file: Option<&str>) -> Result<()> {
        let Some(name) = self.bindings.event_handler(slot).map(str::to_owned) else {
            return Ok(());
        };
        let function = self.lua.global(&name);
        ensure!(
            matches!(function, Value::Function(_)),
            "{}: the registered handler `{name}` is not a Lua global function; the \
             native trigger reports the missing function and keeps the slot \
             (0x146940/0x1bc9a6)",
            slot.name()
        );
        let arguments = self.lua.new_table();
        if let Some(file) = file {
            self.lua
                .set_field(arguments, "file", Value::bytes(file.as_bytes()))?;
        }
        self.sync_host_state();
        self.lua
            .call(
                &function,
                vec![self.bindings.object(), Value::Table(arguments)],
                &mut self.bindings,
            )
            .with_context(|| format!("{}: registered handler `{name}` failed", slot.name()))?;
        self.bindings.take_event_handler(slot);
        Ok(())
    }

    /// Publishes the frame stack to the binding layer before a Lua call, so
    /// `e:getScriptStack` reports the same cursors the machine is using.
    fn sync_host_state(&mut self) {
        let stack: Vec<(String, usize)> = self
            .frames
            .iter()
            .map(|frame| (frame.source.clone(), frame.at))
            .collect();
        self.bindings.set_script_stack(stack);
    }

    /// Applies the requests a Lua call left behind: `e:setScriptStack` and
    /// `e:debugSkip` select machine state the host layer cannot edit itself.
    fn drain_host_requests(&mut self) -> Result<()> {
        for _ in 0..16 {
            let mut progress = false;
            if let Some((file, index)) = self.bindings.take_pending_stack_set() {
                self.apply_stack_set(file, index)?;
                progress = true;
            }
            if let Some((index, label)) = self.bindings.take_pending_debug_skip() {
                self.apply_debug_skip(index, label)?;
                progress = true;
            }
            if !progress {
                return Ok(());
            }
        }
        bail!("e:setScriptStack/e:debugSkip requests did not settle after 16 rounds")
    }

    /// Writes the script status and fires the click-wait transition event of
    /// the native status writer (0x1558a0).
    fn set_script_status(&mut self, value: i64) -> Result<()> {
        if let Some(slot) = self.bindings.set_script_status(value) {
            self.fire_event(slot)?;
            self.drain_host_requests()?;
        }
        Ok(())
    }

    /// `e:setScriptStack{entry, …}`: the body (0x5c23d0) writes the last
    /// entry's `file` into `[engine+0xab0]` and its `index` into
    /// `[engine+0xac8]`. The adapter's frame identity is the executing source,
    /// so a different file is refused by name instead of silently recorded.
    fn apply_stack_set(&mut self, file: Option<String>, index: Option<i64>) -> Result<()> {
        if file.is_none() && index.is_none() {
            return Ok(());
        }
        let frame = self
            .frames
            .last_mut()
            .context("e:setScriptStack: no script frame is running")?;
        if let Some(file) = file {
            ensure!(
                file == frame.source,
                "e:setScriptStack: `{file}` is not the running frame `{}`; the native body \
                 (0x5c23d0) only records the current file at +0xab0 and never loads a script",
                frame.source
            );
        }
        if let Some(index) = index {
            ensure!(
                index >= 0 && index as usize <= frame.items.len(),
                "e:setScriptStack: index {index} is outside the running frame ({} items)",
                frame.items.len()
            );
            frame.at = index as usize;
        }
        Ok(())
    }

    /// `e:debugSkip{index=…}` / `{label=…}`: the body (0x1bea40) resolves the
    /// target into `[engine+0x33d0]`; the interpreter skips to it and fires
    /// `onDebugSkipOut` when the skip completes (0x150f00). The adapter
    /// fast-forwards the running frame to the same cursor (a target past the
    /// frame end, like the framework's `index=99999`, lands on the frame end).
    fn apply_debug_skip(&mut self, index: Option<i64>, label: Option<String>) -> Result<()> {
        let frame = self
            .frames
            .last_mut()
            .context("e:debugSkip: no script frame is running")?;
        let target = if let Some(index) = index {
            ensure!(index >= 0, "e:debugSkip: index {index} is negative");
            (index as usize).min(frame.items.len())
        } else if let Some(label) = label {
            *frame.labels.get(&label).with_context(|| {
                format!(
                    "e:debugSkip: label `{label}` names no label in `{}` (native body \
                     0x1bea40 reports the missing label at file 0x7e1a60)",
                    frame.source
                )
            })?
        } else {
            return Ok(());
        };
        frame.at = target;
        self.fire_event(EventSlot::DebugSkipOut)?;
        self.drain_host_requests()
    }

    fn run_lua_block(&mut self, item: &Located, bytes: &[u8]) -> Result<()> {
        let chunk = match item.line {
            Some(line) => format!("{}:{line}", item.source),
            None => item.source.clone(),
        };
        let function = self
            .lua
            .compile(bytes, &chunk)
            .with_context(|| format!("{chunk}: shared Lua rejected the `[lua]` block"))?;
        self.sync_host_state();
        self.lua
            .call(&function, Vec::new(), &mut self.bindings)
            .with_context(|| format!("{chunk}: `[lua]` block failed"))?;
        self.drain_host_requests()?;
        Ok(())
    }

    fn run_tag(
        &mut self,
        host: &mut dyn HostServices,
        tag: Tag,
        origin: Origin,
    ) -> Result<Option<VmYield>> {
        // A stream name the framework routes through `tags.<name>` runs that
        // handler first; `0`/`false`/`nil` lets the native handler continue.
        // See the module note and `host_map::DUAL_PRECEDENCE`.
        if origin == Origin::Stream {
            if let Some(handler) = self.bindings.lua_tag(&self.lua, &tag.name) {
                if self.call_lua_tag(handler, &tag)? {
                    return Ok(None);
                }
                if let Some(entry) = host_map::native_tag(&tag.name) {
                    return self.run_native(host, tag, entry.route);
                }
                // The framework's own handler declined a name with no native
                // row: the command is consumed with no capability effect.
                return Ok(None);
            }
        }
        if let Some(entry) = host_map::native_tag(&tag.name) {
            return self.run_native(host, tag, entry.route);
        }
        self.run_lua_tag(tag)
    }

    fn run_native(
        &mut self,
        host: &mut dyn HostServices,
        tag: Tag,
        route: Route,
    ) -> Result<Option<VmYield>> {
        match route.state() {
            State::Handled => {}
            State::Unsupported => bail!(
                "{}: native tag `{}` is unsupported: {}",
                tag.origin(),
                tag.name,
                route.reason().unwrap_or("no reason recorded")
            ),
            State::Open => bail!(
                "{}: native tag `{}` is Open: {}",
                tag.origin(),
                tag.name,
                route.reason().unwrap_or("no reason recorded")
            ),
        }
        match tag.name.as_str() {
            "jump" => {
                tag.only(&["label", "file"])?;
                let label = tag.required_attr("label")?.to_string();
                match tag.attr("file") {
                    Some(file) => {
                        let file = file.to_string();
                        let bytes = self.pack.open(&file).with_context(|| {
                            format!("{}: `jump` to missing script `{file}`", tag.origin())
                        })?;
                        let frame = Self::frame(&file, &bytes)
                            .with_context(|| format!("{}: `jump` target", tag.origin()))?;
                        self.frames.pop();
                        self.frames.push(frame);
                        self.seek(&label, &tag)?;
                    }
                    None => self.seek(&label, &tag)?,
                }
                Ok(None)
            }
            "call" => {
                tag.only(&["label"])?;
                let label = tag.required_attr("label")?.to_string();
                // A subroutine call keeps the caller's position: the new frame
                // shares the stream and label map, so `[return]` resumes after
                // the `[call]` item.
                let caller = self
                    .frames
                    .last()
                    .with_context(|| format!("{}: no script frame to call from", tag.origin()))?;
                let frame = Frame {
                    items: Arc::clone(&caller.items),
                    labels: caller.labels.clone(),
                    at: 0,
                    source: caller.source.clone(),
                };
                self.frames.push(frame);
                self.seek(&label, &tag)?;
                Ok(None)
            }
            "return" => {
                tag.only(&[])?;
                self.frames.pop();
                if self.frames.is_empty() {
                    self.halted = true;
                    return Ok(Some(VmYield::Halted));
                }
                Ok(None)
            }
            "stop" | "exit" | "EXIT" => {
                tag.only(&[])?;
                // The native handlers write their status through the same
                // cells: `stop` (0x157690) sets 3 at 0x157726, `exit`
                // (0x157f40) sets 14 at 0x157f82.
                self.set_script_status(if tag.name == "stop" { 3 } else { 14 })?;
                self.halted = true;
                Ok(Some(VmYield::Halted))
            }
            "calllua" => {
                tag.only(&["function"])?;
                let name = tag.required_attr("function")?.to_string();
                let function = self.lua.global(&name);
                ensure!(
                    matches!(function, Value::Function(_)),
                    "{}: `[calllua function=\"{name}\"]` is not a Lua function",
                    tag.origin()
                );
                self.sync_host_state();
                self.lua
                    .call(
                        &function,
                        vec![self.bindings.object()],
                        &mut self.bindings,
                    )
                    .with_context(|| {
                        format!("{}: `[calllua function=\"{name}\"]` failed", tag.origin())
                    })?;
                self.drain_host_requests()?;
                Ok(None)
            }
            // The native click wait: `[@]` handler 0x15c320 and the `wait`
            // branch of 0x15c480 both enter status 1 through the status
            // writer 0x1558a0, which fires `onClickWaitIn`; leaving 1 fires
            // `onClickWaitOut`. Neither handler reads an attribute for an
            // immediate click (the script queue supplies `time` separately).
            "wait" | "@" => {
                tag.only(&[])?;
                self.set_script_status(1)?;
                if self.input.buttons_pressed == 0 {
                    self.click_wait = true;
                    return Ok(Some(VmYield::WaitForInput));
                }
                self.set_script_status(0)?;
                Ok(None)
            }
            "lyc" => {
                self.create_layer(host, &tag)?;
                Ok(None)
            }
            "lydel" => {
                self.remove_layer(host, &tag)?;
                Ok(None)
            }
            "lysave" => {
                tag.only(&["id"])?;
                let id = u32::try_from(tag.required_int("id")?)
                    .with_context(|| format!("{}: tag `lysave`: `id` out of range", tag.origin()))?;
                let layer = *self.layers.get(&id).with_context(|| {
                    format!("{}: tag `lysave`: no layer {id} exists", tag.origin())
                })?;
                host.begin_layer_prefix_image(self.client, self.boot.canvas, [layer.z, layer.z + 1])
                    .with_context(|| format!("{}: tag `lysave` layer {id}", tag.origin()))?;
                Ok(None)
            }
            "takess" => {
                tag.only(&[])?;
                host.begin_canvas_image(self.client, 0)
                    .with_context(|| format!("{}: tag `takess`", tag.origin()))?;
                Ok(None)
            }
            "savess" => {
                tag.only(&[])?;
                host.begin_frame_capture(self.client)
                    .with_context(|| format!("{}: tag `savess`", tag.origin()))?;
                Ok(None)
            }
            "splay" | "seplay" | "voice" => {
                self.play_audio(host, &tag)?;
                Ok(None)
            }
            "sstop" | "sestop" | "/voice" => {
                tag.only(&[])?;
                self.stop_audio(host, &tag)?;
                Ok(None)
            }
            "fontinit" => {
                self.load_font(host, &tag)?;
                Ok(None)
            }
            "var" => {
                self.set_variable(host, &tag)?;
                Ok(None)
            }
            "chgmsg" | "/chgmsg" => {
                self.select_message_layer(&tag)?;
                Ok(None)
            }
            "scetween" => {
                self.update_scene_tween(&tag)?;
                Ok(None)
            }
            "save" => {
                self.write_save(host, &tag)?;
                Ok(None)
            }
            // The native `flip` (RVA 0x172810) tests the engine's stop flag and
            // calls the renderer's present; it reads no attribute at all. The
            // host presents one frame per step, so naming that boundary is the
            // whole contract -- attributes are ignored exactly as the native
            // body ignores its parameter.
            "flip" => Ok(None),
            other => bail!(
                "{}: native tag `{other}` is marked handled but has no dispatcher; \
                 the contract table and the dispatcher disagree",
                tag.origin()
            ),
        }
    }

    fn seek(&mut self, label: &str, tag: &Tag) -> Result<()> {
        let frame = self
            .frames
            .last_mut()
            .with_context(|| format!("{}: no script frame to seek in", tag.origin()))?;
        let at = *frame.labels.get(label).with_context(|| {
            format!(
                "{}: `{}` names no label in `{}`",
                tag.origin(),
                label,
                frame.source
            )
        })?;
        frame.at = at;
        self.label = label.to_string();
        Ok(())
    }

    /// Resolve one pack path through the `e:setMagicPath` table.
    ///
    /// The script layer writes `name→prefix` (`system/init.lua:530`) and
    /// addresses entries as `":name/rest"`; a name the table does not hold
    /// fails the consumer by name with both the key and the original path.
    fn resolve_pack_path(&self, tag: &Tag, file: &str) -> Result<String> {
        match self.bindings.resolve_magic_path(file) {
            MagicPath::Plain(plain) => Ok(plain),
            MagicPath::Resolved(resolved) => Ok(resolved),
            MagicPath::Unknown { name, path } => bail!(
                "{}: tag `{}`: magic path name `{name}` is not bound (path `{path}`); \
                 the script must call e:setMagicPath before the tag runs",
                tag.origin(),
                tag.name
            ),
        }
    }

    fn create_layer(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        // The native handler (RVA 0x166f90) reads exactly six literals: `file`
        // (0x7d8a68), `width` (0x7d8014), `height` (0x7d801c), `color`
        // (0x7d8120), `mask` (0x7dea5c) and `id` (0x7de38c). `path` is not a
        // `lyc` field at all: the framework composes `path..file` in Lua
        // before it queues the tag (`system/adv/image.lua:29,41`), so it is
        // outside the native vocabulary like any other unknown attribute.
        tag.only(&["id", "file", "width", "height", "color", "mask"])?;
        for attribute in ["width", "height", "color", "mask"] {
            if let Some(value) = tag.attr(attribute) {
                bail!(
                    "{}: tag `lyc`: `{attribute}=\"{}\"` names a native field of the \
                     image-less layer path (handler 0x166f90); the adapter has no shared \
                     mapping for a solid-color or masked layer, so it refuses by name",
                    tag.origin(),
                    value
                );
            }
        }
        let id = u32::try_from(tag.required_int("id")?)
            .with_context(|| format!("{}: tag `lyc`: `id` out of range", tag.origin()))?;
        let file = self.resolve_pack_path(tag, &tag.required_attr("file")?.into_owned())?;
        let bytes = self
            .pack
            .open(&file)
            .with_context(|| format!("{}: tag `lyc`: the pack holds no `{file}`", tag.origin()))?;
        let uploaded = host
            .upload_encoded_image(self.client, id, &file, &bytes)
            .with_context(|| format!("{}: tag `lyc` image `{file}`", tag.origin()))?;
        let z = i32::try_from(id)
            .with_context(|| format!("{}: tag `lyc`: `id` too large", tag.origin()))?;
        self.layers.insert(id, Layer { z });
        let bounds = Rect {
            x: 0,
            y: 0,
            width: uploaded.size[0],
            height: uploaded.size[1],
        };
        let node = VisualNode {
            z,
            visual: Visual::Sprite(Sprite {
                asset: uploaded.path,
                bounds,
                tint: Color([255, 255, 255, 255]),
            }),
        };
        host.submit(self.client, &[Command::PutVisual { id, node }])
            .with_context(|| format!("{}: tag `lyc` scene submission", tag.origin()))?;
        Ok(())
    }

    fn remove_layer(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["id"])?;
        let id = u32::try_from(tag.required_int("id")?)
            .with_context(|| format!("{}: tag `lydel`: `id` out of range", tag.origin()))?;
        ensure!(
            self.layers.remove(&id).is_some(),
            "{}: tag `lydel`: no layer {id} exists",
            tag.origin()
        );
        host.submit(self.client, &[Command::RemoveVisual { id }])
            .with_context(|| format!("{}: tag `lydel` scene submission", tag.origin()))?;
        Ok(())
    }

    fn play_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["file", "loop", "vol"])?;
        let channel = match tag.name.as_str() {
            "splay" => BGM_CHANNEL,
            "seplay" => SFX_CHANNEL,
            _ => VOICE_CHANNEL,
        };
        let file = tag.required_attr("file")?.into_owned();
        let file = self.resolve_pack_path(tag, &file)?;
        let bytes = self.pack.open(&file).with_context(|| {
            format!(
                "{}: tag `{}`: the pack holds no `{file}`",
                tag.origin(),
                tag.name
            )
        })?;
        let looping = tag.int("loop")?.unwrap_or(0) != 0;
        let volume = tag.int("vol")?.unwrap_or(100);
        // The native volume unit is not established, so the adapter accepts a
        // percentage and refuses anything else rather than rescaling silently.
        ensure!(
            (0..=100).contains(&volume),
            "{}: tag `{}`: `vol` {volume} is outside the percent range 0..=100; the native \
             volume unit is not established, so it is not rescaled",
            tag.origin(),
            tag.name
        );
        let mut parameters = AudioParameters {
            gain: volume as f32 / 100.,
            looping,
            ..AudioParameters::default()
        };
        if channel == VOICE_CHANNEL {
            parameters.bus = crysirror_core::service::PcmBus::Voice;
        } else if channel == BGM_CHANNEL {
            parameters.bus = crysirror_core::service::PcmBus::Music;
        }
        let playing = host
            .audio_playing(self.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if playing {
            let replaced = host
                .audio_info(self.client, channel)
                .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
            log::debug!(
                target: "crysirror_artemis",
                "channel {channel} replaced; previous transport observed: {}",
                replaced.is_some()
            );
        }
        let ticket = host
            .begin_encoded_audio_resource(
                self.client,
                &file,
                EncodedAudio {
                    bytes: bytes.into(),
                    frame_limit: None,
                },
                false,
            )
            .with_context(|| format!("{}: tag `{}` resource `{file}`", tag.origin(), tag.name))?;
        self.pending_audio.push(PendingAudio {
            channel,
            ticket,
            stage: Stage::Resource,
            parameters,
        });
        Ok(())
    }

    fn stop_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let channel = match tag.name.as_str() {
            "sstop" => BGM_CHANNEL,
            "sestop" => SFX_CHANNEL,
            _ => VOICE_CHANNEL,
        };
        let playing = host
            .audio_playing(self.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if !playing {
            return Ok(());
        }
        let ticket = host
            .begin_audio(
                self.client,
                AudioRequest::Stop {
                    channel,
                    fade_ms: 0.,
                },
            )
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        self.pending_audio.push(PendingAudio {
            channel,
            ticket,
            stage: Stage::Voice,
            parameters: AudioParameters::default(),
        });
        Ok(())
    }

    /// The native `var` tag: writes one variable of the engine's own table.
    ///
    /// The handler at RVA 0x178380 reads `name`, `data` and `system`
    /// (`data`/`name`/`system` literals at 0x1784be/0x178514/0x178599; the
    /// `writelocal` and `var_exist` branches are not established). A `data`
    /// attribute stores its value; a `system` attribute stores the answer of
    /// one query listed in [`host_map::SYSTEM_QUERIES`], whose comparison and
    /// value come from the handler body. Any other query fails visibly with its
    /// key and the handler RVA instead of inventing a value.
    fn set_variable(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["name", "data", "system", "id"])?;
        let name = tag.required_attr("name")?.to_string();
        if let Some(data) = tag.attr_bytes("data") {
            self.bindings.set_variable(&name, data);
            return Ok(());
        }
        let Some(query) = tag.attr("system") else {
            bail!(
                "{}: tag `var`: one of `data` or `system` is required (handler {:#x})",
                tag.origin(),
                host_map::VAR_HANDLER
            )
        };
        let Some(entry) = host_map::system_query(&query) else {
            bail!(
                "{}: tag `var`: `system=\"{query}\"` is Open: only `os`, `screen_width`, \
                 `screen_height` and `fullscreen` are established system queries \
                 (handler {:#x})",
                tag.origin(),
                host_map::VAR_HANDLER
            )
        };
        let value = match entry.value {
            host_map::SystemValue::Text(text) => text.to_string(),
            host_map::SystemValue::Integer => match query.as_ref() {
                "screen_width" => self.boot.canvas[0].to_string(),
                "screen_height" => self.boot.canvas[1].to_string(),
                other => bail!(
                    "{}: tag `var`: `system=\"{other}\"` is recorded as an integer query but \
                     has no dispatcher (handler {:#x})",
                    tag.origin(),
                    host_map::VAR_HANDLER
                ),
            },
            host_map::SystemValue::Flag => match query.as_ref() {
                // The native branch reads the window's fullscreen flag (vtable
                // slot +0x54, `mov al, [ecx+0x5c]`). The host owns the window,
                // so its observation is the value; an unpublished observation
                // is a named failure, never an assumed windowed mode.
                "fullscreen" => match host.window_fullscreen(self.client).with_context(|| {
                    format!("{}: tag `var`: `system=\"fullscreen\"`", tag.origin())
                })? {
                    Some(true) => "1".to_string(),
                    Some(false) => "0".to_string(),
                    None => bail!(
                        "{}: tag `var`: `system=\"fullscreen\"` is Open: the host publishes no \
                         fullscreen observation (handler {:#x})",
                        tag.origin(),
                        host_map::VAR_HANDLER
                    ),
                },
                other => bail!(
                    "{}: tag `var`: `system=\"{other}\"` is recorded as a flag query but has \
                     no dispatcher (handler {:#x})",
                    tag.origin(),
                    host_map::VAR_HANDLER
                ),
            },
        };
        self.bindings.set_variable(&name, &value);
        Ok(())
    }

    /// The native `chgmsg` / `/chgmsg` pair (handlers RVA 0x162590 / 0x162ba0).
    ///
    /// `chgmsg` selects the engine's current message container: it pushes the
    /// previous id on the container stack unless `stack="0"`, then publishes
    /// the new id as `s.current_message_layer`. `/chgmsg` pops the stack and
    /// republishes the restored id; an empty stack is the native logged error,
    /// which leaves the selection unchanged and continues.
    ///
    /// The container record itself (position, size, face, text area) is not
    /// created here: the original copies its default record and the text tags
    /// inside the container write the layout, and those tags stay Open. The
    /// `layered` attribute stores the container's draw mode (-1/0/+1); the
    /// draw path that consumes it is part of the same Open layout contract.
    /// The `id`-less minting is not established and fails by name.
    fn select_message_layer(&mut self, tag: &Tag) -> Result<()> {
        if tag.name == "/chgmsg" {
            tag.only(&[])?;
            let Some(previous) = self.message_layers.pop() else {
                // The native handler logs the mismatched-tag message
                // (file 0x3de870) and returns without touching the selection.
                return Ok(());
            };
            self.message_layer = if previous.is_empty() {
                None
            } else {
                Some(previous.clone())
            };
            self.bindings
                .set_variable(host_map::MESSAGE_LAYER_VARIABLE, &previous);
            return Ok(());
        }
        tag.only(host_map::CHGMSG_ATTRIBUTES)?;
        let Some(id) = tag.attr("id") else {
            bail!(
                "{}: tag `chgmsg`: `id` is absent; the native handler mints an integer \
                 through the engine generator 0x57ed00 and copies the default container, \
                 which is not established (handler {:#x})",
                tag.origin(),
                host_map::CHGMSG_HANDLER
            )
        };
        if tag.attr("stack").as_deref() != Some("0") {
            self.message_layers
                .push(self.message_layer.clone().unwrap_or_default());
        }
        self.message_layer = Some(id.to_string());
        // The native helper `0x5dca30` adjusts the selected container
        // record's draw mode: `layered="0"` stores -1, any other value +1,
        // and an absent attribute leaves the record's mode at its default 0.
        if let Some(layered) = tag.attr("layered") {
            let mode = if layered == "0" { -1 } else { 1 };
            self.message_layer_modes.insert(id.to_string(), mode);
        }
        self.bindings
            .set_variable(host_map::MESSAGE_LAYER_VARIABLE, id.as_bytes());
        Ok(())
    }

    /// The native `scetween` handler (RVA 0x15e2c0).
    ///
    /// `mode="init"` clears the transition list selected by `type`; `mode="add"`
    /// parses one track and appends it to the same list. The lists are the
    /// per-container maps at `[engine+0x3550]`..`[engine+0x3568]`, keyed by the
    /// current container id `[engine+0x3450]`, and the renderer backlog vectors
    /// at `[[engine+0x6c]+0x2bc]`..`+0x2e0`. Any other `mode` or `type` is the
    /// native epilogue at 0x16053d, i.e. a no-op. The draw path that plays the
    /// stored tracks is not established; only the parsed spec is state here.
    fn update_scene_tween(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::SCETWEEN_ATTRIBUTES)?;
        match tag.attr("mode").as_deref().unwrap_or_default() {
            "init" => self.init_scene_tween(tag),
            "add" => self.add_scene_tween(tag),
            _ => Ok(()),
        }
    }

    /// The transition record of the container selected by `[engine+0x3450]`,
    /// created on first use exactly like the native map `operator[]`.
    fn current_transitions(&mut self) -> &mut MessageTransitions {
        let container = self.message_layer.clone().unwrap_or_default();
        self.message_transitions.entry(container).or_default()
    }

    fn init_scene_tween(&mut self, tag: &Tag) -> Result<()> {
        let Some(kind) = tag.attr("type") else {
            return Ok(());
        };
        match TransitionList::from_type(&kind) {
            Some(TransitionList::Enter) => self.current_transitions().enter.clear(),
            Some(TransitionList::Exit) => self.current_transitions().exit.clear(),
            Some(TransitionList::Show) => self.current_transitions().show.clear(),
            Some(TransitionList::Hide) => self.current_transitions().hide.clear(),
            Some(TransitionList::DownIn) => self.backlog_transitions.down_in.clear(),
            Some(TransitionList::DownOut) => self.backlog_transitions.down_out.clear(),
            Some(TransitionList::UpIn) => self.backlog_transitions.up_in.clear(),
            Some(TransitionList::UpOut) => self.backlog_transitions.up_out.clear(),
            None => {}
        }
        Ok(())
    }

    fn add_scene_tween(&mut self, tag: &Tag) -> Result<()> {
        let Some(kind) = tag.attr("type") else {
            return Ok(());
        };
        let Some(list) = TransitionList::from_type(&kind) else {
            // The handler matches `type` again before appending; a value
            // outside the eight names falls to the epilogue at 0x16053d.
            return Ok(());
        };
        let (param, entire) =
            scene_tween_param(tag.attr("param").as_deref().unwrap_or_default());
        // Every native `ease` compare falls through to the same default when
        // none matches, and that slot is only ever written on a match: the
        // track would carry an uninitialized ordinal. Refuse the branch.
        let Some(ease) = host_map::SCETWEEN_EASES
            .iter()
            .copied()
            .find(|name| tag.attr("ease").as_deref() == Some(*name))
        else {
            bail!(
                "{}: tag `scetween`: `ease` is absent or not one of the 31 native names; an \
                 unmatched value leaves the handler's stored ordinal uninitialized \
                 (comparisons 0x15f030..0x15fd74, handler {:#x})",
                tag.origin(),
                host_map::SCETWEEN_HANDLER
            )
        };
        let mut diff = atof(tag.attr("diff").as_deref().unwrap_or_default());
        diff = match param {
            SceneTweenParam::Alpha => diff / 255.0,
            SceneTweenParam::XScale | SceneTweenParam::YScale => diff / 100.0,
            SceneTweenParam::Left | SceneTweenParam::Top | SceneTweenParam::Rotate | SceneTweenParam::Unknown => diff,
        };
        let tween = SceneTween {
            param,
            entire,
            ease,
            diff,
            time: atoi(
                tag.attr("time")
                    .or_else(|| tag.attr("msec"))
                    .as_deref()
                    .unwrap_or_default(),
            ),
            delay: atoi(tag.attr("delay").as_deref().unwrap_or_default()),
            random_delay: tag
                .attr("randomdelay")
                .is_some_and(|value| value.as_ref() != "0"),
        };
        match list {
            TransitionList::Enter => self.current_transitions().enter.push(tween),
            TransitionList::Exit => self.current_transitions().exit.push(tween),
            TransitionList::Show => self.current_transitions().show.push(tween),
            TransitionList::Hide => self.current_transitions().hide.push(tween),
            TransitionList::DownIn => self.backlog_transitions.down_in.push(tween),
            TransitionList::DownOut => self.backlog_transitions.down_out.push(tween),
            TransitionList::UpIn => self.backlog_transitions.up_in.push(tween),
            TransitionList::UpOut => self.backlog_transitions.up_out.push(tween),
        }
        Ok(())
    }

    /// The native `save` tag (handler RVA 0x15a800).
    ///
    /// The handler reads one attribute, `file` (literal 0x7d8a68). The
    /// variable manager it delegates to (RVA 0x1cd3c0) writes the named file
    /// under `SaveDataPath` as a `BOWS` container and then always refreshes
    /// `saveg.dat` (`BOWG`, the global store) and `system.dat` (`BOWX`, the
    /// system store) — `push 0x47`/`push 0x58` beside those two name literals
    /// at RVA 0x1cd77d..0x1cd82b. Without a name only the two default files
    /// are written. `eq` is not read by the native handler: it is the Lua
    /// `tag()` helper's queue selector (`system/adv/func.lua:4-7`) and travels
    /// inside the command table.
    ///
    /// Variables split by the two-character prefixes `g.`, `s.` and `t.`
    /// (adjacent literals at file 0x3d6f04): `g.*` go to the global store,
    /// `s.*` to the system store, `t.*` are temporary and never persisted, and
    /// every other name is slot ("data") store content. The writes go to the
    /// client Save capability under `SAVEPATH`, never to the game install.
    ///
    /// The record section is the established part of the payload; the native
    /// script-position section and the stream tail are not established and are
    /// registered in `SATD.md`, so this writer does not fabricate them.
    fn write_save(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(host_map::SAVE_ATTRIBUTES)?;
        // The native save routine fires `onSave` from inside the variable
        // manager's save entry (0x1cd42a) with `{file=…}` before the
        // containers are written; the registration is one-shot.
        let file = tag.attr("file").map(|value| value.into_owned()).unwrap_or_default();
        self.fire_event_with(EventSlot::Save, Some(&file))?;
        self.drain_host_requests()?;
        let mut data = Vec::new();
        let mut global = Vec::new();
        let mut system = Vec::new();
        for (name, value) in self.bindings.variables() {
            let record = (name.clone(), value.clone());
            match save::classify(name) {
                save::Store::Global => global.push(record),
                save::Store::System => system.push(record),
                save::Store::Temp => {}
                save::Store::Data => data.push(record),
            }
        }
        let storage = host.storage(self.client).map_err(|error| {
            anyhow::anyhow!(
                "{}: tag `save`: the client Save capability is unavailable: {error}",
                tag.origin()
            )
        })?;
        if let Some(file) = tag.attr("file") {
            let file = save::file_name(&file)?;
            self.store_save(
                storage.as_ref(),
                tag,
                file,
                save::Container::Slot,
                &data,
            )?;
        }
        self.store_save(
            storage.as_ref(),
            tag,
            save::GLOBAL_FILE,
            save::Container::Global,
            &global,
        )?;
        self.store_save(
            storage.as_ref(),
            tag,
            save::SYSTEM_FILE,
            save::Container::System,
            &system,
        )?;
        Ok(())
    }

    /// Writes one container below `SAVEPATH` in the client Save mount.
    fn store_save(
        &self,
        storage: &dyn ClientStorage,
        tag: &Tag,
        file: &str,
        container: save::Container,
        records: &[(String, Vec<u8>)],
    ) -> Result<()> {
        let relative = format!("{}/{}", self.boot.save_path, file);
        let path = VfsPath::new(Mount::Save, &relative).map_err(|error| {
            anyhow::anyhow!(
                "{}: tag `save`: `{relative}` is not a client Save path: {error}",
                tag.origin()
            )
        })?;
        let bytes = save::encode(container, records)
            .with_context(|| format!("{}: tag `save`: `{relative}`", tag.origin()))?;
        storage.write_atomic(&path, &bytes).map_err(|error| {
            anyhow::anyhow!(
                "{}: tag `save`: writing `{relative}` to the client Save mount failed: {error}",
                tag.origin()
            )
        })?;
        log::debug!(
            target: "crysirror_artemis",
            "saved {relative}: {} records, {} bytes container {:?}",
            records.len(),
            bytes.len(),
            container
        );
        Ok(())
    }

    fn load_font(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["file", "name"])?;
        let file = tag.required_attr("file")?.to_string();
        let alias = tag
            .attr("name")
            .map(|value| value.into_owned())
            .unwrap_or_else(|| file.clone());
        let bytes = self.pack.open(&file).with_context(|| {
            format!(
                "{}: tag `fontinit`: the pack holds no `{file}`",
                tag.origin()
            )
        })?;
        let library = host
            .font_library(self.client)
            .with_context(|| format!("{}: tag `fontinit`", tag.origin()))?;
        let job = library
            .begin(FontLoadSpec {
                name: alias.clone(),
                source: FontLoadSource::Bytes(bytes.into()),
                face_index: 0,
            })
            .with_context(|| format!("{}: tag `fontinit` face `{alias}`", tag.origin()))?;
        self.pending_fonts.push((job, alias));
        Ok(())
    }

    fn poll_audio(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut index = 0;
        while index < self.pending_audio.len() {
            let pending = self.pending_audio[index].clone();
            let client = self.client;
            match pending.stage {
                Stage::Resource => {
                    let receipt = host.audio_resource_preparation(client, pending.ticket)?;
                    match receipt.phase {
                        AudioPreparePhase::Pending => {
                            index += 1;
                            continue;
                        }
                        AudioPreparePhase::Failed => {
                            self.pending_audio.remove(index);
                            bail!(
                                "audio resource preparation failed on channel {}: {}",
                                pending.channel,
                                receipt.error.unwrap_or_else(|| "no error recorded".into())
                            );
                        }
                        AudioPreparePhase::Ready => {
                            let resource = receipt.resource.with_context(|| {
                                format!(
                                    "audio resource ready without a handle on channel {}",
                                    pending.channel
                                )
                            })?;
                            host.release_audio_resource_preparation(client, pending.ticket)?;
                            let ticket = host.begin_audio(
                                client,
                                AudioRequest::PlayResource {
                                    channel: pending.channel,
                                    resource,
                                    parameters: pending.parameters.clone(),
                                },
                            )?;
                            self.pending_audio[index] = PendingAudio {
                                channel: pending.channel,
                                ticket,
                                stage: Stage::Voice,
                                parameters: pending.parameters,
                            };
                            index += 1;
                            continue;
                        }
                    }
                }
                Stage::Voice => {
                    let receipt = host.audio_preparation(client, pending.ticket)?;
                    match receipt.phase {
                        AudioPreparePhase::Pending => {
                            index += 1;
                            continue;
                        }
                        AudioPreparePhase::Failed => {
                            self.pending_audio.remove(index);
                            bail!(
                                "audio publication failed on channel {}: {}",
                                pending.channel,
                                receipt.error.unwrap_or_else(|| "no error recorded".into())
                            );
                        }
                        AudioPreparePhase::Ready => {
                            self.pending_audio.remove(index);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn poll_fonts(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.pending_fonts.is_empty() {
            return Ok(());
        }
        let library = host.font_library(self.client)?;
        let mut index = 0;
        while index < self.pending_fonts.len() {
            let (job, alias) = self.pending_fonts[index].clone();
            match library.status(job)? {
                crysirror_core::service::FontLoadState::Pending => index += 1,
                crysirror_core::service::FontLoadState::Ready(info) => {
                    self.fonts.insert(alias, info.alias);
                    self.pending_fonts.remove(index);
                }
                crysirror_core::service::FontLoadState::Failed(error) => {
                    self.pending_fonts.remove(index);
                    bail!("font `{alias}` failed to load: {error}");
                }
            }
        }
        Ok(())
    }

    /// The command table a `tags.<name>` handler receives.
    ///
    /// Element 1 is the tag name. A named attribute keeps its name; a bare
    /// word in `.iet` (`[loading off logo]`) is the positional argument at that
    /// slot, and the native readers key those `"0"`, `"1"`, … — `.asb` stores
    /// the same keys and `system/adv/func.lua` reads `p["0"]`/`p["1"]`.
    fn command_table(&mut self, tag: &Tag) -> Result<Value> {
        let command = self.lua.new_table();
        self.lua
            .table_mut(command)?
            .set_key(Key::Int(1), Value::str(&tag.name));
        let mut positional = 0usize;
        for (name, value) in &tag.attrs {
            match value {
                Some(value) => self.lua.set_field(command, name, Value::bytes(value))?,
                None => {
                    let key = positional.to_string();
                    positional += 1;
                    self.lua.set_field(command, &key, Value::str(name))?;
                }
            }
        }
        Ok(Value::Table(command))
    }

    fn run_lua_tag(&mut self, tag: Tag) -> Result<Option<VmYield>> {
        let Some(handler) = self.bindings.lua_tag(&self.lua, &tag.name) else {
            bail!(
                "{}: unknown tag `{}`: the native catalogue has no entry and the handler table \
                 installed by `e:setTagFilter` has no `{}` function",
                tag.origin(),
                tag.name,
                tag.name
            );
        };
        if !matches!(handler, Value::Function(_)) {
            bail!(
                "{}: unknown tag `{}`: the native catalogue has no entry and `tags.{}` is \
                 not a function",
                tag.origin(),
                tag.name,
                tag.name
            );
        }
        self.call_lua_tag(handler, &tag)?;
        Ok(None)
    }

    /// Calls one `tags.<name>` handler and reports whether it consumed the tag.
    ///
    /// The game's handlers are declared `function tags.<name>(e, param)`
    /// (`system/extend/script.lua`, 112 definitions) and return `1` for
    /// "handled" and `0` for "let the native handler run"
    /// (`system/adv/system.lua:248-304`: `tags.jump`/`tags.call` return 0
    /// unless `cond` suppresses the command, `tags.stop` returns 0 unless the
    /// skip must be cancelled). A handler that returns nothing (like
    /// `tags.wt`) counts as consumed: the script did its work.
    fn call_lua_tag(&mut self, handler: Value, tag: &Tag) -> Result<bool> {
        let command = self.command_table(tag)?;
        self.sync_host_state();
        let returned = self
            .lua
            .call(
                &handler,
                vec![self.bindings.object(), command],
                &mut self.bindings,
            )
            .with_context(|| {
                format!("{}: Lua handler `tags.{}` failed", tag.origin(), tag.name)
            })?;
        self.drain_host_requests()?;
        Ok(match returned.first() {
            Some(Value::Bool(value)) => *value,
            Some(Value::Int(value)) => *value != 0,
            Some(Value::Num(value)) => *value != 0.,
            _ => true,
        })
    }

    /// Bounded JSON diagnostics for the runtime's inspection surface.
    pub fn diagnostics(&self) -> Vec<u8> {
        let unlisted: serde_json::Map<String, serde_json::Value> = self
            .bindings
            .diagnostics()
            .iter()
            .map(|(name, count)| (name.clone(), serde_json::Value::from(*count)))
            .collect();
        let report = serde_json::json!({
            "engine": "artemis",
            "boot": self.boot.script,
            "canvas": self.boot.canvas,
            "fps": self.boot.fps,
            "labels": self.frames.last().map(|frame| frame.labels.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
            "frame": self.frame,
            "queued": self.bindings.queued().len(),
            "layers": self.layers.keys().copied().collect::<Vec<_>>(),
            "pending_audio": self.pending_audio.len(),
            "fonts": self.fonts.keys().cloned().collect::<Vec<_>>(),
            "unlisted_methods": unlisted,
        });
        serde_json::to_vec(&report).unwrap_or_default()
    }
}
