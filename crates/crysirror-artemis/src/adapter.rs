//! Player factory for the Artemis Rev.3083 tag-stream machine (`vm`).
//!
//! The volumes are opened through the client's asset capability on the first
//! [`VmAdapter::step`], not in [`VmFactory::create`]: `create` receives no host,
//! so a mount there could only use an ambient filesystem path. Keeping the
//! stream handles client-scoped also keeps network sources working.
use crate::pfs::{self, Pack};
use crate::provider::PackProvider;
use crate::snapshot;
use crate::vm::{Boot, Machine};
use anyhow::{bail, ensure, Result};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame},
    state::ClientId,
    vm::{VmAdapter, VmYield},
    Error,
};
use crysirror_runtime::{model::ClientSpec, runtime::VmFactory, AdapterRegistry};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The only ABI profile with sample evidence.
pub const PROFILE: &str = "artemis-pf8-v1";

fn default_fps() -> u32 {
    60
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// ABI profile; only [`PROFILE`] has evidence in this sample.
    pub profile: String,
    /// `BOOT` start-up script, pack-relative.
    pub boot: String,
    /// `WIDTH`/`HEIGHT` stage extent.
    pub canvas: [u32; 2],
    /// `FPS` start-up rate; 60 when `system.ini` omits the key.
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// `SAVEPATH` write scope.
    pub save_path: String,
    /// `pf8` volumes in mount order, asset-root relative: `root.pfs` first,
    /// then `root.pfs.NNN` ascending. A later volume overrides an earlier name.
    pub volumes: Vec<String>,
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.profile == PROFILE, "unsupported Artemis ABI profile `{}`", self.profile);
        ensure!(
            VfsPath::new(Mount::Asset, &self.boot)?.relative() == self.boot,
            "Artemis BOOT script is not a canonical pack path: `{}`",
            self.boot
        );
        ensure!(self.canvas.iter().all(|axis| (1..=8192).contains(axis)), "Artemis canvas dimensions");
        ensure!((1..=240).contains(&self.fps), "Artemis frame rate");
        ensure!(
            VfsPath::new(Mount::Save, &self.save_path)?.relative() == self.save_path,
            "Artemis SAVEPATH is not a canonical write scope: `{}`",
            self.save_path
        );
        ensure!(!self.volumes.is_empty() && self.volumes.len() <= 8, "Artemis volume list");
        // Mount order decides which payload wins, so a shuffled list would
        // silently read a different game.
        ensure!(self.volumes[0] == pfs::BASE_VOLUME, "Artemis volumes must start with `{}`", pfs::BASE_VOLUME);
        let mut previous: Option<u64> = None;
        for name in &self.volumes[1..] {
            ensure!(
                VfsPath::new(Mount::Asset, name)?.relative() == name,
                "Artemis volume is not a canonical pack path: `{name}`"
            );
            let digits = name
                .strip_prefix(pfs::BASE_VOLUME)
                .and_then(|rest| rest.strip_prefix('.'))
                .filter(|suffix| !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()));
            let Some(digits) = digits else {
                bail!("Artemis patch volume `{name}` is not `{}` plus a numeric suffix", pfs::BASE_VOLUME);
            };
            let number = digits.parse::<u64>()?;
            ensure!(
                previous.is_none_or(|previous| number > previous),
                "Artemis patch volumes must ascend: `{name}`"
            );
            previous = Some(number);
        }
        Ok(())
    }
}

/// The native Artemis machine behind the shared adapter port.
pub struct ArtemisVm {
    client: ClientId,
    config: Config,
    /// Present once the capability streams are mounted and the boot stream is
    /// loaded; every `Open` contract surfaces through `step` errors.
    machine: Option<Machine>,
    /// A snapshot whose envelope and payload were validated by [`restore`]
    /// before the volumes were mounted (the runtime restores into a freshly
    /// created adapter). The frames' pack entries are checked when the machine
    /// mounts, before any instruction runs.
    ///
    /// [`restore`]: VmAdapter::restore
    pending_restore: Option<Vec<u8>>,
    /// Last step failure, repeated in diagnostics.
    last_error: Option<String>,
}

impl ArtemisVm {
    fn new(client: ClientId, config: Config) -> Self {
        Self {
            client,
            config,
            machine: None,
            pending_restore: None,
            last_error: None,
        }
    }

