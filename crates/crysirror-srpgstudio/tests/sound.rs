// SPDX-License-Identifier: MPL-2.0
//! Project sound table, runtime set-B pool, project audio library (data.dts
//! groups 30/31), IScriptResourceHandle, and media-manager playback.
//!
//! Synthetic tests build minimal SRTS/SDTS fixtures; retail tests read one
//! copy only through `SRPG_CENSUS_GAME` and never write under it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crysirror_core::path::VfsPath;
use crysirror_core::service::{
    FileSystem, FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSpec, FontLoadState,
    HostServices, InputFrame, UploadedImage, buttons,
};
use crysirror_core::state::{ClientId, Command, Limits, SceneState};
use crysirror_core::vfs::VfsProvider;
use crysirror_core::vm::VmAdapter;
use crysirror_runtime::model::ClientSpec;
use crysirror_runtime::runtime::VmFactory;
use crysirror_srpgstudio::adapter::{ENGINE_ID, Factory};
use crysirror_srpgstudio::archive::sdts::{
    DATA_BASE, GROUP_TABLE_LEN, GROUP_TABLE_OFFSET, HEADER_LEN, MAGIC as SDTS_MAGIC,
    NAME_LENGTH_OFFSET, VERSION as SDTS_VERSION, read_data_section, read_header,
};
use crysirror_srpgstudio::archive::srts::PoolSet;
use crysirror_srpgstudio::audio::{AudioState, MediaCall};
use crysirror_srpgstudio::crypto::{
    decrypt, derive_data_schedule, derive_record_schedule, record_material,
};
use crysirror_srpgstudio::event::DataSection;
use crysirror_srpgstudio::map_list;
use crysirror_srpgstudio::media::{self, MediaKind};
use crysirror_srpgstudio::sound::{
    self, PROJECT_MUSIC_GROUP, PROJECT_SOUND_GROUP, ProjectAudioLibrary, STOP_REFERENCE, SoundKind,
    SoundPool, SoundProvider, SoundTarget, UNSET_REFERENCE,
};

const MATERIAL: [u8; 16] = [
    0x53, 0x52, 0x50, 0x47, 0x2D, 0x73, 0x6F, 0x75, 0x6E, 0x64, 0x2D, 0x66, 0x69, 0x78, 0x74, 0x75,
];

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect()
}

