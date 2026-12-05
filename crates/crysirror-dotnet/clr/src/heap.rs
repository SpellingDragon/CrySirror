//! An exact, non-moving mark-and-sweep managed heap.
//!
//! Collection is explicit: the executor calls it at a safe point with all
//! live frame and static values. Allocating does not unexpectedly collect
//! temporary references. Cycles are reclaimed without reference counting.

use crate::platform::Counter64;
use crate::fast_hash::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};

pub use crate::value::{DelegateTarget, ObjectData};
use crate::value::{ObjectRef, Value};
use crate::{Error, Result};

#[cfg(test)]
mod budget_tests;
mod budgets;
mod gc_control;
pub use gc_control::GcControlStats;
pub(crate) use gc_control::NoGcFailure;
pub(crate) use gc_control::MAX_NO_GC_BYTES;
#[cfg(test)]
mod handle_tests;
mod handles;
mod native_storage;
mod metadata_roots;
pub(crate) use metadata_roots::MetadataRoots;
mod weak;
pub(crate) use handles::GcHandleKind;
use handles::NativeHandle;
use native_storage::NativeStorage;
pub(crate) use native_storage::is_native_padding_field;
pub(crate) use native_storage::terminated_native_bytes;
pub(crate) use native_storage::{
    decode_native_value, encode_native_value, NativeObjectLayout, NativeScalar, NativeValueKind,
    NativeValueLayout,
};
#[cfg(test)]
mod weak_tests;
use weak::{EphemeronTable, ManagedWeakTarget};

static NEXT_HEAP_ID: Counter64 = Counter64::new(1);

#[derive(Clone, Debug, Default)]
pub struct HeapConfig {
    /// An optional host-selected object limit. No policy limit is imposed by
    /// default; the handle representation can address up to 2^32 slots.
    pub max_objects: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeapStats {
    pub live_objects: usize,
    pub allocated_objects: u64,
    pub reclaimed_objects: u64,
    pub collections: u64,
    pub slots: usize,
    /// Independent root registrations, not the number of cloned handles.
    pub root_registrations: usize,
    pub rooted_objects: usize,
    pub pinned_objects: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GcStats {
    pub before_objects: usize,
    pub live_objects: usize,
    pub reclaimed_objects: usize,
    pub rooted_objects: usize,
    pub pinned_objects: usize,
}

#[derive(Debug)]
struct Slot {
    generation: u32,
    // Slot-vector growth must not relocate an object's storage.
    data: Option<Box<ObjectData>>,
}

#[derive(Clone, Copy, Debug)]
struct RootEntry {
    object: ObjectRef,
    pinned: bool,
}

#[derive(Debug, Default)]
struct RootTable {
    next_id: u64,
    entries: HashMap<u64, RootEntry>,
}

#[derive(Debug)]
struct RootRegistration {
    id: u64,
    object: ObjectRef,
    table: Weak<Mutex<RootTable>>,
}

impl Drop for RootRegistration {
    fn drop(&mut self) {
        if let Some(table) = self.table.upgrade() {
            // Root cleanup must also succeed during unwinding.
            let mut table = table.lock().unwrap_or_else(|error| error.into_inner());
            table.entries.remove(&self.id);
        }
    }
}

/// A host root that remains registered until the last clone is dropped.
///
/// The registration stores identities only, never references into the heap.
/// It may safely outlive the heap; any later use of its identity in another
/// heap is rejected by the heap-id check.
#[derive(Clone, Debug)]
pub struct RootedObject {
    registration: Arc<RootRegistration>,
}

impl RootedObject {
    pub fn object(&self) -> ObjectRef {
        self.registration.object
    }
}

/// A rooted object that must not move if a relocating collector is added.
///
/// This collector does not move any object. The distinct registration records
/// the pinning contract rather than exposing an unstable native address.
#[derive(Clone, Debug)]
pub struct PinnedObject {
    registration: Arc<RootRegistration>,
}

impl PinnedObject {
    pub fn object(&self) -> ObjectRef {
        self.registration.object
    }
}

/// A weak identity. It does not keep its object alive or expose freed storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WeakObject {
    object: ObjectRef,
}

impl WeakObject {
    pub fn object(&self) -> ObjectRef {
        self.object
    }

