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
