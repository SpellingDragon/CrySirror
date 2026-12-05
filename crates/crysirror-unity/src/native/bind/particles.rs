// SPDX-License-Identifier: MPL-2.0
//! ParticleSystem playback state and the module API. Module accessors
//! (2017/2018 `GetX(ParticleSystem)`/`SetX`, 2019 `get_x_Injected(ref
//! Module)`) read the serialized module values (constants, MinMaxCurve and
//! MinMaxGradient included) and keep what scripts assign. Simulation output
//! (live particles) is not produced, so counts and particle reads are empty;
//! the first use is reported.
use super::{on, props};
use crate::managed::{self, Fields};
use crate::native::{Engine, R, Shared, host, math::{bool_arg, f32_arg, put}};
use crysirror_dotnet::clr::{ObjectRef, Runtime, TypeHandle, Value, heap::RootedObject, metadata::TypeSig, value::StructValue};
use std::collections::HashMap;

const PS: &str = "UnityEngine.ParticleSystem";

#[derive(Clone, Copy, Default)]
struct Playback {
    playing: bool,
    paused: bool,
    emitting: bool,
    /// Clock time at simulation time zero.
    origin: f64,
    paused_time: f32,
    initialized: bool,
}

#[derive(Default)]
pub(crate) struct Particles {
    state: HashMap<i32, Playback>,
    values: HashMap<(i32, String), (Value, Vec<RootedObject>)>,
    reported: bool,
}

impl Engine {
    fn particles(&self) -> R<std::sync::MutexGuard<'_, Particles>> {
        self.particles.try_lock().map_err(|_| host("reentrant particle lock"))
    }
}

fn report(e: &Engine) {
    let first = e.particles().map(|mut p| !std::mem::replace(&mut p.reported, true)).unwrap_or(false);
    if first {
        e.warn("ParticleSystem playback is tracked; particle simulation is not presented");
    }
}

fn playback(e: &Engine, id: i32) -> R<Playback> {
    if let Some(p) = e.particles()?.state.get(&id).copied()
        && p.initialized
    {
        return Ok(p);
    }
    let on_awake = props::get_num(e, id, "playOnAwake", 1.0)? != 0.0;
    let now = e.clock()?.time;
    let p = Playback { playing: on_awake, emitting: on_awake, origin: now, initialized: true, ..Playback::default() };
    e.particles()?.state.insert(id, p);
    Ok(p)
}

fn set_playback(e: &Engine, id: i32, f: impl FnOnce(&mut Playback)) -> R<()> {
    let mut p = playback(e, id)?;
    f(&mut p);
    e.particles()?.state.insert(id, p);
    Ok(())
}

fn sim_time(e: &Engine, id: i32) -> R<f32> {
    let p = playback(e, id)?;
    if !p.playing || p.paused {
        return Ok(p.paused_time);
    }
    let speed = props::get_num(e, id, "simulationSpeed", 1.0)? as f32;
    let mut t = ((e.clock()?.time - p.origin) as f32 * speed).max(0.0);
    let duration = props::get_num(e, id, "lengthInSec", 5.0)? as f32;
    if props::get_num(e, id, "looping", 1.0)? != 0.0 && duration > 0.0 {
        t %= duration;
    } else {
        t = t.min(duration);
    }
    Ok(t)
}

/// Particle systems of `id`'s hierarchy (itself first) when `children`.
fn systems(e: &Engine, id: i32, children: bool) -> R<Vec<i32>> {
    if !children {
        return Ok(vec![id]);
    }
    let w = e.world()?;
    let class = w.obj(id)?.class;
    let go = w.owner(id)?;
    Ok(w.hierarchy(go)
        .into_iter()
        .filter_map(|g| w.go(g).ok()?.components.iter().copied().find(|&c| w.obj(c).is_ok_and(|o| o.class == class)))
        .collect())
}

