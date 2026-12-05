// SPDX-License-Identifier: MPL-2.0
use super::*;
use crysirror_dotnet::clr::Value;
use std::path::PathBuf;

#[path = "bind/nav_settings/installed.rs"]
mod installed_baked_nav;
pub(super) fn boot(profile: &str) -> Result<(Live, PathBuf)> {
    let data = PathBuf::from(std::env::var_os("UNITY_MONO_DATA").context("UNITY_MONO_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs =
        crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", profile)?;
    let dir = data
        .file_name()
        .and_then(|s| s.to_str())
        .context("data directory")?;
    let live = Live::start(
        prepare(
            Config {
                data_dir: dir.to_owned(),
                backend: Backend::Mono,
                canvas: None,
            },
            vfs.storage(client)?,
            Cancellation::default(),
        )?,
        0,
    )?;
    Ok((live, data))
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE point to an installed player and isolated storage"]
fn installed_nav_and_quality_settings_match_project() -> Result<()> {
    let (live, _) = boot("settings")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let nav = e.managed_type(&vm, "UnityEngine.AI.NavMesh")?;
    let manager = |class: i32| -> Result<crate::managed::Fields> {
        let files = e.files()?;
        let (idx, f) = files
            .files
            .iter()
            .enumerate()
            .find(|(_, f)| f.name == "globalgamemanagers")
            .context("global managers")?;
        let obj = f
            .file
            .objects
            .iter()
            .find(|o| o.class_id == class)
            .context("manager class")?;
        files.decode(crate::native::assets::Source {
            file: idx,
            path_id: obj.path_id,
        })
    };
    let fields = manager(126)?;
    let agents = fields.array("m_Settings").context("agent table")?;
    let names = fields.array("m_SettingNames").context("agent names")?;
    let count = vm.invoke_static(
        nav.assembly,
        "UnityEngine.AI.NavMesh",
        "GetSettingsCount",
        &[],
    )?;
    ensure!(
        count == Some(Value::I32(agents.len() as i32)) && !agents.is_empty(),
        "wrong agent count"
    );
    for (i, _) in agents.iter().enumerate() {
        let crate::managed::Value::Struct(orig) = &agents[i] else {
            anyhow::bail!("bad agent")
        };
        let id = orig.int("agentTypeID").context("agent ID")? as i32;
        let named = vm
            .invoke_static(
                nav.assembly,
                "UnityEngine.AI.NavMesh",
                "GetSettingsNameFromID",
                &[Value::I32(id)],
            )?
            .context("null agent name")?;
        ensure!(names[i] == crate::managed::Value::String(crate::native::text(&mut vm, &named)?));
        for (method, idx) in [("GetSettingsByIndex", i as i32), ("GetSettingsByID", id)] {
            let Some(Value::Struct(s)) = vm.invoke_static(
                nav.assembly,
                "UnityEngine.AI.NavMesh",
                method,
                &[Value::I32(idx)],
            )?
            else {
                anyhow::bail!("bad returned agent")
            };
            for (field, val) in &s.fields {
                match vm
                    .assembly(field.assembly)?
                    .field(field.token)?
                    .name
                    .as_str()
                {
                    "m_AgentTypeID" => ensure!(val == &Value::I32(id)),
                    "m_AgentRadius" => ensure!(
                        val == &Value::F32(orig.float("agentRadius").context("radius")? as f32)
                    ),
                    _ => {}
                }
            }
        }
    }
    for (i, orig) in fields.array("areas").context("areas")?.iter().enumerate() {
        let crate::managed::Value::Struct(area) = orig else {
            continue;
        };
        let Some(name) = area.string("name").filter(|s| !s.is_empty()) else {
            continue;
        };
        let n = Value::Object(vm.string(name)?);
        ensure!(
            vm.invoke_static(
                nav.assembly,
                "UnityEngine.AI.NavMesh",
                "GetAreaFromName",
                &[n]
            )? == Some(Value::I32(i as i32))
        );
        ensure!(
            vm.invoke_static(
                nav.assembly,
                "UnityEngine.AI.NavMesh",
                "GetAreaCost",
                &[Value::I32(i as i32)]
            )? == Some(Value::F32(area.float("cost").context("cost")? as f32))
        );
    }
    let quality = manager(47)?;
    let qs = e.managed_type(&vm, "UnityEngine.QualitySettings")?;
    let levels = quality
        .array("m_QualitySettings")
        .context("quality levels")?;
    let raw = vm
        .invoke_static(qs.assembly, "UnityEngine.QualitySettings", "get_names", &[])?
        .context("quality names")?;
    let array = vm.array_values(&raw)?;
    ensure!(array.len() == levels.len() && !array.is_empty());
    for (i, n) in array.iter().enumerate() {
        let crate::managed::Value::Struct(fields) = &levels[i] else {
            anyhow::bail!("quality level")
        };
        ensure!(Some(crate::native::text(&mut vm, n)?.as_str()) == fields.string("name"));
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE point to an installed player and isolated storage"]
fn installed_audio_clip_round_trips_interleaved_frames_across_end() -> Result<()> {
    use crysirror_dotnet::clr::TypeHandle;
    let (live, _) = boot("clip")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let clip = e.managed_type(&vm, "UnityEngine.AudioClip")?;
    let name = Value::Object(vm.string("Stereo ring")?);
    let int = TypeHandle::builtin(8);
    let create = vm.find_method_by_signature(
        &clip,
        "Create",
        &[
            TypeHandle::builtin(14),
            int.clone(),
            int.clone(),
            int.clone(),
            TypeHandle::builtin(2),
        ],
    )?;
    let value = vm
        .invoke(
            create,
            &[
                name,
                Value::I32(3),
                Value::I32(2),
                Value::I32(8000),
                Value::I32(0),
            ],
        )?
        .context("AudioClip.Create")?;
    let _root = vm.root(value.as_object()?)?;
    for (method, n) in [
        ("get_channels", 2),
        ("get_frequency", 8000),
        ("get_samples", 3),
    ] {
        let method = vm.find_method_by_signature(&clip, method, &[])?;
        ensure!(vm.invoke(method, std::slice::from_ref(&value))? == Some(Value::I32(n)));
    }
    let float = TypeHandle::builtin(12);
    let array = vm.sz_array_type(&float)?;
    let write = vm.find_method_by_signature(&clip, "SetData", &[array.clone(), int.clone()])?;
    let read = vm.find_method_by_signature(&clip, "GetData", &[array, int])?;
    let source = Value::Object(vm.new_array(
        float.clone(),
        [0.25, -0.25, 0.5, -0.5].map(Value::F32).into(),
    )?);
    ensure!(vm.invoke(write, &[value.clone(), source, Value::I32(2)])? == Some(Value::I32(1)));
    let dst = Value::Object(vm.new_array(float, vec![Value::F32(1.); 6])?);
    let _root = vm.root(dst.as_object()?)?;
    ensure!(vm.invoke(read, &[value.clone(), dst.clone(), Value::I32(0)])? == Some(Value::I32(1)));
    ensure!(vm.array_values(&dst)? == [0.5, -0.5, 0., 0., 0.25, -0.25].map(Value::F32));
    let ty = e.managed_type(&vm, "UnityEngine.AudioSource")?;
    let go = crate::native::bind::core::create_game_object(e, &mut vm, None, "One-shot", false)?;
    let id = crate::native::bind::core::add_component(e, &mut vm, go, &ty)?;
    let source = e.world()?.wrapper(id)?;
    let once = vm.find_method_by_signature(&ty, "PlayOneShot", &[clip])?;
    vm.invoke(once, &[source.clone(), value])?;
    let playing = vm.find_method_by_signature(&ty, "get_isPlaying", &[])?;
    let args = std::slice::from_ref(&source);
    ensure!(vm.invoke(playing.clone(), args)? == Some(Value::I32(1)));
    for (name, expected) in [("Pause", 0), ("UnPause", 1), ("Stop", 0)] {
        let method = vm.find_method_by_signature(&ty, name, &[])?;
        vm.invoke(method, args)?;
        ensure!(
            vm.invoke(playing.clone(), args)? == Some(Value::I32(expected)),
            "{name}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE point to an installed player and isolated storage"]
fn installed_system_sound_bundle_supplies_audible_pcm() -> Result<()> {
    let (live, _) = boot("system-sound")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let path = crysirror_core::path::VfsPath::new(
        crysirror_core::path::Mount::Asset,
        "abdata/sound/data/systemse/00.unity3d",
    )?;
    let bundle = crate::bundle::Bundle::open(e.storage.open_asset(&path)?)?;
    let (file, id, rate, channels, load_type) = {
        let mut f = e.files()?;
        let bi = f.open_bundle(&path, bundle)?;
        let file = f.bundles[bi]
            .files
            .iter()
            .copied()
            .find(|&k| f.files[k].file.objects.iter().any(|o| o.class_id == 83))
            .context("sound file")?;
        let id = f.files[file]
            .file
            .objects
            .iter()
            .find(|o| o.class_id == 83)
            .context("AudioClip")?
            .path_id;
        let meta = f.decode(crate::native::assets::Source { file, path_id: id })?;
        (
            file,
            id,
            meta.int("m_Frequency").context("sample rate")?,
            meta.int("m_Channels").context("source channels")?,
            meta.int("m_LoadType").context("load mode")?,
        )
    };
    let clip = crate::native::loader::load_pptr(
        e,
        &mut vm,
        file,
        crate::PPtr {
            file_id: 0,
            path_id: id,
        },
    )?;
    let id = e.world()?.id(&clip)?;
    let (actual_rate, n, peak) = crate::native::bind::audio::output::decoded_clip_sample(e, id)?;
    ensure!(
        i64::from(actual_rate) == rate && n > 0 && peak > 1e-5,
        "inaudible AudioClip {n} frames at {actual_rate} Hz, peak {peak}"
    );
    eprintln!("installed system sound: {n} decoded frames at {actual_rate} Hz, peak {peak}");
    let ty = e.managed_type(&vm, "UnityEngine.AudioClip")?;
    let float = crysirror_dotnet::clr::TypeHandle::builtin(12);
    let array = vm.sz_array_type(&float)?;
    let get = vm.find_method_by_signature(
        &ty,
        "GetData",
        &[array, crysirror_dotnet::clr::TypeHandle::builtin(8)],
    )?;
    let len = n * usize::try_from(channels)?;
    let dst = Value::Object(vm.new_array(float, vec![Value::F32(0.75); len])?);
    let _keep = vm.root(dst.as_object()?)?;
    let result = vm.invoke(get, &[clip.clone(), dst.clone(), Value::I32(0)])?;
    let samples = vm.array_values(&dst)?;
    let mut actual = 0.0f32;
    for value in &samples {
        let Value::F32(sample) = value else {
            anyhow::bail!("not a PCM float")
        };
        actual = actual.max(sample.abs());
    }
    ensure!(result == Some(Value::I32(i32::from(load_type == 0))));
    ensure!((actual - if load_type == 0 { peak } else { 0. }).abs() < 0.00001);
    eprintln!(
        "installed public AudioClip.GetData: load type {load_type}, {channels} channels, peak {actual}"
    );
    let unload = vm.find_method_by_signature(&ty, "UnloadAudioData", &[])?;
    let load = vm.find_method_by_signature(&ty, "LoadAudioData", &[])?;
    let state = vm.find_method_by_signature(&ty, "get_loadState", &[])?;
    let args = std::slice::from_ref(&clip);
    ensure!(vm.invoke(unload, args)? == Some(Value::I32(1)));
    ensure!(vm.invoke(state.clone(), args)? == Some(Value::I32(0)));
    ensure!(vm.invoke(load, args)? == Some(Value::I32(1)));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        match vm.invoke(state.clone(), args)? {
            Some(Value::I32(2)) => break,
            Some(Value::I32(1)) if std::time::Instant::now() < until => std::thread::yield_now(),
            n => anyhow::bail!("unexpected reloaded AudioClip state {n:?}"),
        }
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_primitives_reference_real_meshes_after_game_object_destruction() -> Result<()> {
    use crate::native::{
        bind::{mesh, props, renderer},
        lifecycle,
    };
    let (live, _) = boot("primitives")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let obj = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let mut saved_sphere = None;
    for (i, (name, collider)) in [
        ("Sphere", 135),
        ("Capsule", 136),
        ("Cylinder", 136),
        ("Cube", 65),
        ("Plane", 64),
        ("Quad", 64),
        ("Sphere", 135),
    ]
    .into_iter()
    .enumerate()
    {
        let go = vm
            .invoke_static(
                obj.assembly,
                "UnityEngine.GameObject",
                "CreatePrimitive",
                &[Value::I32((i % 6) as i32)],
            )?
            .context("primitive")?;
        let id = e.world()?.id(&go)?;
        let (filter, render, col) = {
            let w = e.world()?;
            ensure!(w.obj(id)?.name == name);
            let components = &w.go(id)?.components;
            let find = |cl| {
                components
                    .iter()
                    .copied()
                    .find(|&c| w.obj(c).is_ok_and(|o| o.class == cl))
                    .context("component")
            };
            (find(33)?, find(23)?, find(collider)?)
        };
        let m = props::object_id(e, &mut vm, filter, "m_Mesh")?.context("mesh filter")?;
        ensure!(renderer::renderer_mesh(e, &mut vm, render)? == Some(m));
        if collider == 64 {
            ensure!(props::object_id(e, &mut vm, col, "m_Mesh")? == Some(m));
        }
        if name == "Sphere" {
            if let Some(old) = saved_sphere {
                ensure!(old == m);
            } else {
                saved_sphere = Some(m);
            }
        }
        lifecycle::destroy_now(e, &mut vm, id)?;
        let data = mesh::mesh(e, m)?;
        ensure!(
            data.positions.len() >= 4 && data.submeshes.iter().any(|s| s.indices.len() >= 6),
            "empty built-in {name}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_bounds_wrapper_includes_edges_and_projects_to_translated_box() -> Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    use glam::Vec3;
    let (live, _) = boot("bounds")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.Bounds")?;
    let vec_ty = e.managed_type(&vm, "UnityEngine.Vector3")?;
    let init = vm.find_method_by_signature(&ty, ".ctor", &[vec_ty.clone(), vec_ty.clone()])?;
    let contains = vm.find_method_by_signature(&ty, "Contains", std::slice::from_ref(&vec_ty))?;
    let project =
        vm.find_method_by_signature(&ty, "ClosestPoint", std::slice::from_ref(&vec_ty))?;
    let distance =
        vm.find_method_by_signature(&ty, "SqrDistance", std::slice::from_ref(&vec_ty))?;
    let default = vm.default_value(&ty)?;
    let object = vm.box_value(default, &ty)?.as_object()?;
    let _root = vm.root(object)?;
    let this = Value::ByRef(ManagedByRef::Boxed(object));
    let center = e.layouts.new_vec3(&mut vm, Vec3::new(10., 20., 30.))?;
    let size = e.layouts.new_vec3(&mut vm, Vec3::new(2., 4., 6.))?;
    vm.invoke(init, &[this.clone(), center, size])?;
    let corner = Vec3::new(11., 18., 33.);
    let edge = e.layouts.new_vec3(&mut vm, corner)?;
    ensure!(vm.invoke(contains.clone(), &[this.clone(), edge])? == Some(Value::I32(1)));
    let outside = e.layouts.new_vec3(&mut vm, Vec3::new(14., 14., 33.))?;
    let args = [this.clone(), outside];
    ensure!(vm.invoke(contains, &args)? == Some(Value::I32(0)));
    ensure!(vm.invoke(distance, &args)? == Some(Value::F32(25.)));
    let nearest = vm.invoke(project, &args)?.context("Bounds.ClosestPoint")?;
    ensure!(e.layouts.vec3(&mut vm, &nearest)? == corner);
    let ray = e.managed_type(&vm, "UnityEngine.Ray")?;
    let create_ray = vm.find_method_by_signature(&ray, ".ctor", &[vec_ty.clone(), vec_ty])?;
    let default = vm.default_value(&ray)?;
    let boxed = vm.box_value(default, &ray)?.as_object()?;
    let _keep_ray = vm.root(boxed)?;
    let address = ManagedByRef::Boxed(boxed);
    let start = e.layouts.new_vec3(&mut vm, Vec3::new(10., 20., 30.))?;
    let dir = e.layouts.new_vec3(&mut vm, Vec3::X)?;
    vm.invoke(create_ray, &[Value::ByRef(address.clone()), start, dir])?;
    let original_ray = vm.read_byref(&address)?;
    let call = vm.find_method(ty.assembly, "UnityEngine.Bounds", "IntersectRay", 2)?;
    let out = vm
        .box_value(
            Value::F32(123.),
            &crysirror_dotnet::clr::TypeHandle::builtin(12),
        )?
        .as_object()?;
    let _keep_out = vm.root(out)?;
    let result = ManagedByRef::Boxed(out);
    ensure!(
        vm.invoke(call, &[this, original_ray, Value::ByRef(result.clone())])?
            == Some(Value::I32(1))
    );
    ensure!(vm.read_byref(&result)? == Value::F32(-1.));
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_rect_offset_preserves_asymmetric_signed_padding() -> Result<()> {
    let (live, _) = boot("rect-offset")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.RectOffset")?;
    let rty = e.managed_type(&vm, "UnityEngine.Rect")?;
    let object = vm.new_object(&ty)?;
    let _root = vm.root(object)?;
    let padding = Value::Object(object);
    let ctor = vm.find_method(ty.assembly, "UnityEngine.RectOffset", ".ctor", 4)?;
    vm.invoke(
        ctor,
        &[
            padding.clone(),
            Value::I32(3),
            Value::I32(5),
            Value::I32(-2),
            Value::I32(1),
        ],
    )?;
    let add = vm.find_method_by_signature(&ty, "Add", std::slice::from_ref(&rty))?;
    let remove = vm.find_method_by_signature(&ty, "Remove", &[rty])?;
    let original = [10.5, -3.0, 2.0, 4.0];
    let input = e.layouts.new_rect(&mut vm, original)?;
    let enlarged = vm
        .invoke(add, &[padding.clone(), input])?
        .context("expanded Rect")?;
    ensure!(e.layouts.rect(&mut vm, &enlarged)? == [7.5, -1.0, 10.0, 3.0]);
    let restored = vm
        .invoke(remove, &[padding, enlarged])?
        .context("restored Rect")?;
    ensure!(e.layouts.rect(&mut vm, &restored)? == original);
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_imgui_style_children_copy_by_value() -> Result<()> {
    let (live, _) = boot("imgui-child-owners")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let style_name = "UnityEngine.GUIStyle";
    let offset_name = "UnityEngine.RectOffset";
    let state_name = "UnityEngine.GUIStyleState";
    let style = e.managed_type(&vm, style_name)?;
    let offset = e.managed_type(&vm, offset_name)?;
    let state = e.managed_type(&vm, state_name)?;
    let new_style = vm.find_method(style.assembly, style_name, ".ctor", 0)?;
    let copy_style = vm.find_method_by_signature(&style, ".ctor", std::slice::from_ref(&style))?;
    let new_offset = vm.find_method(offset.assembly, offset_name, ".ctor", 4)?;
    let set_padding = vm.find_method(style.assembly, style_name, "set_padding", 1)?;
    let get_padding = vm.find_method(style.assembly, style_name, "get_padding", 0)?;
    let set_left = vm.find_method(offset.assembly, offset_name, "set_left", 1)?;
    let get_left = vm.find_method(offset.assembly, offset_name, "get_left", 0)?;
    let get_state = vm.find_method(style.assembly, style_name, "get_normal", 0)?;
    let set_hover = vm.find_method(style.assembly, style_name, "set_hover", 1)?;
    let get_hover = vm.find_method(style.assembly, style_name, "get_hover", 0)?;
    let set_color = vm.find_method(state.assembly, state_name, "set_textColor", 1)?;
    let get_color = vm.find_method(state.assembly, state_name, "get_textColor", 0)?;
    let src = vm.new_object(&style)?;
    let _src_root = vm.root(src)?;
    let src = Value::Object(src);
    let other = vm.new_object(&style)?;
    let _other_root = vm.root(other)?;
    let other = Value::Object(other);
    let pad = vm.new_object(&offset)?;
    let _pad_root = vm.root(pad)?;
    let pad = Value::Object(pad);

    vm.invoke(new_style, std::slice::from_ref(&src))?;
    vm.invoke(
        new_offset,
        &[
            pad.clone(),
            Value::I32(11),
            Value::I32(12),
            Value::I32(13),
            Value::I32(14),
        ],
    )?;
    let old_handle = vm
        .invoke(get_padding.clone(), std::slice::from_ref(&src))?
        .context("padding")?;
    vm.invoke(set_padding, &[src.clone(), pad.clone()])?;
    vm.invoke(set_left.clone(), &[pad, Value::I32(-7)])?;
    ensure!(
        vm.invoke(get_left.clone(), std::slice::from_ref(&old_handle))? == Some(Value::I32(11))
    );

    let normal = vm
        .invoke(get_state, std::slice::from_ref(&src))?
        .context("normal state")?;
    let color_ty = e.managed_type(&vm, "UnityEngine.Color")?;
    let color = e.layouts.new_color(&mut vm, [0.75, 0.25, 0.5, 1.0])?;
    vm.invoke(set_color.clone(), &[normal.clone(), color.clone()])?;
    vm.invoke(set_hover, &[src.clone(), normal.clone()])?;
    vm.invoke(copy_style, &[other.clone(), src])?;
    let other_pad = vm
        .invoke(get_padding, std::slice::from_ref(&other))?
        .context("copied padding")?;
    vm.invoke(set_left, &[old_handle, Value::I32(33)])?;
    ensure!(vm.invoke(get_left, &[other_pad])? == Some(Value::I32(11)));
    let clear = vm.default_value(&color_ty)?;
    vm.invoke(set_color, &[normal, clear])?;
    let copied_hover = vm
        .invoke(get_hover, &[other])?
        .context("copied hover state")?;
    ensure!(vm.invoke(get_color, &[copied_hover])? == Some(color));
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_geometry_projects_planes_and_bounds() -> Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    use glam::{Mat4, Vec3};
    let (live, _) = boot("geometry-utility")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let name = "UnityEngine.GeometryUtility";
    let geometry = e.managed_type(&vm, name)?;
    let mat = e.managed_type(&vm, "UnityEngine.Matrix4x4")?;
    let vec_ty = e.managed_type(&vm, "UnityEngine.Vector3")?;
    let extract = vm.find_method_by_signature(&geometry, "CalculateFrustumPlanes", &[mat])?;
    let test = vm.find_method(geometry.assembly, name, "TestPlanesAABB", 2)?;
    let calc = vm.find_method(geometry.assembly, name, "CalculateBounds", 2)?;
    let proj = Mat4::orthographic_rh_gl(-2., 6., -4., 2., 1., 9.);
    let projection = e
        .layouts
        .make(&mut vm, "UnityEngine.Matrix4x4", &proj.to_cols_array())?;
    let planes = vm.invoke(extract, &[projection])?.context("frustum")?;
    let _keep_planes = vm.root(planes.as_object()?)?;
    let plane_ty = e.managed_type(&vm, "UnityEngine.Plane")?;
    let normal = vm.find_method(plane_ty.assembly, "UnityEngine.Plane", "get_normal", 0)?;
    let distance = vm.find_method(plane_ty.assembly, "UnityEngine.Plane", "get_distance", 0)?;
    for (index, (axis, offset)) in [
        (Vec3::X, 2.),
        (-Vec3::X, 6.),
        (Vec3::Y, 4.),
        (-Vec3::Y, 2.),
        (-Vec3::Z, -1.),
        (Vec3::Z, 9.),
    ]
    .into_iter()
    .enumerate()
    {
        let p = Value::ByRef(ManagedByRef::ArrayElement {
            array: planes.as_object()?,
            index,
        });
        let vector = vm
            .invoke(normal.clone(), std::slice::from_ref(&p))?
            .context("plane normal")?;
        ensure!(e.layouts.vec3(&mut vm, &vector)?.abs_diff_eq(axis, 1e-5));
        let Some(Value::F32(measured)) = vm.invoke(distance.clone(), &[p])? else {
            anyhow::bail!("plane distance");
        };
        ensure!((measured - offset).abs() < 1e-5);
    }
    let low = e.layouts.new_vec3(&mut vm, Vec3::new(-0.5, -1., -3.))?;
    let high = e.layouts.new_vec3(&mut vm, Vec3::new(0.5, 1., 3.))?;
    let vertices = Value::Object(vm.new_array(vec_ty, vec![low, high])?);
    let _keep_vertices = vm.root(vertices.as_object()?)?;
    for (x, expected) in [(1.0, 1), (6.4, 1), (6.6, 0)] {
        let trans = Mat4::from_translation(Vec3::new(x, 0., -4.));
        let matrix = e
            .layouts
            .make(&mut vm, "UnityEngine.Matrix4x4", &trans.to_cols_array())?;
        let bounds = vm
            .invoke(calc.clone(), &[vertices.clone(), matrix])?
            .context("bounds")?;
        ensure!(vm.invoke(test.clone(), &[planes.clone(), bounds])? == Some(Value::I32(expected)));
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_orthonormalize_preserves_tangent_sign_and_degenerate_axes() -> Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    use glam::Vec3;
    let (live, _) = boot("basis")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let name = "UnityEngine.Vector3";
    let ty = e.managed_type(&vm, name)?;
    for (inputs, expected) in [
        (vec![Vec3::ZERO, Vec3::ZERO], vec![Vec3::X, Vec3::Y]),
        (
            vec![Vec3::Z, Vec3::Z, Vec3::Z],
            vec![Vec3::Z, -Vec3::Y, Vec3::X],
        ),
        (
            vec![Vec3::X * 2., Vec3::X + Vec3::Y, -Vec3::Z + Vec3::Y],
            vec![Vec3::X, Vec3::Y, -Vec3::Z],
        ),
    ] {
        let method = vm.find_method(ty.assembly, name, "OrthoNormalize", inputs.len())?;
        let mut roots = Vec::new();
        let mut args = Vec::new();
        for v in inputs {
            let vector = e.layouts.new_vec3(&mut vm, v)?;
            let boxed = vm.box_value(vector, &ty)?.as_object()?;
            roots.push(vm.root(boxed)?);
            args.push(Value::ByRef(ManagedByRef::Boxed(boxed)));
        }
        vm.invoke(method, &args)?;
        for (byref, target) in args.iter().zip(expected) {
            ensure!(e.layouts.vec3(&mut vm, byref)?.abs_diff_eq(target, 1e-6));
        }
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_animation_curve_mutation_changes_evaluated_values() -> Result<()> {
    let (live, _) = boot("curve-keys")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let name = "UnityEngine.AnimationCurve";
    let ty = e.managed_type(&vm, name)?;
    let ctor = vm.find_method(ty.assembly, name, ".ctor", 0)?;
    let add = vm.find_method(ty.assembly, name, "AddKey", 2)?;
    let get = vm.find_method(ty.assembly, name, "get_Item", 1)?;
    let smooth = vm.find_method(ty.assembly, name, "SmoothTangents", 2)?;
    let move_key = vm.find_method(ty.assembly, name, "MoveKey", 2)?;
    let eval = vm.find_method(ty.assembly, name, "Evaluate", 1)?;
    let curve = vm.new_object(&ty)?;
    let _keep = vm.root(curve)?;
    let curve = Value::Object(curve);
    vm.invoke(ctor, std::slice::from_ref(&curve))?;
    for (time, val, expected) in [(0., 0., 0), (2., 8., 1), (1., 2., 1), (1., 40., -1)] {
        ensure!(
            vm.invoke(
                add.clone(),
                &[curve.clone(), Value::F32(time), Value::F32(val)]
            )? == Some(Value::I32(expected))
        );
    }
    let get_wrap = vm.find_method(ty.assembly, name, "get_preWrapMode", 0)?;
    let set_wrap = vm.find_method(ty.assembly, name, "set_preWrapMode", 1)?;
    ensure!(vm.invoke(get_wrap.clone(), std::slice::from_ref(&curve))? == Some(Value::I32(8)));
    vm.invoke(set_wrap, &[curve.clone(), Value::I32(2)])?;
    ensure!(vm.invoke(get_wrap, std::slice::from_ref(&curve))? == Some(Value::I32(2)));
    ensure!(vm.invoke(eval.clone(), &[curve.clone(), Value::F32(-1.)])? == Some(Value::F32(2.)));
    // Endpoints slope at 2 and 6, midpoint at (2+6)/2.
    ensure!(vm.invoke(eval.clone(), &[curve.clone(), Value::F32(0.5)])? == Some(Value::F32(0.75)));
    vm.invoke(smooth, &[curve.clone(), Value::I32(1), Value::F32(1.)])?;
    ensure!(vm.invoke(eval.clone(), &[curve.clone(), Value::F32(0.5)])? == Some(Value::F32(1.0)));
    let k = vm
        .invoke(get.clone(), &[curve.clone(), Value::I32(1)])?
        .context("curve key")?;
    let mut fields = e.layouts.read(&mut vm, "UnityEngine.Keyframe", &k)?;
    ensure!(fields[2] == 2. && fields[3] == 2.);
    fields[0] = 3.;
    fields[1] = 12.;
    let new = e.layouts.make(&mut vm, "UnityEngine.Keyframe", &fields)?;
    ensure!(
        vm.invoke(move_key.clone(), &[curve.clone(), Value::I32(1), new])? == Some(Value::I32(2))
    );
    fields[0] = 2.;
    fields[1] = 17.;
    let overlap = e.layouts.make(&mut vm, "UnityEngine.Keyframe", &fields)?;
    ensure!(vm.invoke(move_key, &[curve.clone(), Value::I32(2), overlap])? == Some(Value::I32(2)));
    ensure!(vm.invoke(eval.clone(), &[curve.clone(), Value::F32(3.)])? == Some(Value::F32(17.)));
    if fields.len() == 7 {
        let ky = e.managed_type(&vm, "UnityEngine.Keyframe")?;
        let first = e.layouts.make(
            &mut vm,
            "UnityEngine.Keyframe",
            &[0., 0., 0., 3., 2., 0., 1.],
        )?;
        let last = e.layouts.make(
            &mut vm,
            "UnityEngine.Keyframe",
            &[2., 4., 0., 0., 1., 0., 0.],
        )?;
        let keys = Value::Object(vm.new_array(ky, vec![first, last])?);
        let set_keys = vm.find_method(ty.assembly, name, "set_keys", 1)?;
        vm.invoke(set_keys, &[curve.clone(), keys])?;
        let Some(Value::F32(sample)) = vm.invoke(eval, &[curve.clone(), Value::F32(1.75)])? else {
            anyhow::bail!("weighted sample");
        };
        ensure!((sample - 4.25).abs() < 1e-5);
    }
    ensure!(
        vm.invoke(get, &[curve, Value::I32(-1)])
            .unwrap_err()
            .to_string()
            .contains("IndexOutOfRangeException")
    );
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE identify an installed player and isolated storage"]
fn installed_imgui_font_measures_glyphs_and_padding() -> Result<()> {
    use crate::managed::{Fields, Value as Field};
    let (live, _) = boot("imgui-font-fit")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let st = e.managed_type(&vm, "UnityEngine.GUIStyle")?;
    let method = |name: &str, n| vm.find_method(st.assembly, "UnityEngine.GUIStyle", name, n);
    let ctor = method(".ctor", 0)?;
    let line = method("get_lineHeight", 0)?;
    let fit = method("GetNumCharactersThatFitWithinWidth", 2)?;
    let default_font = method("SetDefaultFont", 1)?;
    let set_font = method("set_font", 1)?;
    let get_font = method("get_font", 0)?;
    let set_size = method("set_fontSize", 1)?;
    let get_pad = method("get_padding", 0)?;
    let style = vm.new_object(&st)?;
    let _root = vm.root(style)?;
    let style = Value::Object(style);
    vm.invoke(ctor, std::slice::from_ref(&style))?;
    let ft = e.managed_type(&vm, "UnityEngine.Font")?;
    let wrapper = vm.new_object(&ft)?;
    let glyph = |ch: char, advance| Field::Struct(Fields(vec![
        ("index".into(), Field::Int(ch as i64)), ("advance".into(), Field::Float(advance)),
    ]));
    let fields = Fields(vec![
        ("m_FontSize".into(), Field::Int(10)), ("m_LineSpacing".into(), Field::Float(13.)),
        ("m_Ascent".into(), Field::Float(9.)), ("m_ConvertCase".into(), Field::Int(0)),
        ("m_CharacterRects".into(), Field::Array(vec![glyph('i', 2.), glyph('界', 7.)])),
    ]);
    crate::native::bind::material::new_asset(e, &mut vm, wrapper, 128, "fixture bitmap", fields)?;
    let font = Value::Object(wrapper);
    vm.invoke(default_font, std::slice::from_ref(&font))?;
    ensure!(vm.invoke(get_font.clone(), std::slice::from_ref(&style))? == Some(Value::Null));
    ensure!(vm.invoke(line.clone(), std::slice::from_ref(&style))? == Some(Value::F32(13.)));
    vm.invoke(set_font, &[style.clone(), font.clone()])?;
    ensure!(vm.invoke(get_font, std::slice::from_ref(&style))? == Some(font));
    vm.invoke(set_size.clone(), &[style.clone(), Value::I32(20)])?;
    ensure!(vm.invoke(line.clone(), std::slice::from_ref(&style))? == Some(Value::F32(26.)));
    vm.invoke(set_size.clone(), &[style.clone(), Value::I32(1000)])?;
    ensure!(vm.invoke(line, std::slice::from_ref(&style))? == Some(Value::F32(650.)));
    vm.invoke(set_size, &[style.clone(), Value::I32(10)])?;
    let padding = vm.invoke(get_pad, std::slice::from_ref(&style))?.context("padding")?;
    let rt = e.managed_type(&vm, "UnityEngine.RectOffset")?;
    let left = vm.find_method(rt.assembly, "UnityEngine.RectOffset", "set_left", 1)?;
    vm.invoke(left, &[padding, Value::I32(3)])?;
    let text = Value::Object(vm.string("i界i")?);
    for (width, count) in [(4., 0), (5., 1), (11., 1), (12., 2), (14., 3)] {
        ensure!(vm.invoke(fit.clone(), &[style.clone(), text.clone(), Value::F32(width)])? == Some(Value::I32(count)));
    }
    let missing = Value::Object(vm.string("i?")?);
    ensure!(vm.invoke(fit, &[style, missing, Value::F32(20.)])? == Some(Value::I32(-1)));
    Ok(())
}
