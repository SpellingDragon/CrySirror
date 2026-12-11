// SPDX-License-Identifier: MPL-2.0
//! The media manager's playback state and its shared-scene command batching.
//!
//! Script-side calls (`MediaManager.musicPlay`/`musicStop`/`soundPlay`/
//! `soundStop`/`resetMusicList`/volume setters) queue onto the lent
//! [`AudioState`]; the adapter drains them at the hook boundary into
//! `Command::PlayAudio`/`StopAudio`/`SetAudioGain` over the shared host service.
//!
//! Handle resolution follows `game.exe` `0x406C60`:
//! * channel `0` is BGM (`project+0x510[0]` = `data.dts` group 30,
//!   `project+0x518[0]` = `runtime.rts` set B slot 0);
//! * channels `1..=8` are SE slots `0..8` (`project+0x510[1]` = `data.dts`
//!   group 31, `project+0x518[1]` = `runtime.rts` set B slot 1);
//! * `0x20000` is an unassigned no-op (`0x406CFC -> 0x4071A9`), `0x30000` stops
//!   the BGM channel (`0x406D0C -> 0x406D48`), and `0x40000` is resume.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Result, bail, ensure};
use crysirror_core::service::HostServices;
use crysirror_core::state::{AudioVoice, ClientId, Command};

use crate::sound::{
    self, ProjectAudioLibrary, SoundKind, SoundPool, SoundProvider, SoundTable, SoundTarget,
    UNSET_REFERENCE,
};

/// The BGM channel.
pub const MUSIC_CHANNEL: u32 = 0;
/// The first SE channel; the manager's slot `i` uses `SE_CHANNEL + i`.
pub const SE_CHANNEL: u32 = 1;
/// Sound slots the port maps onto channels.
pub const SE_SLOTS: u32 = 8;

/// One call the script side queued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaCall {
    MusicPlay {
        first: u32,
        reference: u32,
        play_type: i32,
    },
    MusicStop {
        stop_type: i32,
        speed: i32,
    },
    MusicReset,
    SoundPlay {
        first: u32,
        reference: u32,
        slot: i32,
    },
    SoundStop {
        slot: i32,
        all: bool,
    },
    Volume {
        slot: usize,
    },
}

/// The client's media-manager state.
pub struct AudioState {
    client: ClientId,
    table: Option<Result<SoundTable, String>>,
    runtime: Option<Result<(Arc<[u8]>, SoundPool), String>>,
    project: Option<Result<Arc<ProjectAudioLibrary>, String>>,
    provider: Option<Arc<SoundProvider>>,
    mounted: bool,
    mount_error: Option<String>,
    volumes: [u16; 3],
    pending: Vec<MediaCall>,
    music: Option<(u32, u32)>,
    sounds: BTreeMap<u32, (u32, u32)>,
    gaps: Vec<String>,
}

impl AudioState {
    pub fn new(client: ClientId) -> Self {
        Self {
            client,
            table: None,
            runtime: None,
            project: None,
            provider: None,
            mounted: false,
            mount_error: None,
            volumes: [1000; 3],
            pending: Vec::new(),
            music: None,
            sounds: BTreeMap::new(),
            gaps: Vec::new(),
        }
    }

    pub fn client(&self) -> ClientId {
        self.client
    }

    pub fn install_table(&mut self, table: Result<SoundTable, String>) {
        self.table = Some(table);
    }

    /// Install the runtime audio pool (`runtime.rts` set B slots 0 and 1).
    pub fn install_pool(&mut self, bytes: Arc<[u8]>) {
        let decoded = SoundPool::decode(&bytes)
            .map(|pool| (bytes, pool))
            .map_err(|error| format!("{error:#}"));
        if let Err(reason) = &decoded {
            self.note_gap(format!("runtime.rts audio pool: {reason}"));
        }
        self.runtime = Some(decoded);
        self.rebuild_provider();
    }

    /// Install the project audio library (`data.dts` bulk groups 30 and 31).
    pub fn install_project_library(&mut self, library: Result<ProjectAudioLibrary, String>) {
        let wrapped = library.map(Arc::new);
        if let Err(reason) = &wrapped {
            self.note_gap(format!("data.dts project audio library: {reason}"));
        }
        self.project = Some(wrapped);
        self.rebuild_provider();
    }

