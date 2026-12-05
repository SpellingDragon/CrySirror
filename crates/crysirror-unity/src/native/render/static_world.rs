// SPDX-License-Identifier: MPL-2.0
//! Translate scene MeshFilter/MeshRenderer pairs to retained, depth-tested
//! World entities. A WorldView layer places the selected camera between its
//! clear and subsequent camera/UI draws.
mod model;
mod skin;
pub(crate) use skin::bake_mesh;
#[cfg(test)]
mod tests;

use super::super::{
    Engine,
    bind::{camera, material, mesh, props, renderer},
    loader::ASSET_SCENE,
    world::Kind,
};
use crate::{gltf, world6::UnityMaterial};
use anyhow::{Context, Result};
use crysirror_core::{path::VfsPath, service::HostServices, state::ClientId};
use crysirror_dotnet::clr::Runtime;
use crysirror_scene::{components::AnimationState, model::Camera, world::Transform};
use glam::{EulerRot, Mat4, Vec2, Vec3};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq)]
struct Geometry {
    mesh: i32,
    revision: u64,
    batch: Option<(usize, usize)>,
    materials: Vec<Option<UnityMaterial>>,
    rig: Option<skin::Rig>,
    textures: Vec<(i32, Option<u64>)>,
    // Nonuniformly scaled, rotated ancestors can introduce shear which
    // World TRS cannot express. Bake only the residual into local vertices.
    residual: Mat4,
}

#[derive(Clone)]
struct Retained {
    geometry: Geometry,
    transform: Transform,
    asset: Option<VfsPath>,
    animation: Option<AnimationState>,
}

#[derive(Default)]
pub(crate) struct Presentation {
    retained: BTreeMap<i32, Retained>,
    camera: Option<Camera>,
    environment: Option<Value>,
    warnings: BTreeSet<String>,
}

pub(crate) struct ViewLayer {
    pub order: usize,
    pub camera: i32,
    pub rect: [f32; 4],
    pub renderers: usize,
    pub skins: usize,
}

fn x_mirror(v: Vec3) -> [f32; 3] {
    gltf::mirror_point(v.to_array())
}

fn camera_data(view: &camera::View) -> Option<Camera> {
    let p = view.projection;
    // Perspective and orthographic projections in the adapter are OpenGL
    // style. Reject off-axis/oblique custom matrices until World can carry them.
    let ortho = p.w_axis.w == 1.0;
    if p.x_axis.x <= 0.
        || p.y_axis.y <= 0.
        || p.x_axis.y != 0.
        || p.x_axis.z != 0.
        || p.x_axis.w != 0.
        || p.y_axis.x != 0.
        || p.y_axis.z != 0.
        || p.y_axis.w != 0.
        || p.z_axis.x != 0.
        || p.z_axis.y != 0.
        || (!ortho
            && (p.z_axis.w != -1. || p.w_axis.w != 0. || p.w_axis.x != 0. || p.w_axis.y != 0.))
        || (ortho && p.z_axis.w != 0.)
    {
        return None;
    }
    let (near, far, orthographic) = if ortho {
        (
            (p.w_axis.z + 1.) / p.z_axis.z,
            (p.w_axis.z - 1.) / p.z_axis.z,
            Some([
                (-1. - p.w_axis.x) / p.x_axis.x,
                (1. - p.w_axis.x) / p.x_axis.x,
                (1. - p.w_axis.y) / p.y_axis.y,
                (-1. - p.w_axis.y) / p.y_axis.y,
            ]),
        )
    } else {
        (
            p.w_axis.z / (p.z_axis.z - 1.),
            p.w_axis.z / (p.z_axis.z + 1.),
            None,
        )
    };
    let inverse = view.world_to_camera.inverse();
    let pos = inverse.transform_point3(Vec3::ZERO);
    Some(Camera {
        eye: x_mirror(pos),
        target: x_mirror(inverse.transform_point3(Vec3::NEG_Z)),
        up: x_mirror(inverse.transform_vector3(Vec3::Y).normalize()),
        fov_y_degrees: if ortho {
            60.
        } else {
            (2. * (1. / p.y_axis.y).atan()).to_degrees()
        },
        near,
        far,
        orthographic,
    })
}

