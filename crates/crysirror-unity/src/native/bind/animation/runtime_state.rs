// SPDX-License-Identifier: MPL-2.0
//! Animator members outside pose evaluation: root motion, IK goals and
//! look-at state, target matching, recorder playback, the humanoid avatar
//! bone map and state-machine behaviours.
//!
//! Pose sampling here extracts no root motion, so `deltaPosition` and
//! `deltaRotation` are the identity and `rootPosition`/`rootRotation` are the
//! object's own placement. IK goals are retained as the managed API sees them;
//! no IK pass runs, so `IsInIKPass` is false (OnAnimatorIK is not delivered).
use super::*;
use crate::managed;
use crate::native::math::{bool_arg, boolean, f32_arg};
use glam::{Quat, Vec3};

const ANIMATOR: &str = "UnityEngine.Animator";

#[derive(Clone, Default)]
pub(super) struct Extras {
    goal_position: [Vec3; 4],
    goal_rotation: [Quat; 4],
    goal_position_weight: [f32; 4],
    goal_rotation_weight: [f32; 4],
    look_at: Vec3,
    look_at_weights: [f32; 5],
    recording: bool,
    playback: bool,
    playback_time: f32,
    behaviours: Option<Vec<i32>>,
}

fn extras<T>(e: &Engine, id: i32, f: impl FnOnce(&mut Extras) -> T) -> R<T> {
    let mut a = e.animators()?;
    Ok(f(a.extras.entry(id).or_default()))
}

fn goal(v: &Value) -> R<usize> {
    let g = v.as_i32()?;
    usize::try_from(g).ok().filter(|&g| g < 4).ok_or_else(|| host(format!("invalid AvatarIKGoal {g}")))
}

/// Avatar data of the Animator's `m_Avatar`, if it is a humanoid with a
/// complete bone table.
fn avatar(e: &Engine, id: i32) -> R<Option<managed::Fields>> {
    let (file, ptr) = {
        let w = e.world()?;
        let Kind::Component(c) = &w.obj(id)?.kind else { return Err(host("expected Animator component")) };
        let Some(file) = c.file else { return Ok(None) };
        (file, c.fields.pptr("m_Avatar").unwrap_or_default())
    };
    let mut files = e.files()?;
    let Some(src) = resolve(&mut files, file, ptr)? else { return Ok(None) };
    Ok(Some(files.decode(src).map_err(anyhow_err)?))
}

fn ints(v: Option<&managed::Value>) -> Vec<i64> {
    match v {
        Some(managed::Value::Array(items)) => items.iter().map(|i| props::num(Some(i)).unwrap_or(-1.0) as i64).collect(),
        _ => Vec::new(),
    }
}

fn is_human(avatar: &managed::Fields) -> bool {
    !ints(props::field(avatar, "m_Avatar.m_HumanSkeletonIndexArray")).is_empty()
}

/// Avatar-relative transform path of a human bone, through the human
/// skeleton, the avatar skeleton node hash and the TOS path table.
fn bone_path(avatar: &managed::Fields, bone: usize) -> Option<String> {
    let human_index = *ints(props::field(avatar, "m_Avatar.m_Human.data.m_HumanBoneIndex")).get(bone)?;
    let node = *ints(props::field(avatar, "m_Avatar.m_HumanSkeletonIndexArray")).get(usize::try_from(human_index).ok()?)?;
    let hash = *ints(props::field(avatar, "m_Avatar.m_AvatarSkeleton.data.m_ID")).get(usize::try_from(node).ok()?)? as u32;
    let Some(managed::Value::Array(tos)) = props::field(avatar, "m_TOS") else { return None };
    tos.iter().find_map(|pair| match pair {
        managed::Value::Struct(p) => {
            let key = props::num(props::field(p, "first"))? as u32;
            match props::field(p, "second") {
                Some(managed::Value::String(path)) if key == hash => Some(path.clone()),
                _ => None,
            }
        }
        _ => None,
    })
}