/// Serialized module of an API module type.
fn serialized_module(api: &str) -> Option<&'static str> {
    Some(match api {
        "MainModule" => "InitialModule",
        "EmissionModule" => "EmissionModule",
        "ShapeModule" => "ShapeModule",
        "VelocityOverLifetimeModule" => "VelocityModule",
        "LimitVelocityOverLifetimeModule" => "ClampVelocityModule",
        "InheritVelocityModule" => "InheritVelocityModule",
        "ForceOverLifetimeModule" => "ForceModule",
        "ColorOverLifetimeModule" => "ColorModule",
        "ColorBySpeedModule" => "ColorBySpeedModule",
        "SizeOverLifetimeModule" => "SizeModule",
        "SizeBySpeedModule" => "SizeBySpeedModule",
        "RotationOverLifetimeModule" => "RotationModule",
        "RotationBySpeedModule" => "RotationBySpeedModule",
        "ExternalForcesModule" => "ExternalForcesModule",
        "NoiseModule" => "NoiseModule",
        "CollisionModule" => "CollisionModule",
        "TriggerModule" => "TriggerModule",
        "SubEmittersModule" => "SubModule",
        "TextureSheetAnimationModule" => "UVModule",
        "LightsModule" => "LightsModule",
        "TrailModule" => "TrailModule",
        "CustomDataModule" => "CustomDataModule",
        _ => return None,
    })
}

/// Serialized path of a module property (and whether it reads a curve's
/// multiplier).
fn serialized_path(module: &str, prop: &str) -> (String, bool) {
    let main_root = |p: &str| -> Option<&'static str> {
        Some(match p {
            "duration" => "lengthInSec",
            "loop" => "looping",
            "prewarm" => "prewarm",
            "startDelay" => "startDelay",
            "playOnAwake" => "playOnAwake",
            "simulationSpeed" => "simulationSpeed",
            "useUnscaledTime" => "useUnscaledTime",
            "simulationSpace" => "moveWithTransform",
            "customSimulationSpace" => "moveWithCustomTransform",
            "scalingMode" => "scalingMode",
            "stopAction" => "stopAction",
            _ => return None,
        })
    };
    let (prop, multiplier) = match prop.strip_suffix("Multiplier") {
        Some(p) if !p.is_empty() && prop != "octaveMultiplier" && prop != "multiplier" => (p.to_owned(), true),
        _ => (prop.to_owned(), false),
    };
    if module == "MainModule" {
        if let Some(r) = main_root(&prop) {
            return (r.to_owned(), multiplier);
        }
        let field = match prop.as_str() {
            "maxParticles" => "maxNumParticles",
            "startSizeX" => "startSize",
            "startRotationZ" => "startRotation",
            "startSize3D" => "size3D",
            "startRotation3D" => "rotation3D",
            "flipRotation" => "randomizeRotationDirection",
            p => p,
        };
        return (format!("InitialModule.{field}"), multiplier);
    }
    let ser = serialized_module(module).unwrap_or(module);
    let field = match (module, prop.as_str()) {
        ("EmissionModule", "burstCount") => "m_BurstCount",
        ("ShapeModule", "shapeType") => "type",
        ("ShapeModule", "position") => "m_Position",
        ("ShapeModule", "rotation") => "m_Rotation",
        ("ShapeModule", "scale") => "m_Scale",
        ("ShapeModule", "mesh") => "m_Mesh",
        ("LimitVelocityOverLifetimeModule", "limit") => "magnitude",
        ("ColorOverLifetimeModule" | "ColorBySpeedModule", "color") => "gradient",
        ("SizeOverLifetimeModule" | "SizeBySpeedModule", "size" | "x") => "curve",
        ("RotationOverLifetimeModule" | "RotationBySpeedModule", "z") => "curve",
        ("TextureSheetAnimationModule", "numTilesX") => "tilesX",
        ("TextureSheetAnimationModule", "numTilesY") => "tilesY",
        ("InheritVelocityModule", "mode") => "m_Mode",
        ("InheritVelocityModule", "curve") => "m_Curve",
        ("VelocityOverLifetimeModule" | "ForceOverLifetimeModule", "space") => "inWorldSpace",
        (_, p) => p,
    };
    (format!("{ser}.{field}"), multiplier)
}

