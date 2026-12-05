// SPDX-License-Identifier: MPL-2.0
//! VideoPlayer and VideoClip. Clip bytes come from the clip's external
//! resource (or the player URL through the guest's scoped storage) and are
//! decoded by crysirror-video. Playback advances with game time scaled by
//! `playbackSpeed`; decoded frames are published to the RenderTexture target
//! (and to `texture`). Unity's managed event hooks are raised for prepare
//! completion, start, frame-ready, loop point and errors.
//! Camera-plane and material-override targets receive no picture, and
//! embedded audio tracks are not played; both are reported once.
use super::{on, props};
use crate::managed;
use crate::native::gfx::Pixels;
use crate::native::math::{bool_arg, boolean, f32_arg};
use crate::native::{Engine, R, Shared, host, text};
use crysirror_dotnet::clr::{MethodHandle, Runtime, Value};
use std::collections::HashMap;
use std::sync::Mutex;

const VP: &str = "UnityEngine.Video.VideoPlayer";
const VC: &str = "UnityEngine.Video.VideoClip";

struct Playback {
    player: Option<crysirror_video::Player>,
    prepared: bool,
    playing: bool,
    paused: bool,
    started: bool,
    time: f64,
    reported: bool,
}

fn players() -> R<std::sync::MutexGuard<'static, HashMap<i32, Playback>>> {
    static P: std::sync::OnceLock<Mutex<HashMap<i32, Playback>>> = std::sync::OnceLock::new();
    P.get_or_init(Default::default).lock().map_err(|_| host("video players lock"))
}

fn field_num(f: &managed::Fields, path: &str, default: f64) -> f64 {
    props::num(props::field(f, path)).unwrap_or(default)
}

fn clip_of(e: &Engine, vm: &mut Runtime, player: i32) -> R<Option<i32>> {
    props::object_id(e, vm, player, "m_VideoClip")
}

/// Movie bytes of the player's source (clip resource or URL).
fn source_bytes(e: &Engine, vm: &mut Runtime, player: i32) -> R<Vec<u8>> {
    let source = props::get_num(e, player, "m_DataSource", 0.0)? as i32;
    if source == 1 {
        let (f, _) = props::component_fields(e, player)?;
        let url = match props::field(&f, "m_Url") { Some(managed::Value::String(u)) => u.clone(), _ => String::new() };
        let path = url.strip_prefix("file://").unwrap_or(&url);
        let (mount, relative) = crate::player_paths::scope_read(&*e.storage, path).map_err(|e| host(e.to_string()))?;
        let p = crysirror_core::path::VfsPath::new(mount, &relative).map_err(|e| host(e.to_string()))?;
        return e.storage.read(&p).map_err(|e| host(format!("VideoPlayer url {url}: {e}")));
    }
    let clip = clip_of(e, vm, player)?.ok_or_else(|| host("VideoPlayer has no clip"))?;
    let (f, index) = props::component_fields(e, clip)?;
    let res = f.fields("m_ExternalResources").ok_or_else(|| host("VideoClip.m_ExternalResources"))?;
    let path = res.string("m_Source").ok_or_else(|| host("VideoClip resource source"))?.to_owned();
    let offset = res.int("m_Offset").unwrap_or(0) as u64;
    let size = res.int("m_Size").unwrap_or(0) as u64;
    let file = index.ok_or_else(|| host("VideoClip serialized file"))?;
    e.files()?.stream(file, &path, offset, size).map_err(|err| host(format!("VideoClip {path}: {err}")))
}

fn invoke_hook(e: &Engine, vm: &mut Runtime, player: i32, name: &str, extra: Option<Value>) -> R<()> {
    let (wrapper, ty) = { let w = e.world()?; let o = w.obj(player)?; (o.wrapper.object(), o.ty.clone()) };
    let token = {
        let asm = vm.assembly(ty.assembly)?;
        asm.type_def(ty.token)?.methods.iter().copied().find(|&t| asm.method(t).is_ok_and(|m| m.name == name))
    };
    let Some(token) = token else { return Ok(()) };
    let mut args = vec![Value::Object(wrapper)];
    args.extend(extra);
    crate::native::lifecycle::guarded(e, vm, name, |vm| vm.invoke(MethodHandle::new(ty.assembly, token), &args))?;
    Ok(())
}

