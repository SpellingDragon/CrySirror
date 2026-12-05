// SPDX-License-Identifier: MPL-2.0
//! Terrain and TerrainData. The heightmap (`m_Heightmap.m_Heights`, 16-bit
//! samples over 32766), the splat alpha textures and the detail patches
//! are read from the serialized asset on first use; edits through the
//! managed API keep a per-asset copy that later queries observe.
//! `SampleHeight` interpolates the same triangle split as Unity's
//! heightmap (bilinear per cell) relative to the terrain position.
use super::{on, props};
use crate::managed;
use crate::native::world::{self, Kind};
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::Vec3;
use std::collections::HashMap;
use std::sync::Mutex;

const T: &str = "UnityEngine.Terrain";
const TD: &str = "UnityEngine.TerrainData";
const CLASS_TERRAIN: i32 = 218;
const CLASS_TERRAIN_DATA: i32 = 156;
const HEIGHT_SCALE: f32 = 32766.0;

#[derive(Clone, Default)]
struct Data {
    width: usize,
    height: usize,
    heights: Vec<f32>,
    scale: Vec3,
    alpha: Option<(usize, usize, Vec<f32>)>,
    details: HashMap<usize, (usize, Vec<i32>)>,
    detail_resolution: Option<(i32, i32)>,
}

fn cache() -> R<std::sync::MutexGuard<'static, HashMap<i32, Data>>> {
    static C: std::sync::OnceLock<Mutex<HashMap<i32, Data>>> = std::sync::OnceLock::new();
    C.get_or_init(Default::default).lock().map_err(|_| host("terrain lock"))
}

fn neighbors() -> R<std::sync::MutexGuard<'static, HashMap<i32, [Option<i32>; 4]>>> {
    static N: std::sync::OnceLock<Mutex<HashMap<i32, [Option<i32>; 4]>>> = std::sync::OnceLock::new();
    N.get_or_init(Default::default).lock().map_err(|_| host("terrain neighbors lock"))
}

fn load(e: &Engine, id: i32) -> R<Data> {
    if let Some(d) = cache()?.get(&id) {
        return Ok(d.clone());
    }
    let (f, _) = props::component_fields(e, id)?;
    let hm = props::field(&f, "m_Heightmap");
    let hm = match hm { Some(managed::Value::Struct(s)) => s.clone(), _ => managed::Fields::default() };
    let width = props::num(props::field(&hm, "m_Width")).or_else(|| props::num(props::field(&hm, "m_Resolution"))).unwrap_or(33.0) as usize;
    let height = props::num(props::field(&hm, "m_Height")).or_else(|| props::num(props::field(&hm, "m_Resolution"))).unwrap_or(33.0) as usize;
    let heights = match props::field(&hm, "m_Heights") {
        Some(managed::Value::Array(v)) => v.iter().map(|x| props::num(Some(x)).unwrap_or(0.0) as f32 / HEIGHT_SCALE).collect(),
        Some(managed::Value::Bytes(b)) => b.chunks_exact(2).map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) / HEIGHT_SCALE).collect(),
        _ => vec![0.0; width * height],
    };
    let scale = props::floats(props::field(&hm, "m_Scale"), 3).map_or(Vec3::ONE, |s| Vec3::new(s[0], s[1], s[2]));
    let data = Data { width, height, heights, scale, ..Default::default() };
    cache()?.insert(id, data.clone());
    Ok(data)
}

fn update(id: i32, f: impl FnOnce(&mut Data)) -> R<()> {
    if let Some(d) = cache()?.get_mut(&id) {
        f(d);
    }
    Ok(())
}

fn size(d: &Data) -> Vec3 {
    Vec3::new(d.scale.x * (d.width.max(2) - 1) as f32, d.scale.y, d.scale.z * (d.height.max(2) - 1) as f32)
}

