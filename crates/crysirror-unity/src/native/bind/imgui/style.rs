// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::bind::values::NativeValue;

#[derive(Clone, Copy)]
enum Child {
    Offset,
    State,
}

impl Child {
    fn table(self, bags: &mut Bags) -> &mut HashMap<(isize, i32), isize> {
        match self {
            Self::Offset => &mut bags.offsets,
            Self::State => &mut bags.states,
        }
    }

    fn get(self, e: &Engine, style: isize, index: i32) -> R<isize> {
        let mut bags = e.bags()?;
        let key = (style, index);
        if let Some(&p) = self.table(&mut bags).get(&key) {
            return Ok(p);
        }
        let p = match self {
            Self::Offset => e.native_new(NativeValue::Offset([0; 4]))?,
            Self::State => bags.allocate(),
        };
        self.table(&mut bags).insert(key, p);
        Ok(p)
    }

    fn assign(self, e: &Engine, vm: &mut Runtime, from: isize, to: isize) -> R<()> {
        match self {
            Self::Offset => {
                let NativeValue::Offset(offset) = e.native_get(from)? else {
                    return Err(host("expected GUIStyle RectOffset"));
                };
                e.native_set(to, NativeValue::Offset(offset))
            }
            Self::State => copy_properties(e, vm, from, to),
        }
    }
}

fn copy_properties(e: &Engine, vm: &mut Runtime, from: isize, to: isize) -> R<()> {
    if from == to {
        return Ok(());
    }
    let mut bags = e.bags()?;
    let mut copied = Vec::new();
    for ((owner, name), (value, _)) in &bags.values {
        if *owner == from {
            let root = match value {
                Value::Object(o) => Some(vm.root(*o)?),
                _ => None,
            };
            copied.push(((to, name.clone()), (value.clone(), root)));
        }
    }
    bags.values.retain(|(owner, _), _| *owner != to);
    bags.values.extend(copied);
    Ok(())
}

fn copy_style(e: &Engine, vm: &mut Runtime, source: isize) -> R<isize> {
    let target = new_ptr(e)?;
    copy_properties(e, vm, source, target)?;
    for child in [Child::Offset, Child::State] {
        let children: Vec<_> = {
            let mut bags = e.bags()?;
            child
                .table(&mut bags)
                .iter()
                .filter_map(|(&(owner, index), &handle)| {
                    (owner == source).then_some((index, handle))
                })
                .collect()
        };
        for (index, handle) in children {
            child.assign(e, vm, handle, child.get(e, target, index)?)?;
        }
    }
    Ok(target)
}

fn destroy(e: &Engine, style: isize) -> R<()> {
    let mut bags = e.bags()?;
    let mut removed = vec![style];
    bags.states.retain(|(owner, _), state| {
        if *owner == style {
            removed.push(*state);
        }
        *owner != style
    });
    bags.values.retain(|(owner, _), _| !removed.contains(owner));
    bags.offsets.retain(|(owner, _), offset| {
        if *owner == style {
            e.native_drop(*offset);
        }
        *owner != style
    });
    e.native_drop(style);
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const STYLE: &str = "UnityEngine.GUIStyle";
    const STATE: &str = "UnityEngine.GUIStyleState";
    on(
        vm,
        e,
        STATE,
        &[
            "GetBackgroundInternal",
            "GetBackgroundInternalFromDeserialization",
        ],
        0,
        false,
        |e, vm, a| {
            let state = ptr(vm, &a[0])?;
            let key = (state, "background".to_owned());
            Ok(Some(
                e.bags()?
                    .values
                    .get(&key)
                    .map_or(Value::Null, |(v, _)| v.clone()),
            ))
        },
    );
    on(
        vm,
        e,
        STATE,
        &["SetBackgroundInternal"],
        1,
        false,
        |e, vm, a| {
            let state = ptr(vm, &a[0])?;
            let root = match a[1] {
                Value::Object(o) => Some(vm.root(o)?),
                _ => None,
            };
            e.bags()?
                .values
                .insert((state, "background".to_owned()), (a[1].clone(), root));
            Ok(None)
        },
    );
    on(vm, e, STYLE, &["Internal_Copy"], 2, true, |e, vm, a| {
        let p = ptr(vm, &a[1])?;
        Ok(Some(Value::NativeInt(copy_style(e, vm, p)?)))
    });
    on(vm, e, STYLE, &["InitCopy"], 1, false, |e, vm, a| {
        let src = ptr(vm, &a[1])?;
        let p = copy_style(e, vm, src)?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, STYLE, &["Internal_Destroy"], 1, true, |e, _, a| {
        destroy(e, a[0].as_native_int()?)?;
        Ok(None)
    });
    on(vm, e, STYLE, &["Cleanup"], 0, false, |e, vm, a| {
        destroy(e, ptr(vm, &a[0])?)?;
        Ok(None)
    });
    for (child, getter, getter_out, setter) in [
        (
            Child::Offset,
            "GetRectOffsetPtr",
            "INTERNAL_CALL_GetRectOffsetPtr",
            "AssignRectOffset",
        ),
        (
            Child::State,
            "GetStyleStatePtr",
            "INTERNAL_CALL_GetStyleStatePtr",
            "AssignStyleState",
        ),
    ] {
        on(vm, e, STYLE, &[getter], 1, false, move |e, vm, a| {
            Ok(Some(Value::NativeInt(child.get(
                e,
                ptr(vm, &a[0])?,
                a[1].as_i32()?,
            )?)))
        });
        on(vm, e, STYLE, &[getter_out], 3, true, move |e, vm, a| {
            let p = child.get(e, ptr(vm, &a[0])?, a[1].as_i32()?)?;
            put(vm, &a[2], Value::NativeInt(p))?;
            Ok(None)
        });
        on(vm, e, STYLE, &[setter], 2, false, move |e, vm, a| {
            let dest = child.get(e, ptr(vm, &a[0])?, a[1].as_i32()?)?;
            child.assign(e, vm, a[2].as_native_int()?, dest)?;
            Ok(None)
        });
    }
}