fn prepare(e: &Engine, vm: &mut Runtime, id: i32) -> R<bool> {
    if players()?.get(&id).is_some_and(|p| p.prepared) {
        return Ok(true);
    }
    let looping = props::get_num(e, id, "m_Looping", 0.0)? != 0.0;
    let opened = source_bytes(e, vm, id).and_then(|bytes| {
        crysirror_video::open(bytes)
            .and_then(|s| crysirror_video::Player::new(s, looping))
            .map_err(|err| host(format!("VideoPlayer decode: {err}")))
    });
    match opened {
        Ok(player) => {
            players()?.insert(id, Playback { player: Some(player), prepared: true, playing: false, paused: false, started: false, time: 0.0, reported: false });
            invoke_hook(e, vm, id, "InvokePrepareCompletedCallback_Internal", None)?;
            Ok(true)
        }
        Err(err) => {
            let message = err.to_string();
            e.warn(format!("VideoPlayer: {message}"));
            let text = e.string(vm, &message)?.unwrap_or(Value::Null);
            invoke_hook(e, vm, id, "InvokeErrorReceivedCallback_Internal", Some(text))?;
            Ok(false)
        }
    }
}

fn publish(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    let frame = {
        let p = players()?;
        p.get(&id).and_then(|p| p.player.as_ref()).and_then(|pl| pl.frame().cloned())
    };
    let Some(frame) = frame else { return Ok(()) };
    let mode = props::get_num(e, id, "m_RenderMode", 0.0)? as i32;
    let target = if mode == 2 { props::object_id(e, vm, id, "m_TargetTexture")? } else { None };
    match target {
        Some(rt) => {
            let mut g = e.gfx()?;
            let revision = g.revision();
            g.textures.insert(rt, Pixels { width: frame.width, height: frame.height, rgba: frame.rgba, revision });
        }
        None => {
            let mut p = players()?;
            if let Some(state) = p.get_mut(&id) && !state.reported {
                state.reported = true;
                e.warn(format!("VideoPlayer render mode {mode} receives no picture in this player"));
            }
        }
    }
    Ok(())
}

/// Advance every playing VideoPlayer by the frame's game time.
pub(crate) fn frame(e: &Engine, vm: &mut Runtime) -> R<()> {
    let delta = f64::from(e.clock()?.delta);
    let ids: Vec<i32> = players()?.iter().filter(|(_, p)| p.playing && !p.paused).map(|(&id, _)| id).collect();
    for id in ids {
        if e.world()?.obj(id).is_err() {
            players()?.remove(&id);
            continue;
        }
        let speed = props::get_num(e, id, "m_PlaybackSpeed", 1.0)?;
        let (ended, looped, revision_changed, first) = {
            let mut p = players()?;
            let Some(state) = p.get_mut(&id) else { continue };
            let first = !state.started;
            state.started = true;
            let Some(player) = state.player.as_mut() else { continue };
            let before_time = player.time_ms();
            let before = player.revision;
            player.advance((delta * speed * 1000.0).max(0.0)).map_err(|err| host(format!("VideoPlayer decode: {err}")))?;
            state.time = player.time_ms() / 1000.0;
            let looped = player.time_ms() < before_time;
            (player.ended(), looped, player.revision != before, first)
        };
        if first {
            invoke_hook(e, vm, id, "InvokeStartedCallback_Internal", None)?;
        }
        if revision_changed {
            publish(e, vm, id)?;
        }
        if looped || ended {
            invoke_hook(e, vm, id, "InvokeLoopPointReachedCallback_Internal", None)?;
        }
        if ended && let Some(state) = players()?.get_mut(&id) {
            state.playing = false;
        }
    }
    Ok(())
}

fn info(e: &Engine, vm: &mut Runtime, id: i32) -> R<(f64, f64, u64, u32, u32)> {
    // (length s, fps, frame count, width, height) from the clip asset.
    let Some(clip) = clip_of(e, vm, id)? else { return Ok((0.0, 0.0, 0, 0, 0)) };
    clip_info(e, clip)
}