/// State-machine behaviours declared by the controller, loaded once per Animator.
fn behaviours(e: &Engine, vm: &mut Runtime, id: i32) -> R<Vec<i32>> {
    if let Some(list) = extras(e, id, |x| x.behaviours.clone())? {
        return Ok(list);
    }
    let mut list = Vec::new();
    if prepare(e, id)? {
        let source = e.animators()?.instances[&id].source;
        let pointers = {
            let mut files = e.files()?;
            let fields = files.decode(source).map_err(anyhow_err)?;
            match props::field(&fields, "m_StateMachineBehaviours") {
                Some(managed::Value::Array(items)) => items.iter().filter_map(|v| match v {
                    managed::Value::PPtr(p) => Some(*p),
                    _ => None,
                }).collect::<Vec<_>>(),
                _ => Vec::new(),
            }
        };
        for p in pointers {
            if let Some(b) = e.world()?.try_id(&crate::native::loader::load_pptr(e, vm, source.file, p)?) {
                list.push(b);
            }
        }
    }
    extras(e, id, |x| x.behaviours = Some(list.clone()))?;
    Ok(list)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    props::table(vm, e, ANIMATOR, &[("applyRootMotion", "m_ApplyRootMotion", props::P::Bool(false))]);
    on(vm, e, ANIMATOR, &["get_hasRootMotion"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, ANIMATOR, &["get_gravityWeight"], 0, false, |_, _, _| Ok(Some(Value::F32(0.0))));
    on(vm, e, ANIMATOR, &["get_logWarnings"], 0, false, |_, _, _| Ok(boolean(true)));
    on(vm, e, ANIMATOR, &["get_isInitialized"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(prepare(e, id)?))
    });
    on(vm, e, ANIMATOR, &["get_isHuman"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(avatar(e, id)?.is_some_and(|f| is_human(&f))))
    });
    for name in ["get_deltaPosition_Injected", "INTERNAL_get_deltaPosition"] {
        on(vm, e, ANIMATOR, &[name], 1, false, |e, vm, a| {
            e.layouts.put_vec3(vm, &a[1], Vec3::ZERO)?;
            Ok(None)
        });
    }
    for name in ["get_deltaRotation_Injected", "INTERNAL_get_deltaRotation"] {
        on(vm, e, ANIMATOR, &[name], 1, false, |e, vm, a| {
            e.layouts.put_quat(vm, &a[1], Quat::IDENTITY)?;
            Ok(None)
        });
    }
    for name in ["get_rootPosition_Injected", "get_pivotPosition_Injected", "INTERNAL_get_pivotPosition"] {
        on(vm, e, ANIMATOR, &[name], 1, false, |e, vm, a| {
            let p = {
                let w = e.world()?;
                let tr = w.transform_of(w.owner(w.id(&a[0])?)?)?;
                w.world_position(tr)?
            };
            e.layouts.put_vec3(vm, &a[1], p)?;
            Ok(None)
        });
    }
    on(vm, e, ANIMATOR, &["get_rootRotation_Injected"], 1, false, |e, vm, a| {
        let q = {
            let w = e.world()?;
            let tr = w.transform_of(w.owner(w.id(&a[0])?)?)?;
            w.world_rotation(tr)?
        };
        e.layouts.put_quat(vm, &a[1], q)?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["GetBoneTransformInternal"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let bone = a[1].as_i32()?;
        let Some(avatar) = avatar(e, id)? else { return Ok(Some(Value::Null)) };
        let Some(path) = usize::try_from(bone).ok().and_then(|b| bone_path(&avatar, b)) else { return Ok(Some(Value::Null)) };
        let w = e.world()?;
        let root = w.transform_of(w.owner(id)?)?;
        let found = if path.is_empty() { Some(root) } else { w.find_child(root, &path) };
        Ok(Some(w.wrapper_opt(found)))
    });

    // ---- IK and look-at goals ----
    on(vm, e, ANIMATOR, &["SetGoalPosition_Injected"], 2, false, |e, vm, a| {
        let (id, g, p) = (e.world()?.id(&a[0])?, goal(&a[1])?, e.layouts.vec3(vm, &a[2])?);
        extras(e, id, |x| x.goal_position[g] = p)
    }.map(|_| None));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_SetIKPositionInternal"], 3, true, |e, vm, a| {
        let (id, g, p) = (e.world()?.id(&a[0])?, goal(&a[1])?, e.layouts.vec3(vm, &a[2])?);
        extras(e, id, |x| x.goal_position[g] = p)
    }.map(|_| None));
    on(vm, e, ANIMATOR, &["SetGoalRotation_Injected"], 2, false, |e, vm, a| {
        let (id, g, q) = (e.world()?.id(&a[0])?, goal(&a[1])?, e.layouts.quat(vm, &a[2])?);
        extras(e, id, |x| x.goal_rotation[g] = q)
    }.map(|_| None));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_SetIKRotationInternal"], 3, true, |e, vm, a| {
        let (id, g, q) = (e.world()?.id(&a[0])?, goal(&a[1])?, e.layouts.quat(vm, &a[2])?);
        extras(e, id, |x| x.goal_rotation[g] = q)
    }.map(|_| None));
    for (names, rotation) in [(&["SetGoalWeightPosition", "SetIKPositionWeightInternal"][..], false), (&["SetGoalWeightRotation", "SetIKRotationWeightInternal"][..], true)] {
        on(vm, e, ANIMATOR, names, 2, false, move |e, _, a| {
            let (id, g, w) = (e.world()?.id(&a[0])?, goal(&a[1])?, f32_arg(&a[2])?.clamp(0.0, 1.0));
            extras(e, id, |x| if rotation { x.goal_rotation_weight[g] = w } else { x.goal_position_weight[g] = w })?;
            Ok(None)
        });
    }
    on(vm, e, ANIMATOR, &["SetLookAtPositionInternal_Injected"], 1, false, |e, vm, a| {
        let (id, p) = (e.world()?.id(&a[0])?, e.layouts.vec3(vm, &a[1])?);
        extras(e, id, |x| x.look_at = p)
    }.map(|_| None));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_SetLookAtPositionInternal"], 2, true, |e, vm, a| {
        let (id, p) = (e.world()?.id(&a[0])?, e.layouts.vec3(vm, &a[1])?);
        extras(e, id, |x| x.look_at = p)
    }.map(|_| None));
    on(vm, e, ANIMATOR, &["SetLookAtWeightInternal"], 5, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let mut w = [0f32; 5];
        for (i, v) in w.iter_mut().enumerate() {
            *v = f32_arg(&a[i + 1])?.clamp(0.0, 1.0);
        }
        extras(e, id, |x| x.look_at_weights = w)?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["IsInIKPass", "CheckIfInIKPassInternal"], 0, false, |_, _, _| Ok(boolean(false)));

    // ---- Target matching: no matching runs, so none is active ----
    on(vm, e, ANIMATOR, &["MatchTarget_Injected"], 6, false, |e, _, _| {
        e.warn("Animator.MatchTarget: target matching is not evaluated");
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["InterruptMatchTarget"], 1, false, |_, _, _| Ok(None));
    on(vm, e, ANIMATOR, &["get_isMatchingTarget"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, ANIMATOR, &["IsParameterControlledByCurveString"], 1, false, |_, _, _| Ok(boolean(false)));

    // ---- Recorder: modes and time; recorded frames are not replayed ----
    on(vm, e, ANIMATOR, &["StartRecording"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        extras(e, id, |x| { x.recording = true; x.playback = false; })?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["StopRecording"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        extras(e, id, |x| x.recording = false)?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["StartPlayback"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        extras(e, id, |x| { x.playback = true; x.recording = false; x.playback_time = 0.0; })?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["StopPlayback"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        extras(e, id, |x| x.playback = false)?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["get_playbackTime"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(extras(e, id, |x| if x.playback { x.playback_time } else { -1.0 })?)))
    });
    on(vm, e, ANIMATOR, &["set_playbackTime"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let t = f32_arg(&a[1])?;
        extras(e, id, |x| x.playback_time = t)?;
        Ok(None)
    });

    // ---- State-machine behaviours ----
    on(vm, e, ANIMATOR, &["GetBehaviour"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let want = vm.type_of_object(&a[1])?.ok_or_else(|| host("GetBehaviour requires a type"))?;
        for b in behaviours(e, vm, id)? {
            let (wrapper, ty) = { let w = e.world()?; let o = w.obj(b)?; (o.wrapper.object(), o.ty.clone()) };
            if crate::player_resources::derives(vm, &ty, &want).map_err(anyhow_err)? {
                return Ok(Some(Value::Object(wrapper)));
            }
        }
        Ok(Some(Value::Null))
    });
    on(vm, e, ANIMATOR, &["InternalGetBehaviours"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let want = vm.type_of_object(&a[1])?.ok_or_else(|| host("GetBehaviours requires a type"))?;
        let mut found = Vec::new();
        for b in behaviours(e, vm, id)? {
            let (wrapper, ty) = { let w = e.world()?; let o = w.obj(b)?; (o.wrapper.object(), o.ty.clone()) };
            if crate::player_resources::derives(vm, &ty, &want).map_err(anyhow_err)? {
                found.push(Value::Object(wrapper));
            }
        }
        let element = e.managed_type(vm, "UnityEngine.ScriptableObject")?;
        Ok(Some(Value::Object(vm.new_array(element, found)?)))
    });
    let _ = bool_arg;
}