fn split_transform(matrix: Mat4) -> Option<(Transform, Mat4)> {
    if !matrix.is_finite() || matrix.determinant().abs() < 1e-12 {
        return None;
    }
    let m = Mat4::from_cols_array(&gltf::mirror_matrix(matrix.to_cols_array()));
    let (scale, rotation, pos) = m.to_scale_rotation_translation();
    let (x, y, z) = rotation.normalize().to_euler(EulerRot::XYZ);
    let t = Transform {
        translation: pos.to_array(),
        rotation_degrees: [x, y, z].map(f32::to_degrees),
        scale: scale.to_array(),
    };
    let residual = t.matrix().inverse() * m;
    let residual = if residual.abs_diff_eq(Mat4::IDENTITY, 1e-5) {
        Mat4::IDENTITY
    } else {
        Mat4::from_cols_array(&gltf::mirror_matrix(residual.to_cols_array()))
    };
    Some((t, residual))
}

pub(super) fn mask_value(f: &crate::managed::Fields, name: &str) -> u32 {
    f.fields(name)
        .and_then(|s| s.int("m_Bits"))
        .or_else(|| f.int(name))
        .unwrap_or(-1) as u32
}

pub(super) fn layer_matches(mask: u32, layer: i32) -> bool {
    u32::try_from(layer)
        .ok()
        .and_then(|l| 1u32.checked_shl(l))
        .is_some_and(|b| b & mask != 0)
}

/// Scene directional light and ambient settings used by the PBR world.
fn environment(e: &Engine) -> Result<Value> {
    let w = e.world()?;
    let mut strongest = 0.;
    let mut sun = Value::Null;
    for &id in &w.order {
        let Some(o) = w.objects.get(&id) else {
            continue;
        };
        let Kind::Component(c) = &o.kind else {
            continue;
        };
        if o.class != 108
            || !c.enabled
            || !w.active_in_hierarchy(c.go)
            || w.go(c.go)?.scene == ASSET_SCENE
            || c.fields.int("m_Type") != Some(1)
        {
            continue;
        }
        let intensity = c.fields.float("m_Intensity").unwrap_or(1.) as f32;
        if intensity <= strongest {
            continue;
        }
        let color = props::floats(c.fields.get("m_Color"), 3).unwrap_or_else(|| vec![1.; 3]);
        let dir = w.world_rotation(w.transform_of(c.go)?)? * Vec3::Z;
        let shadows = c.fields.fields("m_Shadows");
        sun = json!({"direction":x_mirror(dir),"color":[color[0],color[1],color[2]],"intensity":intensity,
            "shadows":shadows.is_some_and(|s|s.int("m_Type").unwrap_or(0)!=0),
            "shadow_strength":shadows.and_then(|s|s.float("m_Strength")).unwrap_or(1.).clamp(0.,1.)});
        strongest = intensity;
    }
    drop(w);
    let (settings, source) =
        crate::native::bind::auto::static_fields(e, "UnityEngine.RenderSettings")?;
    let ambient =
        source.map(|_| crate::world6::RenderSettings6::decode(&settings).ambient_linear());
    Ok(
        json!({"sun":sun,"ambient":ambient,"show_sky":false,"bloom":0.0,"tonemap":"none","temporal_aa":false,"ambient_occlusion":0.0}),
    )
}

pub(super) fn candidates(e: &Engine) -> Result<Vec<(i32, i32)>> {
    let w = e.world()?;
    let mut out = Vec::new();
    for &id in &w.order {
        let Some(o) = w.objects.get(&id) else {
            continue;
        };
        let Kind::Component(c) = &o.kind else {
            continue;
        };
        if !matches!(o.class, 23 | renderer::CLASS_SKINNED_MESH_RENDERER)
            || !c.fields.bool("m_Enabled").unwrap_or(c.enabled)
            || !w.active_in_hierarchy(c.go)
            || c.fields.bool("m_ForceRenderingOff") == Some(true)
        {
            continue;
        }
        let go = w.go(c.go)?;
        if go.scene != ASSET_SCENE {
            out.push((id, go.layer));
        }
    }
    Ok(out)
}

