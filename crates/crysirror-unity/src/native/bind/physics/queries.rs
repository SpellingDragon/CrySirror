// SPDX-License-Identifier: MPL-2.0
use super::*;

#[derive(Clone, Copy)]
enum Output {
    Test,
    First,
    All,
    Buffer,
}

fn scene_args<'a>(a: &'a [Value], vm: &Runtime, has_scene: bool) -> R<&'a [Value]> {
    if !has_scene {
        return Ok(a);
    }
    let id = member(vm, &a[0], "m_Handle")?.as_i32()?;
    if id != 0 {
        return Err(host(format!("Unity local physics scene {id} unavailable")));
    }
    Ok(&a[1..])
}

#[derive(Clone, Copy)]
enum Abi {
    Legacy,
    Ray,
    Scene,
}
impl Abi {
    fn arity(self, count: usize) -> usize {
        count + usize::from(matches!(self, Self::Scene))
    }
}

fn bind_ray(vm: &mut Runtime, e: &Shared, owner: &str, name: &str, abi: Abi, output: Output) {
    let legacy = matches!(abi, Abi::Legacy);
    let arity = abi.arity(
        4 + usize::from(legacy) + usize::from(matches!(output, Output::First | Output::Buffer)),
    );
    on(vm, e, owner, &[name], arity, true, move |e, vm, params| {
        let a = scene_args(params, vm, matches!(abi, Abi::Scene))?;
        let (origin, direction) = if legacy {
            (e.layouts.vec3(vm, &a[0])?, e.layouts.vec3(vm, &a[1])?)
        } else {
            ray(e, vm, &a[0])?
        };
        let args = &a[1 + usize::from(legacy)..a.len() - 2];
        let (distance, out) = match output {
            Output::First if !legacy => (&args[0], args.get(1)),
            Output::Buffer | Output::First => (&args[1], args.first()),
            _ => (&args[0], None),
        };
        let distance = f32_arg(distance)?;
        let mask = a[a.len() - 2].as_i32()?;
        let include = triggers(e, vm, &a[a.len() - 1])?;
        let backfaces = auto::physics_flag(e, vm, "m_QueriesHitBackfaces", false)?;
        let mut hits = Vec::new();
        for id in geometry::eligible(e, mask, include)? {
            if let Some(hit) = geometry::placed(e, vm, id)?
                .and_then(|s| s.ray_from_outside(origin, direction, distance, backfaces))
            {
                if matches!(output, Output::Test) {
                    return Ok(boolean(true));
                }
                hits.push((id, hit));
            }
        }
        return_hits(e, vm, output, &hits, out)
    });
}

