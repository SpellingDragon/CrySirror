// SPDX-License-Identifier: MPL-2.0
use super::{Engine, Geometry, Runtime, UnityMaterial, material, renderer};
use crate::{
    PPtr,
    gltf::GlbBuilder,
    native::gfx::{MeshData, Pixels},
    unity6::{Mesh6, SubMesh6},
    world6::{self, ShaderSupport, TexEnv},
};
use anyhow::{Context, Result, ensure};
use crysirror_image::ImageSurface;

pub(super) fn materials(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
) -> Result<Vec<Option<UnityMaterial>>> {
    let ids = renderer::shared_materials(e, vm, id)?;
    let mut out = Vec::with_capacity(ids.len());
    for (slot, material_id) in ids.into_iter().enumerate() {
        let Some(mid) = material_id else {
            out.push(None);
            continue;
        };
        let mut m = material::material(e, vm, mid)?;
        let gfx = e.gfx()?;
        // The per-material block takes precedence over the renderer-wide block.
        if let Some(b) = gfx
            .property_blocks
            .get(&(id, slot as i32))
            .or_else(|| gfx.property_blocks.get(&(id, -1)))
        {
            m.colors.extend(b.colors.clone());
            m.textures.extend(b.textures.clone());
            m.floats.extend(b.floats.clone());
        }
        drop(gfx);
        let name = e.world()?.obj(mid)?.name.clone();
        out.push(Some(UnityMaterial {
            name,
            shader: m
                .shader
                .map(|s| material::shader_name(e, s))
                .transpose()?
                .unwrap_or_default(),
            floats: m.floats,
            colors: m
                .colors
                .into_iter()
                .map(|(n, c)| (n, c.to_array()))
                .collect(),
            textures: m
                .textures
                .into_iter()
                .filter_map(|(n, t)| {
                    Some((
                        n,
                        TexEnv {
                            texture: PPtr {
                                file_id: 0,
                                path_id: i64::from(t.texture?),
                            },
                            scale: t.scale.to_array(),
                            offset: t.offset.to_array(),
                        },
                    ))
                })
                .collect(),
            keywords: m.keywords,
            render_queue: m.render_queue,
            ..Default::default()
        }));
    }
    Ok(out)
}

pub(super) fn build(
    name: &str,
    data: &MeshData,
    geometry: &Geometry,
    pose: Option<&crysirror_scene::components::AnimationState>,
    mut pixels: impl FnMut(i32) -> Result<Option<Pixels>>,
) -> Result<Option<Vec<u8>>> {
    if data.positions.is_empty() || geometry.materials.iter().all(Option::is_none) {
        return Ok(None);
    }
    let mut b = GlbBuilder::new("CrySirror Unity MeshRenderer");
    let node = b.node(name, None, [0.; 3], [0., 0., 0., 1.], [1.; 3])?;
    let mut maps = Vec::new();
    for material in &geometry.materials {
        let Some(m) = material else {
            maps.push(None);
            continue;
        };
        let (pbr, support) = world6::engine_material(m, &mut |t, usage| {
            let id = i32::try_from(t.texture.path_id)?;
            let key = format!("{id}:{usage:?}");
            // Cache the encoded image inside this GLB by both identity and usage.
            Ok(Some(b.image(&key, || {
                let p = pixels(id)?.with_context(|| {
                    format!(
                        "MeshRenderer material {} requires unavailable texture {id}",
                        m.name
                    )
                })?;
                let mut img = ImageSurface {
                    width: p.width,
                    height: p.height,
                    rgba: p.rgba,
                };
                world6::convert_texels(&mut img, usage);
                Ok((crysirror_image::encode_png(&img)?, "image/png"))
            })?))
        })?;
        maps.push(match support {
            ShaderSupport::Skipped => None,
            support => {
                if support == ShaderSupport::Approximated {
                    b.dropped(format!("approximated shader {}", m.shader));
                }
                Some(b.material(&m.name, pbr))
            }
        });
    }
    let mut mesh = Mesh6 {
        name: name.into(),
        ..Mesh6::default()
    };
    mesh.positions = data
        .positions
        .iter()
        .map(|p| geometry.residual.transform_point3(*p).to_array())
        .collect();
    let normal = geometry.residual.inverse().transpose();
    mesh.normals = data
        .normals
        .iter()
        .map(|n| normal.transform_vector3(*n).normalize_or_zero().to_array())
        .collect();
    mesh.uv[0] = data.uv[0].iter().map(|v| [v.x, v.y]).collect();
    let (start, count) = geometry.batch.unwrap_or((0, data.submeshes.len()));
    let end = start
        .checked_add(count)
        .context("static batch range overflow")?;
    let slices = data
        .submeshes
        .get(start..end)
        .context("static batch submesh range exceeds mesh")?;
    for sub in slices {
        if sub.topology == 0 {
            ensure!(
                sub.indices.len().is_multiple_of(3)
                    && sub.indices.iter().all(|i| i
                        .checked_add(sub.base_vertex)
                        .is_some_and(|v| (v as usize) < mesh.positions.len())),
                "mesh {name}: invalid triangle index"
            );
        }
        mesh.submeshes.push(SubMesh6 {
            first_index: u32::try_from(mesh.indices.len())?,
            index_count: u32::try_from(sub.indices.len())?,
            topology: sub.topology,
            base_vertex: sub.base_vertex,
        });
        mesh.indices.extend_from_slice(&sub.indices);
    }
    let index = match &geometry.rig {
        Some(rig) => super::skin::add_mesh(
            &mut b,
            node,
            &mut mesh,
            &maps,
            rig,
            data.skin.as_deref().context("missing mesh skin")?,
            pose.context("missing renderer pose")?,
        )?,
        None => b.mesh6(node, &mesh, 0..mesh.submeshes.len(), &maps)?,
    };
    if index.is_none() {
        return Ok(None);
    }
    Ok(Some(b.finish()?))
}