    /// Mounts the configured volumes from the client's asset capability and
    /// boots the pack's start-up stream.
    ///
    /// Reads are streamed: every volume stays a ranged capability reader, so
    /// the 3 GB sample pack is never copied into memory.
    fn mount(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let storage = host
            .storage(self.client)
            .map_err(|error| anyhow::anyhow!("Artemis asset capability: {error}"))?;
        let mut volumes = Vec::with_capacity(self.config.volumes.len());
        for name in &self.config.volumes {
            let path = VfsPath::new(Mount::Asset, name)?;
            let source = storage
                .open_read(&path)
                .map_err(|error| anyhow::anyhow!("Artemis volume `{name}`: {error}"))?;
            volumes.push((name.clone(), source));
        }
        let pack: Pack = pfs::mount_readers(volumes)?;
        let boot = Boot {
            script: self.config.boot.clone(),
            canvas: self.config.canvas,
            fps: self.config.fps,
            save_path: self.config.save_path.clone(),
        };
        let mut machine = Machine::boot_with(self.client, pack, boot)?;
        machine.set_save_storage(storage.clone());
        if self.pending_restore.is_none() {
            machine.preload_profile_saves(storage.as_ref())?;
        }
        // The native layer tree draws pack entries where they are stored, so
        // the pack is mounted in the client's asset namespace once: every
        // later `lyc` references the entry by path instead of publishing a
        // copy through `upload_encoded_image`.
        host.mount_asset_provider(
            self.client,
            "",
            Arc::new(PackProvider::new(machine.pack().clone())),
        )
        .map_err(|error| anyhow::anyhow!("Artemis asset provider: {error}"))?;
        self.machine = Some(machine);
        Ok(())
    }

    fn failure(&mut self, error: anyhow::Error) -> Error {
        let error = format!("{error:#}");
        self.last_error = Some(error.clone());
        Error::Io(error)
    }

    /// A refusal that keeps the detailed reason in [`Self::last_error`]: the
    /// core error variants carry `&'static str`, so the typed answer names the
    /// operation while `diagnostics` keeps the whole cause.
    fn refusal(&mut self, kind: &'static str, error: anyhow::Error) -> Error {
        self.last_error = Some(format!("{kind}: {error:#}"));
        Error::Invalid(kind)
    }
}

impl VmAdapter for ArtemisVm {