fn sample(d: &Data, u: f32, v: f32) -> f32 {
    if d.width == 0 || d.height == 0 || d.heights.is_empty() {
        return 0.0;
    }
    let x = (u.clamp(0.0, 1.0) * (d.width - 1) as f32).min((d.width - 1) as f32);
    let z = (v.clamp(0.0, 1.0) * (d.height - 1) as f32).min((d.height - 1) as f32);
    let (x0, z0) = (x.floor() as usize, z.floor() as usize);
    let (x1, z1) = ((x0 + 1).min(d.width - 1), (z0 + 1).min(d.height - 1));
    let (fx, fz) = (x - x0 as f32, z - z0 as f32);
    let h = |x: usize, z: usize| d.heights.get(z * d.width + x).copied().unwrap_or(0.0);
    let (a, b, c, dd) = (h(x0, z0), h(x1, z0), h(x0, z1), h(x1, z1));
    // Two triangles per cell, split along the (x0,z0)-(x1,z1) diagonal.
    let n = if fx > fz { a + (b - a) * fx + (dd - b) * fz } else { a + (dd - c) * fx + (c - a) * fz };
    n * d.scale.y
}

fn terrain_data(e: &Engine, vm: &mut Runtime, terrain: i32) -> R<Option<i32>> {
    props::object_id(e, vm, terrain, "m_TerrainData")
}