/// A managed value of `ty` from a serialized value.
fn from_serialized(e: &Engine, vm: &mut Runtime, ty: &TypeHandle, v: &managed::Value, multiplier: bool) -> R<Option<Value>> {
    let name = vm.type_name(ty)?;
    let num = |v: &managed::Value| props::num(Some(v));
    Ok(Some(match (name.as_str(), v) {
        ("UnityEngine.ParticleSystem/MinMaxCurve" | "UnityEngine.ParticleSystem+MinMaxCurve", managed::Value::Struct(f)) => {
            if multiplier {
                return Ok(f.float("scalar").map(|s| Value::F32(s as f32)));
            }
            min_max_curve(e, vm, ty, f)?
        }
        ("UnityEngine.ParticleSystem/MinMaxGradient" | "UnityEngine.ParticleSystem+MinMaxGradient", managed::Value::Struct(f)) => min_max_gradient(e, vm, ty, f)?,
        ("System.Boolean", _) => Value::I32(i32::from(num(v).unwrap_or(0.0) != 0.0)),
        ("System.Single", managed::Value::Struct(f)) => Value::F32(f.float("scalar").unwrap_or(0.0) as f32),
        ("System.Single", _) => Value::F32(num(v).unwrap_or(0.0) as f32),
        ("System.Int32" | "System.UInt32", _) => Value::I32(num(v).unwrap_or(0.0) as i64 as i32),
        (_, managed::Value::Floats(c)) if name.starts_with("UnityEngine.Vector") || name == "UnityEngine.Color" => e.layouts.make(vm, &name, c)?,
        _ => {
            if vm.enum_underlying(ty)?.is_some() {
                Value::I32(num(v).unwrap_or(0.0) as i64 as i32)
            } else {
                return Ok(None);
            }
        }
    }))
}

fn set_struct_field(vm: &mut Runtime, s: &mut StructValue, ty: &TypeHandle, field: &str, v: Value) -> R<()> {
    for f in vm.instance_fields(ty)? {
        if vm.assembly(f.assembly)?.field(f.token)?.name == field {
            s.fields.insert(f, v);
            return Ok(());
        }
    }
    Ok(())
}

fn native_object(e: &Engine, vm: &mut Runtime, class: &str, f: &Fields) -> R<Value> {
    let ty = e.managed_type(vm, class)?;
    let obj = vm.new_object(&ty)?;
    super::values::restore_native(e, vm, class, obj, f)?;
    Ok(Value::Object(obj))
}

fn min_max_curve(e: &Engine, vm: &mut Runtime, ty: &TypeHandle, f: &Fields) -> R<Value> {
    let mut s = match vm.default_value(ty)? {
        Value::Struct(s) => *s,
        _ => StructValue::new(ty.clone()),
    };
    let mode = f.int("minMaxState").unwrap_or(0);
    let scalar = f.float("scalar").unwrap_or(0.0) as f32;
    set_struct_field(vm, &mut s, ty, "m_Mode", Value::I32(mode as i32))?;
    set_struct_field(vm, &mut s, ty, "m_CurveMultiplier", Value::F32(scalar))?;
    set_struct_field(vm, &mut s, ty, "m_ConstantMax", Value::F32(scalar))?;
    set_struct_field(vm, &mut s, ty, "m_ConstantMin", Value::F32(f.float("minScalar").unwrap_or(0.0) as f32))?;
    if matches!(mode, 1 | 2) {
        for (src, dst) in [("maxCurve", "m_CurveMax"), ("minCurve", "m_CurveMin")] {
            if let Some(c) = f.fields(src) {
                let v = native_object(e, vm, "UnityEngine.AnimationCurve", c)?;
                set_struct_field(vm, &mut s, ty, dst, v)?;
            }
        }
    }
    Ok(Value::Struct(Box::new(s)))
}