    /// The framework boot runs several Lua files and the tag stream to its
    /// first named gate; the 1024-instruction default would stretch that over
    /// minutes at one step per frame. The host clamps this to 100_000.
    fn instruction_budget(&self) -> u32 {
        100_000
    }
    fn engine_id(&self) -> &'static str {
        "artemis"
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    /// Dormant boot phase: the volumes are read through the host capability,
    /// which only `step` receives.
    fn preparation_pending(&self) -> bool {
        self.machine.is_none()
    }
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        if self.machine.is_none() {
            if let Err(error) = self.mount(host) {
                return Err(self.failure(error));
            }
            // A snapshot staged before the mount is applied here, before any
            // instruction of the freshly booted stream runs. The mount tick
            // still yields without executing, exactly like a plain boot.
            if let Some(bytes) = self.pending_restore.take() {
                let machine = self.machine.as_mut().expect("machine mounted above");
                if let Err(error) = machine.restore_bytes(&bytes) {
                    return Err(self.refusal("artemis snapshot restore", error));
                }
            }
            // Ready now; the boot stream itself starts on the next tick.
            return Ok(VmYield::BudgetExhausted);
        }
        let machine = self.machine.as_mut().expect("machine mounted above");
        match machine.step(host, input, budget.max(1)) {
            Ok(yielded) => Ok(yielded),
            Err(error) => Err(self.failure(error)),
        }
    }
    /// Serializes the adapter-owned session state: the script stack (source
    /// and cursor per frame), the native variable store, the declarative layer
    /// tree and the tag/flag records. No raw GPU or host handle enters the
    /// payload.
    ///
    /// A snapshot is taken only at a safepoint. While an audio/font/image
    /// worker ticket, a civil-clock query or an unapplied
    /// `e:setScriptStack`/`e:debugSkip` request is live the machine refuses by
    /// name; the exact cause is logged and repeated in `diagnostics`.
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        let Some(machine) = &self.machine else {
            return Err(Error::Unsupported(
                "Artemis snapshot before boot: the volumes are mounted on the first step, so \
                 the session has no state to capture yet",
            ));
        };
        machine.snapshot_bytes().map_err(|error| {
            log::debug!(
                target: "crysirror_artemis",
                "snapshot refused: {error:#}"
            );
            Error::Unsupported(
                "Artemis snapshot: the machine is not at a safepoint (a worker ticket or an \
                 unapplied host request is live); the reason is in diagnostics and the log",
            )
        })
    }

    /// Validates the whole snapshot and then replaces the live session state in
    /// one commit.
    ///
    /// A truncated payload, a foreign magic, a wrong schema, a missing script
    /// entry, an out-of-range cursor or a malformed binding state all fail
    /// before the first assignment, so the running session keeps its variables,
    /// layers and cursors unchanged. When the machine is not mounted yet (the
    /// runtime restores into a freshly created adapter), the validated bytes
    /// are staged and applied by the mount tick before any instruction runs.
    fn restore(&mut self, bytes: &[u8]) -> crysirror_core::Result<()> {
        let session = match snapshot::decode(bytes) {
            Ok(session) => session,
            Err(error) => return Err(self.refusal("artemis snapshot restore", error)),
        };
        match self.machine.as_mut() {
            Some(machine) => match machine.restore_session(session) {
                Ok(()) => Ok(()),
                Err(error) => Err(self.refusal("artemis snapshot restore", error)),
            },
            None => {
                self.pending_restore = Some(bytes.to_vec());
                Ok(())
            }
        }
    }

    /// No generated asset exists after a restore: every layer names a pack
    /// entry and the mount publishes the pack once as the client asset
    /// provider, which the mount tick after a staged restore repeats. Nothing
    /// is uploaded, so there is nothing to rebuild at the restricted host.
    fn restore_resources(&mut self, _host: &mut dyn HostServices) -> crysirror_core::Result<()> {
        Ok(())
    }

    /// Exports the native named slot container (`BOWS`) of the data store.
    ///
    /// The native manager writes three files; `saveg.dat`/`system.dat` are
    /// profile stores it refreshes on every save, so the per-slot original file
    /// is the `BOWS` container alone. The bytes parse back through
    /// [`crate::save::parse`] to the same records.
    fn export_original_save(&mut self) -> crysirror_core::Result<Vec<u8>> {
        let Some(machine) = self.machine.as_mut() else {
            return Err(Error::Unsupported(
                "Artemis original save export before boot: there is no variable store yet",
            ));
        };
        machine
            .export_slot_container()
            .map_err(|error| Error::Io(format!("Artemis original save export: {error:#}")))
    }

    /// Imports one native container (`BOWS`, `BOWG` or `BOWX`) after parsing
    /// and validating it in full; a corrupt payload leaves the live variable
    /// store untouched, which is what makes the import transactional.
    fn import_original_save(&mut self, bytes: &[u8]) -> crysirror_core::Result<()> {
        let Some(machine) = self.machine.as_mut() else {
            return Err(Error::Unsupported(
                "Artemis original save import before boot: there is no variable store yet",
            ));
        };
        machine
            .import_container(bytes)
            .map_err(|error| Error::Io(format!("Artemis original save import: {error:#}")))
    }

    fn original_save_import_is_transactional(&self) -> bool {
        true
    }
    fn diagnostics(&self) -> Vec<u8> {
        let mut report = match &self.machine {
            Some(machine) => {
                let mut report = serde_json::from_slice(&machine.diagnostics())
                    .unwrap_or_else(|_| serde_json::json!({"engine": "artemis"}));
                report["booted"] = serde_json::Value::Bool(true);
                report
            }
            None => serde_json::json!({
                "engine": "artemis",
                "booted": false,
                "profile": self.config.profile,
                "boot": self.config.boot,
                "canvas": self.config.canvas,
                "fps": self.config.fps,
                "save_path": self.config.save_path,
                "volumes": self.config.volumes,
            }),
        };
        report["snapshot_schema"] = serde_json::Value::from(self.snapshot_schema());
        report["restore_staged"] = serde_json::Value::Bool(self.pending_restore.is_some());
        if let Some(error) = &self.last_error {
            report["error"] = serde_json::Value::String(error.clone());
        }
        serde_json::to_vec(&report).unwrap_or_default()
    }
}

pub struct Factory;
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(spec.program.is_empty(), "Artemis executes native tag streams, not data VM actions");
        let config: Config = serde_json::from_value(spec.config.clone())?;
        config.validate()?;
        Ok(Box::new(ArtemisVm::new(client, config)))
    }
}

pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register("artemis", Arc::new(Factory))
}
