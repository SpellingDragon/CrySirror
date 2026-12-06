//! Player factory for the Aoi `AOIEV8` executor (`vm`), `adopt` mode.
//!
//! The adapter is a thin shell: it mounts the game directory through
//! [`crate::archive::mount_archives`] (shared `aoi/vfs` reader), opens the boot
//! script and forwards [`crysirror_core::vm::VmAdapter`] calls to
//! [`crate::vm::Machine`]. Nothing here renders, mixes or decodes: draws go out
//! as `Command::PutVisual` after the shared `aoi/iph` decoder ran, and audio as
//! `Command::PlayAudio`/`StopAudio`.
//!
//! The boot path is the native one measured for SP.1: `0x422ce0` allocates the
//! `GameStart` task and `0x422d72` calls `0x402334(work, "pro.box", 0, 0)`, so
//! the configured container/entry pair is what a `crysirror play` boot opens.
//! The title is a native task (`0x409d51`), not a script draw: once that script
//! runs off its code section, [`AoiVm::step`] allocates [`crate::native::TitleTask`]
//! and drives its four-segment chain (scroll, background, assembly, poll) one
//! frame per call, consuming the host `InputFrame` through the machine's
//! AGS.dll input block. A menu dispatch either opens the `GameStart` script in
//! the same step, ends the session (`_AgsexSystemEnd`) or fails by name — no
//! sub-task that has no host mapping is faked.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use crysirror_core::service::{HostServices, InputFrame};
use crysirror_core::state::ClientId;
use crysirror_core::vm::{VmAdapter, VmYield};
use crysirror_runtime::AdapterRegistry;
use crysirror_runtime::model::ClientSpec;
use crysirror_runtime::runtime::VmFactory;
use serde::{Deserialize, Serialize};

use crate::archive::{Mount, mount_archives};
use crate::vm::{Machine, OpenSyscall};

/// Adapter id registered in [`AdapterRegistry`].
pub const ENGINE_ID: &str = "aoi";

/// Boot configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Game directory that holds the `*.vfs` archives. Read-only.
    pub root: String,
    /// BOX8 container opened at boot (`0x402334` first argument).
    pub container: String,
    /// Entry inside that container (`0x4024b7` index 0 in the native boot).
    pub entry: String,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.root.is_empty() && self.root.len() <= 1024 && !self.root.contains('\0'),
            "aoi game root"
        );
        ensure!(
            !self.container.is_empty()
                && self.container.len() <= 64
                && !self.container.contains(['/', '\\', '\0']),
            "aoi boot container"
        );
        ensure!(
            !self.entry.is_empty()
                && self.entry.len() <= 64
                && !self.entry.contains(['/', '\\', '\0']),
            "aoi boot entry"
        );
        Ok(())
    }
}

/// One Aoi client.
pub struct AoiVm {
    client: ClientId,
    mount: Mount,
    machine: Machine,
    /// The boot script halted once and its `Title` task took over.
    title_begun: bool,
    /// The session ended (`_AgsexSystemEnd` or the post-menu script ran out).
    finished: bool,
    last_error: Option<String>,
}