fn utf16z(text: &str) -> Vec<u8> {
    let mut bytes = utf16(text);
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

fn text(value: &str) -> Vec<u8> {
    let body = utf16(value);
    let mut bytes = (body.len() as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(&body);
    bytes
}

fn record(id: u32, first: u32, reference: u32, class: u32, display: &str, key: &str) -> Vec<u8> {
    let mut bytes = id.to_le_bytes().to_vec();
    bytes.extend_from_slice(&first.to_le_bytes());
    bytes.extend_from_slice(&reference.to_le_bytes());
    bytes.extend_from_slice(&class.to_le_bytes());
    bytes.extend_from_slice(&text(display));
    bytes.extend_from_slice(&text(key));
    bytes
}

fn table(records: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = (records.len() as u32).to_le_bytes().to_vec();
    for record in records {
        bytes.extend_from_slice(record);
    }
    bytes
}

fn section(table_bytes: &[u8]) -> DataSection {
    let mut bytes = MATERIAL.to_vec();
    bytes.extend_from_slice(&238u32.to_le_bytes());
    bytes.extend_from_slice(table_bytes);
    DataSection::open(bytes, &MATERIAL).expect("fixture data section")
}

fn structural_ogg() -> Vec<u8> {
    let mut page = Vec::new();
    page.extend_from_slice(b"OggS");
    page.push(0);
    page.push(0x02);
    page.extend_from_slice(&0u64.to_le_bytes());
    page.extend_from_slice(&1u32.to_le_bytes());
    page.extend_from_slice(&0u32.to_le_bytes());
    page.extend_from_slice(&0u32.to_le_bytes());
    page.push(1);
    page.push(4);
    page.extend_from_slice(&[0x01, 0x76, 0x6F, 0x72]);
    page
}

/// A minimal valid 16-bit PCM stereo WAV (44100 Hz, 16 frames of silence) that
/// `crysirror-audio` decodes end-to-end.
fn valid_wav() -> Vec<u8> {
    let frames = 16u32;
    let data_bytes = frames * 4;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&2u16.to_le_bytes()); // stereo
    wav.extend_from_slice(&44100u32.to_le_bytes());
    wav.extend_from_slice(&(44100u32 * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.resize(wav.len() + data_bytes as usize, 0);
    wav
}

fn structural_mp3() -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFB, 0x90, 0x40];
    bytes.extend_from_slice(&[0u8; 28]);
    bytes
}

fn push_name(out: &mut Vec<u8>, name: &str) {
    let units: Vec<u16> = name.encode_utf16().collect();
    out.extend_from_slice(&((units.len() as u32 + 1) * 2).to_le_bytes());
    for unit in units {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
}

fn push_srts_record(out: &mut Vec<u8>, name: &str, id: u32, part: &[u8]) {
    push_name(out, name);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(part.len() as u32).to_le_bytes());
    out.extend_from_slice(part);
}

fn srts_table(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut bodies = Vec::new();
    let mut starts = Vec::new();
    let header_len = 4 + entries.len() as u32 * 4;
    for (name, id, payload) in entries {
        starts.push(header_len + bodies.len() as u32);
        push_srts_record(&mut bodies, name, *id, payload);
    }
    let mut out = (entries.len() as u32).to_le_bytes().to_vec();
    for s in starts {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out.extend_from_slice(&bodies);
    out
}

/// An SRTS v10 pool with distinct set-B slot-0 (BGM) and slot-1 (SE) records.
fn pool_fixture(bgm_entries: &[(&str, u32, &[u8])], se_entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut bytes = vec![0u8; 0x90];
    bytes[..4].copy_from_slice(b"SRTS");
    bytes[4..8].copy_from_slice(&10u32.to_le_bytes());
    let bgm_off = bytes.len() as u32;
    bytes.extend_from_slice(&srts_table(bgm_entries));
    let se_off = bytes.len() as u32;
    bytes.extend_from_slice(&srts_table(se_entries));
    let empty = bytes.len() as u32;
    bytes.extend_from_slice(&0u32.to_le_bytes());
    for set in PoolSet::ALL {
        for slot in 0..set.slots() {
            let field = set.header_offset() + 4 * usize::from(slot);
            let target = match (set, slot) {
                (PoolSet::B, 0) => bgm_off,
                (PoolSet::B, 1) => se_off,
                _ => empty,
            };
            bytes[field..field + 4].copy_from_slice(&target.to_le_bytes());
        }
    }
    let logical = bytes.len() as u32;
    bytes[8..12].copy_from_slice(&logical.to_le_bytes());
    bytes
}

fn sdts_group(entries: &[(&str, u32, &[u8])], key: &crysirror_srpgstudio::crypto::KeySchedule) -> Vec<u8> {
    let mut bodies = Vec::new();
    let mut starts = Vec::new();
    let header_len = 4 + entries.len() as u32 * 4;
    for (name, id, plain) in entries {
        starts.push(header_len + bodies.len() as u32);
        let enc = decrypt(key, plain).expect("RC4 is symmetric");
        let name_bytes = utf16z(name);
        bodies.extend_from_slice(&(name_bytes.len() as u32).to_le_bytes());
        bodies.extend_from_slice(&name_bytes);
        bodies.extend_from_slice(&id.to_le_bytes());
        bodies.extend_from_slice(&1u32.to_le_bytes());
        bodies.extend_from_slice(&1u32.to_le_bytes());
        bodies.extend_from_slice(&(enc.len() as u32).to_le_bytes());
        bodies.extend_from_slice(&enc);
    }
    let mut out = (entries.len() as u32).to_le_bytes().to_vec();
    for s in starts {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out.extend_from_slice(&bodies);
    out
}

/// Build an SDTS container carrying RC4-encrypted audio records in groups 30 and 31.
fn project_sdts_fixture(
    bgm_entries: &[(&str, u32, &[u8])],
    se_entries: &[(&str, u32, &[u8])],
) -> (Vec<u8>, crysirror_srpgstudio::crypto::KeySchedule) {
    let schedule = derive_record_schedule(&MATERIAL);
    let mut bytes = vec![0u8; HEADER_LEN as usize];
    bytes[0..4].copy_from_slice(&SDTS_MAGIC);
    bytes[4..8].copy_from_slice(&SDTS_VERSION.to_le_bytes());
    bytes[0x08..0x0C].copy_from_slice(&0x524u32.to_le_bytes());
    let name = utf16z("fixture");
    bytes[NAME_LENGTH_OFFSET as usize..NAME_LENGTH_OFFSET as usize + 4]
        .copy_from_slice(&(name.len() as u32).to_le_bytes());
    bytes[0xF4..0xF4 + name.len()].copy_from_slice(&name);

    let g30_start = bytes.len() as u64;
    bytes.extend_from_slice(&sdts_group(bgm_entries, &schedule));
    let g31_start = bytes.len() as u64;
    bytes.extend_from_slice(&sdts_group(se_entries, &schedule));
    let end = bytes.len() as u64;

    for index in 0..GROUP_TABLE_LEN {
        let off = if index < PROJECT_MUSIC_GROUP {
            g30_start
        } else if index == PROJECT_MUSIC_GROUP {
            g30_start
        } else if index == PROJECT_SOUND_GROUP {
            g31_start
        } else {
            end
        };
        let at = GROUP_TABLE_OFFSET as usize + index * 4;
        bytes[at..at + 4].copy_from_slice(&((off - DATA_BASE) as u32).to_le_bytes());
    }
    bytes[0x14..0x18].copy_from_slice(&((end - DATA_BASE) as u32).to_le_bytes());
    (bytes, schedule)
}

fn fixture_table() -> Vec<u8> {
    table(&[
        record(0, 0, UNSET_REFERENCE, 0, "FixtureTitle", "titlemusic"),
        record(1, 0, 0x1_0001, 1, "FixtureSelect", "commandselect"),
        record(2, 0, 0x0000_001d, 0, "FixtureGameOver", "gameovermusic"),
        record(3, 0, 0x0000_00a1, 1, "FixtureCursor", "commandcursor"),
        record(4, 0, 0x1_0007, 0, "FixtureRunBgm", "runbgm"),
        record(5, 0, STOP_REFERENCE, 0, "FixtureStop", "stopmusic"),
    ])
}

#[test]
fn sound_table_decodes_the_measured_record_shape() -> anyhow::Result<()> {
    let decoded = sound::decode(&section(&fixture_table()))?;
    assert_eq!(decoded.offset, 20);
    assert_eq!(decoded.records().len(), 6);
    let title = decoded.record("titlemusic").expect("title key");
    assert_eq!(title.kind, SoundKind::Music);
    assert_eq!(title.target()?, SoundTarget::Unassigned);
    assert!(title.is_unassigned());
    let select = decoded.record("commandselect").expect("select key");
    assert_eq!(select.kind, SoundKind::Sound);
    assert_eq!(select.target()?, SoundTarget::RuntimePool { id: 1 });
    let gameover = decoded.record("gameovermusic").expect("gameover key");
    assert_eq!(gameover.target()?, SoundTarget::ProjectLibrary { id: 29 });
    let stop = decoded.record("stopmusic").expect("stop key");
    assert_eq!(stop.target()?, SoundTarget::Stop);
    Ok(())
}

#[test]
fn sound_table_refuses_unknown_keys_and_wrong_shapes_by_name() {
    let fixture = section(&fixture_table());
    let mut state = AudioState::new(ClientId(1));
    state.install_table(sound::decode(&fixture).map_err(|error| format!("{error:#}")));
    let message = state
        .resolve_key("missing")
        .expect_err("unknown key")
        .to_string();
    assert!(message.contains("missing"), "{message}");
    assert!(
        message.contains("0x14"),
        "the table offset is named: {message}"
    );

    let odd = table(&[record(0, 7, UNSET_REFERENCE, 0, "Odd", "odd")]);
    let odd_table = sound::decode(&section(&odd)).expect("structurally complete");
    let message = odd_table
        .record("odd")
        .expect("odd")
        .target()
        .expect_err("+0x18");
    assert!(message.to_string().contains("+0x18"), "{message}");

    let bad = table(&[record(0, 0, UNSET_REFERENCE, 2, "Bad", "bad")]);
    let message = format!("{:#}", sound::decode(&section(&bad)).expect_err("class 2"));
    assert!(message.contains("class 2"), "{message}");

    let duplicate = table(&[
        record(0, 0, UNSET_REFERENCE, 0, "One", "same"),
        record(1, 0, UNSET_REFERENCE, 0, "Two", "same"),
    ]);
    let message = format!(
        "{:#}",
        sound::decode(&section(&duplicate)).expect_err("duplicate")
    );
    assert!(message.contains("repeats key"), "{message}");
}

#[test]
fn sound_pool_separates_bgm_and_se_slots_and_serves_both() -> anyhow::Result<()> {
    let bgm_wav = valid_wav();
    let se_ogg = structural_ogg();
    let bytes = pool_fixture(&[("bgm7", 7, &bgm_wav)], &[("se1", 1, &se_ogg)]);
    let pool = SoundPool::decode(&bytes)?;
    assert_eq!(pool.division_for(SoundKind::Music, 7)?.kind, MediaKind::Wav);
    assert_eq!(pool.division_for(SoundKind::Sound, 1)?.kind, MediaKind::Ogg);
    assert!(
        pool.division_for(SoundKind::Music, 1).is_err(),
        "SE id 1 must never bleed into runtime BGM slot 0"
    );
    assert!(
        pool.division_for(SoundKind::Sound, 7).is_err(),
        "BGM id 7 must never bleed into runtime SE slot 1"
    );
    let provider = SoundProvider::new(Some((Arc::from(bytes), pool)), None);
    assert_eq!(provider.read("srpg-audio/runtime-bgm-7.wav")?, bgm_wav);
    assert_eq!(provider.read("srpg-audio/runtime-se-1.ogg")?, se_ogg);
    Ok(())
}

#[derive(Default)]
struct AudioHost {
    commands: Vec<Command>,
    providers: Vec<Arc<dyn VfsProvider>>,
}

impl FileSystem for AudioHost {
    fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::NotFound)
    }
    fn write_atomic(
        &mut self,
        _client: ClientId,
        _path: &VfsPath,
        _data: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for AudioHost {
    fn submit(&mut self, _client: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        self.commands.extend_from_slice(commands);
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        0
    }
    fn mount_asset_provider(
        &mut self,
        _client: ClientId,
        _point: &str,
        provider: Arc<dyn VfsProvider>,
    ) -> crysirror_core::Result<()> {
        self.providers.push(provider);
        Ok(())
    }
}

impl AudioHost {
    fn audio(&self) -> Vec<&Command> {
        self.commands
            .iter()
            .filter(|command| {
                matches!(
                    command,
                    Command::PlayAudio { .. }
                        | Command::StopAudio { .. }
                        | Command::SetAudioGain { .. }
                )
            })
            .collect()
    }
}

#[test]
fn project_library_lazy_decrypts_and_media_manager_batches_all_commands() -> anyhow::Result<()> {
    let wav = valid_wav();
    let mp3 = structural_mp3();
    let ogg = structural_ogg();
    let pool_bytes = pool_fixture(&[("rbgm", 7, &wav)], &[("rse", 1, &ogg)]);
    let (sdts_bytes, schedule) =
        project_sdts_fixture(&[("pbgm29", 29, &mp3)], &[("pse161", 161, &wav)]);
    let project_lib = ProjectAudioLibrary::decode_from_bytes(Arc::from(sdts_bytes), schedule)?;

    let mut state = AudioState::new(ClientId(1));
    state.install_table(sound::decode(&section(&fixture_table())).map_err(|e| format!("{e:#}")));
    state.install_pool(Arc::from(pool_bytes));
    state.install_project_library(Ok(project_lib));

    let mut host = AudioHost::default();

    // 1. Project BGM (MP3) plays on channel 0.
    let (first, reference) = state.resolve_key("gameovermusic")?;
    state.queue(MediaCall::MusicPlay {
        first,
        reference,
        play_type: 0,
    });
    state.drain(&mut host)?;
    assert!(matches!(
        host.audio().last(),
        Some(Command::PlayAudio { channel: 0, voice })
            if voice.looping && voice.asset.relative() == "srpg-audio/project-bgm-29.mp3"
    ));
    assert_eq!(host.providers.len(), 1, "mounted once");
    assert_eq!(
        host.providers[0].read("srpg-audio/project-bgm-29.mp3")?,
        mp3
    );

    // 2. Unassigned titlemusic (0x20000) is a native no-op and does NOT stop active BGM.
    let (tf, tr) = state.resolve_key("titlemusic")?;
    state.queue(MediaCall::MusicPlay {
        first: tf,
        reference: tr,
        play_type: 0,
    });
    state.drain(&mut host)?;
    assert_eq!(state.active_music_raw(), (first, reference));

    // 3. Project SE (WAV) plays on channel 2 and decodes through crysirror-audio.
    let (cf, cr) = state.resolve_key("commandcursor")?;
    state.queue(MediaCall::SoundPlay {
        first: cf,
        reference: cr,
        slot: 1,
    });
    state.drain(&mut host)?;
    assert!(matches!(
        host.audio().last(),
        Some(Command::PlayAudio { channel: 2, voice })
            if !voice.looping && voice.asset.relative() == "srpg-audio/project-se-161.wav"
    ));
    let decoded_wav = host.providers[0].read("srpg-audio/project-se-161.wav")?;
    let mut source = media::open_audio(&decoded_wav)?;
    assert_eq!(source.sample_rate(), 44100);
    let mut pcm = [[0.0f32; 2]; 16];
    assert!(source.read(&mut pcm)? > 0);

    // 4. Runtime SE (Ogg) plays on channel 2.
    let (sf, sr) = state.resolve_key("commandselect")?;
    state.queue(MediaCall::SoundPlay {
        first: sf,
        reference: sr,
        slot: 1,
    });
    state.drain(&mut host)?;
    assert!(matches!(
        host.audio().last(),
        Some(Command::PlayAudio { channel: 2, voice })
            if !voice.looping && voice.asset.relative() == "srpg-audio/runtime-se-1.ogg"
    ));

    // 5. Volume scaling updates active SE channel.
    state.set_volume(1, 128)?;
    state.drain(&mut host)?;
    assert!(matches!(
        host.audio().last(),
        Some(Command::SetAudioGain { channel: 2, gain_milli }) if *gain_milli == 501
    ));

    // 6. STOP_REFERENCE (0x30000) stops active BGM.
    let (stf, str_ref) = state.resolve_key("stopmusic")?;
    state.queue(MediaCall::MusicPlay {
        first: stf,
        reference: str_ref,
        play_type: 0,
    });
    state.drain(&mut host)?;
    assert!(matches!(
        host.audio().last(),
        Some(Command::StopAudio { channel: 0 })
    ));
    assert_eq!(state.active_music_raw(), (0, UNSET_REFERENCE));

    // 7. Missing runtime BGM id stops cleanly without crashing.
    state.queue(MediaCall::MusicPlay {
        first: 0,
        reference: 0x1_0050,
        play_type: 0,
    });
    state.drain(&mut host)?;
    assert!(
        state.gaps().iter().any(|g| g.contains("id 80")),
        "{:?}",
        state.gaps()
    );
    Ok(())
}

fn retail_dir_or_skip(what: &str) -> Option<PathBuf> {
    match std::env::var_os("SRPG_CENSUS_GAME") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => {
            eprintln!("{what}: SRPG_CENSUS_GAME is not set, skipping");
            None
        }
    }
}

#[test]
fn retail_sound_table_and_project_audio_library_decode_all_formats() -> anyhow::Result<()> {
    let Some(dir) = retail_dir_or_skip("retail sound library") else {
        return Ok(());
    };
    let data_path = dir.join("data.dts");
    let mut file = std::fs::File::open(&data_path)?;
    let header = read_header(&mut file)?;
    let material = record_material(&std::fs::read(dir.join("system.dat"))?)?;
    let plaintext = read_data_section(&mut file, &header, Some(&derive_data_schedule()))?;
    let section = DataSection::open(plaintext, &material)?;
    let pool_bytes = std::fs::read(dir.join("runtime.rts"))?;

    let sound_table = sound::decode(&section)?;
    assert_eq!(sound_table.offset, 0x1485f4c);
    assert_eq!(sound_table.records().len(), 33);
    assert_eq!(
        sound_table.record("titlemusic").unwrap().target()?,
        SoundTarget::Unassigned
    );
    assert_eq!(
        sound_table.record("commandselect").unwrap().target()?,
        SoundTarget::RuntimePool { id: 1 }
    );
    assert_eq!(
        sound_table.record("commandcursor").unwrap().target()?,
        SoundTarget::ProjectLibrary { id: 161 }
    );
    assert_eq!(
        sound_table.record("commandcancel").unwrap().target()?,
        SoundTarget::ProjectLibrary { id: 168 }
    );
    assert_eq!(
        sound_table.record("gameovermusic").unwrap().target()?,
        SoundTarget::ProjectLibrary { id: 29 }
    );

    let library = ProjectAudioLibrary::decode_from_file(
        data_path,
        &mut file,
        &header,
        derive_record_schedule(&material),
    )?;
    assert_eq!(library.records(SoundKind::Music).len(), 107);
    assert_eq!(library.records(SoundKind::Sound).len(), 198);

    // Map 1 (start map) PlayerTurn BGM -> ProjLib:4 (Ogg).
    let maps = map_list::decode(&section, header.tag)?;
    let start_map = maps.record_with_index(1).expect("map index 1");
    assert_eq!(
        SoundTarget::from_raw(start_map.music_handles[0].0, start_map.music_handles[0].1)?,
        SoundTarget::ProjectLibrary { id: 4 }
    );

    let pool = SoundPool::decode(&pool_bytes)?;
    assert_eq!(pool.divisions_for(SoundKind::Sound).len(), 157);
    let provider = SoundProvider::new(
        Some((Arc::from(pool_bytes), pool)),
        Some(Arc::new(library.clone())),
    );

    // Decode real MP3, Ogg, and WAV payloads end-to-end into stereo PCM frames.
    let wav_id = *library
        .records(SoundKind::Sound)
        .iter()
        .find(|(_, r)| r.kind == MediaKind::Wav)
        .expect("retail WAV SE")
        .0;
    let probes = [
        ("project-se-mp3", "srpg-audio/project-se-161.mp3".to_string()),
        ("project-se-ogg", "srpg-audio/project-se-168.ogg".to_string()),
        ("project-bgm-mp3", "srpg-audio/project-bgm-29.mp3".to_string()),
        ("project-bgm-ogg", "srpg-audio/project-bgm-4.ogg".to_string()),
        ("runtime-se-ogg", "srpg-audio/runtime-se-1.ogg".to_string()),
        ("project-se-wav", format!("srpg-audio/project-se-{wav_id}.wav")),
    ];
    for (label, path) in probes {
        let bytes = provider.read(&path)?;
        let mut source = media::open_audio(&bytes)?;
        let rate = source.sample_rate();
        let mut buf = [[0.0f32; 2]; 256];
        let frames = source.read(&mut buf)?;
        assert!(rate > 0, "{label}: sample_rate={rate}");
        assert!(frames > 0, "{label}: decoded 0 PCM frames");
        println!("retail_audio_probe={label} path={path} rate={rate} frames={frames}");
    }
    Ok(())
}

// Minimal full-VM host for driving the retail title through audio playback.
struct RetailVmHost {
    clock: u64,
    scene: SceneState,
    commands: Vec<Command>,
    providers: Vec<Arc<dyn VfsProvider>>,
    logs: Vec<String>,
}

impl Default for RetailVmHost {
    fn default() -> Self {
        Self {
            clock: 0,
            scene: SceneState::default(),
            commands: Vec::new(),
            providers: Vec::new(),
            logs: Vec::new(),
        }
    }
}

impl FileSystem for RetailVmHost {
    fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::NotFound)
    }
    fn write_atomic(
        &mut self,
        _client: ClientId,
        _path: &VfsPath,
        _data: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

struct StubFonts;
impl FontLibrary for StubFonts {
    fn begin(&self, _: FontLoadSpec) -> crysirror_core::Result<FontJob> {
        Err(crysirror_core::Error::Unsupported("audio fixture font"))
    }
    fn status(&self, _: FontJob) -> crysirror_core::Result<FontLoadState> {
        Err(crysirror_core::Error::Unsupported("audio fixture font"))
    }
    fn is_loaded(&self, _: &str) -> crysirror_core::Result<bool> {
        Ok(false)
    }
    fn release_job(&self, _: FontJob) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn release_font(&self, _: FontHandle) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn resolve(&self, _: &str) -> crysirror_core::Result<Option<FontInfo>> {
        Ok(None)
    }
    fn resolve_alias(&self, name: &str) -> crysirror_core::Result<Option<String>> {
        Ok((!name.is_empty()).then(|| name.to_string()))
    }
}

impl HostServices for RetailVmHost {
    fn submit(&mut self, client: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        self.scene
            .apply_batch(client, commands, Limits::default())?;
        self.commands.extend_from_slice(commands);
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        self.clock
    }
    fn font_library(&mut self, _client: ClientId) -> crysirror_core::Result<Arc<dyn FontLibrary>> {
        Ok(Arc::new(StubFonts))
    }
    fn append_log(
        &mut self,
        client: ClientId,
        message: &str,
    ) -> crysirror_core::Result<crysirror_core::service::LogReceipt> {
        self.logs.push(message.to_string());
        Ok(crysirror_core::service::LogReceipt {
            client,
            sequence: self.logs.len() as u64,
        })
    }
    fn mount_asset_provider(
        &mut self,
        _client: ClientId,
        _point: &str,
        provider: Arc<dyn VfsProvider>,
    ) -> crysirror_core::Result<()> {
        self.providers.push(provider);
        Ok(())
    }
    fn upload_encoded_image(
        &mut self,
        _client: ClientId,
        id: u32,
        _name: &str,
        bytes: &[u8],
    ) -> crysirror_core::Result<UploadedImage> {
        let surface = crysirror_srpgstudio::media::decode_image(
            &crysirror_image::DecoderRegistry::default(),
            bytes,
        )
        .map_err(|error| crysirror_core::Error::Io(format!("{error:#}")))?;
        let path = VfsPath::new(
            crysirror_core::path::Mount::Asset,
            &format!("__crysirror/{id}-{}-{}.png", surface.width, surface.height),
        )?;
        let opaque = surface.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255);
        Ok(UploadedImage {
            path,
            size: [surface.width, surface.height],
            opaque,
        })
    }
    fn storage(
        &mut self,
        _client: ClientId,
    ) -> crysirror_core::Result<Arc<dyn crysirror_core::service::ClientStorage>> {
        struct EmptyStorage;
        impl crysirror_core::service::ClientStorage for EmptyStorage {
            fn read(&self, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
                Err(crysirror_core::Error::NotFound)
            }
            fn write_atomic(&self, _path: &VfsPath, _data: &[u8]) -> crysirror_core::Result<()> {
                Err(crysirror_core::Error::ReadOnly)
            }
            fn remove(&self, _path: &VfsPath) -> crysirror_core::Result<()> {
                Err(crysirror_core::Error::ReadOnly)
            }
            fn list(
                &self,
                _mount: crysirror_core::path::Mount,
                _dir: &str,
            ) -> crysirror_core::Result<Vec<String>> {
                Ok(Vec::new())
            }
        }
        Ok(Arc::new(EmptyStorage))
    }
}

fn empty_input() -> InputFrame {
    InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: 0,
        pointer_y: 0,
    }
}