    /// Root a live target, or return `None` if it was collected. A different
    /// heap is an error rather than an unrelated missing target.
    pub fn upgrade(&self, heap: &Heap) -> Result<Option<RootedObject>> {
        heap.check_heap(self.object)?;
        if heap.is_live(self.object) {
            heap.root(self.object).map(Some)
        } else {
            Ok(None)
        }
    }
}

#[derive(Debug)]
pub struct Heap {
    id: u64,
    config: HeapConfig,
    resource_limits: crate::resource_limits::HeapResourceLimits,
    slots: Vec<Slot>,
    free: Vec<u32>,
    roots: Arc<Mutex<RootTable>>,
    live_objects: usize,
    allocated_objects: u64,
    reclaimed_objects: u64,
    collections: u64,
    gc_control: gc_control::GcControl,
    // These identities are NOT unconditional GC roots. The collector owns
    // their short/long-weak and conditional-edge phases explicitly.
    weak_targets: HashMap<ObjectRef, ManagedWeakTarget>,
    ephemerons: HashMap<ObjectRef, EphemeronTable>,
    gc_handles: HashMap<isize, NativeHandle>,
    native_pins: HashMap<ObjectRef, NativeStorage>,
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

impl Heap {
    pub fn new() -> Self {
        Self::with_config(HeapConfig::default())
    }

