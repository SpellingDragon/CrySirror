// SPDX-License-Identifier: MPL-2.0
//! LineRenderer, TrailRenderer and SpriteRenderer serialized state:
//! line positions (`m_Positions`), the colour gradient of the line
//! parameters (`m_Parameters.colorGradient`) and the sprite reference.
use super::values::{GradientData, NativeValue};
use super::{on, props};
use crate::managed::{self, Fields};
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::Vec3;

const LR: &str = "UnityEngine.LineRenderer";
const TR: &str = "UnityEngine.TrailRenderer";
const SR: &str = "UnityEngine.SpriteRenderer";

fn positions(e: &Engine, id: i32) -> R<Vec<Vec3>> {
    let (f, _) = props::component_fields(e, id)?;
    Ok(match props::field(&f, "m_Positions") {
        Some(managed::Value::Array(items)) => items.iter().filter_map(|p| props::floats(Some(p), 3)).map(|p| Vec3::new(p[0], p[1], p[2])).collect(),
        _ => Vec::new(),
    })
}

fn store_positions(e: &Engine, id: i32, p: &[Vec3]) -> R<()> {
    let items = p.iter().map(|v| managed::Value::Floats(v.to_array().to_vec())).collect();
    props::update_fields(e, id, |f| props::set_field(f, "m_Positions", managed::Value::Array(items)))
}

/// Serialized `Gradient` (key0..7, ctime/atime in 1/65535, key counts).
fn gradient_fields(g: &GradientData) -> Fields {
    let mut out = Vec::new();
    for i in 0..8 {
        let rgb = g.colors.get(i).map_or([1.0; 3], |c| c.0);
        let a = g.alphas.get(i).map_or(1.0, |a| a.0);
        out.push((format!("key{i}"), managed::Value::Floats(vec![rgb[0], rgb[1], rgb[2], a])));
    }
    for i in 0..8 {
        out.push((format!("ctime{i}"), managed::Value::Int(g.colors.get(i).map_or(0, |c| (c.1.clamp(0.0, 1.0) * 65535.0).round() as i64))));
    }
    for i in 0..8 {
        out.push((format!("atime{i}"), managed::Value::Int(g.alphas.get(i).map_or(0, |a| (a.1.clamp(0.0, 1.0) * 65535.0).round() as i64))));
    }
    out.push(("m_Mode".into(), managed::Value::Int(i64::from(g.mode))));
    out.push(("m_NumColorKeys".into(), managed::Value::Int(g.colors.len() as i64)));
    out.push(("m_NumAlphaKeys".into(), managed::Value::Int(g.alphas.len() as i64)));
    Fields(out)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    fn me(e: &Engine, a: &[Value]) -> R<i32> { e.world()?.id(&a[0]) }
    for ty in [LR, TR] {
        on(vm, e, ty, &["SetPosition_Injected"], 2, false, |e, vm, a| {
            let id = me(e, a)?;
            let index = a[1].as_i32()?;
            let p = e.layouts.vec3(vm, &a[2])?;
            let mut all = positions(e, id)?;
            let slot = usize::try_from(index).ok().filter(|&i| i < all.len()).ok_or_else(|| host(format!("LineRenderer.SetPosition index {index} out of bounds")))?;
            all[slot] = p;
            store_positions(e, id, &all)?;
            Ok(None)
        });
        on(vm, e, ty, &["GetPosition_Injected"], 2, false, |e, vm, a| {
            let id = me(e, a)?;
            let index = a[1].as_i32()?;
            let p = usize::try_from(index).ok().and_then(|i| positions(e, id).ok()?.get(i).copied()).unwrap_or(Vec3::ZERO);
            e.layouts.put_vec3(vm, &a[2], p)?;
            Ok(None)
        });
        on(vm, e, ty, &["SetPositions"], 1, false, |e, vm, a| {
            let id = me(e, a)?;
            let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
            let mut all = positions(e, id)?;
            for (i, v) in items.iter().enumerate().take(all.len()) {
                all[i] = e.layouts.vec3(vm, v)?;
            }
            store_positions(e, id, &all)?;
            Ok(None)
        });
        on(vm, e, ty, &["GetPositions"], 1, false, |e, vm, a| {
            let id = me(e, a)?;
            let all = positions(e, id)?;
            if a[1].is_null() {
                return Ok(Some(Value::I32(0)));
            }
            let mut values = Vec::with_capacity(all.len());
            for p in &all {
                values.push(e.layouts.new_vec3(vm, *p)?);
            }
            let target = a[1].as_object()?;
            let n = vm.array_values(&a[1])?.len().min(values.len());
            for (index, v) in values.into_iter().take(n).enumerate() {
                vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array: target, index }, v)?;
            }
            Ok(Some(Value::I32(n as i32)))
        });
        on(vm, e, ty, &["get_positionCount", "get_numPositions"], 0, false, |e, _, a| Ok(Some(Value::I32(positions(e, me(e, a)?)?.len() as i32))));
        on(vm, e, ty, &["set_positionCount", "set_numPositions", "SetVertexCount"], 1, false, |e, _, a| {
            let id = me(e, a)?;
            let mut all = positions(e, id)?;
            all.resize(a[1].as_i32()?.max(0) as usize, Vec3::ZERO);
            store_positions(e, id, &all)?;
            Ok(None)
        });
        on(vm, e, ty, &["get_colorGradient"], 0, false, |e, vm, a| {
            let (f, _) = props::component_fields(e, me(e, a)?)?;
            let fields = match props::field(&f, "m_Parameters.colorGradient") { Some(managed::Value::Struct(s)) => s.clone(), _ => Fields::default() };
            let ty = e.managed_type(vm, "UnityEngine.Gradient")?;
            let obj = vm.new_object(&ty)?;
            super::values::restore_native(e, vm, "UnityEngine.Gradient", obj, &fields)?;
            Ok(Some(Value::Object(obj)))
        });
        on(vm, e, ty, &["set_colorGradient"], 1, false, |e, vm, a| {
            let id = me(e, a)?;
            if a[1].is_null() {
                return Ok(None);
            }
            let Value::NativeInt(p) = vm.get_field(a[1].as_object()?, "m_Ptr")? else { return Err(host("Gradient without native pointer")) };
            let NativeValue::Gradient(g) = e.native_get(p)? else { return Err(host("Gradient native value")) };
            let fields = gradient_fields(&g);
            props::update_fields(e, id, |f| props::set_field(f, "m_Parameters.colorGradient", managed::Value::Struct(fields)))?;
            Ok(None)
        });
    }
    on(vm, e, SR, &["GetSprite_INTERNAL", "get_sprite"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        props::get_object(e, vm, id, "m_Sprite").map(Some)
    });
    on(vm, e, SR, &["SetSprite_INTERNAL", "set_sprite"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        props::set_object(e, id, "m_Sprite", &a[1])?;
        Ok(None)
    });
}
