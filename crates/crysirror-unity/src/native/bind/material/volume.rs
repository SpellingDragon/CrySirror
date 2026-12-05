// SPDX-License-Identifier: MPL-2.0
//! Runtime-created volume textures. Coordinates increase first in x, then
//! y, then slice z. Apply makes CPU edits visible as one immutable revision.
use super::{asset_fields, color_array, is_readable, new_asset, require_readable};
use crate::managed::{Fields, Value as Field};
use crate::native::{
    Engine, R, Shared,
    bind::{graphics_format, on, props},
    host,
    math::{bool_arg, boolean},
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::sync::Arc;

pub(crate) const CLASS: i32 = 117;
const OWNER: &str = "UnityEngine.Texture3D";
type Pixel = [u8; 4];
type Level = Option<Arc<Vec<Pixel>>>;

pub(crate) struct Volume {
    dims: [usize; 3],
    format: i32,
    readable: bool,
    published: Vec<Level>,
    edits: Vec<Level>,
    /// Texture2DArray: z counts slices, which mips keep.
    array: bool,
}
impl Volume {
    fn new(dims: [i32; 3], format: i32, mip_count: i32) -> R<Self> {
        Self::with_kind(dims, format, mip_count, false)
    }
    fn with_kind(dims: [i32; 3], format: i32, mip_count: i32, array: bool) -> R<Self> {
        if !matches!(format, 1 | 3 | 4 | 5 | 14 | 63) {
            return Err(host(format!(
                "Texture3D color storage for TextureFormat {format}"
            )));
        }
        if dims.iter().any(|&d| d <= 0 || d > 2048) {
            return Err(host(format!("invalid Texture3D extent {dims:?}")));
        }
        let max = if array { dims[0].max(dims[1]) } else { dims.into_iter().max().unwrap() }.ilog2() as i32 + 1;
        let count = if mip_count == -1 { max } else { mip_count };
        if !(1..=max).contains(&count) {
            return Err(host(format!(
                "invalid Texture3D mip count {count} for {dims:?}"
            )));
        }
        Ok(Self {
            dims: dims.map(|n| n as usize),
            format,
            readable: true,
            published: vec![None; count as usize],
            edits: vec![None; count as usize],
            array,
        })
    }
    fn level(&self, mip: i32) -> R<(usize, [usize; 3])> {
        if !self.readable {
            return Err(host("Texture3D CPU copy was released by Apply"));
        }
        let i = usize::try_from(mip)
            .ok()
            .filter(|&i| i < self.edits.len())
            .ok_or_else(|| host("Texture3D mip index"))?;
        let mut extent = self.dims.map(|n| (n >> i).max(1));
        if self.array {
            extent[2] = self.dims[2];
        }
        Ok((i, extent))
    }
    fn convert(&self, p: Pixel) -> Pixel {
        match self.format {
            1 => [255, 255, 255, p[3]],
            3 => [p[0], p[1], p[2], 255],
            63 => [p[0], 0, 0, 255],
            _ => p,
        }
    }
    fn write(&mut self, mip: i32, mut pixels: Vec<Pixel>) -> R<()> {
        let (i, extent) = self.level(mip)?;
        if extent.iter().product::<usize>() != pixels.len() {
            return Err(host(format!(
                "Texture3D mip {mip} expects {:?} voxels, got {}",
                extent,
                pixels.len()
            )));
        }
        for p in &mut pixels {
            *p = self.convert(*p);
        }
        self.edits[i] = Some(Arc::new(pixels));
        Ok(())
    }
    /// One slice of a Texture2DArray level.
    fn write_slice(&mut self, mip: i32, slice: i32, pixels: Vec<Pixel>) -> R<()> {
        let (_, extent) = self.level(mip)?;
        let area = extent[0] * extent[1];
        let z = usize::try_from(slice).ok().filter(|&z| z < extent[2]).ok_or_else(|| host(format!("Texture2DArray slice {slice} out of range")))?;
        if pixels.len() != area {
            return Err(host(format!("Texture2DArray mip {mip} expects {area} pixels, got {}", pixels.len())));
        }
        let mut level = (*self.read(mip)?).clone();
        level[z * area..(z + 1) * area].copy_from_slice(&pixels);
        self.write(mip, level)
    }
    fn read_slice(&self, mip: i32, slice: i32) -> R<Vec<Pixel>> {
        let (_, extent) = self.level(mip)?;
        let area = extent[0] * extent[1];
        let z = usize::try_from(slice).ok().filter(|&z| z < extent[2]).ok_or_else(|| host(format!("Texture2DArray slice {slice} out of range")))?;
        Ok(self.read(mip)?[z * area..(z + 1) * area].to_vec())
    }
    fn read(&self, mip: i32) -> R<Arc<Vec<Pixel>>> {
        let (i, extent) = self.level(mip)?;
        if let Some(v) = &self.edits[i] {
            return Ok(v.clone());
        }
        let n = extent.iter().product::<usize>();
        let mut v = Vec::new();
        v.try_reserve_exact(n)
            .map_err(|_| host("Texture3D read allocation"))?;
        v.resize(n, self.convert([0; 4]));
        Ok(Arc::new(v))
    }
    fn apply(&mut self, mips: bool, release: bool) -> R<()> {
        self.level(0)?;
        // Build a new chain before publishing. An allocation failure leaves both the
        // previous published texture and the caller's pending edits intact.
        let mut chain = self.edits.clone();
        if mips {
            for i in 1..chain.len() {
                let (_, from) = self.level(i as i32 - 1)?;
                let (_, to) = self.level(i as i32)?;
                let Some(src) = &chain[i - 1] else {
                    chain[i] = None;
                    continue;
                };
                let mut dst = Vec::new();
                dst.try_reserve_exact(to.iter().product())
                    .map_err(|_| host("Texture3D mip allocation"))?;
                for z in 0..to[2] {
                    for y in 0..to[1] {
                        for x in 0..to[0] {
                            let mut sum = [0u32; 4];
                            let mut count = 0;
                            // Cover the complete source extent, including odd final slices.
                            let range = |v: usize, axis: usize| {
                                v * from[axis] / to[axis]..(v + 1) * from[axis] / to[axis]
                            };
                            for k in range(z, 2) {
                                for j in range(y, 1) {
                                    for h in range(x, 0) {
                                        let p = src[(k * from[1] + j) * from[0] + h];
                                        for c in 0..4 {
                                            sum[c] += u32::from(p[c]);
                                        }
                                        count += 1;
                                    }
                                }
                            }
                            dst.push(sum.map(|n| ((n + count / 2) / count) as u8));
                        }
                    }
                }
                chain[i] = Some(Arc::new(dst));
            }
        }
        self.edits = if release { Vec::new() } else { chain.clone() };
        self.published = chain;
        self.readable = !release;
        Ok(())
    }
}
fn create(e: &Engine, vm: &mut Runtime, a: &[Value], format: i32, count: i32) -> R<()> {
    let dims = [a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?];
    let v = Volume::new(dims, format, count)?;
    let mut f = Fields::default();
    for (name, n) in [
        ("m_Width", dims[0]),
        ("m_Height", dims[1]),
        ("m_Depth", dims[2]),
        ("m_MipCount", v.published.len() as i32),
        ("m_TextureFormat", format),
    ] {
        props::set_field(&mut f, name, Field::Int(i64::from(n)));
    }
    props::set_field(&mut f, "m_IsReadable", Field::Bool(true));
    let id = new_asset(e, vm, a[0].as_object()?, CLASS, "", f)?;
    e.gfx()?.volumes.insert(id, v);
    Ok(())
}
/// Borrow the managed array and decode the four public channels directly.
/// A full noise volume can contain hundreds of thousands of value types.
fn pixel_array(e: &Engine, vm: &mut Runtime, value: &Value, packed: bool) -> R<Vec<Pixel>> {
    let ty = if packed {
        "UnityEngine.Color32"
    } else {
        "UnityEngine.Color"
    };
    let layout = e.layouts.get(vm, ty)?;
    let crysirror_dotnet::clr::value::ObjectData::Array {
        element_type,
        elements,
        ..
    } = vm.heap.get(value.as_object()?)?
    else {
        return Err(host("Texture3D requires a color array"));
    };
    if *element_type != layout.ty || layout.fields.len() != 4 {
        return Err(host(format!("invalid {ty} array layout")));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(elements.len())
        .map_err(|_| host("Texture3D color allocation"))?;
    for element in elements {
        let Value::Struct(s) = element else {
            return Err(host("Texture3D non-struct color"));
        };
        let mut pixel = [0; 4];
        for (i, field) in layout.fields.iter().enumerate() {
            pixel[i] = match s.fields.get(field) {
                Some(Value::F32(v)) if !packed => (v.clamp(0., 1.) * 255.).round() as u8,
                Some(Value::I32(v)) if packed => *v as u8,
                None => 0,
                _ => return Err(host("Texture3D invalid color component")),
            };
        }
        out.push(pixel);
    }
    Ok(out)
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version.starts_with("2017.") {
        on(vm, e, OWNER, &["Internal_Create"], 6, true, |e, vm, a| {
            create(
                e,
                vm,
                a,
                a[4].as_i32()?,
                if bool_arg(&a[5])? { -1 } else { 1 },
            )?;
            Ok(None)
        });
    }
    on(
        vm,
        e,
        OWNER,
        &["Internal_CreateImpl"],
        6,
        true,
        |e, vm, a| {
            let flags = a[5].as_i32()?;
            create(
                e,
                vm,
                a,
                graphics_format::texture_id(a[4].as_i32()?)?,
                if flags & 1 != 0 { -1 } else { 1 },
            )?;
            Ok(boolean(true))
        },
    );
    on(
        vm,
        e,
        OWNER,
        &["Internal_CreateImpl"],
        7,
        true,
        |e, vm, a| {
            let flags = a[6].as_i32()?;
            create(
                e,
                vm,
                a,
                graphics_format::texture_id(a[5].as_i32()?)?,
                if flags & 1 != 0 { a[4].as_i32()? } else { 1 },
            )?;
            Ok(boolean(true))
        },
    );
    for (name, field) in [("get_depth", "m_Depth"), ("get_format", "m_TextureFormat")] {
        on(vm, e, OWNER, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let n = asset_fields(e, id)?
                .0
                .int(field)
                .ok_or_else(|| host(format!("missing Texture3D {field}")))?;
            Ok(Some(Value::I32(n as i32)))
        });
    }
    on(
        vm,
        e,
        OWNER,
        &["IsReadable", "get_isReadable"],
        0,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(boolean(is_readable(e, id)?))
        },
    );
    for (get, set, packed) in [
        ("GetPixels", "SetPixels", false),
        ("GetPixels32", "SetPixels32", true),
    ] {
        on(vm, e, OWNER, &[set], 2, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            require_readable(e, id)?;
            let mip = a[2].as_i32()?;
            let colors = pixel_array(e, vm, &a[1], packed)?;
            e.gfx()?
                .volumes
                .get_mut(&id)
                .ok_or_else(|| host("unavailable serialized Texture3D pixels"))?
                .write(mip, colors)?;
            Ok(None)
        });
        on(vm, e, OWNER, &[get], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            require_readable(e, id)?;
            let data = e
                .gfx()?
                .volumes
                .get(&id)
                .ok_or_else(|| host("unavailable serialized Texture3D pixels"))?
                .read(a[1].as_i32()?)?;
            color_array(e, vm, &data, packed).map(Some)
        });
    }
    on(
        vm,
        e,
        OWNER,
        &["Apply", "ApplyImpl"],
        2,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            require_readable(e, id)?;
            let release = bool_arg(&a[2])?;
            e.gfx()?
                .volumes
                .get_mut(&id)
                .ok_or_else(|| host("unavailable serialized Texture3D pixels"))?
                .apply(bool_arg(&a[1])?, release)?;
            if release {
                props::update_fields(e, id, |f| {
                    props::set_field(f, "m_IsReadable", Field::Bool(false))
                })?;
            }
            Ok(None)
        },
    );
}
pub(crate) const ARRAY_CLASS: i32 = 187;
const ARRAY: &str = "UnityEngine.Texture2DArray";

