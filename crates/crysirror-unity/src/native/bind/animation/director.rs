// SPDX-License-Identifier: MPL-2.0
//! A PlayableDirector's serialized asset and per-instance track bindings.
//! A binding with a null target is distinct from a removed binding.
mod graph;
pub(super) mod play;
use super::{on, props, resolve};
use crate::native::{Engine, R, Shared, host, loader};
use crate::{
    PPtr,
    managed::{Fields, Value as Field},
};
use crysirror_dotnet::clr::{Runtime, Value};

const DIRECTOR: &str = "UnityEngine.Playables.PlayableDirector";

fn runtime_ptr(e: &Engine, value: &Value) -> R<PPtr> {
    if value.is_null() {
        return Ok(PPtr::default());
    }
    Ok(PPtr {
        file_id: props::INSTANCE_FILE,
        path_id: i64::from(e.world()?.id(value)?),
    })
}

fn binding_index(e: &Engine, file: Option<usize>, rows: &[Field], key: i32) -> R<Option<usize>> {
    for (index, row) in rows.iter().enumerate() {
        let Field::Struct(row) = row else { continue };
        let Some(ptr) = row.pptr("key") else { continue };
        let found = if ptr.file_id == props::INSTANCE_FILE {
            ptr.path_id == i64::from(key)
        } else if let Some(file) = file {
            let src = resolve(&mut *e.files()?, file, ptr)?;
            let loaded = e
                .loaded
                .lock()
                .map_err(|_| host("Unity loaded object lock"))?;
            src.and_then(|s| loaded.get(&s).copied()) == Some(key)
        } else {
            false
        };
        if found {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn bound_value(e: &Engine, vm: &mut Runtime, file: Option<usize>, row: &Field) -> R<Value> {
    let Field::Struct(row) = row else {
        return Err(host("invalid PlayableDirector scene binding"));
    };
    let ptr = row.pptr("value").unwrap_or_default();
    if ptr.file_id == props::INSTANCE_FILE {
        return Ok(e.world()?.wrapper_opt(Some(ptr.path_id as i32)));
    }
    match file {
        Some(f) => loader::load_pptr(e, vm, f, ptr),
        None => Ok(Value::Null),
    }
}

fn change(e: &Engine, director: i32, key: &Value, target: Option<&Value>) -> R<()> {
    let key = runtime_ptr(e, key)?;
    if key.is_null() {
        return Ok(());
    }
    let (fields, file) = props::component_fields(e, director)?;
    let mut rows = fields.array("m_SceneBindings").unwrap_or(&[]).to_vec();
    let index = binding_index(e, file, &rows, key.path_id as i32)?;
    match target {
        Some(value) => {
            let row = Field::Struct(Fields(vec![
                ("key".to_owned(), Field::PPtr(key)),
                ("value".to_owned(), Field::PPtr(runtime_ptr(e, value)?)),
            ]));
            if let Some(i) = index {
                rows[i] = row
            } else {
                rows.push(row)
            }
        }
        None => {
            if let Some(i) = index {
                rows.remove(i);
            } else {
                return Ok(());
            }
        }
    }
    props::update_fields(e, director, |f| {
        props::set_field(f, "m_SceneBindings", Field::Array(rows))
    })
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    play::install(vm, e);
    on(
        vm,
        e,
        DIRECTOR,
        &["SetPlayableAsset"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            if props::get_object(e, vm, id, "m_PlayableAsset")?.object_ref() != a[1].object_ref() {
                play::stop(e, vm, id)?;
            }
            props::set_object(e, id, "m_PlayableAsset", &a[1])?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        DIRECTOR,
        &["Internal_GetPlayableAsset"],
        0,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            props::get_object(e, vm, id, "m_PlayableAsset").map(Some)
        },
    );
    on(
        vm,
        e,
        DIRECTOR,
        &["Internal_SetGenericBinding"],
        2,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            change(e, id, &a[1], Some(&a[2]))?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        DIRECTOR,
        &["ClearGenericBinding"],
        1,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            change(e, id, &a[1], None)?;
            Ok(None)
        },
    );
    for (name, has_only) in [("GetGenericBinding", false), ("HasGenericBinding", true)] {
        on(vm, e, DIRECTOR, &[name], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let key = e.world()?.try_id(&a[1]);
            let (fields, file) = props::component_fields(e, id)?;
            let rows = fields.array("m_SceneBindings").unwrap_or(&[]);
            let index = match key {
                Some(k) => binding_index(e, file, rows, k)?,
                None => None,
            };
            Ok(Some(if has_only {
                Value::I32(i32::from(index.is_some()))
            } else if let Some(i) = index {
                bound_value(e, vm, file, &rows[i])?
            } else {
                Value::Null
            }))
        });
    }
}