fn return_hits(
    e: &Engine,
    vm: &mut Runtime,
    output: Output,
    hits: &[(i32, SurfaceHit)],
    out: Option<&Value>,
) -> R<Option<Value>> {
    match output {
        Output::Test => Ok(boolean(false)),
        Output::First => {
            let first = hits
                .iter()
                .min_by(|a, b| a.1.distance.total_cmp(&b.1.distance));
            let value = hit_value(e, vm, first.map(|(id, h)| (*id, h)))?;
            put(
                vm,
                out.ok_or_else(|| host("missing raycast destination"))?,
                value,
            )?;
            Ok(boolean(first.is_some()))
        }
        Output::All | Output::Buffer => {
            let values = hits
                .iter()
                .map(|(id, h)| hit_value(e, vm, Some((*id, h))))
                .collect::<R<Vec<_>>>()?;
            results(e, vm, HIT, values, out)
        }
    }
}
#[derive(Clone, Copy)]
enum Volume {
    Sphere,
    Capsule,
    Box,
}
fn overlap(
    vm: &mut Runtime,
    e: &Shared,
    owner: &str,
    name: &str,
    shape: Volume,
    with_scene: bool,
    buffer: bool,
) {
    let size = match shape {
        Volume::Sphere => 2,
        Volume::Capsule | Volume::Box => 3,
    };
    on(
        vm,
        e,
        owner,
        &[name],
        size + 2 + usize::from(with_scene) + usize::from(buffer),
        true,
        move |e, vm, params| {
            let a = scene_args(params, vm, with_scene)?;
            let center = e.layouts.vec3(vm, &a[0])?;
            let query = match shape {
                Volume::Sphere => ShapeQuery::new(
                    &Shape::Ball {
                        radius: f32_arg(&a[1])?,
                    },
                    Pose::at(center),
                )
                .map_err(anyhow_err)?,
                Volume::Capsule => {
                    geometry::capsule(center, e.layouts.vec3(vm, &a[1])?, f32_arg(&a[2])?)?
                }
                Volume::Box => ShapeQuery::new(
                    &Shape::Cuboid {
                        half_extents: e.layouts.vec3(vm, &a[1])?,
                    },
                    Pose {
                        translation: center,
                        rotation: e.layouts.quat(vm, &a[2 + usize::from(buffer)])?,
                    },
                )
                .map_err(anyhow_err)?,
            };
            let mask = a[a.len() - 2].as_i32()?;
            let include = triggers(e, vm, &a[a.len() - 1])?;
            let mut values = Vec::new();
            for id in geometry::eligible(e, mask, include)? {
                if let Some(target) = geometry::placed(e, vm, id)? {
                    if query.intersects(&target).map_err(anyhow_err)? {
                        values.push(e.world()?.wrapper_opt(Some(id)))
                    }
                }
            }
            let out = buffer.then(|| {
                &a[if matches!(shape, Volume::Box) {
                    2
                } else {
                    size
                }]
            });
            results(e, vm, COL, values, out)
        },
    );
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (o, name, abi, output) in [
        (
            PHYS,
            "INTERNAL_CALL_Internal_RaycastTest",
            Abi::Legacy,
            Output::Test,
        ),
        (
            PHYS,
            "INTERNAL_CALL_Internal_Raycast",
            Abi::Legacy,
            Output::First,
        ),
        (PHYS, "INTERNAL_CALL_RaycastAll", Abi::Legacy, Output::All),
        (
            PHYS,
            "INTERNAL_CALL_RaycastNonAlloc",
            Abi::Legacy,
            Output::Buffer,
        ),
        (PHYS, "Query_RaycastTest_Injected", Abi::Ray, Output::Test),
        (PHYS, "Internal_Raycast_Injected", Abi::Ray, Output::First),
        (PHYS, "Internal_RaycastAll_Injected", Abi::Ray, Output::All),
        (
            PHYS,
            "Internal_RaycastNonAlloc_Injected",
            Abi::Ray,
            Output::Buffer,
        ),
        (
            SCENE,
            "Internal_RaycastTest_Injected",
            Abi::Scene,
            Output::Test,
        ),
        (
            SCENE,
            "Internal_Raycast_Injected",
            Abi::Scene,
            Output::First,
        ),
        (
            PHYS,
            "Internal_RaycastAll_Injected",
            Abi::Scene,
            Output::All,
        ),
        (
            SCENE,
            "Internal_RaycastNonAlloc_Injected",
            Abi::Scene,
            Output::Buffer,
        ),
    ] {
        bind_ray(vm, e, o, name, abi, output);
    }
    bind_sweeps(vm, e);
    for (base, shape) in [
        ("OverlapSphere", Volume::Sphere),
        ("OverlapCapsule", Volume::Capsule),
        ("OverlapBox", Volume::Box),
    ] {
        for buffer in [false, true] {
            let method = format!("{base}{}", if buffer { "NonAlloc" } else { "" });
            overlap(
                vm,
                e,
                PHYS,
                &format!("INTERNAL_CALL_{method}"),
                shape,
                false,
                buffer,
            );
            overlap(
                vm,
                e,
                PHYS,
                &format!("{method}_Injected"),
                shape,
                false,
                buffer,
            );
            overlap(
                vm,
                e,
                if buffer { SCENE } else { PHYS },
                &format!("{method}_Internal_Injected"),
                shape,
                true,
                buffer,
            );
        }
    }
}