pub(super) fn install_array(vm: &mut Runtime, e: &Shared) {
    fn create_array(e: &Engine, vm: &mut Runtime, a: &[Value], format: i32, count: i32) -> R<()> {
        let dims = [a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?];
        let v = Volume::with_kind(dims, format, count, true)?;
        let mut f = Fields::default();
        for (name, n) in [("m_Width", dims[0]), ("m_Height", dims[1]), ("m_Depth", dims[2]), ("m_MipCount", v.published.len() as i32), ("m_Format", format), ("m_TextureFormat", format)] {
            props::set_field(&mut f, name, Field::Int(i64::from(n)));
        }
        props::set_field(&mut f, "m_IsReadable", Field::Bool(true));
        let id = new_asset(e, vm, a[0].as_object()?, ARRAY_CLASS, "", f)?;
        e.gfx()?.volumes.insert(id, v);
        Ok(())
    }
    if e.unity_version.starts_with("2017.") {
        on(vm, e, ARRAY, &["Internal_Create"], 6, true, |e, vm, a| {
            create_array(e, vm, a, a[4].as_i32()?, if bool_arg(&a[5])? { -1 } else { 1 })?;
            Ok(None)
        });
    }
    on(vm, e, ARRAY, &["Internal_CreateImpl"], 6, true, |e, vm, a| {
        let flags = a[5].as_i32()?;
        create_array(e, vm, a, graphics_format::texture_id(a[4].as_i32()?)?, if flags & 1 != 0 { -1 } else { 1 })?;
        Ok(boolean(true))
    });
    on(vm, e, ARRAY, &["Internal_CreateImpl"], 7, true, |e, vm, a| {
        let flags = a[6].as_i32()?;
        create_array(e, vm, a, graphics_format::texture_id(a[5].as_i32()?)?, if flags & 1 != 0 { a[4].as_i32()? } else { 1 })?;
        Ok(boolean(true))
    });
    // Texture.AllSlices (-1) selects every slice in render target binding.
    on(vm, e, ARRAY, &["get_allSlices"], 0, true, |_, _, _| Ok(Some(Value::I32(-1))));
    for (name, field) in [("get_depth", "m_Depth"), ("get_format", "m_TextureFormat")] {
        on(vm, e, ARRAY, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let n = asset_fields(e, id)?.0.int(field).or_else(|| (field == "m_TextureFormat").then(|| asset_fields(e, id).ok()?.0.int("m_Format")).flatten()).ok_or_else(|| host(format!("missing Texture2DArray {field}")))?;
            Ok(Some(Value::I32(n as i32)))
        });
    }
    on(vm, e, ARRAY, &["IsReadable", "get_isReadable"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(is_readable(e, id)?))
    });
    for (get, set, packed) in [("GetPixels", "SetPixels", false), ("GetPixels32", "SetPixels32", true)] {
        on(vm, e, ARRAY, &[set], 3, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            require_readable(e, id)?;
            let colors = pixel_array(e, vm, &a[1], packed)?;
            e.gfx()?.volumes.get_mut(&id).ok_or_else(|| host("unavailable serialized Texture2DArray pixels"))?.write_slice(a[3].as_i32()?, a[2].as_i32()?, colors)?;
            Ok(None)
        });
        on(vm, e, ARRAY, &[get], 2, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            require_readable(e, id)?;
            let data = e.gfx()?.volumes.get(&id).ok_or_else(|| host("unavailable serialized Texture2DArray pixels"))?.read_slice(a[2].as_i32()?, a[1].as_i32()?)?;
            color_array(e, vm, &data, packed).map(Some)
        });
    }
    on(vm, e, ARRAY, &["Apply", "ApplyImpl"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        require_readable(e, id)?;
        let release = bool_arg(&a[2])?;
        e.gfx()?.volumes.get_mut(&id).ok_or_else(|| host("unavailable serialized Texture2DArray pixels"))?.apply(bool_arg(&a[1])?, release)?;
        if release {
            props::update_fields(e, id, |f| props::set_field(f, "m_IsReadable", Field::Bool(false)))?;
        }
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn volume_apply_preserves_slice_order_mips_and_published_data() {
        let mut v = Volume::new([3, 2, 2], 4, -1).unwrap();
        let pixels = (0..12).map(|p| [p * 2; 4]).collect::<Vec<_>>();
        v.write(0, pixels.clone()).unwrap();
        assert_eq!(v.read(0).unwrap()[6], [12; 4]);
        assert!(v.published[0].is_none());
        assert!(v.write(0, vec![[0; 4]; 2]).is_err());
        v.apply(true, false).unwrap();
        assert_eq!(&**v.published[0].as_ref().unwrap(), &pixels);
        assert_eq!(v.read(1).unwrap()[0], [11; 4]);
        v.write(0, vec![[255; 4]; 12]).unwrap();
        assert_eq!(v.published[0].as_ref().unwrap()[0], [0; 4]);
        v.apply(false, true).unwrap();
        assert!(v.read(0).is_err());
        assert_eq!(v.published[0].as_ref().unwrap()[0], [255; 4]);
        assert_eq!(v.published[1].as_ref().unwrap()[0], [11; 4]);
    }
}
