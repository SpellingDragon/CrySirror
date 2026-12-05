// SPDX-License-Identifier: MPL-2.0
//! Owned IMGUI Event values. In the 2019.4.9f1 player, Internal_Create
//! (RVA 0x3af730) calls 0x76f9e0 to initialize an Ignore event, zero
//! the input fields and set the supplied display index.
use super::{Engine, R, Shared, host, new_ptr, on, ptr};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::Vec2;

#[derive(Default, Clone)]
pub(super) struct EventData {
    raw_type: i32,
    display_index: i32,
    button: i32,
    modifiers: i32,
    click_count: i32,
    character: u16,
    key_code: u16,
    pointer_type: i32,
    pressure: f32,
    mouse: Vec2,
    delta: Vec2,
}

impl EventData {
    fn new(display_index: i32) -> Self {
        Self {
            raw_type: 11,
            display_index,
            ..Default::default()
        }
    }
}

fn native_ptr(value: &Value) -> R<isize> {
    match value {
        Value::NativeInt(p) => Ok(*p),
        _ => Err(host("expected an IMGUI Event pointer")),
    }
}

fn access<T>(e: &Engine, p: isize, f: impl FnOnce(&mut EventData) -> T) -> R<T> {
    let mut b = e.bags()?;
    Ok(f(b
        .events
        .get_mut(&p)
        .ok_or_else(|| host("released IMGUI Event"))?))
}

fn allocate(e: &Engine, value: EventData) -> R<isize> {
    let p = new_ptr(e)?;
    e.bags()?.events.insert(p, value);
    Ok(p)
}

fn copy(e: &Engine, p: isize) -> R<EventData> {
    access(e, p, |v| v.clone())
}

const EVENT: &str = "UnityEngine.Event";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, EVENT, &["Internal_Create"], 1, true, |e, _, a| {
        Ok(Some(Value::NativeInt(allocate(
            e,
            EventData::new(a[0].as_i32()?),
        )?)))
    });
    on(vm, e, EVENT, &["Internal_Destroy"], 1, true, |e, _, a| {
        e.bags()?.events.remove(&native_ptr(&a[0])?);
        Ok(None)
    });
    on(vm, e, EVENT, &["Internal_Copy"], 1, true, |e, _, a| {
        let data = copy(e, native_ptr(&a[0])?)?;
        Ok(Some(Value::NativeInt(allocate(e, data)?)))
    });
    on(vm, e, EVENT, &["CopyFromPtr"], 1, false, |e, vm, a| {
        let data = copy(e, native_ptr(&a[1])?)?;
        access(e, ptr(vm, &a[0])?, |v| *v = data)?;
        Ok(None)
    });
    // 2017.4 exposes these as instance internal calls on the wrapper.
    on(vm, e, EVENT, &["Init"], 1, false, |e, vm, a| {
        let p = allocate(e, EventData::new(a[1].as_i32()?))?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, EVENT, &["InitCopy"], 1, false, |e, vm, a| {
        let data = copy(e, ptr(vm, &a[1])?)?;
        let p = allocate(e, data)?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, EVENT, &["Cleanup"], 0, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        e.bags()?.events.remove(&p);
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(0))?;
        Ok(None)
    });

    on(vm, e, EVENT, &["Internal_Use"], 0, false, |e, vm, a| {
        access(e, ptr(vm, &a[0])?, |v| v.raw_type = 12)?;
        Ok(None)
    });
    // get_type additionally consults the current GUI context; rawType is
    // the event payload itself. Setting type changes that payload directly.
    on(vm, e, EVENT, &["set_type"], 1, false, |e, vm, a| {
        let ty = a[1].as_i32()?;
        access(e, ptr(vm, &a[0])?, |v| v.raw_type = ty)?;
        Ok(None)
    });
    // Event.type; GetTypeForControl hides mouse events from controls other
    // than the hot control and keyboard events from unfocused controls.
    on(vm, e, EVENT, &["get_type"], 0, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        Ok(Some(Value::I32(access(e, p, |v| v.raw_type)?)))
    });
    on(vm, e, EVENT, &["GetTypeForControl"], 1, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        let id = a[1].as_i32()?;
        let ty = access(e, p, |v| v.raw_type)?;
        let (hot, keyboard) = { let g = super::state::gui(e)?; (g.hot, g.keyboard) };
        let hidden = match ty {
            0 | 1 | 3 => hot != 0 && hot != id,
            4 | 5 => keyboard != 0 && keyboard != id,
            _ => false,
        };
        Ok(Some(Value::I32(if hidden { 11 } else { ty })))
    });
    on(vm, e, EVENT, &["get_rawType"], 0, false, |e, vm, a| {
        Ok(Some(Value::I32(access(e, ptr(vm, &a[0])?, |v| {
            v.raw_type
        })?)))
    });
    macro_rules! integer {
        ($field:ident, $name:literal, $ty:ty) => {{
            on(
                vm,
                e,
                EVENT,
                &[concat!("get_", $name)],
                0,
                false,
                |e, vm, a| {
                    Ok(Some(Value::I32(access(e, ptr(vm, &a[0])?, |v| {
                        i32::from(v.$field)
                    })?)))
                },
            );
            on(
                vm,
                e,
                EVENT,
                &[concat!("set_", $name)],
                1,
                false,
                |e, vm, a| {
                    let n = a[1].as_i32()? as $ty;
                    access(e, ptr(vm, &a[0])?, |v| v.$field = n)?;
                    Ok(None)
                },
            );
        }};
    }
    integer!(display_index, "displayIndex", i32);
    integer!(button, "button", i32);
    integer!(modifiers, "modifiers", i32);
    integer!(click_count, "clickCount", i32);
    integer!(pointer_type, "pointerType", i32);
    integer!(character, "character", u16);
    integer!(key_code, "keyCode", u16);
    on(vm, e, EVENT, &["get_pressure"], 0, false, |e, vm, a| {
        Ok(Some(Value::F32(access(e, ptr(vm, &a[0])?, |v| {
            v.pressure
        })?)))
    });
    on(vm, e, EVENT, &["set_pressure"], 1, false, |e, vm, a| {
        let value = crate::native::math::f32_arg(&a[1])?;
        access(e, ptr(vm, &a[0])?, |v| v.pressure = value)?;
        Ok(None)
    });
    for (getter, old_getter, setter, old_setter, delta) in [
        (
            "get_mousePosition_Injected",
            "Internal_GetMousePosition",
            "set_mousePosition_Injected",
            "INTERNAL_CALL_Internal_SetMousePosition",
            false,
        ),
        (
            "get_delta_Injected",
            "Internal_GetMouseDelta",
            "set_delta_Injected",
            "INTERNAL_CALL_Internal_SetMouseDelta",
            true,
        ),
    ] {
        on(
            vm,
            e,
            EVENT,
            &[getter, old_getter],
            1,
            false,
            move |e, vm, a| {
                let value = access(
                    e,
                    ptr(vm, &a[0])?,
                    |v| if delta { v.delta } else { v.mouse },
                )?;
                e.layouts.put_vec2(vm, &a[1], value)?;
                Ok(None)
            },
        );
        let write = move |e: &Engine, vm: &mut Runtime, a: &[Value]| {
            let value = e.layouts.vec2(vm, &a[1])?;
            access(e, ptr(vm, &a[0])?, |v| {
                if delta {
                    v.delta = value
                } else {
                    v.mouse = value
                }
            })?;
            Ok(None)
        };
        on(vm, e, EVENT, &[setter], 1, false, write);
        on(vm, e, EVENT, &[old_setter], 2, true, write);
    }
}