    fn rebuild_provider(&mut self) {
        let runtime = match &self.runtime {
            Some(Ok((bytes, pool))) => Some((Arc::clone(bytes), pool.clone())),
            _ => None,
        };
        let project = match &self.project {
            Some(Ok(lib)) => Some(Arc::clone(lib)),
            _ => None,
        };
        if runtime.is_some() || project.is_some() {
            self.provider = Some(Arc::new(SoundProvider::new(runtime, project)));
        } else {
            self.provider = None;
        }
    }

    pub fn table(&self) -> Result<&SoundTable> {
        match &self.table {
            None => bail!("srpgstudio audio: the project sound table is not decoded yet"),
            Some(Ok(table)) => Ok(table),
            Some(Err(reason)) => bail!("srpgstudio audio: the project sound table: {reason}"),
        }
    }

    pub fn runtime_pool(&self) -> Result<&SoundPool> {
        match &self.runtime {
            None => bail!("srpgstudio audio: runtime.rts is not decoded yet"),
            Some(Ok((_, pool))) => Ok(pool),
            Some(Err(reason)) => bail!("srpgstudio audio: runtime.rts: {reason}"),
        }
    }

    pub fn project_library(&self) -> Result<&ProjectAudioLibrary> {
        match &self.project {
            None => bail!("srpgstudio audio: data.dts audio groups are not indexed yet"),
            Some(Ok(lib)) => Ok(lib),
            Some(Err(reason)) => bail!("srpgstudio audio: data.dts audio groups: {reason}"),
        }
    }

    /// Resolve `root.querySoundHandle(key)` to its native `(first, reference)`
    /// pair. An unknown key fails by name with the table's offset.
    pub fn resolve_key(&self, key: &str) -> Result<(u32, u32)> {
        let table = self.table()?;
        let record = table.record(key).ok_or_else(|| {
            anyhow::anyhow!(
                "srpgstudio audio: root.querySoundHandle({key:?}) names no record in the {} \
                 record project sound table at {:#x}",
                table.records().len(),
                table.offset
            )
        })?;
        record.target()?;
        Ok((record.first, record.reference))
    }

    pub fn queue(&mut self, call: MediaCall) {
        self.pending.push(call);
    }

    pub fn set_volume(&mut self, slot: usize, value: i32) -> Result<()> {
        ensure!(
            slot < 3,
            "srpgstudio audio: volume slot {slot} is not one of three"
        );
        ensure!(
            (0..=255).contains(&value),
            "srpgstudio audio: volume {value} is outside 0..=255"
        );
        let milli = u16::try_from(value * 1000 / 255).expect("0..=1000");
        self.volumes[slot] = milli;
        self.queue(MediaCall::Volume { slot });
        Ok(())
    }

    pub fn volume(&self, slot: usize) -> u16 {
        self.volumes.get(slot).copied().unwrap_or(1000)
    }

    /// The active BGM's `(first, reference)`, or `(0, UNSET_REFERENCE)` when silent.
    pub fn active_music_raw(&self) -> (u32, u32) {
        self.music.unwrap_or((0, UNSET_REFERENCE))
    }

    pub fn gaps(&self) -> &[String] {
        &self.gaps
    }

    fn note_gap(&mut self, message: String) {
        if !self.gaps.contains(&message) {
            log::warn!("srpgstudio audio: {message}");
            self.gaps.push(message);
        }
    }

    /// Drain the queued calls into one command batch.
    pub fn drain(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let calls = std::mem::take(&mut self.pending);
        let mut commands = Vec::new();
        for call in calls {
            self.apply(call, host, &mut commands)?;
        }
        if !commands.is_empty() {
            host.submit(self.client, &commands)?;
        }
        Ok(())
    }