impl AoiVm {
    /// Mount `root` and open the boot script. No host side effect.
    pub fn new(client: ClientId, config: &Config) -> Result<Self> {
        config.validate()?;
        let mount = mount_archives(&PathBuf::from(&config.root), client)
            .with_context(|| format!("mount {}", config.root))?;
        let script = mount
            .script(&config.container, &config.entry)
            .with_context(|| format!("boot script {}/{}", config.container, config.entry))?;
        let machine = Machine::load(script)?;
        Ok(Self {
            client,
            mount,
            machine,
            title_begun: false,
            finished: false,
            last_error: None,
        })
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// Mutable access for the input gate lock and snapshot tests.
    pub fn machine_mut(&mut self) -> &mut Machine {
        &mut self.machine
    }

    pub fn mount(&self) -> &Mount {
        &self.mount
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// `0x40a1a9`: dispatch the poll segment's hit entry.
    ///
    /// `GameStart` (`0x422ce0`) opens `pro.box/pro00.txt` through the same
    /// mount a script call uses and runs it in this step, so the first game
    /// frame reaches the presenter; `_AgsexSystemEnd` ends the session. The
    /// other three slots have no host behaviour and fail by name.
    fn dispatch(
        &mut self,
        action: crate::ui::MenuAction,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        match action {
            crate::ui::MenuAction::GameStart => {
                let script = crate::native::game_start(&self.mount).map_err(|error| {
                    let text = format!("{error:#}");
                    self.last_error = Some(text);
                    vm_error(error)
                })?;
                self.machine = Machine::load(script).map_err(|error| {
                    let text = format!("{error:#}");
                    self.last_error = Some(text);
                    vm_error(error)
                })?;
                let outcome = self
                    .machine
                    .step(host, input, budget.max(1), &self.mount, self.client)
                    .map_err(|error| {
                        let text = format!("{error:#}");
                        self.last_error = Some(text);
                        vm_error(error)
                    })?;
                if outcome == VmYield::Halted {
                    self.finished = true;
                }
                Ok(if self.finished {
                    VmYield::Halted
                } else {
                    outcome
                })
            }
            crate::ui::MenuAction::SystemEnd => {
                self.finished = true;
                Ok(VmYield::Halted)
            }
            other => {
                let text = format!(
                    "{} dispatches no host behaviour in this adapter",
                    other.native()
                );
                self.last_error = Some(text);
                Err(crysirror_core::Error::Unsupported(other.native()))
            }
        }
    }
}

fn vm_error(error: anyhow::Error) -> crysirror_core::Error {
    match error.downcast_ref::<OpenSyscall>() {
        Some(open) => crysirror_core::Error::Unsupported(open.id),
        None => crysirror_core::Error::Io(format!("{error:#}")),
    }
}

impl VmAdapter for AoiVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn snapshot_schema(&self) -> u32 {
        2
    }

    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        if self.finished {
            return Ok(VmYield::Halted);
        }
        // The `GameStart` script is over: the `Title` task owns the session.
        // One call is one frame of its chain, so the host pumps input at its
        // own frame rate and the poll segment sees the same pointer/keys.
        if self.machine.halted() {
            if !self.machine.has_title() {
                self.finished = true;
                return Ok(VmYield::Halted);
            }
            let tick = self
                .machine
                .title_step(host, input, &self.mount, self.client)
                .map_err(|error| {
                    let text = format!("{error:#}");
                    self.last_error = Some(text);
                    vm_error(error)
                })?;
            return match tick {
                crate::native::TitleTick::Waiting => Ok(VmYield::WaitForInput),
                crate::native::TitleTick::Dispatched(action) => {
                    self.dispatch(action, host, input, budget)
                }
            };
        }
        let outcome = self
            .machine
            .step(host, input, budget.max(1), &self.mount, self.client)
            .map_err(|error| {
                let text = format!("{error:#}");
                self.last_error = Some(text);
                vm_error(error)
            })?;
        if outcome != VmYield::Halted {
            return Ok(outcome);
        }
        if self.title_begun {
            // A script that ran out after the title menu dispatched is the end
            // of this session, not a second boot.
            self.finished = true;
            return Ok(VmYield::Halted);
        }
        // `GameStart` ended where the native boot chains the next task, so this
        // is the one hand-over: the title task starts (its scroll paint goes
        // out here) and the session stays up.
        self.machine
            .begin_title(host, &self.mount, self.client)
            .map_err(|error| {
                let text = format!("{error:#}");
                self.last_error = Some(text);
                vm_error(error)
            })?;
        self.title_begun = true;
        Ok(VmYield::WaitForInput)
    }

    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Ok(self.machine.snapshot())
    }

    fn restore(&mut self, bytes: &[u8]) -> crysirror_core::Result<()> {
        self.machine
            .restore(bytes)
            .map_err(|error| crysirror_core::Error::Io(format!("{error:#}")))
    }

    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "engine": ENGINE_ID,
            "script": self.machine.script().label,
            "pc": self.machine.pc(),
            "unit": self.machine.unit(),
            "depth": self.machine.depth(),
            "draws": self.machine.draws().len(),
            "recorded": self.machine.unmapped().len(),
            "slots": self.machine.slots().len(),
            "counters": self.machine.counters().len(),
            "flags": self.machine.flags().len(),
            "title": self.machine.title().map(|title| format!("{:?}", title.phase())),
            "wait": self.machine.wait().map(|wait| wait.counter),
            "error": self.last_error,
        }))
        .unwrap_or_default()
    }
}

struct Factory;

impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "Aoi executes native AOIEV8 scripts, not data VM actions"
        );
        let config: Config = serde_json::from_value(spec.config.clone()).context("aoi config")?;
        Ok(Box::new(AoiVm::new(client, &config)?))
    }
}

/// Register the `aoi` factory. Called from `crysirror-launch`'s registry.
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))
}
