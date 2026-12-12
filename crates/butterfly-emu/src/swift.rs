//! Swift runtime entry points, the first set: heap allocation, reference counting, lazy
//! globals (`swift_once`), and access and throw hooks.
//!
//! Objects get a 16-byte header, as in the Swift ABI: the metadata pointer, then the
//! strong count. Memory is not freed yet, so `swift_release` only lowers the count.
//! Objects outside the Swift heap (for example Objective-C objects) are left alone.

use crate::{EmuError, HostFn, Machine, HEAP_BASE, HEAP_SIZE};
use std::collections::HashMap;

/// Offset of the strong count inside an object's header.
const COUNT_OFFSET: u64 = 8;

/// Registers the Swift runtime functions in `host`.
pub(crate) fn register(host: &mut HashMap<&'static str, HostFn>) {
    host.insert("_swift_allocObject", alloc_object);
    host.insert("_swift_slowAlloc", slow_alloc);
    host.insert("_swift_slowDealloc", zero);
    host.insert("_swift_deallocObject", zero);
    host.insert("_swift_retain", retain);
    host.insert("_swift_bridgeObjectRetain", retain);
    host.insert("_swift_unknownObjectRetain", retain);
    host.insert("_swift_retain_n", retain_n);
    host.insert("_swift_bridgeObjectRetain_n", retain_n);
    host.insert("_swift_release", release);
    host.insert("_swift_bridgeObjectRelease", release);
    host.insert("_swift_unknownObjectRelease", release);
    host.insert("_swift_release_n", release_n);
    host.insert("_swift_bridgeObjectRelease_n", release_n);
    host.insert("_swift_isUniquelyReferenced_nonNull_native", is_uniquely_referenced);
    host.insert("_swift_isUniquelyReferenced_native", is_uniquely_referenced);
    host.insert("_swift_once", once);
    host.insert("_swift_getSingletonMetadata", singleton_metadata);
    host.insert("_swift_getWitnessTable", witness_table);
    host.insert("_swift_allocBox", alloc_box);
    host.insert("_swift_allocEmptyBox", alloc_empty_box);
    host.insert("_swift_projectBox", project_box);
    host.insert("_swift_bufferAllocate", buffer_allocate);
    host.insert("_swift_getObjectType", object_type);
    host.insert("_swift_getDynamicType", object_type);
    host.insert("_swift_weakInit", weak_init);
    host.insert("_swift_weakAssign", weak_assign);
    host.insert("_swift_weakDestroy", zero);
    host.insert("_swift_weakLoadStrong", weak_load_strong);
    host.insert("_swift_unownedRetain", retain);
    host.insert("_swift_unownedRelease", release);
    host.insert("_swift_unownedRetainStrong", retain);
    host.insert("_swift_stdlib_random", stdlib_random);
    host.insert("_swift_errorRetain", retain);
    host.insert("_swift_errorRelease", release);
    host.insert("_swift_initStaticObject", init_object);
    host.insert("_swift_initStackObject", init_object);
    host.insert("_swift_task_alloc", slow_alloc);
    host.insert("_swift_task_dealloc", zero);
    host.insert("_swift_coroFrameAlloc", slow_alloc);
    host.insert("_swift_defaultActor_initialize", zero);
    host.insert("_swift_defaultActor_destroy", zero);
    host.insert("_swift_defaultActor_deallocate", zero);
    host.insert("_swift_isEscapingClosureAtFileLocation", zero);
    host.insert("_swift_unexpectedError", unexpected_error);
    host.insert("_swift_deletedMethodError", deleted_method_error);
    host.insert("_swift_deletedAsyncMethodErrorTu", deleted_method_error);
    host.insert("_swift_beginAccess", zero);
    host.insert("_swift_endAccess", zero);
    host.insert("_swift_willThrow", zero);
    host.insert("_swift_setDeallocating", zero);
    host.insert("_swift_stdlib_isStackAllocationSafe", one);
}

fn zero(_: &mut Machine) -> Result<u64, EmuError> {
    Ok(0)
}

fn one(_: &mut Machine) -> Result<u64, EmuError> {
    Ok(1)
}

fn in_heap(address: u64) -> bool {
    (HEAP_BASE..HEAP_BASE + HEAP_SIZE).contains(&address)
}

/// `void *swift_allocObject(const void *metadata, size_t size, size_t alignMask)`
fn alloc_object(machine: &mut Machine) -> Result<u64, EmuError> {
    let metadata = machine.arg(0)?;
    let size = machine.arg(1)?;
    let object = machine.heap_alloc(size)?;
    machine.write_u64(object, metadata)?;
    machine.write_u64(object + COUNT_OFFSET, 1)?;
    Ok(object)
}