fn texture_revisions(
    e: &Engine,
    materials: &[Option<UnityMaterial>],
) -> Result<Vec<(i32, Option<u64>)>> {
    let gfx = e.gfx()?;
    let ids = materials
        .iter()
        .flatten()
        .flat_map(|m| m.textures.values().map(|t| t.texture.path_id as i32))
        .collect::<BTreeSet<_>>();
    Ok(ids
        .into_iter()
        .map(|id| (id, gfx.textures.get(&id).map(|p| p.revision)))
        .collect())
}

impl Presentation {
    fn warn_once(&mut self, e: &Engine, message: String) {
        if self.warnings.len() < 1024 && self.warnings.insert(message.clone()) {
            e.warn(message);
        }
    }

    pub fn sync(
        &mut self,
        e: &Engine,
        vm: &mut Runtime,
        host: &mut dyn HostServices,
        client: ClientId,
        screen: Vec2,
    ) -> Result<Option<ViewLayer>> {
        let renderers = candidates(e)?;
        let mut chosen = None;
        if !renderers.is_empty() {
            for (order, cam) in camera::cameras(e)?.into_iter().enumerate().rev() {
                let (f, _) = props::component_fields(e, cam)?;
                let mask = mask_value(&f, "m_CullingMask");
                if !renderers
                    .iter()
                    .any(|&(_, layer)| layer_matches(mask, layer))
                    || !super::screen_camera(&f)
                {
                    continue;
                }
                let view = camera::view(e, cam)?;
                let [x, y, width, height] = view.pixel;
                if !(width > 0. && height > 0.) {
                    continue;
                }
                if let Some(camera) = camera_data(&view) {
                    chosen = Some((
                        camera,
                        mask,
                        ViewLayer {
                            order,
                            camera: cam,
                            rect: [x, screen.y - y - height, width, height],
                            renderers: 0,
                            skins: 0,
                        },
                    ));
                    break;
                }
            }
        }
        let mut uploads = Vec::new();
        let mut released = Vec::new();
        let mut next = BTreeMap::new();
        let mut ops = Vec::new();
        let mut env = None;
        let prepared: Result<()> = (|| {
            if let Some((camera, mask, view)) = &mut chosen {
                for (id, layer) in renderers {
                    if !layer_matches(*mask, layer) {
                        continue;
                    }
                    let Some(mid) = renderer::renderer_mesh(e, vm, id)? else {
                        continue;
                    };
                    let (fields, file) = props::component_fields(e, id)?;
                    let batch = fields.fields("m_StaticBatchInfo").and_then(|s| {
                        let n = usize::try_from(s.int("subMeshCount")?).ok()?;
                        (n > 0).then_some((usize::try_from(s.int("firstSubMesh")?).ok()?, n))
                    });
                    let (mut matrix, name, skinned) = {
                        let w = e.world()?;
                        let go = w.owner(id)?;
                        let m = if batch.is_some() {
                            Mat4::IDENTITY
                        } else {
                            w.world_matrix(w.transform_of(go)?)?
                        };
                        (
                            m,
                            super::super::world::entity_label(&w.obj(go)?.name, id),
                            w.obj(id)?.class == renderer::CLASS_SKINNED_MESH_RENDERER,
                        )
                    };
                    let revision = e.gfx()?.meshes.get(&mid).map(|m| m.revision);
                    let revision = match revision {
                        Some(v) => v,
                        None => {
                            mesh::mesh(e, mid)?;
                            e.gfx()?
                                .meshes
                                .get(&mid)
                                .context("decoded mesh absent")?
                                .revision
                        }
                    };
                    let (rig, animation) = if skinned {
                        let skin_data = e.gfx()?.meshes.get(&mid).and_then(|m| m.skin.clone());
                        let Some(s) = skin_data else {
                            self.warn_once(e,format!("SkinnedMeshRenderer {id} {name}: mesh {mid} has no skin channels or blend shapes"));
                            continue;
                        };
                        let (rig, animation) = match skin::capture(e, vm, &fields, file, &s) {
                            Ok(r) => r,
                            Err(err) => {
                                self.warn_once(
                                    e,
                                    format!("SkinnedMeshRenderer {id} {name}: {err:#}"),
                                );
                                continue;
                            }
                        };
                        if !rig.bones.is_empty() {
                            matrix = Mat4::IDENTITY;
                        }
                        (Some(rig), Some(animation))
                    } else {
                        (None, None)
                    };
                    let Some((transform, residual)) = split_transform(matrix) else {
                        continue;
                    };
                    let materials = model::materials(e, vm, id)?;
                    let textures = texture_revisions(e, &materials)?;
                    let mut geom = Geometry {
                        mesh: mid,
                        revision,
                        batch,
                        materials,
                        rig,
                        textures,
                        residual,
                    };
                    let prev = self.retained.get(&id);
                    let changed = prev.is_none_or(|p| p.geometry != geom);
                    let asset = if changed {
                        let decoded = mesh::mesh(e, mid)?;
                        let glb =
                            match model::build(&name, &decoded, &geom, animation.as_ref(), |tex| {
                                Ok(material::pixels(e, tex)?)
                            }) {
                                Ok(glb) => glb,
                                Err(err) => {
                                    e.warn(format!("renderer {id} {name}: {err:#}"));
                                    None
                                }
                            };
                        geom.textures = texture_revisions(e, &geom.materials)?;
                        match glb {
                            Some(b) => {
                                let asset = host.upload_model(client, id as u32, &b)?;
                                uploads.push(asset.clone());
                                Some(asset)
                            }
                            None => None,
                        }
                    } else {
                        prev.and_then(|p| p.asset.clone())
                    };
                    if let Some(asset) = &asset {
                        view.renderers += 1;
                        view.skins += usize::from(skinned);
                        if prev.and_then(|p| p.asset.as_ref()) != Some(asset) {
                            if prev.is_some_and(|p| p.asset.is_some()) {
                                ops.push(json!({"op":"despawn","id":id as u32}));
                            }
                            ops.push(json!({"op":"spawn","entity":{"id":id as u32,"name":name,"geometry":{"kind":"scene","asset":asset.relative()},"transform":transform,"animation":animation}}));
                        } else {
                            if prev.is_some_and(|p| p.transform != transform) {
                                ops.push(
                                json!({"op":"set_transform","id":id as u32,"transform":transform}),
                            );
                            }
                            if prev.is_some_and(|p| p.animation != animation) {
                                ops.push(json!({"op":"set_animation","id":id as u32,"animation":animation}));
                            }
                        }
                    } else if prev.is_some_and(|p| p.asset.is_some()) {
                        ops.push(json!({"op":"despawn","id":id as u32}));
                    }
                    next.insert(
                        id,
                        Retained {
                            geometry: geom,
                            transform,
                            asset,
                            animation,
                        },
                    );
                }
                if view.renderers > 0 {
                    if self.camera.as_ref() != Some(camera) {
                        ops.push(json!({"op":"set_camera","camera":camera}));
                    }
                    let new = environment(e)?;
                    if self.environment.as_ref() != Some(&new) {
                        ops.push(json!({"op":"set_environment","environment":new}));
                    }
                    env = Some(new);
                }
            }
            for (&id, r) in &self.retained {
                if let Some(asset) = &r.asset {
                    if !next.contains_key(&id) {
                        ops.push(json!({"op":"despawn","id":id as u32}));
                    }
                    if next.get(&id).and_then(|n| n.asset.as_ref()) != Some(asset) {
                        released.push(asset.clone());
                    }
                }
            }
            if !ops.is_empty() {
                host.submit_engine(client, 1, &serde_json::to_vec(&json!({"world":ops}))?)?;
            }
            Ok(())
        })();
        if let Err(err) = prepared {
            for p in uploads {
                if !self.retained.values().any(|r| r.asset.as_ref() == Some(&p)) {
                    host.release_model(client, &p)?;
                }
            }
            return Err(err);
        }
        self.retained = next;
        self.environment = env;
        let visible = chosen.filter(|(_, _, v)| v.renderers > 0);
        self.camera = visible.as_ref().map(|(c, _, _)| c.clone());
        for p in released {
            host.release_model(client, &p)?;
        }
        Ok(visible.map(|(_, _, v)| v))
    }
}
