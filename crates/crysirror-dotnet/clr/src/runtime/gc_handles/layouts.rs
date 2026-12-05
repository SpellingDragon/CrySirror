use super::*;

fn references() -> Error {
    managed(
        "System.ArgumentException",
        "object contains managed references",
    )
}
fn align_up(value: usize, align: usize) -> Result<usize> {
    value
        .checked_add(align - 1)
        .map(|value| value & !(align - 1))
        .ok_or_else(|| Error::ResourceLimit("native layout size overflow".into()))
}

impl Runtime {
    pub(crate) fn reference_free_value_layout(&mut self, ty: &TypeHandle) -> Result<NativeValueLayout> {
        if matches!(self.compound_elements.get(ty),Some((_,CompoundTypeKind::Pointer))) {
            return Ok(NativeScalar::NativeInt.layout());
        }
        self.native_value_layout(ty, &mut HashSet::default(), false, true)
    }

    pub(in crate::runtime) fn gc_object_layout(&mut self, object: ObjectRef) -> Result<NativeObjectLayout> {
        enum Shape {
            Array(TypeHandle, usize),
            Boxed(TypeHandle),
            Instance(TypeHandle),
            String(usize),
            Invalid,
        }
        let shape = match self.heap.get(object)? {
            ObjectData::Array {
                element_type,
                elements,
                ..
            } => Shape::Array(element_type.clone(), elements.len()),
            ObjectData::Boxed { ty, .. } => Shape::Boxed(ty.clone()),
            ObjectData::Instance { ty, .. } => Shape::Instance(ty.clone()),
            ObjectData::String(text) => Shape::String(text.len()),
            _ => Shape::Invalid,
        };
        Ok(match shape {
            Shape::Array(ty, length) => NativeObjectLayout::Array {
                element: self.gc_native_layout(&ty, &mut HashSet::default(), false)?,
                length,
            },
            Shape::Boxed(ty) => {
                NativeObjectLayout::Boxed(self.gc_native_layout(&ty, &mut HashSet::default(), false)?)
            }
            Shape::Instance(ty) => NativeObjectLayout::Instance(self.gc_native_layout(
                &ty,
                &mut HashSet::default(),
                true,
            )?),
            Shape::String(length) => NativeObjectLayout::String { length },
            Shape::Invalid => return Err(references()),
        })
    }

    fn gc_native_layout(
        &mut self,
        ty: &TypeHandle,
        visiting: &mut HashSet<TypeHandle>,
        instance: bool,
    ) -> Result<NativeValueLayout> {
        self.native_value_layout(ty, visiting, instance, false)
    }