    fn apply(
        &mut self,
        call: MediaCall,
        host: &mut dyn HostServices,
        commands: &mut Vec<Command>,
    ) -> Result<()> {
        match call {
            MediaCall::MusicPlay {
                first,
                reference,
                play_type,
            } => self.play_music(first, reference, play_type, host, commands),
            MediaCall::MusicStop { stop_type, speed } => {
                if !(0..=2).contains(&stop_type) {
                    bail!("srpgstudio audio: musicStop type {stop_type} is outside 0..=2");
                }
                if stop_type == 2 {
                    self.note_gap(
                        "MediaManager.musicStop(PAUSE): the shared scene service has no pause \
                         command; the BGM channel stops instead"
                            .to_string(),
                    );
                }
                if speed != 0 {
                    self.note_gap(format!(
                        "MediaManager.musicStop(speed {speed}): the shared scene service has no \
                         fade; the BGM channel stops immediately"
                    ));
                }
                self.stop_music(commands);
                Ok(())
            }
            MediaCall::MusicReset => {
                self.stop_music(commands);
                Ok(())
            }
            MediaCall::SoundPlay {
                first,
                reference,
                slot,
            } => {
                let channel = se_channel(slot)?;
                self.play_sound(first, reference, channel, host, commands)
            }
            MediaCall::SoundStop { slot, all } => {
                if all && slot == 0 {
                    for channel in self.sounds.keys().copied().collect::<Vec<_>>() {
                        commands.push(Command::StopAudio { channel });
                    }
                    self.sounds.clear();
                    return Ok(());
                }
                let channel = se_channel(slot)?;
                if self.sounds.remove(&channel).is_some() {
                    commands.push(Command::StopAudio { channel });
                }
                Ok(())
            }
            MediaCall::Volume { slot } => {
                if slot == 0 {
                    if self.music.is_some() {
                        commands.push(Command::SetAudioGain {
                            channel: MUSIC_CHANNEL,
                            gain_milli: self.volumes[0],
                        });
                    }
                } else if slot == 1 {
                    for channel in self.sounds.keys() {
                        commands.push(Command::SetAudioGain {
                            channel: *channel,
                            gain_milli: self.volumes[1],
                        });
                    }
                }
                Ok(())
            }
        }
    }

    fn stop_music(&mut self, commands: &mut Vec<Command>) {
        if let Some((_, reference)) = self.music.take() {
            log::info!("srpgstudio audio: stop BGM {reference:#010x}");
            commands.push(Command::StopAudio {
                channel: MUSIC_CHANNEL,
            });
        }
    }

    fn play_music(
        &mut self,
        first: u32,
        reference: u32,
        play_type: i32,
        host: &mut dyn HostServices,
        commands: &mut Vec<Command>,
    ) -> Result<()> {
        ensure!(
            (0..=2).contains(&play_type),
            "srpgstudio audio: musicPlay type {play_type} is outside 0..=2"
        );
        let target = SoundTarget::from_raw(first, reference)?;
        match target {
            SoundTarget::Unassigned => {
                // `0x406CFC -> 0x4071A9`: unassigned reference 0x20000 returns
                // immediately without stopping the current BGM.
                self.note_gap(
                    "musicPlay received unassigned handle 0x20000 (native no-op)".to_string(),
                );
                Ok(())
            }
            SoundTarget::Stop => {
                self.stop_music(commands);
                Ok(())
            }
            SoundTarget::Resume => {
                self.note_gap(
                    "musicPlay received resume handle 0x40000 (shared scene has no pause/resume)"
                        .to_string(),
                );
                Ok(())
            }
            SoundTarget::RuntimePool { id } | SoundTarget::ProjectLibrary { id } => {
                let media_kind = match self.resolve_media(target, SoundKind::Music) {
                    Ok(kind) => kind,
                    Err(error) => {
                        // `0x406D38..0x406D48`: missing BGM record stops BGM cleanly.
                        self.stop_music(commands);
                        self.note_gap(format!(
                            "BGM target {target:?} (id {id}) is not present in this copy: {error:#}"
                        ));
                        return Ok(());
                    }
                };
                self.ensure_mounted(host)?;
                let asset = sound::asset_path_for(target, SoundKind::Music, media_kind)?;
                let looping = play_type != 2;
                log::info!(
                    "srpgstudio audio: play BGM {} (ref {reference:#010x}, looping {looping})",
                    asset.relative()
                );
                commands.push(Command::PlayAudio {
                    channel: MUSIC_CHANNEL,
                    voice: AudioVoice {
                        asset,
                        looping,
                        gain_milli: self.volumes[0],
                    },
                });
                self.music = Some((first, reference));
                Ok(())
            }
        }
    }

    fn play_sound(
        &mut self,
        first: u32,
        reference: u32,
        channel: u32,
        host: &mut dyn HostServices,
        commands: &mut Vec<Command>,
    ) -> Result<()> {
        let target = SoundTarget::from_raw(first, reference)?;
        match target {
            SoundTarget::Unassigned | SoundTarget::Stop | SoundTarget::Resume => Ok(()),
            SoundTarget::RuntimePool { id } | SoundTarget::ProjectLibrary { id } => {
                let media_kind = match self.resolve_media(target, SoundKind::Sound) {
                    Ok(kind) => kind,
                    Err(error) => {
                        // `0x406D42 -> 0x4071A9`: missing SE record returns cleanly.
                        self.note_gap(format!(
                            "SE target {target:?} (id {id}) is not present in this copy: {error:#}"
                        ));
                        return Ok(());
                    }
                };
                self.ensure_mounted(host)?;
                let asset = sound::asset_path_for(target, SoundKind::Sound, media_kind)?;
                log::info!(
                    "srpgstudio audio: play SE {} (ref {reference:#010x}, channel {channel})",
                    asset.relative()
                );
                commands.push(Command::PlayAudio {
                    channel,
                    voice: AudioVoice {
                        asset,
                        looping: false,
                        gain_milli: self.volumes[1],
                    },
                });
                self.sounds.insert(channel, (first, reference));
                Ok(())
            }
        }
    }