/// `void *swift_slowAlloc(size_t size, size_t alignMask)`
fn slow_alloc(machine: &mut Machine) -> Result<u64, EmuError> {
    let size = machine.arg(0)?;
    machine.heap_alloc(size)
}

/// Adds `delta` to the strong count of `object`, if it is a Swift heap object.
fn adjust_count(machine: &mut Machine, object: u64, delta: i64) -> Result<(), EmuError> {
    if object == 0 || !in_heap(object) {
        return Ok(());
    }
    let count = machine.read_u64(object + COUNT_OFFSET)? as i64;
    machine.write_u64(object + COUNT_OFFSET, (count + delta).max(0) as u64)
}

/// `void *swift_retain(void *object)`
fn retain(machine: &mut Machine) -> Result<u64, EmuError> {
    let object = machine.arg(0)?;
    adjust_count(machine, object, 1)?;
    Ok(object)
}

/// `void *swift_retain_n(void *object, uint32_t n)`
fn retain_n(machine: &mut Machine) -> Result<u64, EmuError> {
    let object = machine.arg(0)?;
    let count = machine.arg(1)? as i64;
    adjust_count(machine, object, count)?;
    Ok(object)
}

/// `void swift_release(void *object)`
fn release(machine: &mut Machine) -> Result<u64, EmuError> {
    let object = machine.arg(0)?;
    adjust_count(machine, object, -1)?;
    Ok(0)
}

/// `void swift_release_n(void *object, uint32_t n)`
fn release_n(machine: &mut Machine) -> Result<u64, EmuError> {
    let object = machine.arg(0)?;
    let count = machine.arg(1)? as i64;
    adjust_count(machine, object, -count)?;
    Ok(0)
}

/// `bool swift_isUniquelyReferenced_nonNull_native(const void *object)`
fn is_uniquely_referenced(machine: &mut Machine) -> Result<u64, EmuError> {
    let object = machine.arg(0)?;
    if !in_heap(object) {
        return Ok(0);
    }
    Ok(u64::from(machine.read_u64(object + COUNT_OFFSET)? == 1))
}

/// `void swift_once(intptr_t *predicate, void (*fn)(void *), void *context)`
/// Runs `fn(context)` the first time only. The predicate word starts at zero.
fn once(machine: &mut Machine) -> Result<u64, EmuError> {
    let predicate = machine.arg(0)?;
    let function = machine.arg(1)?;
    let context = machine.arg(2)?;
    if machine.read_u64(predicate)? == 0 {
        machine.write_u64(predicate, 1)?;
        machine.set_reg(crate::sys::REG_X0, context)?;
        machine.redirect(function);
    }
    Ok(0)
}

/// `MetadataResponse swift_getSingletonMetadata(MetadataRequest request, const void *descriptor)`
/// Returns one metadata block per type descriptor, in x0, with the complete state (0) in x1.
/// The block holds the descriptor at offset 8. Its other fields are not filled in yet.
fn singleton_metadata(machine: &mut Machine) -> Result<u64, EmuError> {
    let descriptor = machine.arg(1)?;
    let key = if descriptor != 0 { descriptor } else { machine.arg(0)? };
    let metadata = match machine.swift_metadata.get(&key).copied() {
        Some(metadata) => metadata,
        None => {
            let metadata = machine.heap_alloc(64)?;
            machine.write_u64(metadata + 8, descriptor)?;
            machine.swift_metadata.insert(key, metadata);
            metadata
        }
    };
    machine.set_reg(crate::sys::REG_X0 + 1, 0)?;
    Ok(metadata)
}

/// `const void *swift_getWitnessTable(const void *conformance, const void *type, void **args)`
/// Returns one witness table per conformance. The table's first word is the conformance
/// descriptor; the witness slots after it are not filled in yet.
fn witness_table(machine: &mut Machine) -> Result<u64, EmuError> {
    let conformance = machine.arg(0)?;
    if let Some(table) = machine.witness_tables.get(&conformance).copied() {
        return Ok(table);
    }
    let table = machine.heap_alloc(128)?;
    machine.write_u64(table, conformance)?;
    machine.witness_tables.insert(conformance, table);
    Ok(table)
}

/// A box is a heap object whose value lives after the 16-byte header.
const BOX_VALUE_OFFSET: u64 = 16;