fn sweep(
    vm: &mut Runtime,
    e: &Shared,
    owner: &str,
    name: &str,
    abi: Abi,
    volume: Volume,
    output: Output,
) {
    let sphere = matches!(volume, Volume::Sphere);
    let arity = abi.arity(7 - usize::from(sphere) + usize::from(!matches!(output, Output::All)));
    on(vm, e, owner, &[name], arity, true, move |e, vm, params| {
        let a = scene_args(params, vm, matches!(abi, Abi::Scene))?;
        let buffer = matches!(output, Output::Buffer);
        let first = matches!(output, Output::First);
        let legacy = matches!(abi, Abi::Legacy);
        let center = e.layouts.vec3(vm, &a[0])?;
        let (query, direction) = match volume {
            Volume::Sphere => (
                ShapeQuery::new(
                    &Shape::Ball {
                        radius: f32_arg(&a[1])?,
                    },
                    Pose::at(center),
                )
                .map_err(anyhow_err)?,
                e.layouts.vec3(vm, &a[2])?,
            ),
            Volume::Capsule => (
                geometry::capsule(center, e.layouts.vec3(vm, &a[1])?, f32_arg(&a[2])?)?,
                e.layouts.vec3(vm, &a[3])?,
            ),
            Volume::Box => {
                let (orientation, direction) = if legacy && first {
                    (2, 3)
                } else {
                    (3 + usize::from(buffer), 2)
                };
                (
                    ShapeQuery::new(
                        &Shape::Cuboid {
                            half_extents: e.layouts.vec3(vm, &a[1])?,
                        },
                        Pose {
                            translation: center,
                            rotation: e.layouts.quat(vm, &a[orientation])?,
                        },
                    )
                    .map_err(anyhow_err)?,
                    e.layouts.vec3(vm, &a[direction])?,
                )
            }
        };
        let max_index = a.len() - 3 - usize::from(first && !legacy);
        let max = f32_arg(&a[max_index])?;
        let mask = a[a.len() - 2].as_i32()?;
        let triggers = triggers(e, vm, &a[a.len() - 1])?;
        let out = match output {
            Output::First => Some(&a[if legacy { max_index - 1 } else { max_index + 1 }]),
            Output::Buffer => Some(
                &a[if matches!(volume, Volume::Box) {
                    3
                } else {
                    max_index - 1
                }],
            ),
            _ => None,
        };
        let mut hits = Vec::new();
        if max >= 0.0 && direction.try_normalize().is_some() {
            for id in geometry::eligible(e, mask, triggers)? {
                if let Some(target) = geometry::placed(e, vm, id)?
                    && let Some(hit) = query.sweep(direction, max, &target).map_err(anyhow_err)?
                {
                    hits.push((id, hit));
                }
            }
        }
        return_hits(e, vm, output, &hits, out)
    })
}

fn bind_sweeps(vm: &mut Runtime, e: &Shared) {
    for (stem, shape) in [
        ("SphereCast", Volume::Sphere),
        ("CapsuleCast", Volume::Capsule),
        ("BoxCast", Volume::Box),
    ] {
        let regular_all = if matches!(shape, Volume::Box) {
            "Internal"
        } else {
            "Query"
        };
        for (output, legacy, current) in [
            (
                Output::First,
                format!("INTERNAL_CALL_Internal_{stem}"),
                format!("Query_{stem}_Injected"),
            ),
            (
                Output::Buffer,
                format!("INTERNAL_CALL_{stem}NonAlloc"),
                format!("Internal_{stem}NonAlloc_Injected"),
            ),
            (
                Output::All,
                format!("INTERNAL_CALL_{stem}All"),
                format!("{regular_all}_{stem}All_Injected"),
            ),
        ] {
            sweep(vm, e, PHYS, &legacy, Abi::Legacy, shape, output);
            sweep(vm, e, PHYS, &current, Abi::Ray, shape, output);
            sweep(
                vm,
                e,
                if matches!(output, Output::All) {
                    PHYS
                } else {
                    SCENE
                },
                &current,
                Abi::Scene,
                shape,
                output,
            );
        }
    }
}