fn float_2d(vm: &mut Runtime, rows: usize, cols: usize, values: Vec<f32>) -> R<Value> {
    let elements = values.into_iter().map(Value::F32).collect();
    Ok(Value::Object(vm.new_md_array(crysirror_dotnet::clr::TypeHandle::builtin(12), &[rows, cols], elements)?))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    fn me(e: &Engine, a: &[Value]) -> R<i32> { e.world()?.id(&a[0]) }
    // ---- Terrain ----
    on(vm, e, T, &["get_activeTerrains"], 0, true, |e, vm, _| {
        let ids: Vec<i32> = {
            let w = e.world()?;
            w.order.iter().copied().filter(|&id| w.obj(id).is_ok_and(|o| o.class == CLASS_TERRAIN)
                && w.owner(id).is_ok_and(|g| w.active_in_hierarchy(g))).collect()
        };
        let ty = e.managed_type(vm, T)?;
        let values = { let w = e.world()?; ids.iter().map(|&id| w.wrapper(id)).collect::<R<Vec<_>>>()? };
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, T, &["GetPosition_Injected"], 1, false, |e, vm, a| {
        let p = { let w = e.world()?; let tr = w.transform_of(w.owner(me(e, a)?)?)?; w.world_position(tr)? };
        e.layouts.put_vec3(vm, &a[1], p)?;
        Ok(None)
    });
    on(vm, e, T, &["SampleHeight_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let at = e.layouts.vec3(vm, &a[1])?;
        let Some(td) = terrain_data(e, vm, id)? else { return Ok(Some(Value::F32(0.0))) };
        let origin = { let w = e.world()?; let tr = w.transform_of(w.owner(id)?)?; w.world_position(tr)? };
        let d = load(e, td)?;
        let s = size(&d);
        let local = at - origin;
        Ok(Some(Value::F32(sample(&d, local.x / s.x.max(1e-6), local.z / s.z.max(1e-6)))))
    });
    on(vm, e, T, &["SetNeighbors"], 4, false, |e, _, a| {
        let id = me(e, a)?;
        let w = e.world()?;
        let n = [w.try_id(&a[1]), w.try_id(&a[2]), w.try_id(&a[3]), w.try_id(&a[4])];
        drop(w);
        neighbors()?.insert(id, n);
        Ok(None)
    });
    // Rendering re-reads the heightmap every frame; there is nothing to flush.
    on(vm, e, T, &["Flush"], 0, false, |_, _, _| Ok(None));
    on(vm, e, T, &["SetSplatMaterialPropertyBlock"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let data = if a[1].is_null() { None } else { Some(super::renderer::block(e, vm, &a[1])?.1) };
        let mut g = e.gfx()?;
        match data { Some(d) => { g.property_blocks.insert((id, -1), d); } None => { g.property_blocks.remove(&(id, -1)); } }
        Ok(None)
    });
    on(vm, e, T, &["Internal_GetSplatMaterialPropertyBlock"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let data = e.gfx()?.property_blocks.get(&(id, -1)).cloned().unwrap_or_default();
        let p = super::renderer::block_ptr(vm, &a[1])?;
        e.native_set(p, super::values::NativeValue::Block(data))?;
        Ok(None)
    });

    // ---- TerrainData ----
    on(vm, e, TD, &["Internal_Create"], 1, true, |e, vm, a| {
        if e.world()?.try_id(&a[0]).is_some() {
            return Ok(None);
        }
        let ty = vm.runtime_type(&a[0])?;
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        let mut fields = managed::Fields::default();
        props::set_field(&mut fields, "m_Heightmap", managed::Value::Struct(managed::Fields(vec![
            ("m_Width".into(), managed::Value::Int(33)),
            ("m_Height".into(), managed::Value::Int(33)),
            ("m_Scale".into(), managed::Value::Floats(vec![1.0, 1.0, 1.0])),
        ])));
        w.insert(vm, id, a[0].as_object()?, CLASS_TERRAIN_DATA, ty, String::new(), Kind::Asset(world::Asset { source: None, fields: Some(fields) }))?;
        Ok(None)
    });
    on(vm, e, TD, &["Internal_GetHeights"], 4, false, |e, vm, a| {
        let d = load(e, me(e, a)?)?;
        let (x, y, w, h) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        if x + w > d.width || y + h > d.height {
            return Err(host("TerrainData.GetHeights region outside the heightmap"));
        }
        let mut out = Vec::with_capacity(w * h);
        for row in y..y + h {
            out.extend_from_slice(&d.heights[row * d.width + x..row * d.width + x + w]);
        }
        float_2d(vm, h, w, out)
    }.map(Some));
    on(vm, e, TD, &["Internal_SetHeights"], 5, false, |e, vm, a| {
        let id = me(e, a)?;
        load(e, id)?;
        let (x, y) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize);
        let (dims, values) = vm.array_dims(&a[5])?;
        let (h, w) = (dims.first().copied().unwrap_or(0), dims.get(1).copied().unwrap_or(0));
        let values: Vec<f32> = values.iter().map(|v| crate::native::math::f32_arg(v).unwrap_or(0.0).clamp(0.0, 1.0)).collect();
        update(id, |d| for row in 0..h {
            for col in 0..w {
                if y + row < d.height && x + col < d.width {
                    d.heights[(y + row) * d.width + x + col] = values[row * w + col];
                }
            }
        })?;
        Ok(None)
    });
    on(vm, e, TD, &["GetInterpolatedNormal_Injected"], 3, false, |e, vm, a| {
        let d = load(e, me(e, a)?)?;
        let (u, v) = (crate::native::math::f32_arg(&a[1])?, crate::native::math::f32_arg(&a[2])?);
        let s = size(&d);
        let (du, dv) = (1.0 / (d.width.max(2) - 1) as f32, 1.0 / (d.height.max(2) - 1) as f32);
        let dx = (sample(&d, u + du, v) - sample(&d, u - du, v)) / (2.0 * du * s.x).max(1e-6);
        let dz = (sample(&d, u, v + dv) - sample(&d, u, v - dv)) / (2.0 * dv * s.z).max(1e-6);
        e.layouts.put_vec3(vm, &a[3], Vec3::new(-dx, 1.0, -dz).normalize())?;
        Ok(None)
    });
    // ---- Alphamaps: layer weights in the RGBA of the splat alpha textures ----
    fn alphamaps(e: &Engine, vm: &mut Runtime, id: i32) -> R<(usize, usize, Vec<f32>)> {
        if let Some(a) = load(e, id)?.alpha {
            return Ok(a);
        }
        let (f, _) = props::component_fields(e, id)?;
        let textures: Vec<Value> = match props::field(&f, "m_SplatDatabase.m_AlphaTextures") {
            Some(managed::Value::Array(v)) => v.clone().into_iter().filter_map(|p| match p { managed::Value::PPtr(_) => Some(p), _ => None }).map(|_| Value::Null).collect(),
            _ => Vec::new(),
        };
        let _ = textures;
        let ids: Vec<i32> = {
            let count = match props::field(&f, "m_SplatDatabase.m_AlphaTextures") { Some(managed::Value::Array(v)) => v.len(), _ => 0 };
            (0..count).filter_map(|i| props::object_id(e, vm, id, &format!("m_SplatDatabase.m_AlphaTextures.{i}")).ok().flatten()).collect()
        };
        let resolution = props::num(props::field(&f, "m_SplatDatabase.m_AlphamapResolution")).unwrap_or(512.0) as usize;
        let layers = match props::field(&f, "m_SplatDatabase.m_TerrainLayers").or_else(|| props::field(&f, "m_SplatDatabase.m_Splats")) {
            Some(managed::Value::Array(v)) => v.len(),
            _ => ids.len() * 4,
        }.max(1);
        let mut out = vec![0f32; resolution * resolution * layers];
        for (t, tex) in ids.iter().enumerate() {
            let Some(px) = super::material::pixels(e, *tex)? else { continue };
            for y in 0..resolution.min(px.height as usize) {
                for x in 0..resolution.min(px.width as usize) {
                    for c in 0..4 {
                        let layer = t * 4 + c;
                        if layer < layers {
                            out[(y * resolution + x) * layers + layer] = f32::from(px.rgba[(y * px.width as usize + x) * 4 + c]) / 255.0;
                        }
                    }
                }
            }
        }
        update(id, |d| d.alpha = Some((resolution, layers, out.clone())))?;
        Ok((resolution, layers, out))
    }
    on(vm, e, TD, &["Internal_GetAlphamaps"], 4, false, |e, vm, a| {
        let id = me(e, a)?;
        let (res, layers, data) = alphamaps(e, vm, id)?;
        let (x, y, w, h) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        let mut out = Vec::with_capacity(w * h * layers);
        for row in y..y + h {
            for col in x..x + w {
                for l in 0..layers {
                    out.push(Value::F32(if row < res && col < res { data[(row * res + col) * layers + l] } else { 0.0 }));
                }
            }
        }
        Ok(Some(Value::Object(vm.new_md_array(crysirror_dotnet::clr::TypeHandle::builtin(12), &[h, w, layers], out)?)))
    });
    on(vm, e, TD, &["Internal_SetAlphamaps"], 5, false, |e, vm, a| {
        let id = me(e, a)?;
        let (res, layers, _) = alphamaps(e, vm, id)?;
        let (x, y) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize);
        let (dims, values) = vm.array_dims(&a[5])?;
        let (h, w, l) = (dims.first().copied().unwrap_or(0), dims.get(1).copied().unwrap_or(0), dims.get(2).copied().unwrap_or(0));
        let values: Vec<f32> = values.iter().map(|v| crate::native::math::f32_arg(v).unwrap_or(0.0)).collect();
        update(id, |d| if let Some((_, _, data)) = d.alpha.as_mut() {
            for row in 0..h { for col in 0..w { for k in 0..l.min(layers) {
                if y + row < res && x + col < res {
                    data[((y + row) * res + x + col) * layers + k] = values[(row * w + col) * l + k];
                }
            }}}
        })?;
        Ok(None)
    });
    on(vm, e, TD, &["GetAlphamapTexture"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let i = a[1].as_i32()?;
        let t = props::object_id(e, vm, id, &format!("m_SplatDatabase.m_AlphaTextures.{i}"))?;
        Ok(Some(e.world()?.wrapper_opt(t)))
    });
    // ---- Details ----
    on(vm, e, TD, &["Internal_SetDetailResolution"], 2, false, |e, _, a| {
        let id = me(e, a)?;
        load(e, id)?;
        let r = (a[1].as_i32()?, a[2].as_i32()?);
        update(id, |d| { d.detail_resolution = Some(r); d.details.clear(); })?;
        Ok(None)
    });
    fn detail_resolution(e: &Engine, id: i32) -> R<usize> {
        if let Some((patches, per)) = load(e, id)?.detail_resolution {
            return Ok((patches * per).max(0) as usize);
        }
        let (f, _) = props::component_fields(e, id)?;
        let patches = props::num(props::field(&f, "m_DetailDatabase.m_PatchCount")).unwrap_or(0.0);
        let per = props::num(props::field(&f, "m_DetailDatabase.m_PatchSamples")).unwrap_or(0.0);
        Ok((patches * per) as usize)
    }
    on(vm, e, TD, &["GetDetailLayer"], 5, false, |e, vm, a| {
        let id = me(e, a)?;
        let res = detail_resolution(e, id)?;
        let (x, y, w, h, layer) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize, a[5].as_i32()?.max(0) as usize);
        let grid = load(e, id)?.details.get(&layer).cloned();
        let mut out = Vec::with_capacity(w * h);
        for row in y..y + h {
            for col in x..x + w {
                out.push(Value::I32(grid.as_ref().filter(|(r, _)| row < *r && col < *r).map_or(0, |(r, g)| g[row * r + col])));
            }
        }
        let _ = res;
        Ok(Some(Value::Object(vm.new_md_array(crysirror_dotnet::clr::TypeHandle::builtin(8), &[h, w], out)?)))
    });
    on(vm, e, TD, &["Internal_SetDetailLayer"], 6, false, |e, vm, a| {
        let id = me(e, a)?;
        let res = detail_resolution(e, id)?.max(1);
        let (x, y, layer) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, a[5].as_i32()?.max(0) as usize);
        let (dims, values) = vm.array_dims(&a[6])?;
        let (h, w) = (dims.first().copied().unwrap_or(0), dims.get(1).copied().unwrap_or(0));
        let values: Vec<i32> = values.iter().map(|v| v.as_i32().unwrap_or(0)).collect();
        update(id, |d| {
            let (_, grid) = d.details.entry(layer).or_insert_with(|| (res, vec![0; res * res]));
            for row in 0..h { for col in 0..w {
                if y + row < res && x + col < res { grid[(y + row) * res + x + col] = values[row * w + col]; }
            }}
        })?;
        Ok(None)
    });
    // ---- Trees and prototypes: managed values kept on the asset ----
    for (getter, setter, element) in [
        ("get_treePrototypes", "set_treePrototypes", "UnityEngine.TreePrototype"),
        ("get_detailPrototypes", "set_detailPrototypes", "UnityEngine.DetailPrototype"),
        ("get_splatPrototypes", "set_splatPrototypes", "UnityEngine.SplatPrototype"),
        ("Internal_GetTreeInstances", "Internal_SetTreeInstances", "UnityEngine.TreeInstance"),
    ] {
        let slot: &'static str = Box::leak(format!("crysirror:{getter}").into_boxed_str());
        on(vm, e, TD, &[getter], 0, false, move |e, vm, a| {
            let id = me(e, a)?;
            let stored = stored_array(e, id, slot)?;
            if let Some(array) = stored {
                // Copies: the managed API returns a new array each call.
                let values = vm.array_values(&Value::Object(array.object()))?;
                let ty = e.managed_type(vm, element)?;
                return Ok(Some(Value::Object(vm.new_array(ty, values)?)));
            }
            let ty = e.managed_type(vm, element)?;
            Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
        });
        on(vm, e, TD, &[setter], 1, false, move |e, vm, a| {
            let id = me(e, a)?;
            let values = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
            let ty = e.managed_type(vm, element)?;
            let copy = vm.new_array(ty, values)?;
            let root = vm.root(copy)?;
            arrays()?.insert((id, slot), std::sync::Arc::new(root));
            Ok(None)
        });
    }
}

type Stored = std::sync::Arc<crysirror_dotnet::clr::heap::RootedObject>;
fn arrays() -> R<std::sync::MutexGuard<'static, HashMap<(i32, &'static str), Stored>>> {
    static A: std::sync::OnceLock<Mutex<HashMap<(i32, &'static str), Stored>>> = std::sync::OnceLock::new();
    A.get_or_init(Default::default).lock().map_err(|_| host("terrain arrays lock"))
}
fn stored_array(_e: &Engine, id: i32, slot: &'static str) -> R<Option<Stored>> {
    Ok(arrays()?.get(&(id, slot)).cloned())
}