fn min_max_gradient(e: &Engine, vm: &mut Runtime, ty: &TypeHandle, f: &Fields) -> R<Value> {
    let mut s = match vm.default_value(ty)? {
        Value::Struct(s) => *s,
        _ => StructValue::new(ty.clone()),
    };
    let mode = f.int("minMaxState").unwrap_or(0);
    set_struct_field(vm, &mut s, ty, "m_Mode", Value::I32(mode as i32))?;
    for (src, dst) in [("maxColor", "m_ColorMax"), ("minColor", "m_ColorMin")] {
        let c = f.components(src).unwrap_or_else(|| vec![1.0; 4]);
        let v = e.layouts.make(vm, "UnityEngine.Color", &c)?;
        set_struct_field(vm, &mut s, ty, dst, v)?;
    }
    if matches!(mode, 1 | 3 | 4) {
        for (src, dst) in [("maxGradient", "m_GradientMax"), ("minGradient", "m_GradientMin")] {
            if let Some(g) = f.fields(src) {
                let v = native_object(e, vm, "UnityEngine.Gradient", g)?;
                set_struct_field(vm, &mut s, ty, dst, v)?;
            }
        }
    }
    Ok(Value::Struct(Box::new(s)))
}

fn collect_refs(v: &Value, out: &mut Vec<ObjectRef>) {
    match v {
        Value::Object(o) => out.push(*o),
        Value::Struct(s) => {
            for (_, f) in s.fields.iter() {
                collect_refs(f, out);
            }
        }
        _ => {}
    }
}

fn get_value(e: &Engine, vm: &mut Runtime, ps: i32, module: &str, prop: &str, key_suffix: &str, ty: &TypeHandle) -> R<Value> {
    let key = format!("{module}.{prop}{key_suffix}");
    if let Some((v, _)) = e.particles()?.values.get(&(ps, key.clone())) {
        return Ok(v.clone());
    }
    let (path, multiplier) = serialized_path(module, prop);
    let (fields, _) = props::component_fields(e, ps)?;
    let initial = match props::field(&fields, &path).cloned() {
        Some(v) => from_serialized(e, vm, ty, &v, multiplier)?,
        None => None,
    };
    let v = match initial {
        Some(v) => v,
        None if prop == "enabled" => Value::I32(i32::from(module == "MainModule")),
        None => vm.default_value(ty)?,
    };
    let mut refs = Vec::new();
    collect_refs(&v, &mut refs);
    let roots = refs.into_iter().map(|o| vm.root(o)).collect::<Result<Vec<_>, _>>()?;
    e.particles()?.values.insert((ps, key), (v.clone(), roots));
    Ok(v)
}

fn set_value(e: &Engine, vm: &mut Runtime, ps: i32, module: &str, prop: &str, key_suffix: &str, v: Value) -> R<()> {
    let mut refs = Vec::new();
    collect_refs(&v, &mut refs);
    let roots = refs.into_iter().map(|o| vm.root(o)).collect::<Result<Vec<_>, _>>()?;
    e.particles()?.values.insert((ps, format!("{module}.{prop}{key_suffix}")), (v, roots));
    Ok(())
}

