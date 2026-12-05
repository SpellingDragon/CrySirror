// SPDX-License-Identifier: MPL-2.0
//! AnimationClip time bounds and the original controller's ordered clip table.
use super::{on, props};
use crate::managed::{Fields, Value as Field};
use crate::native::{R, Shared, host, loader};
use crysirror_dotnet::clr::{Runtime, Value};

pub(super) fn time_bounds(f: &Fields) -> R<(f32, f32)> {
    if !f.bool("m_Legacy").unwrap_or(false)
        && let Some(m) = f.fields("m_MuscleClip")
        && let (Some(start), Some(end)) = (m.float("m_StartTime"), m.float("m_StopTime"))
    {
        return Ok((start as f32, end as f32));
    }
    // Legacy float/vector/quaternion curves carry their times in individual
    // keyframes; object reference keyframes carry time directly on each key.
    if f.array("m_CompressedRotationCurves")
        .is_some_and(|a| !a.is_empty())
    {
        return Err(host("compressed legacy rotation key times are unsupported"));
    }
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for k in [
        "m_RotationCurves",
        "m_EulerCurves",
        "m_PositionCurves",
        "m_ScaleCurves",
        "m_FloatCurves",
        "m_PPtrCurves",
    ] {
        for curve in f.array(k).unwrap_or_default() {
            let Field::Struct(curve) = curve else {
                continue;
            };
            let keys = curve
                .fields("curve")
                .and_then(|v| v.array("m_Curve"))
                .or_else(|| curve.array("curve"));
            for key in keys.unwrap_or_default() {
                if let Field::Struct(key) = key
                    && let Some(time) = key.float("time")
                {
                    lo = lo.min(time as f32);
                    hi = hi.max(time as f32);
                }
            }
        }
    }
    Ok(if lo > hi { (0., 0.) } else { (lo, hi) })
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const CLIP: &str = "UnityEngine.AnimationClip";
    props::table(
        vm,
        e,
        CLIP,
        &[
            ("frameRate", "m_SampleRate", props::P::Float(60.)),
            ("wrapMode", "m_WrapMode", props::P::Int(0)),
        ],
    );
    for name in ["get_length", "get_startTime", "get_stopTime"] {
        on(vm, e, CLIP, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let (fields, _) = props::component_fields(e, id)?;
            let (start, stop) = time_bounds(&fields)?;
            Ok(Some(Value::F32(match name {
                "get_startTime" => start,
                "get_stopTime" => stop,
                _ => (stop - start).max(0.),
            })))
        });
    }
    for owner in [CLIP, "UnityEngine.Motion"] {
        on(vm, e, owner, &["get_legacy"], 0, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(i32::from(
                props::get_num(e, id, "m_Legacy", 0.)? != 0.,
            ))))
        });
    }
    on(
        vm,
        e,
        "UnityEngine.RuntimeAnimatorController",
        &["get_animationClips"],
        0,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            if e.world()?.obj(id)?.class == 221 {
                let key = super::overrides::Asset::id(e, id)?;
                let mut clips = Vec::new();
                for clip in super::overrides::animation_clips(e, key)? {
                    clips.push(clip.wrapper(e, vm)?);
                }
                let ty = e.managed_type(vm, CLIP)?;
                return Ok(Some(Value::Object(vm.new_array(ty, clips)?)));
            }
            let (f, file) = props::component_fields(e, id)?;
            let slots = f
                .array("m_AnimationClips")
                .ok_or_else(|| host("RuntimeAnimatorController has no clip table"))?;
            let file =
                file.ok_or_else(|| host("RuntimeAnimatorController has no serialized file"))?;
            let mut clips = Vec::with_capacity(slots.len());
            for slot in slots {
                let Field::PPtr(p) = slot else {
                    return Err(host("invalid AnimatorController clip reference"));
                };
                clips.push(loader::load_pptr(e, vm, file, *p)?);
            }
            let ty = e.managed_type(vm, CLIP)?;
            Ok(Some(Value::Object(vm.new_array(ty, clips)?)))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_clip_takes_extent_of_every_curve() {
        let curve = |times: [f64; 2]| {
            Field::Struct(Fields(vec![(
                "curve".into(),
                Field::Struct(Fields(vec![(
                    "m_Curve".into(),
                    Field::Array(
                        times
                            .into_iter()
                            .map(|t| Field::Struct(Fields(vec![("time".into(), Field::Float(t))])))
                            .collect(),
                    ),
                )])),
            )]))
        };
        let f = Fields(vec![
            ("m_Legacy".into(), Field::Bool(true)),
            (
                "m_RotationCurves".into(),
                Field::Array(vec![curve([1., 2.])]),
            ),
            ("m_FloatCurves".into(), Field::Array(vec![curve([-1., 3.])])),
        ]);
        assert_eq!(time_bounds(&f).unwrap(), (-1., 3.));
    }
}