fn tap(vm: &mut dyn VmAdapter, host: &mut RetailVmHost, button: u64) -> anyhow::Result<()> {
    let mut pressed = empty_input();
    pressed.buttons_down = button;
    pressed.buttons_pressed = button;
    vm.step(host, pressed, 64)
        .map_err(|e| anyhow::anyhow!("{e:#}"))?;
    host.clock += 16;
    vm.step(host, pressed, 64)
        .map_err(|e| anyhow::anyhow!("{e:#}"))?;
    host.clock += 16;
    vm.step(host, empty_input(), 64)
        .map_err(|e| anyhow::anyhow!("{e:#}"))?;
    host.clock += 16;
    Ok(())
}

fn spec_for(dir: &Path) -> ClientSpec {
    serde_json::from_value(serde_json::json!({
        "name": "game",
        "adapter": ENGINE_ID,
        "game": "local-installed",
        "config": {"game_dir": dir, "screen": [640, 480]},
    }))
    .expect("client spec")
}

#[test]
fn retail_title_menu_emits_playable_project_and_runtime_audio() -> anyhow::Result<()> {
    let Some(dir) = retail_dir_or_skip("retail title audio") else {
        return Ok(());
    };
    let mut vm = Factory
        .create(ClientId(1), &spec_for(&dir))
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let mut host = RetailVmHost::default();
    let mut reached_select = false;
    for _ in 0..2048 {
        let diag: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
        if diag["title_menu"]["mode"].as_i64() == Some(2)
            && diag["title_menu"]["active"].as_bool() == Some(true)
        {
            reached_select = true;
            break;
        }
        vm.step(&mut host, empty_input(), 64)
            .map_err(|e| anyhow::anyhow!("{e:#}"))?;
        host.clock += 16;
    }
    anyhow::ensure!(reached_select, "retail title did not reach SELECT");

    // DOWN -> commandcursor (project-se-161.mp3)
    // ENTER on disabled Continue -> operationblock (project-se-158.mp3)
    // UP -> commandcursor (project-se-161.mp3)
    // ENTER on NewGame -> commandselect (runtime-se-1.ogg)
    tap(vm.as_mut(), &mut host, buttons::DOWN)?;
    tap(vm.as_mut(), &mut host, buttons::ENTER)?;
    tap(vm.as_mut(), &mut host, buttons::UP)?;
    tap(vm.as_mut(), &mut host, buttons::ENTER)?;

    let played: Vec<String> = host
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            Command::PlayAudio { voice, .. } => Some(voice.asset.relative().to_string()),
            _ => None,
        })
        .collect();
    assert!(
        played.iter().any(|p| p == "srpg-audio/project-se-161.mp3"),
        "DOWN/UP must play commandcursor MP3: {played:?}"
    );
    assert!(
        played.iter().any(|p| p == "srpg-audio/project-se-158.mp3"),
        "ENTER on disabled Continue must play operationblock MP3: {played:?}"
    );
    assert!(
        played.iter().any(|p| p == "srpg-audio/runtime-se-1.ogg"),
        "ENTER on NewGame must play commandselect Ogg: {played:?}"
    );
    let provider = host.providers.first().expect("sound provider mounted");
    for asset in ["srpg-audio/project-se-161.mp3", "srpg-audio/project-se-158.mp3", "srpg-audio/runtime-se-1.ogg"] {
        let bytes = provider.read(asset)?;
        let mut src = media::open_audio(&bytes)?;
        let mut pcm = [[0.0f32; 2]; 256];
        let frames = src.read(&mut pcm)?;
        assert!(frames > 0 && src.sample_rate() > 0, "{asset} failed to decode PCM");
    }
    println!("retail_vm_played={played:?}");
    Ok(())
}