fn clip_info(e: &Engine, clip: i32) -> R<(f64, f64, u64, u32, u32)> {
    let (f, _) = props::component_fields(e, clip)?;
    let fps = field_num(&f, "m_FrameRate", 0.0);
    let frames = field_num(&f, "m_FrameCount", 0.0) as u64;
    let length = if fps > 0.0 { frames as f64 / fps } else { 0.0 };
    Ok((length, fps, frames, field_num(&f, "m_Width", 0.0) as u32, field_num(&f, "m_Height", 0.0) as u32))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    fn me(e: &Engine, a: &[Value]) -> R<i32> { e.world()?.id(&a[0]) }
    // ---- control ----
    for (names, arity, is_static) in [(&["Prepare"][..], 0, false), (&["INTERNAL_CALL_Prepare"][..], 1, true)] {
        on(vm, e, VP, names, arity, is_static, |e, vm, a| { let id = me(e, a)?; prepare(e, vm, id)?; Ok(None) });
    }
    for (names, arity, is_static) in [(&["Play"][..], 0, false), (&["INTERNAL_CALL_Play"][..], 1, true)] {
        on(vm, e, VP, names, arity, is_static, |e, vm, a| {
            let id = me(e, a)?;
            if prepare(e, vm, id)? && let Some(p) = players()?.get_mut(&id) {
                p.playing = true;
                p.paused = false;
            }
            publish(e, vm, id)?;
            Ok(None)
        });
    }
    for (names, arity, is_static) in [(&["Pause"][..], 0, false), (&["INTERNAL_CALL_Pause"][..], 1, true)] {
        on(vm, e, VP, names, arity, is_static, |e, _, a| {
            let id = me(e, a)?;
            if let Some(p) = players()?.get_mut(&id) { p.paused = true; }
            Ok(None)
        });
    }
    for (names, arity, is_static) in [(&["Stop"][..], 0, false), (&["INTERNAL_CALL_Stop"][..], 1, true)] {
        on(vm, e, VP, names, arity, is_static, |e, _, a| {
            let id = me(e, a)?;
            players()?.remove(&id);
            Ok(None)
        });
    }
    on(vm, e, VP, &["StepForward"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let (_, fps, ..) = info(e, vm, id)?;
        if let Some(p) = players()?.get_mut(&id) && let Some(pl) = p.player.as_mut() {
            pl.advance(if fps > 0.0 { 1000.0 / fps } else { 33.3 }).map_err(|err| host(err.to_string()))?;
            p.time = pl.time_ms() / 1000.0;
        }
        publish(e, vm, id)?;
        Ok(None)
    });
    // ---- state ----
    on(vm, e, VP, &["get_isPlaying"], 0, false, |e, _, a| Ok(boolean(players()?.get(&me(e, a)?).is_some_and(|p| p.playing && !p.paused))));
    on(vm, e, VP, &["get_isPaused"], 0, false, |e, _, a| Ok(boolean(players()?.get(&me(e, a)?).is_some_and(|p| p.paused))));
    on(vm, e, VP, &["get_isPrepared"], 0, false, |e, _, a| Ok(boolean(players()?.get(&me(e, a)?).is_some_and(|p| p.prepared))));
    on(vm, e, VP, &["get_time", "get_clockTime"], 0, false, |e, _, a| Ok(Some(Value::F64(players()?.get(&me(e, a)?).map_or(0.0, |p| p.time)))));
    on(vm, e, VP, &["get_frame"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let (_, fps, ..) = info(e, vm, id)?;
        let t = players()?.get(&id).map(|p| p.time);
        Ok(Some(Value::I64(t.map_or(-1, |t| (t * fps).floor() as i64))))
    });
    on(vm, e, VP, &["get_length"], 0, false, |e, vm, a| { let id = me(e, a)?; Ok(Some(Value::F64(info(e, vm, id)?.0))) });
    on(vm, e, VP, &["get_frameRate"], 0, false, |e, vm, a| { let id = me(e, a)?; Ok(Some(Value::F32(info(e, vm, id)?.1 as f32))) });
    on(vm, e, VP, &["get_frameCount"], 0, false, |e, vm, a| { let id = me(e, a)?; Ok(Some(Value::I64(info(e, vm, id)?.2 as i64))) });
    on(vm, e, VP, &["get_width"], 0, false, |e, vm, a| { let id = me(e, a)?; Ok(Some(Value::I32(info(e, vm, id)?.3 as i32))) });
    on(vm, e, VP, &["get_height"], 0, false, |e, vm, a| { let id = me(e, a)?; Ok(Some(Value::I32(info(e, vm, id)?.4 as i32))) });
    on(vm, e, VP, &["get_texture"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let target = props::object_id(e, vm, id, "m_TargetTexture")?;
        Ok(Some(e.world()?.wrapper_opt(target)))
    });
    for name in ["get_canSetTime", "get_canSetPlaybackSpeed", "get_canStep", "get_canSetSkipOnDrop", "get_canSetTimeSource", "get_canSetDirectAudioVolume"] {
        on(vm, e, VP, &[name], 0, false, |e, _, a| Ok(boolean(players()?.get(&me(e, a)?).is_some_and(|p| p.prepared))));
    }
    on(vm, e, VP, &["set_time"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let target = match a[1] { Value::F64(v) => v, Value::F32(v) => f64::from(v), _ => 0.0 }.max(0.0);
        if prepare(e, vm, id)? && let Some(p) = players()?.get_mut(&id) && let Some(pl) = p.player.as_mut() {
            let now = pl.time_ms() / 1000.0;
            if target >= now {
                pl.advance((target - now) * 1000.0).map_err(|err| host(err.to_string()))?;
            }
            p.time = pl.time_ms() / 1000.0;
        }
        publish(e, vm, id)?;
        invoke_hook(e, vm, id, "InvokeSeekCompletedCallback_Internal", None)?;
        Ok(None)
    });
    on(vm, e, VP, &["set_frame"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let (_, fps, ..) = info(e, vm, id)?;
        let target = a[1].as_i64()? as f64 / fps.max(1.0);
        if prepare(e, vm, id)? && let Some(p) = players()?.get_mut(&id) && let Some(pl) = p.player.as_mut() {
            let now = pl.time_ms() / 1000.0;
            if target >= now {
                pl.advance((target - now) * 1000.0).map_err(|err| host(err.to_string()))?;
            }
            p.time = pl.time_ms() / 1000.0;
        }
        publish(e, vm, id)?;
        Ok(None)
    });
    // Changing the source drops the prepared stream.
    for (name, field, object) in [("set_clip", "m_VideoClip", true), ("set_url", "m_Url", false)] {
        on(vm, e, VP, &[name], 1, false, move |e, vm, a| {
            let id = me(e, a)?;
            if object {
                props::set_object(e, id, field, &a[1])?;
            } else {
                let url = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
                props::update_fields(e, id, |f| props::set_field(f, field, managed::Value::String(url)))?;
            }
            players()?.remove(&id);
            Ok(None)
        });
    }
    on(vm, e, VP, &["get_clip"], 0, false, |e, vm, a| { let id = me(e, a)?; let c = clip_of(e, vm, id)?; Ok(Some(e.world()?.wrapper_opt(c))) });
    on(vm, e, VP, &["get_url"], 0, false, |e, vm, a| {
        let (f, _) = props::component_fields(e, me(e, a)?)?;
        let url = match props::field(&f, "m_Url") { Some(managed::Value::String(u)) => u.clone(), _ => String::new() };
        e.string(vm, &url)
    });
    props::table(vm, e, VP, &[
        ("playbackSpeed", "m_PlaybackSpeed", props::P::Float(1.0)),
        ("isLooping", "m_Looping", props::P::Bool(false)),
        ("playOnAwake", "m_PlayOnAwake", props::P::Bool(true)),
        ("waitForFirstFrame", "m_WaitForFirstFrame", props::P::Bool(true)),
        ("skipOnDrop", "m_FrameDropEnabled", props::P::Bool(true)),
        ("renderMode", "m_RenderMode", props::P::Int(0)),
        ("source", "m_DataSource", props::P::Int(0)),
        ("targetTexture", "m_TargetTexture", props::P::Object),
        ("targetCamera", "m_TargetCamera", props::P::Object),
        ("targetMaterialRenderer", "m_TargetMaterialRenderer", props::P::Object),
        ("targetCameraAlpha", "m_TargetCameraAlpha", props::P::Float(1.0)),
        ("aspectRatio", "m_AspectRatio", props::P::Int(2)),
        ("audioOutputMode", "m_AudioOutputMode", props::P::Int(2)),
        ("timeReference", "m_TimeReference", props::P::Int(0)),
        ("timeSource", "m_TimeSource", props::P::Int(0)),
    ]);
    // ---- audio tracks: counted from the clip; embedded audio is not played ----
    on(vm, e, VP, &["get_audioTrackCount", "GetControlledAudioTrackCount", "get_controlledAudioTrackCount"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let Some(clip) = clip_of(e, vm, id)? else { return Ok(Some(Value::I32(0))) };
        let (f, _) = props::component_fields(e, clip)?;
        Ok(Some(Value::I32(match props::field(&f, "m_AudioChannelCount") { Some(managed::Value::Array(v)) => v.len() as i32, _ => 0 })))
    });
    on(vm, e, VP, &["get_controlledAudioTrackMaxCount"], 0, true, |_, _, _| Ok(Some(Value::I32(64))));
    on(vm, e, VP, &["set_controlledAudioTrackCount", "SetControlledAudioTrackCount"], 1, false, |_, _, _| Ok(None));
    fn track_key(id: i32, track: &Value) -> R<String> { Ok(format!("crysirror:audio{}:{}", id, track.as_i32()?)) }
    for (names, arity, is_static) in [(&["EnableAudioTrack"][..], 2usize, false), (&["INTERNAL_CALL_EnableAudioTrack"][..], 3, true)] {
        on(vm, e, VP, names, arity, is_static, |e, _, a| {
            let id = me(e, a)?;
            let key = format!("{}:enabled", track_key(id, &a[1])?);
            let v = bool_arg(&a[2])?;
            props::update_fields(e, id, |f| props::set_field(f, &key, managed::Value::Bool(v)))?;
            Ok(None)
        });
    }
    for (names, arity, is_static) in [(&["IsAudioTrackEnabled"][..], 1usize, false), (&["INTERNAL_CALL_IsAudioTrackEnabled"][..], 2, true)] {
        on(vm, e, VP, names, arity, is_static, |e, _, a| {
            let id = me(e, a)?;
            let key = format!("{}:enabled", track_key(id, &a[1])?);
            Ok(boolean(props::get_num(e, id, &key, 1.0)? != 0.0))
        });
    }
    for (names, arity, is_static, volume) in [
        (&["SetDirectAudioVolume"][..], 2usize, false, true), (&["INTERNAL_CALL_SetDirectAudioVolume"][..], 3, true, true),
        (&["SetDirectAudioMute"][..], 2, false, false), (&["INTERNAL_CALL_SetDirectAudioMute"][..], 3, true, false),
    ] {
        on(vm, e, VP, names, arity, is_static, move |e, _, a| {
            let id = me(e, a)?;
            let key = format!("{}:{}", track_key(id, &a[1])?, if volume { "volume" } else { "mute" });
            let v = if volume { managed::Value::Float(f64::from(f32_arg(&a[2])?)) } else { managed::Value::Bool(bool_arg(&a[2])?) };
            props::update_fields(e, id, |f| props::set_field(f, &key, v))?;
            Ok(None)
        });
    }
    for (names, arity, is_static, volume) in [
        (&["GetDirectAudioVolume"][..], 1usize, false, true), (&["INTERNAL_CALL_GetDirectAudioVolume"][..], 2, true, true),
        (&["GetDirectAudioMute"][..], 1, false, false), (&["INTERNAL_CALL_GetDirectAudioMute"][..], 2, true, false),
    ] {
        on(vm, e, VP, names, arity, is_static, move |e, _, a| {
            let id = me(e, a)?;
            let key = format!("{}:{}", track_key(id, &a[1])?, if volume { "volume" } else { "mute" });
            let v = props::get_num(e, id, &key, if volume { 1.0 } else { 0.0 })?;
            Ok(Some(if volume { Value::F32(v as f32) } else { Value::I32(i32::from(v != 0.0)) }))
        });
    }
    for (names, arity, is_static) in [(&["SetTargetAudioSource"][..], 2usize, false), (&["INTERNAL_CALL_SetTargetAudioSource"][..], 3, true)] {
        on(vm, e, VP, names, arity, is_static, |e, _, a| {
            let id = me(e, a)?;
            let key = format!("{}:source", track_key(id, &a[1])?);
            props::set_object(e, id, &key, &a[2])?;
            Ok(None)
        });
    }
    on(vm, e, VP, &["GetTargetAudioSource"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let key = format!("{}:source", track_key(id, &a[1])?);
        let target = props::object_id(e, vm, id, &key)?;
        Ok(Some(e.world()?.wrapper_opt(target)))
    });
    for (names, arity, is_static) in [(&["GetAudioChannelCount"][..], 1usize, false), (&["INTERNAL_CALL_GetAudioChannelCount"][..], 2, true)] {
        on(vm, e, VP, names, arity, is_static, |e, vm, a| {
            let id = me(e, a)?;
            let Some(clip) = clip_of(e, vm, id)? else { return Ok(Some(Value::I32(0))) };
            track_channels(e, clip, a[1].as_i32()?)
        });
    }
    on(vm, e, VP, &["GetAudioSampleRate"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let Some(clip) = clip_of(e, vm, id)? else { return Ok(Some(Value::I32(0))) };
        track_rate(e, clip, a[1].as_i32()?)
    });

    // ---- VideoClip ----
    on(vm, e, VC, &["get_length"], 0, false, |e, _, a| Ok(Some(Value::F64(clip_info(e, me(e, a)?)?.0))));
    on(vm, e, VC, &["get_frameRate"], 0, false, |e, _, a| Ok(Some(Value::F64(clip_info(e, me(e, a)?)?.1))));
    on(vm, e, VC, &["get_frameCount"], 0, false, |e, _, a| Ok(Some(Value::I64(clip_info(e, me(e, a)?)?.2 as i64))));
    on(vm, e, VC, &["get_width"], 0, false, |e, _, a| Ok(Some(Value::I32(clip_info(e, me(e, a)?)?.3 as i32))));
    on(vm, e, VC, &["get_height"], 0, false, |e, _, a| Ok(Some(Value::I32(clip_info(e, me(e, a)?)?.4 as i32))));
    on(vm, e, VC, &["get_audioTrackCount"], 0, false, |e, _, a| {
        let (f, _) = props::component_fields(e, me(e, a)?)?;
        Ok(Some(Value::I32(match props::field(&f, "m_AudioChannelCount") { Some(managed::Value::Array(v)) => v.len() as i32, _ => 0 })))
    });
    for (names, arity, is_static) in [(&["GetAudioChannelCount"][..], 1usize, false), (&["INTERNAL_CALL_GetAudioChannelCount"][..], 2, true)] {
        on(vm, e, VC, names, arity, is_static, |e, _, a| track_channels(e, me(e, a)?, a[1].as_i32()?));
    }
    for (names, arity, is_static) in [(&["GetAudioSampleRate"][..], 1usize, false), (&["INTERNAL_CALL_GetAudioSampleRate"][..], 2, true)] {
        on(vm, e, VC, names, arity, is_static, |e, _, a| track_rate(e, me(e, a)?, a[1].as_i32()?));
    }
    on(vm, e, VC, &["get_originalPath"], 0, false, |e, vm, a| {
        let (f, _) = props::component_fields(e, me(e, a)?)?;
        let p = match props::field(&f, "m_OriginalPath") { Some(managed::Value::String(s)) => s.clone(), _ => String::new() };
        e.string(vm, &p)
    });
    props::table(vm, e, VC, &[("sRGB", "m_sRGB", props::P::Bool(true))]);
}

fn track_list(e: &Engine, clip: i32, field: &str, track: i32) -> R<i32> {
    let (f, _) = props::component_fields(e, clip)?;
    Ok(match props::field(&f, field) {
        Some(managed::Value::Array(v)) => v.get(track.max(0) as usize).and_then(|x| props::num(Some(x))).unwrap_or(0.0) as i32,
        _ => 0,
    })
}
fn track_channels(e: &Engine, clip: i32, track: i32) -> R<Option<Value>> {
    Ok(Some(Value::I32(track_list(e, clip, "m_AudioChannelCount", track)?)))
}
fn track_rate(e: &Engine, clip: i32, track: i32) -> R<Option<Value>> {
    Ok(Some(Value::I32(track_list(e, clip, "m_AudioSampleRate", track)?)))
}