/// `SwiftBox *swift_allocBox(const void *type)`: a box holding a 16-byte value.
fn alloc_box(machine: &mut Machine) -> Result<u64, EmuError> {
    let metadata = machine.arg(0)?;
    let box_object = machine.heap_alloc(BOX_VALUE_OFFSET + 16)?;
    machine.write_u64(box_object, metadata)?;
    machine.write_u64(box_object + COUNT_OFFSET, 1)?;
    Ok(box_object)
}

/// `SwiftBox *swift_allocEmptyBox(void)`: a box with no value.
fn alloc_empty_box(machine: &mut Machine) -> Result<u64, EmuError> {
    let box_object = machine.heap_alloc(BOX_VALUE_OFFSET)?;
    machine.write_u64(box_object + COUNT_OFFSET, 1)?;
    Ok(box_object)
}

/// `void *swift_projectBox(SwiftBox *box)`: the address of the value inside the box.
fn project_box(machine: &mut Machine) -> Result<u64, EmuError> {
    Ok(machine.arg(0)? + BOX_VALUE_OFFSET)
}

/// `void *swift_bufferAllocate(const void *metadata, size_t size, size_t alignMask)`
fn buffer_allocate(machine: &mut Machine) -> Result<u64, EmuError> {
    let metadata = machine.arg(0)?;
    let size = machine.arg(1)?;
    let object = machine.heap_alloc(size)?;
    machine.write_u64(object, metadata)?;
    machine.write_u64(object + COUNT_OFFSET, 1)?;
    Ok(object)
}

/// `const void *swift_getObjectType(void *object)`: the metadata word of a heap object.
fn object_type(machine: &mut Machine) -> Result<u64, EmuError> {
    let object = machine.arg(0)?;
    if !in_heap(object) {
        return Ok(0);
    }
    machine.read_u64(object)
}

/// `void swift_weakInit(WeakReference *ref, void *object)`
/// A weak reference stores the object's address. Objects are never freed yet, so the
/// reference never needs to be cleared.
fn weak_init(machine: &mut Machine) -> Result<u64, EmuError> {
    let reference = machine.arg(0)?;
    let object = machine.arg(1)?;
    machine.write_u64(reference, object)?;
    Ok(reference)
}

/// `void swift_weakAssign(WeakReference *ref, void *object)`
fn weak_assign(machine: &mut Machine) -> Result<u64, EmuError> {
    let reference = machine.arg(0)?;
    let object = machine.arg(1)?;
    machine.write_u64(reference, object)?;
    Ok(reference)
}

/// `void *swift_weakLoadStrong(WeakReference *ref)`: a retained strong reference, or nil.
fn weak_load_strong(machine: &mut Machine) -> Result<u64, EmuError> {
    let object = machine.read_u64(machine.arg(0)?)?;
    adjust_count(machine, object, 1)?;
    Ok(object)
}

/// `void swift_stdlib_random(void *buffer, size_t length)`: fills the buffer. Values come
/// from a fixed-seed generator, so runs are repeatable; this is not secure randomness.
fn stdlib_random(machine: &mut Machine) -> Result<u64, EmuError> {
    const MAX_LENGTH: u64 = 1 << 20;
    let buffer = machine.arg(0)?;
    let length = machine.arg(1)?.min(MAX_LENGTH);
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut bytes = Vec::with_capacity(length as usize);
    for _ in 0..length {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.push(state as u8);
    }
    machine.write_bytes(buffer, &bytes)?;
    Ok(0)
}

/// `HeapObject *swift_initStaticObject(const void *metadata, HeapObject *object)` and
/// `swift_initStackObject`: sets up an object that lives outside the heap. Its count is
/// set high so that retains and releases never reach zero.
fn init_object(machine: &mut Machine) -> Result<u64, EmuError> {
    const IMMORTAL_COUNT: u64 = 1 << 40;
    let metadata = machine.arg(0)?;
    let object = machine.arg(1)?;
    machine.write_u64(object, metadata)?;
    machine.write_u64(object + COUNT_OFFSET, IMMORTAL_COUNT)?;
    Ok(object)
}

/// `void swift_unexpectedError(...)`: the runtime reached a state it cannot continue from.
fn unexpected_error(_: &mut Machine) -> Result<u64, EmuError> {
    Err(EmuError::Unsupported("the Swift runtime reported an unexpected error".into()))
}

/// Called when code reaches a method the compiler marked as deleted.
fn deleted_method_error(_: &mut Machine) -> Result<u64, EmuError> {
    Err(EmuError::Unsupported("the app called a deleted Swift method".into()))
}