/// The ParticleSystem a module accessor addresses.
fn owner(e: &Engine, vm: &mut Runtime, first: &Value, by_module: bool) -> R<Option<i32>> {
    if !by_module {
        return Ok(e.world()?.try_id(first));
    }
    let v = crate::native::math::deref(vm, first)?;
    let Value::Struct(s) = v else { return Ok(None) };
    for (f, value) in s.fields.iter() {
        if vm.assembly(f.assembly)?.field(f.token)?.name == "m_ParticleSystem" {
            return Ok(e.world()?.try_id(value));
        }
    }
    Ok(None)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, PS, &["Play"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let now = e.clock()?.time;
        for s in systems(e, id, bool_arg(&a[1])?)? {
            set_playback(e, s, |p| {
                if !p.playing || !p.emitting {
                    p.origin = now - f64::from(if p.paused { p.paused_time } else { 0.0 });
                }
                p.playing = true;
                p.paused = false;
                p.emitting = true;
            })?;
        }
        Ok(None)
    });
    on(vm, e, PS, &["Stop"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        for s in systems(e, id, bool_arg(&a[1])?)? {
            set_playback(e, s, |p| {
                p.playing = false;
                p.emitting = false;
                p.paused = false;
                p.paused_time = 0.0;
            })?;
        }
        Ok(None)
    });
    on(vm, e, PS, &["Pause"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        for s in systems(e, id, bool_arg(&a[1])?)? {
            let t = sim_time(e, s)?;
            set_playback(e, s, |p| {
                p.paused = true;
                p.paused_time = t;
            })?;
        }
        Ok(None)
    });
    on(vm, e, PS, &["Clear"], 1, false, |_, _, _| Ok(None));
    on(vm, e, PS, &["IsAlive"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let mut alive = false;
        for s in systems(e, id, bool_arg(&a[1])?)? {
            alive |= playback(e, s)?.playing;
        }
        Ok(Some(Value::I32(i32::from(alive))))
    });
    for (name, which) in [("get_isPlaying", 0u8), ("get_isEmitting", 1), ("get_isStopped", 2), ("get_isPaused", 3)] {
        on(vm, e, PS, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let p = playback(e, id)?;
            Ok(Some(Value::I32(i32::from(match which {
                0 => p.playing && !p.paused,
                1 => p.emitting && !p.paused,
                2 => !p.playing,
                _ => p.paused,
            }))))
        });
    }
    on(vm, e, PS, &["get_time"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(sim_time(e, id)?)))
    });
    on(vm, e, PS, &["set_time"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let t = f32_arg(&a[1])?;
        let now = e.clock()?.time;
        set_playback(e, id, |p| {
            p.origin = now - f64::from(t);
            p.paused_time = t;
        })?;
        Ok(None)
    });
    on(vm, e, PS, &["Simulate"], 4, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let t = f32_arg(&a[1])?;
        let restart = bool_arg(&a[3])?;
        for s in systems(e, id, bool_arg(&a[2])?)? {
            let base = if restart { 0.0 } else { sim_time(e, s)? };
            set_playback(e, s, |p| {
                p.paused = true;
                p.paused_time = base + t;
            })?;
        }
        Ok(None)
    });
    on(vm, e, PS, &["get_particleCount"], 0, false, |e, _, _| {
        report(e);
        Ok(Some(Value::I32(0)))
    });
    on(vm, e, PS, &["GetParticles"], 1, false, |e, _, _| {
        report(e);
        Ok(Some(Value::I32(0)))
    });
    on(vm, e, PS, &["GetParticles"], 2, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, PS, &["GetParticles"], 3, false, |_, _, _| Ok(Some(Value::I32(0))));
    for arity in [1usize, 2, 3, 4] {
        on(vm, e, PS, &["SetParticles", "Internal_Emit", "TriggerSubEmitter", "Internal_TriggerSubEmitter"], arity, false, |_, _, _| Ok(None));
    }
    on(vm, e, PS, &["Internal_EmitOld"], 1, false, |_, _, _| Ok(None));
    on(vm, e, PS, &["INTERNAL_CALL_Emit"], 2, true, |_, _, _| Ok(None));
    on(vm, e, PS, &["Emit_Internal"], 1, false, |_, _, _| Ok(None));
    on(vm, e, PS, &["Emit_Injected"], 2, false, |e, _, _| {
        report(e);
        Ok(None)
    });
    // Without simulated particles there are no collision events.
    const EXT: &str = "UnityEngine.ParticleSystemExtensionsImpl";
    on(vm, e, EXT, &["GetCollisionEvents"], 3, true, |_, vm, a| {
        if let Value::Object(list) = &a[2] {
            vm.list_assign(*list, Vec::new())?;
        }
        Ok(Some(Value::I32(0)))
    });
    on(vm, e, "UnityEngine.ParticleCollisionEvent", &["InstanceIDToColliderComponent"], 1, true, |e, _, a| {
        let id = a[0].as_i32()?;
        let w = e.world()?;
        Ok(Some(w.wrapper_opt(w.objects.contains_key(&id).then_some(id))))
    });
    on(vm, e, PS, &["SetCustomParticleDataInternal"], 2, false, |_, _, _| Ok(None));
    on(vm, e, PS, &["GetCustomParticleDataInternal"], 2, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, PS, &["EnableMeshNonUniformScaleFix", "ResetPreMappedBufferMemory"], 1, true, |_, _, _| Ok(None));
    on(vm, e, PS, &["ResetPreMappedBufferMemory"], 0, true, |_, _, _| Ok(None));

    // Module accessors (and the ParticleSystem's own legacy properties).
    let Ok(root) = e.managed_type(vm, PS) else { return };
    let mut plans = Vec::new();
    {
        let Ok(asm) = vm.assembly(root.assembly) else { return };
        let owners: Vec<u32> = std::iter::once(root.token)
            .chain(asm.nested_types.iter().filter(|(_, outer)| *outer == root.token).map(|(n, _)| *n))
            .collect();
        for t in owners {
            let Ok(def) = asm.type_def(t) else { continue };
            let module = if t == root.token { "MainModule".to_owned() } else { def.name.clone() };
            let type_name = if t == root.token { PS.to_owned() } else { format!("{PS}+{}", def.name) };
            for &m in &def.methods {
                let Ok(md) = asm.method(m) else { continue };
                if md.body.is_some() || md.flags & 0x0400 != 0 {
                    continue;
                }
                plans.push((type_name.clone(), module.clone(), md.name.clone(), md.signature.clone()));
            }
        }
    }
    let asm_id = root.assembly;
    for (type_name, module, name, sig) in plans {
        let is_static = !sig.has_this;
        let arity = sig.params.len();
        if vm.has_named_binding(&type_name, &name, arity, is_static) {
            continue;
        }
        let bare = name.trim_start_matches("INTERNAL_CALL_").trim_start_matches("INTERNAL_").trim_end_matches("_Injected");
        let (getter, prop) = if let Some(p) = bare.strip_prefix("get_").or_else(|| bare.strip_prefix("Get")) {
            (true, p)
        } else if let Some(p) = bare.strip_prefix("set_").or_else(|| bare.strip_prefix("Set")) {
            (false, p)
        } else {
            continue;
        };
        let mut prop = prop.to_owned();
        if let Some(c) = prop.get_mut(0..1) {
            c.make_ascii_lowercase();
        }
        // Owner: `this` (ParticleSystem), a ParticleSystem first parameter, or a module struct.
        let first_is_module = matches!(sig.params.first(), Some(TypeSig::ByRef(_))) && is_static && type_name != PS;
        let first_is_system = is_static && !first_is_module;
        let skip = usize::from(first_is_system || first_is_module);
        let rest = &sig.params[skip.min(sig.params.len())..];
        // Value: the return, or the last (byref) parameter; ints before it index.
        let (value_sig, out_param, extra) = if getter {
            match (&sig.return_type, rest.last()) {
                (TypeSig::Void, Some(TypeSig::ByRef(inner))) => ((**inner).clone(), true, rest.len() - 1),
                (TypeSig::Void, _) => continue,
                (r, _) => (r.clone(), false, rest.len()),
            }
        } else {
            match rest.last() {
                Some(TypeSig::ByRef(inner)) => ((**inner).clone(), false, rest.len() - 1),
                Some(s) => (s.clone(), false, rest.len() - 1),
                None => continue,
            }
        };
        let Ok(value_ty) = vm.signature_type(asm_id, &value_sig, &[], &[]) else { continue };
        let label: &'static str = Box::leak(name.into_boxed_str());
        let type_name: &'static str = Box::leak(type_name.into_boxed_str());
        let module: &'static str = Box::leak(module.into_boxed_str());
        let prop: &'static str = Box::leak(prop.into_boxed_str());
        on(vm, e, type_name, &[label], arity, is_static, move |e, vm, a| {
            let Some(ps) = owner(e, vm, &a[0], first_is_module)? else { return Ok(if getter && !out_param { Some(vm.default_value(&value_ty)?) } else { None }) };
            let start = if is_static { skip } else { 1 };
            let suffix: String = a[start..start + extra].iter().map(|v| format!("[{}]", v.as_i32().unwrap_or(0))).collect();
            if getter {
                let v = get_value(e, vm, ps, module, prop, &suffix, &value_ty)?;
                if out_param {
                    put(vm, &a[a.len() - 1], v)?;
                    return Ok(None);
                }
                Ok(Some(v))
            } else {
                let v = crate::native::math::deref(vm, &a[a.len() - 1])?;
                set_value(e, vm, ps, module, prop, &suffix, v)?;
                Ok(None)
            }
        });
    }
}