    pub fn with_config(config: HeapConfig) -> Self {
        // Never wrap: reuse could make a handle from a destroyed runtime valid
        // in a different runtime. Exhaustion requires creating 2^64 heaps.
        let id = NEXT_HEAP_ID
            .next()
            .expect("managed heap identity space exhausted");
        Self {
            id,
            config,
            resource_limits: crate::resource_limits::HeapResourceLimits::default(),
            slots: Vec::new(),
            free: Vec::new(),
            roots: Arc::new(Mutex::new(RootTable::default())),
            live_objects: 0,
            allocated_objects: 0,
            reclaimed_objects: 0,
            collections: 0,
            gc_control: gc_control::GcControl::default(),
            weak_targets: HashMap::default(),
            ephemerons: HashMap::default(),
            gc_handles: HashMap::default(),
            native_pins: HashMap::default(),
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn allocate(&mut self, data: ObjectData) -> Result<ObjectRef> {
        if self
            .config
            .max_objects
            .is_some_and(|limit| self.live_objects >= limit)
        {
            return Err(Error::ResourceLimit(
                "host-selected managed object limit reached".into(),
            ));
        }
        self.validate_shape(&data)?;
        // Reject stale/foreign children before publishing this object. Writes
        // through get_mut are checked again when traced during collection.
        let mut invalid = None;
        data.visit_object_refs(|object| {
            if invalid.is_none() {
                invalid = self.get(object).err();
            }
        });
        if let Some(error) = invalid {
            return Err(error);
        }
        self.check_allocation_budget(&data)?;
        let allocation_charge = self.prepare_gc_allocation(&data)?;

        let object = if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            debug_assert!(slot.data.is_none());
            slot.data = Some(Box::new(data));
            ObjectRef {
                heap_id: self.id,
                slot: index,
                generation: slot.generation,
            }
        } else {
            let index = u32::try_from(self.slots.len()).map_err(|_| {
                Error::ResourceLimit("managed object handle index space exhausted".into())
            })?;
            self.slots
                .try_reserve(1)
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
            self.slots.push(Slot {
                generation: 1,
                data: Some(Box::new(data)),
            });
            ObjectRef {
                heap_id: self.id,
                slot: index,
                generation: 1,
            }
        };
        self.live_objects += 1;
        self.allocated_objects = self.allocated_objects.saturating_add(1);
        self.commit_gc_allocation(allocation_charge);
        Ok(object)
    }

    pub fn get(&self, object: ObjectRef) -> Result<&ObjectData> {
        let index = self.index(object)?;
        // index() verifies both generation and occupancy.
        Ok(self.slots[index]
            .data
            .as_deref()
            .expect("validated occupied slot"))
    }

    /// Mutate an object without relocating it. Callers must preserve array
    /// shape and store only live references belonging to this heap. Collection
    /// validates references before changing liveness, and fails atomically if
    /// a malformed edge is found.
    ///
    /// This low-level embedding escape hatch does not enforce resource limits
    /// on mutations. [`Self::resource_usage`] measures its resulting owned
    /// storage, but cannot retroactively reject an unchecked write. Use
    /// [`Self::replace_data`] or [`Self::mutate_data`] when a mutation must be
    /// admitted transactionally under the configured heap policy.
    pub fn get_mut(&mut self, object: ObjectRef) -> Result<&mut ObjectData> {
        let index = self.index(object)?;
        Ok(self.slots[index]
            .data
            .as_deref_mut()
            .expect("validated occupied slot"))
    }

    pub fn is_live(&self, object: ObjectRef) -> bool {
        self.index(object).is_ok()
    }

    pub fn root(&self, object: ObjectRef) -> Result<RootedObject> {
        Ok(RootedObject {
            registration: self.register_root(object, false)?,
        })
    }

    pub fn pin(&self, object: ObjectRef) -> Result<PinnedObject> {
        Ok(PinnedObject {
            registration: self.register_root(object, true)?,
        })
    }

    pub fn downgrade(&self, object: ObjectRef) -> Result<WeakObject> {
        self.index(object)?;
        Ok(WeakObject { object })
    }

    fn register_root(&self, object: ObjectRef, pinned: bool) -> Result<Arc<RootRegistration>> {
        self.index(object)?;
        let mut roots = self.roots.lock().unwrap_or_else(|error| error.into_inner());
        let id = roots.next_id;
        let next_id = id.checked_add(1).ok_or_else(|| {
            Error::ResourceLimit("managed root registration identity space exhausted".into())
        })?;
        roots
            .entries
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let registration = Arc::new(RootRegistration {
            id,
            object,
            table: Arc::downgrade(&self.roots),
        });
        roots.entries.insert(id, RootEntry { object, pinned });
        roots.next_id = next_id;
        Ok(registration)
    }

    /// Trace explicit VM roots and RAII host roots, then reclaim unreachable
    /// objects. Invalid/stale/foreign reachable references abort the collection
    /// before any object is reclaimed. Root removal during collection can only
    /// retain an object for one extra cycle.
    pub fn collect(&mut self, vm_roots: &[Value]) -> Result<GcStats> {
        self.collect_with_finalizers(vm_roots, &[])
            .map(|(stats, _)| stats)
    }

    /// Runtime finalization adds a second reachability pass. Select all
    /// unreachable candidates before marking any of them: a finalizable
    /// object's references must not hide another candidate in the same cycle.
    pub(crate) fn collect_with_finalizers(
        &mut self,
        vm_roots: &[Value],
        candidates: &[ObjectRef],
    ) -> Result<(GcStats, Vec<ObjectRef>)> {
        let (stats, ready, _) =
            self.collect_with_finalizer_policy(vm_roots, candidates, &HashMap::default())?;
        Ok((stats, ready))
    }

    /// Suppression is consumed only for candidates unreachable from ordinary
    /// roots, before finalizer promotion. A true policy value suppresses the
    /// candidate entirely; false leaves additional registrations to execute.
    pub(crate) fn collect_with_finalizer_policy(
        &mut self,
        vm_roots: &[Value],
        candidates: &[ObjectRef],
        suppressed: &HashMap<ObjectRef, bool>,
    ) -> Result<(GcStats, Vec<ObjectRef>, Vec<ObjectRef>)> {
        self.collect_with_metadata_policy(vm_roots, candidates, suppressed, &MetadataRoots::default())
    }

    pub(crate) fn collect_with_metadata_policy(
        &mut self,
        vm_roots: &[Value],
        candidates: &[ObjectRef],
        suppressed: &HashMap<ObjectRef, bool>,
        metadata: &MetadataRoots,
    ) -> Result<(GcStats, Vec<ObjectRef>, Vec<ObjectRef>)> {
        // Collection remains available on targets without a host clock.
        let gc_started = crate::platform::instant_now().ok();
        let root_entries: Vec<_> = {
            let roots = self.roots.lock().unwrap_or_else(|error| error.into_inner());
            roots.entries.values().copied().collect()
        };
        let rooted_objects = root_entries
            .iter()
            .map(|entry| entry.object)
            .collect::<HashSet<_>>()
            .len();
        let pinned_objects = root_entries
            .iter()
            .filter(|entry| entry.pinned)
            .map(|entry| entry.object)
            .collect::<HashSet<_>>()
            .len();

        let mut marked = Vec::new();
        marked
            .try_reserve_exact(self.slots.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        marked.resize(self.slots.len(), false);
        let mut pending: Vec<ObjectRef> = root_entries.iter().map(|entry| entry.object).collect();
        for value in vm_roots {
            value.visit_object_refs(|object| pending.push(object));
            metadata.value_roots(value, &mut pending);
        }

        // An ephemeron needs BOTH its table owner and its primary key. Index
        // by both prerequisites so a newly marked owner/key activates its
        // dependents, including chains that cross several tables.
        let mut dependencies: HashMap<_, Vec<_>> = HashMap::default();
        let count = self.ephemerons.values().try_fold(0usize, |count, table| {
            count
                .checked_add(table.entries.len())
                .ok_or_else(|| Error::ResourceLimit("ephemeron edge count overflow".into()))
        })?;
        dependencies
            .try_reserve(count.saturating_mul(2))
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for (&owner, table) in &self.ephemerons {
            for (&key, entry) in &table.entries {
                let edge = (owner, key, entry.value);
                let list = dependencies.entry(owner).or_default();
                list.try_reserve(1)
                    .map_err(|error| Error::ResourceLimit(error.to_string()))?;
                list.push(edge);
                if key != owner {
                    let list = dependencies.entry(key).or_default();
                    list.try_reserve(1)
                        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
                    list.push(edge);
                }
            }
        }
        self.mark_with_ephemerons(&mut marked, &mut pending, &dependencies, metadata)?;

        // Short weak references are severed BEFORE finalizable objects and
        // their graphs are promoted. Keep the decision separate from mutation:
        // a bad edge in the finalization pass must leave handles unchanged.
        let mut short_dead = Vec::new();
        short_dead
            .try_reserve(self.weak_targets.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for (&owner, entry) in &self.weak_targets {
            if !entry.track_resurrection {
                if let Some(target) = entry.target {
                    if !marked[self.index(target)?] {
                        short_dead.push(owner);
                    }
                }
            }
        }

        let mut short_handles = Vec::new();
        short_handles
            .try_reserve(self.gc_handles.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for (&id, handle) in &self.gc_handles {
            if handle.kind == GcHandleKind::Weak {
                if let Some(target) = handle.target {
                    if !marked[self.index(target)?] {
                        short_handles.push(id);
                    }
                }
            }
        }

        let mut ready = Vec::new();
        ready
            .try_reserve(candidates.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let mut consumed_suppression = Vec::new();
        consumed_suppression
            .try_reserve(suppressed.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for &object in candidates {
            if metadata.late_finalizers.contains(&object) { continue; }
            if !marked[self.index(object)?] {
                if let Some(skip_entirely) = suppressed.get(&object) {
                    consumed_suppression.push(object);
                    if *skip_entirely {
                        continue;
                    }
                }
                ready.push(object);
            }
        }
        pending.extend(ready.iter().copied());
        self.mark_with_ephemerons(&mut marked, &mut pending, &dependencies, metadata)?;
        // Loader scouts are candidates only after ordinary finalizer graphs
        // have been promoted: a pending private destructor still owns its
        // executable image and its context, even with no ordinary roots.
        for &object in candidates {
            if !metadata.late_finalizers.contains(&object) || marked[self.index(object)?] { continue; }
            if let Some(skip_entirely) = suppressed.get(&object) {
                consumed_suppression.push(object);
                if *skip_entirely { continue; }
            }
            ready.push(object);
            pending.push(object);
        }
        self.mark_with_ephemerons(&mut marked, &mut pending, &dependencies, metadata)?;

        let before_objects = self.live_objects;
        let reclaimable = self
            .slots
            .iter()
            .zip(&marked)
            .filter(|(slot, marked)| slot.data.is_some() && !**marked)
            .count();
        self.free
            .try_reserve(reclaimable)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        // All validation and fallible allocation is complete. Publish weak
        // clearing, conditional-edge pruning and object reclamation together.
        for owner in short_dead {
            self.weak_targets
                .get_mut(&owner)
                .expect("stable weak owner")
                .target = None;
        }
        for id in short_handles {
            self.gc_handles
                .get_mut(&id)
                .expect("stable explicit handle")
                .target = None;
        }
        for handle in self.gc_handles.values_mut() {
            if handle
                .target
                .is_some_and(|target| !marked[target.slot as usize])
            {
                handle.target = None;
            }
        }
        self.weak_targets.retain(|owner, entry| {
            if !marked[owner.slot as usize] {
                return false;
            }
            if entry
                .target
                .is_some_and(|target| !marked[target.slot as usize])
            {
                entry.target = None;
            }
            true
        });
        self.ephemerons.retain(|owner, table| {
            if !marked[owner.slot as usize] {
                return false;
            }
            table.entries.retain(|key, _| marked[key.slot as usize]);
            table.order.retain(|(ordinal, key)| {
                table
                    .entries
                    .get(key)
                    .is_some_and(|entry| entry.ordinal == *ordinal)
            });
            true
        });
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.data.is_some() && !marked[index] {
                slot.data = None;
                // Retire a slot on generation exhaustion. Wrapping would make
                // an ancient stale handle alias a newly allocated object.
                if let Some(next) = slot.generation.checked_add(1) {
                    slot.generation = next;
                    self.free.push(index as u32);
                }
            }
        }
        self.live_objects -= reclaimable;
        self.reclaimed_objects = self.reclaimed_objects.saturating_add(reclaimable as u64);
        self.collections = self.collections.saturating_add(1);
        let elapsed = gc_started.and_then(|start| crate::platform::instant_now().ok()
            .map(|end| end.saturating_duration_since(start)));
        self.record_gc_collection(elapsed);
        Ok((
            GcStats {
                before_objects,
                live_objects: self.live_objects,
                reclaimed_objects: reclaimable,
                rooted_objects,
                pinned_objects,
            },
            ready,
            consumed_suppression,
        ))
    }

    pub fn live_object_count(&self) -> usize {
        self.live_objects
    }
    pub fn stats(&self) -> HeapStats {
        let roots = self.roots.lock().unwrap_or_else(|error| error.into_inner());
        HeapStats {
            live_objects: self.live_objects,
            allocated_objects: self.allocated_objects,
            reclaimed_objects: self.reclaimed_objects,
            collections: self.collections,
            slots: self.slots.len(),
            root_registrations: roots.entries.len(),
            rooted_objects: roots
                .entries
                .values()
                .map(|entry| entry.object)
                .collect::<HashSet<_>>()
                .len(),
            pinned_objects: roots
                .entries
                .values()
                .filter(|entry| entry.pinned)
                .map(|entry| entry.object)
                .collect::<HashSet<_>>()
                .len(),
        }
    }

    fn check_heap(&self, object: ObjectRef) -> Result<()> {
        if object.heap_id != self.id {
            return Err(Error::InvalidHandle(format!(
                "object belongs to heap {}, expected {}",
                object.heap_id, self.id
            )));
        }
        Ok(())
    }

    fn index(&self, object: ObjectRef) -> Result<usize> {
        self.check_heap(object)?;
        let index = object.slot as usize;
        let valid = self
            .slots
            .get(index)
            .is_some_and(|slot| slot.generation == object.generation && slot.data.is_some());
        if !valid {
            return Err(Error::InvalidHandle(format!(
                "stale or unknown object slot {} generation {}",
                object.slot, object.generation
            )));
        }
        Ok(index)
    }

    fn validate_shape(&self, data: &ObjectData) -> Result<()> {
        if let ObjectData::Array {
            lengths,
            lower_bounds,
            elements,
            ..
        } = data
        {
            if lengths.is_empty() || lower_bounds.len() != lengths.len() {
                return Err(Error::InvalidProgram(
                    "array rank and bounds disagree".into(),
                ));
            }
            let count = lengths
                .iter()
                .try_fold(1usize, |count, length| count.checked_mul(*length))
                .ok_or_else(|| {
                    Error::ResourceLimit("array dimensions overflow address space".into())
                })?;
            if count != elements.len() {
                return Err(Error::InvalidProgram(
                    "array dimensions and storage length disagree".into(),
                ));
            }
            for (&length, &lower) in lengths.iter().zip(lower_bounds) {
                if length > 0 {
                    let span = isize::try_from(length - 1).map_err(|_| {
                        Error::ResourceLimit("array bound exceeds native integer range".into())
                    })?;
                    if lower.checked_add(span).is_none() {
                        return Err(Error::ResourceLimit(
                            "array upper bound overflows native integer".into(),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhausted_generation_retires_slot_instead_of_wrapping() {
        let mut heap = Heap::new();
        let object = heap.allocate(ObjectData::String(Vec::new())).unwrap();
        heap.slots[object.slot as usize].generation = u32::MAX;
        heap.collect(&[]).unwrap();
        let replacement = heap.allocate(ObjectData::String(Vec::new())).unwrap();
        assert_ne!(replacement.slot, object.slot);
        assert!(heap
            .get(ObjectRef {
                generation: u32::MAX,
                ..object
            })
            .is_err());
    }
}