    fn native_value_layout(
        &mut self,
        ty: &TypeHandle,
        visiting: &mut HashSet<TypeHandle>,
        instance: bool,
        intrinsic_values: bool,
    ) -> Result<NativeValueLayout> {
        if let Some(storage) = self.enum_storage_type(ty)? {
            return self.native_value_layout(&storage, visiting, false, intrinsic_values);
        }
        if ty.is_builtin() {
            // Binary value codecs do not expand the independently validated
            // GCHandle pin/mirror surface. Intrinsic payload words acquire a
            // native layout only at this explicit MemoryMarshal boundary.
            if intrinsic_values && ty.generic_args.is_empty() {
                let name = self.base_type_name(ty)?;
                if let Some(layout) = numeric_types::native_value_layout(ty, &name) {
                    return Ok(layout);
                }
                if name == "System.Decimal" {
                    return Ok(decimal::native_value_layout(ty));
                }
                if name == "System.TimeSpan" {
                    return Ok(time::timespan_native_layout(ty));
                }
            }
            let scalar = match ty.token {
                2 | 5 => NativeScalar::U8,
                4 => NativeScalar::I8,
                3 | 7 => NativeScalar::U16,
                6 => NativeScalar::I16,
                8 => NativeScalar::I32,
                9 => NativeScalar::U32,
                10 | 11 => NativeScalar::I64,
                12 => NativeScalar::F32,
                13 => NativeScalar::F64,
                24 | 25 => NativeScalar::NativeInt,
                28 if instance => {
                    return Ok(NativeValueLayout {
                        size: 1,
                        align: 1,
                        kind: NativeValueKind::Fields(vec![]),
                    })
                }
                _ if !self.is_value_type(ty)? => return Err(references()),
                _ => {
                    return Err(Error::Unsupported(format!(
                        "pinned builtin value layout {}",
                        self.type_name(ty)?
                    )))
                }
            };
            return Ok(scalar.layout());
        }
        if !instance && !self.is_value_type(ty)? {
            return Err(references());
        }
        if !visiting.insert(ty.clone()) {
            return Err(Error::TypeLoad("recursive native value layout".into()));
        }
        let definition = self.assembly(ty.assembly)?.type_def(ty.token)?.clone();
        let class_layout = self
            .assembly(ty.assembly)?
            .class_layouts
            .iter()
            .find(|layout| layout.parent == ty.token)
            .cloned();
        let packing = class_layout
            .as_ref()
            .map(|layout| layout.packing_size as usize)
            .filter(|&packing| packing != 0)
            // CoreCLR's default layout packing is 64. The older pin surface
            // has only fields of at most eight-byte alignment and retains its
            // existing policy; intrinsic Int128 codecs need the real default.
            .unwrap_or(if intrinsic_values { 64 } else { 8 });
        if !packing.is_power_of_two() || packing > 128 {
            return Err(Error::TypeLoad("invalid sequential layout packing".into()));
        }
        let mut fields = Vec::new();
        let mut size = 0usize;
        let mut alignment = 1usize;
        let explicit = definition.flags & 0x18 == 0x10;
        // Check fields before layout policy so managed-reference containment
        // retains the CLR ArgumentException even for an auto-layout class.
        for token in &definition.fields {
            let metadata = self.assembly(ty.assembly)?.field(*token)?.clone();
            if metadata.flags & 0x10 != 0 {
                continue;
            }
            if matches!(metadata.ty,TypeSig::ByRef(_))
                || !intrinsic_values && matches!(metadata.ty,TypeSig::Ptr(_) | TypeSig::FnPtr(_)) {
                return Err(Error::Unsupported(
                    "pinned pointer/byref field layout".into(),
                ));
            }
            let layout = if matches!(metadata.ty,TypeSig::Ptr(_) | TypeSig::FnPtr(_)) {
                NativeScalar::NativeInt.layout()
            } else {
                let field_ty = self.resolve_sig(ty.assembly, &metadata.ty, &ty.generic_args, &[])?;
                self.native_value_layout(&field_ty, visiting, false, intrinsic_values)?
            };
            let field_align = layout.align.min(packing);
            let offset = if explicit {
                self.assembly(ty.assembly)?.field_layouts.iter().find(|entry|entry.field==*token)
                    .map(|entry|entry.offset as usize).ok_or_else(||Error::TypeLoad("explicit instance field lacks offset".into()))?
            } else { align_up(size, field_align)? };
            let end = offset
                .checked_add(layout.size)
                .ok_or_else(|| Error::ResourceLimit("native layout size overflow".into()))?;
            size=size.max(end);
            alignment = alignment.max(field_align);
            fields.push((
                FieldHandle::new(ty.assembly, *token, ty.clone()),
                offset,
                layout,
            ));
        }
        if definition.flags & 0x18 != 0x08 && !(explicit && intrinsic_values) {
            return Err(Error::Unsupported(
                "pinned managed type requires sequential reference-free layout".into(),
            ));
        }
        if let Some(base) = definition.extends {
            let base = self.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
            if !base.is_builtin()
                || !matches!(
                    self.base_type_name(&base)?.as_str(),
                    "System.Object" | "System.ValueType"
                )
            {
                return Err(Error::Unsupported(
                    "pinned inherited sequential layout".into(),
                ));
            }
        }
        size = align_up(size, alignment)?
            .max(
                class_layout
                    .map(|layout| layout.class_size as usize)
                    .unwrap_or(0),
            )
            .max(1);
        visiting.remove(ty);
        Ok(NativeValueLayout {
            size,
            align: alignment,
            kind: NativeValueKind::Fields(fields),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[repr(C)]
    struct Pair {
        a: i32,
        b: i64,
    }
    #[repr(C)]
    struct Nested {
        pair: Pair,
        c: i16,
    }
    #[repr(C, packed)]
    struct Packed {
        a: u8,
        b: i32,
        c: i16,
    }

    #[test]
    fn platform_native_layout_matches_target_c_abi_and_explicit_packing() {
        let mut vm = Runtime::new();
        let assembly = vm
            .load_assembly(include_bytes!(
                "../../../tests/fixtures/GCHandlesFixture.dll"
            ))
            .unwrap();
        for (name, size, align, offsets, instance) in [
            (
                "Pair",
                size_of::<Pair>(),
                align_of::<Pair>(),
                vec![offset_of!(Pair, a), offset_of!(Pair, b)],
                false,
            ),
            (
                "Nested",
                size_of::<Nested>(),
                align_of::<Nested>(),
                vec![offset_of!(Nested, pair), offset_of!(Nested, c)],
                false,
            ),
            (
                "Packed",
                size_of::<Packed>(),
                align_of::<Packed>(),
                vec![
                    offset_of!(Packed, a),
                    offset_of!(Packed, b),
                    offset_of!(Packed, c),
                ],
                false,
            ),
            (
                "PlainLayout",
                size_of::<Pair>(),
                align_of::<Pair>(),
                vec![offset_of!(Pair, a), offset_of!(Pair, b)],
                true,
            ),
        ] {
            let ty = vm
                .find_type(assembly, &format!("GCHandlesFixtures.{name}"))
                .unwrap();
            let layout = vm
                .gc_native_layout(&ty, &mut HashSet::default(), instance)
                .unwrap();
            assert_eq!((layout.size, layout.align), (size, align), "{name}");
            let NativeValueKind::Fields(fields) = layout.kind else {
                panic!("{name} is not a field layout");
            };
            assert_eq!(
                fields
                    .iter()
                    .map(|(_, offset, _)| *offset)
                    .collect::<Vec<_>>(),
                offsets,
                "{name}"
            );
        }
    }
}