    fn resolve_media(
        &self,
        target: SoundTarget,
        kind: SoundKind,
    ) -> Result<crate::media::MediaKind> {
        match target {
            SoundTarget::RuntimePool { id } => Ok(self.runtime_pool()?.division_for(kind, id)?.kind),
            SoundTarget::ProjectLibrary { id } => Ok(self.project_library()?.record(kind, id)?.kind),
            other => bail!("srpgstudio audio: {other:?} has no media payload"),
        }
    }

    /// Mount the sound asset provider once.
    pub fn mount(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.ensure_mounted(host)
    }

    fn ensure_mounted(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.mounted {
            return Ok(());
        }
        if let Some(reason) = &self.mount_error {
            bail!("srpgstudio audio: the sound asset provider is not mounted: {reason}");
        }
        let Some(provider) = self.provider.clone() else {
            bail!(
                "srpgstudio audio: neither runtime.rts nor data.dts audio groups are available as \
                 assets"
            );
        };
        match host.mount_asset_provider(self.client, "", provider) {
            Ok(()) => {
                self.mounted = true;
                Ok(())
            }
            Err(error) => {
                let reason = format!(
                    "host.mount_asset_provider rejected the srpgstudio sound provider: {error}"
                );
                self.mount_error = Some(reason.clone());
                bail!("srpgstudio audio: {reason}")
            }
        }
    }

    pub fn target_of(&self, key: &str) -> Result<SoundTarget> {
        let (first, reference) = self.resolve_key(key)?;
        SoundTarget::from_raw(first, reference)
    }

    pub fn kind_of(&self, key: &str) -> Result<SoundKind> {
        let table = self.table()?;
        table
            .record(key)
            .map(|record| record.kind)
            .ok_or_else(|| anyhow::anyhow!("srpgstudio audio: sound key {key:?} is not in the table"))
    }
}

fn se_channel(slot: i32) -> Result<u32> {
    ensure!(
        (0..SE_SLOTS as i32).contains(&slot),
        "srpgstudio audio: sound slot {slot} is outside 0..{SE_SLOTS}"
    );
    Ok(SE_CHANNEL + slot as u32)
}

thread_local! {
    static AUDIO: RefCell<Option<Rc<RefCell<AudioState>>>> = const { RefCell::new(None) };
}

/// Lend the adapter's audio state for one hook call.
pub struct AudioScope {
    previous: Option<Rc<RefCell<AudioState>>>,
}

impl Drop for AudioScope {
    fn drop(&mut self) {
        let previous = self.previous.take();
        AUDIO.with(|slot| *slot.borrow_mut() = previous);
    }
}

pub fn lend(state: Rc<RefCell<AudioState>>) -> AudioScope {
    let previous = AUDIO.with(|slot| slot.replace(Some(state)));
    AudioScope { previous }
}

fn with_state<R>(f: impl FnOnce(&mut AudioState) -> Result<R>) -> Result<R> {
    let Some(state) = AUDIO.with(|slot| slot.borrow().clone()) else {
        bail!("srpgstudio audio: a media manager call ran with no audio state lent");
    };
    f(&mut state.borrow_mut())
}

/// Queue a script-side media call.
pub fn queue(call: MediaCall) -> Result<()> {
    with_state(|state| {
        state.queue(call);
        Ok(())
    })
}

/// Resolve a project sound table key to its native `(first, reference)` pair.
pub fn resolve_key(key: &str) -> Result<(u32, u32)> {
    with_state(|state| state.resolve_key(key))
}

/// Apply one of the three volume setters.
pub fn set_volume(slot: usize, value: i32) -> Result<()> {
    with_state(|state| state.set_volume(slot, value))
}

/// The active BGM's `(first, reference)`, or `(0, UNSET_REFERENCE)` when silent.
pub fn active_music_raw() -> (u32, u32) {
    AUDIO.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|state| state.borrow().active_music_raw())
            .unwrap_or((0, UNSET_REFERENCE))
    })
}
