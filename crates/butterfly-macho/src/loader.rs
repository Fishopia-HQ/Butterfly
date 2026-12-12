//! Static arm64 image mapping and classic dyld fixup planning.
//!
//! This maps segment bytes into an owned buffer and replaces unresolved bind
//! locations with reserved stub addresses. It does not create executable memory,
//! emit stub instructions, or execute the image.

use crate::chained::ChainedFixup;
use crate::{parse, Architecture, DyldInfo, FileType, ParseError, Segment, Slice};
use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fmt;

const POINTER_SIZE: u64 = 8;
const DEFAULT_MAX_IMAGE_SIZE: usize = 512 * 1024 * 1024;
const ABSOLUTE_MAX_IMAGE_SIZE: usize = 1024 * 1024 * 1024;
const MAX_FIXUPS: usize = 10_000_000;

const REBASE_OPCODE_MASK: u8 = 0xf0;
const REBASE_IMMEDIATE_MASK: u8 = 0x0f;
const REBASE_DONE: u8 = 0x00;
const REBASE_SET_TYPE_IMM: u8 = 0x10;
const REBASE_SET_SEGMENT_AND_OFFSET_ULEB: u8 = 0x20;
const REBASE_ADD_ADDR_ULEB: u8 = 0x30;
const REBASE_ADD_ADDR_IMM_SCALED: u8 = 0x40;
const REBASE_DO_REBASE_IMM_TIMES: u8 = 0x50;
const REBASE_DO_REBASE_ULEB_TIMES: u8 = 0x60;
const REBASE_DO_REBASE_ADD_ADDR_ULEB: u8 = 0x70;
const REBASE_DO_REBASE_ULEB_TIMES_SKIPPING_ULEB: u8 = 0x80;

const BIND_OPCODE_MASK: u8 = 0xf0;
const BIND_IMMEDIATE_MASK: u8 = 0x0f;
const BIND_DONE: u8 = 0x00;
const BIND_SET_DYLIB_ORDINAL_IMM: u8 = 0x10;
const BIND_SET_DYLIB_ORDINAL_ULEB: u8 = 0x20;
const BIND_SET_DYLIB_SPECIAL_IMM: u8 = 0x30;
const BIND_SET_SYMBOL_TRAILING_FLAGS_IMM: u8 = 0x40;
const BIND_SET_TYPE_IMM: u8 = 0x50;
const BIND_SET_ADDEND_SLEB: u8 = 0x60;
const BIND_SET_SEGMENT_AND_OFFSET_ULEB: u8 = 0x70;
const BIND_ADD_ADDR_ULEB: u8 = 0x80;
const BIND_DO_BIND: u8 = 0x90;
const BIND_DO_BIND_ADD_ADDR_ULEB: u8 = 0xa0;
const BIND_DO_BIND_ADD_ADDR_IMM_SCALED: u8 = 0xb0;
const BIND_DO_BIND_ULEB_TIMES_SKIPPING_ULEB: u8 = 0xc0;
const BIND_TYPE_POINTER: u8 = 1;
const BIND_SYMBOL_FLAGS_WEAK_IMPORT: u8 = 1;

/// Options for producing a non-executable in-memory image.
#[derive(Debug, Clone)]
pub struct LoadOptions {
    /// Address at which the lowest mapped segment should appear. Defaults to
    /// the preferred Mach-O base, which means no slide is applied.
    pub load_address: Option<u64>,
    /// Start of the reserved import-stub address range.
    pub stub_base: u64,
    /// Maximum contiguous image size accepted by the mapper.
    pub max_image_size: usize,
    /// Imports already backed by host-controlled implementations.
    pub resolved_symbols: HashMap<String, u64>,
    /// Also accept dynamic libraries (MH_DYLIB), as embedded frameworks are.
    pub allow_dylib: bool,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            load_address: None,
            stub_base: 0x0000_7000_0000_0000,
            max_image_size: DEFAULT_MAX_IMAGE_SIZE,
            resolved_symbols: HashMap::new(),
            allow_dylib: false,
        }
    }
}

/// Why an image could not be mapped safely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    Parse(ParseError),
    NoArm64Slice,
    Encrypted { cryptid: u32 },
    Unsupported(&'static str),
    InvalidImage(&'static str),
    InvalidImageDetail(String),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(error) => write!(f, "{error}"),
            Self::NoArm64Slice => f.write_str("Mach-O has no arm64 slice"),
            Self::Encrypted { cryptid } => write!(
                f,
                "this binary is FairPlay-encrypted (cryptid {cryptid}); only decrypted (cryptid 0) binaries can be loaded"
            ),
            Self::Unsupported(what) => write!(f, "unsupported Mach-O feature: {what}"),
            Self::InvalidImage(what) => write!(f, "invalid Mach-O image: {what}"),
            Self::InvalidImageDetail(what) => write!(f, "invalid Mach-O image: {what}"),
        }
    }
}

impl Error for LoadError {}

impl From<ParseError> for LoadError {
    fn from(error: ParseError) -> Self {
        Self::Parse(error)
    }
}

/// A mapped segment in the owned image buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedSegment {
    pub name: String,
    pub address: u64,
    pub memory_offset: usize,
    pub size: usize,
    pub initial_protection: u32,
}

/// A section's location after its containing image has been slid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedSection {
    pub name: String,
    pub segment_name: String,
    pub address: u64,
    pub memory_offset: usize,
    pub size: usize,
}

/// A controlled stub slot assigned to one unresolved symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportStub {
    pub symbol: String,
    pub library: String,
    pub address: u64,
    pub weak: bool,
}

/// A pointer-sized slot the loader filled with an import's address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindSlot {
    /// Address of the slot in the loaded image.
    pub address: u64,
    pub symbol: String,
    pub library: String,
    /// The value written into the slot (the import stub, plus any addend).
    pub value: u64,
}

/// Mapped bytes and fixup results. This is data for a future emulator, not
/// executable memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedImage {
    pub preferred_base: u64,
    pub load_base: u64,
    pub slide: i128,
    pub entry_address: Option<u64>,
    pub memory: Vec<u8>,
    pub segments: Vec<LoadedSegment>,
    pub sections: Vec<LoadedSection>,
    pub rebases_applied: usize,
    pub binds_applied: usize,
    pub stubs: Vec<ImportStub>,
    pub unresolved_symbols: Vec<String>,
    /// Every slot the loader filled with an import address, in fixup order.
    pub bind_slots: Vec<BindSlot>,
}

/// Selects the arm64 image, maps its segments, applies classic rebase/bind
/// streams, and assigns stub addresses to imports absent from `resolved_symbols`.
pub fn map_arm64(bytes: &[u8], options: &LoadOptions) -> Result<LoadedImage, LoadError> {
    let binary = parse(bytes)?;
    let slice = binary
        .slices
        .iter()
        .find(|slice| slice.architecture == Architecture::Arm64)
        .ok_or(LoadError::NoArm64Slice)?;
    if slice.is_encrypted() {
        let cryptid = slice.encryption.map_or(0, |info| info.cryptid);
        return Err(LoadError::Encrypted { cryptid });
    }
    if slice.file_type != FileType::Execute && !(options.allow_dylib && slice.file_type == FileType::Dylib) {
        return Err(LoadError::Unsupported(
            "only MH_EXECUTE application images are mapped",
        ));
    }
    let end = slice
        .offset
        .checked_add(slice.size)
        .ok_or(LoadError::InvalidImage("slice range overflow"))?;
    let slice_bytes = bytes
        .get(slice.offset..end)
        .ok_or(LoadError::InvalidImage("arm64 slice is outside the file"))?;

    let (preferred_base, image_size, segments) = map_segments(slice, slice_bytes, options)?;
    let load_base = options.load_address.unwrap_or(preferred_base);
    let load_end = load_base
        .checked_add(image_size as u64)
        .ok_or(LoadError::InvalidImage("loaded address range overflow"))?;
    let _ = load_end;
    let slide = i128::from(load_base) - i128::from(preferred_base);
    let mut image = LoadedImage {
        preferred_base,
        load_base,
        slide,
        entry_address: entry_address(slice, load_base, preferred_base)?,
        memory: vec![0; image_size],
        segments,
        sections: map_sections(slice, preferred_base, load_base)?,
        rebases_applied: 0,
        binds_applied: 0,
        stubs: Vec::new(),
        unresolved_symbols: Vec::new(),
        bind_slots: Vec::new(),
    };

    for segment in slice
        .segments
        .iter()
        .filter(|segment| segment.name != "__PAGEZERO" && segment.vmsize > 0)
    {
        let memory_offset = usize::try_from(segment.vmaddr - preferred_base)
            .map_err(|_| LoadError::InvalidImage("segment offset does not fit memory"))?;
        let file_offset = usize::try_from(segment.fileoff)
            .map_err(|_| LoadError::InvalidImage("segment file offset does not fit memory"))?;
        let file_size = usize::try_from(segment.filesize)
            .map_err(|_| LoadError::InvalidImage("segment file size does not fit memory"))?;
        let file_end = file_offset
            .checked_add(file_size)
            .ok_or(LoadError::InvalidImage("segment file range overflow"))?;
        let memory_end = memory_offset
            .checked_add(file_size)
            .ok_or(LoadError::InvalidImage("segment memory range overflow"))?;
        let source = slice_bytes
            .get(file_offset..file_end)
            .ok_or(LoadError::InvalidImage(
                "segment file range is outside the slice",
            ))?;
        let target = image
            .memory
            .get_mut(memory_offset..memory_end)
            .ok_or(LoadError::InvalidImage("segment exceeds mapped image"))?;
        target.copy_from_slice(source);
    }

    if let Some((offset, size)) = slice.dyld_info.as_ref().and_then(|info| info.chained_fixups) {
        let applied = apply_chained(
            slice,
            slice_bytes,
            offset,
            size,
            preferred_base,
            slide,
            &mut image.memory,
            options,
            &mut image.bind_slots,
        )?;
        image.rebases_applied = applied.rebases;
        image.stubs = applied.stubs;
        image.unresolved_symbols = applied.unresolved;
        image.binds_applied = applied.binds;
    } else if let Some(info) = &slice.dyld_info {
        image.rebases_applied = apply_rebases(slice, slice_bytes, info, slide, &mut image.memory)?;
        let (stubs, unresolved, bind_count) = apply_binds(
            slice,
            slice_bytes,
            info,
            options,
            &mut image.memory,
            &mut image.bind_slots,
        )?;
        image.stubs = stubs;
        image.unresolved_symbols = unresolved;
        image.binds_applied = bind_count;
    }

    Ok(image)
}

struct ChainedApplied {
    rebases: usize,
    binds: usize,
    stubs: Vec<ImportStub>,
    unresolved: Vec<String>,
}

/// Applies LC_DYLD_CHAINED_FIXUPS: rebases write pointers, binds go through the same
/// stub and slot code as dyld opcode binds.
#[allow(clippy::too_many_arguments)]
fn apply_chained(
    slice: &Slice,
    slice_bytes: &[u8],
    offset: u32,
    size: u32,
    preferred_base: u64,
    slide: i128,
    memory: &mut [u8],
    options: &LoadOptions,
    bind_slots: &mut Vec<BindSlot>,
) -> Result<ChainedApplied, LoadError> {
    let start = usize::try_from(offset)
        .map_err(|_| LoadError::InvalidImage("chained fixups offset does not fit"))?;
    let end = start
        .checked_add(
            usize::try_from(size)
                .map_err(|_| LoadError::InvalidImage("chained fixups size does not fit"))?,
        )
        .ok_or(LoadError::InvalidImage("chained fixups range overflow"))?;
    let blob = slice_bytes
        .get(start..end)
        .ok_or(LoadError::InvalidImage("chained fixups are outside the slice"))?;

    let fixups = crate::chained::decode(blob, memory, preferred_base, &slice.segments)?;
    let mut applied = ChainedApplied {
        rebases: 0,
        binds: 0,
        stubs: Vec::new(),
        unresolved: Vec::new(),
    };
    let mut stub_addresses = BTreeMap::new();
    for fixup in fixups {
        match fixup {
            ChainedFixup::Rebase { address, target } => {
                let index = address
                    .checked_sub(preferred_base)
                    .and_then(|value| usize::try_from(value).ok())
                    .ok_or(LoadError::InvalidImage("chained rebase precedes the image"))?;
                let value = target.wrapping_add(slide as u64);
                let slot = memory
                    .get_mut(index..index + 8)
                    .ok_or(LoadError::InvalidImage("chained rebase is outside the image"))?;
                slot.copy_from_slice(&value.to_le_bytes());
                applied.rebases += 1;
            }
            ChainedFixup::Bind {
                address,
                segment_index,
                symbol,
                library_ordinal,
                weak,
                addend,
            } => {
                let segment = slice
                    .segments
                    .get(segment_index)
                    .ok_or(LoadError::InvalidImage("chained bind names a missing segment"))?;
                let state = BindState {
                    dylib_ordinal: library_ordinal,
                    symbol: Some(symbol),
                    weak,
                    bind_type: BIND_TYPE_POINTER,
                    addend,
                    segment_index: Some(segment_index),
                    segment_offset: address.wrapping_sub(segment.vmaddr),
                };
                bind_one(
                    slice,
                    &state,
                    options,
                    memory,
                    &mut applied.stubs,
                    &mut applied.unresolved,
                    &mut stub_addresses,
                    bind_slots,
                )?;
                applied.binds += 1;
            }
        }
    }
    Ok(applied)
}

fn map_sections(
    slice: &Slice,
    preferred_base: u64,
    load_base: u64,
) -> Result<Vec<LoadedSection>, LoadError> {
    slice
        .sections
        .iter()
        .map(|section| {
            let relative = section
                .address
                .checked_sub(preferred_base)
                .ok_or(LoadError::InvalidImage("section precedes image base"))?;
            Ok(LoadedSection {
                name: section.name.clone(),
                segment_name: section.segment_name.clone(),
                address: load_base
                    .checked_add(relative)
                    .ok_or(LoadError::InvalidImage("loaded section address overflow"))?,
                memory_offset: usize::try_from(relative)
                    .map_err(|_| LoadError::InvalidImage("section offset does not fit memory"))?,
                size: usize::try_from(section.size)
                    .map_err(|_| LoadError::InvalidImage("section size does not fit memory"))?,
            })
        })
        .collect()
}

fn map_segments(
    slice: &Slice,
    slice_bytes: &[u8],
    options: &LoadOptions,
) -> Result<(u64, usize, Vec<LoadedSegment>), LoadError> {
    let mut ranges = Vec::new();
    for segment in &slice.segments {
        if segment.name == "__PAGEZERO" || segment.vmsize == 0 {
            continue;
        }
        if segment.filesize > segment.vmsize {
            return Err(LoadError::InvalidImage(
                "segment file size exceeds its virtual size",
            ));
        }
        let vm_end = segment
            .vmaddr
            .checked_add(segment.vmsize)
            .ok_or(LoadError::InvalidImage("segment virtual range overflow"))?;
        let file_end = segment
            .fileoff
            .checked_add(segment.filesize)
            .ok_or(LoadError::InvalidImage("segment file range overflow"))?;
        if file_end > slice_bytes.len() as u64 {
            return Err(LoadError::InvalidImage(
                "segment file range is outside the slice",
            ));
        }
        ranges.push((segment.vmaddr, vm_end, segment));
    }
    if ranges.is_empty() {
        return Err(LoadError::InvalidImage("no mappable segments"));
    }
    ranges.sort_by_key(|range| range.0);
    for pair in ranges.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err(LoadError::InvalidImage("virtual segment ranges overlap"));
        }
    }
    let preferred_base = ranges[0].0;
    let last = ranges.last().expect("non-empty ranges");
    let image_size_u64 = last
        .1
        .checked_sub(preferred_base)
        .ok_or(LoadError::InvalidImage("invalid virtual image range"))?;
    let image_size = usize::try_from(image_size_u64)
        .map_err(|_| LoadError::InvalidImage("image does not fit host address space"))?;
    let max_size = options.max_image_size.min(ABSOLUTE_MAX_IMAGE_SIZE);
    if image_size == 0 || image_size > max_size {
        return Err(LoadError::InvalidImage(
            "contiguous mapped image exceeds the configured size limit",
        ));
    }
    let load_base = options.load_address.unwrap_or(preferred_base);
    let loaded_end = load_base
        .checked_add(image_size_u64)
        .ok_or(LoadError::InvalidImage("loaded address range overflow"))?;
    let _ = loaded_end;

    let mut segments = Vec::with_capacity(ranges.len());
    for (vmaddr, vm_end, segment) in ranges {
        let relative = vmaddr
            .checked_sub(preferred_base)
            .ok_or(LoadError::InvalidImage("segment precedes image base"))?;
        let memory_offset = usize::try_from(relative)
            .map_err(|_| LoadError::InvalidImage("segment offset does not fit memory"))?;
        let size = usize::try_from(vm_end - vmaddr)
            .map_err(|_| LoadError::InvalidImage("segment size does not fit memory"))?;
        let address = load_base
            .checked_add(relative)
            .ok_or(LoadError::InvalidImage("loaded segment address overflow"))?;
        segments.push(LoadedSegment {
            name: segment.name.clone(),
            address,
            memory_offset,
            size,
            initial_protection: segment.initprot,
        });
    }
    Ok((preferred_base, image_size, segments))
}

fn entry_address(
    slice: &Slice,
    load_base: u64,
    preferred_base: u64,
) -> Result<Option<u64>, LoadError> {
    let Some(entry_offset) = slice.entry_offset else {
        return Ok(None);
    };
    let text = slice
        .segments
        .iter()
        .find(|segment| segment.name == "__TEXT")
        .ok_or(LoadError::InvalidImage("LC_MAIN exists without __TEXT"))?;
    let file_end = text
        .fileoff
        .checked_add(text.filesize)
        .ok_or(LoadError::InvalidImage("text file range overflow"))?;
    if entry_offset < text.fileoff || entry_offset >= file_end {
        return Err(LoadError::InvalidImage(
            "LC_MAIN entry offset is outside __TEXT file data",
        ));
    }
    let offset_in_text = entry_offset - text.fileoff;
    if offset_in_text >= text.vmsize {
        return Err(LoadError::InvalidImage(
            "LC_MAIN entry offset is outside __TEXT memory",
        ));
    }
    let preferred_entry = text
        .vmaddr
        .checked_add(offset_in_text)
        .ok_or(LoadError::InvalidImage("entry address overflow"))?;
    let relative = preferred_entry
        .checked_sub(preferred_base)
        .ok_or(LoadError::InvalidImage("entry precedes image base"))?;
    Ok(Some(load_base.checked_add(relative).ok_or(
        LoadError::InvalidImage("loaded entry address overflow"),
    )?))
}

fn apply_rebases(
    slice: &Slice,
    slice_bytes: &[u8],
    info: &DyldInfo,
    slide: i128,
    memory: &mut [u8],
) -> Result<usize, LoadError> {
    let stream = stream_bytes(slice_bytes, info.rebase_off, info.rebase_size, "rebase")?;
    let mut cursor = 0;
    let mut kind = 0u8;
    let mut segment_index = None;
    let mut segment_offset = 0u64;
    let mut applied = 0usize;
    while cursor < stream.len() {
        let byte = stream[cursor];
        cursor += 1;
        let opcode = byte & REBASE_OPCODE_MASK;
        let immediate = byte & REBASE_IMMEDIATE_MASK;
        match opcode {
            REBASE_DONE => break,
            REBASE_SET_TYPE_IMM => kind = immediate,
            REBASE_SET_SEGMENT_AND_OFFSET_ULEB => {
                segment_index = Some(immediate as usize);
                segment_offset = read_uleb(stream, &mut cursor)?;
            }
            REBASE_ADD_ADDR_ULEB => {
                segment_offset = checked_add(segment_offset, read_uleb(stream, &mut cursor)?)?;
            }
            REBASE_ADD_ADDR_IMM_SCALED => {
                segment_offset = checked_add(
                    segment_offset,
                    u64::from(immediate)
                        .checked_mul(POINTER_SIZE)
                        .ok_or(LoadError::InvalidImage("rebase offset overflow"))?,
                )?;
            }
            REBASE_DO_REBASE_IMM_TIMES => {
                for _ in 0..immediate {
                    rebase_one(
                        slice,
                        segment_index,
                        &mut segment_offset,
                        kind,
                        slide,
                        memory,
                    )?;
                    applied = checked_increment(applied)?;
                    if applied > MAX_FIXUPS {
                        return Err(LoadError::InvalidImage(
                            "rebase stream exceeds the fixup limit",
                        ));
                    }
                }
            }
            REBASE_DO_REBASE_ULEB_TIMES => {
                let count = bounded_count(read_uleb(stream, &mut cursor)?)?;
                for _ in 0..count {
                    rebase_one(
                        slice,
                        segment_index,
                        &mut segment_offset,
                        kind,
                        slide,
                        memory,
                    )?;
                    applied = checked_increment(applied)?;
                    if applied > MAX_FIXUPS {
                        return Err(LoadError::InvalidImage(
                            "rebase stream exceeds the fixup limit",
                        ));
                    }
                }
            }
            REBASE_DO_REBASE_ADD_ADDR_ULEB => {
                rebase_one(
                    slice,
                    segment_index,
                    &mut segment_offset,
                    kind,
                    slide,
                    memory,
                )?;
                applied = checked_increment(applied)?;
                if applied > MAX_FIXUPS {
                    return Err(LoadError::InvalidImage(
                        "rebase stream exceeds the fixup limit",
                    ));
                }
                segment_offset = checked_add(segment_offset, read_uleb(stream, &mut cursor)?)?;
            }
            REBASE_DO_REBASE_ULEB_TIMES_SKIPPING_ULEB => {
                let count = bounded_count(read_uleb(stream, &mut cursor)?)?;
                let skip = read_uleb(stream, &mut cursor)?;
                for _ in 0..count {
                    rebase_one(
                        slice,
                        segment_index,
                        &mut segment_offset,
                        kind,
                        slide,
                        memory,
                    )?;
                    applied = checked_increment(applied)?;
                    if applied > MAX_FIXUPS {
                        return Err(LoadError::InvalidImage(
                            "rebase stream exceeds the fixup limit",
                        ));
                    }
                    segment_offset = checked_add(segment_offset, skip)?;
                }
            }
            _ => return Err(LoadError::Unsupported("unknown dyld rebase opcode")),
        }
        if applied > MAX_FIXUPS {
            return Err(LoadError::InvalidImage(
                "rebase stream exceeds the fixup limit",
            ));
        }
    }
    Ok(applied)
}

fn rebase_one(
    slice: &Slice,
    segment_index: Option<usize>,
    segment_offset: &mut u64,
    kind: u8,
    slide: i128,
    memory: &mut [u8],
) -> Result<(), LoadError> {
    if kind != 1 {
        return Err(LoadError::Unsupported("non-pointer rebase type"));
    }
    let segment = indexed_segment(slice, segment_index)?;
    if segment_offset
        .checked_add(POINTER_SIZE)
        .filter(|end| *end <= segment.vmsize)
        .is_none()
    {
        return Err(LoadError::InvalidImage(
            "rebase location exceeds its segment",
        ));
    }
    let location = segment_memory_offset(slice, segment, *segment_offset)?;
    let end = location
        .checked_add(POINTER_SIZE as usize)
        .ok_or(LoadError::InvalidImage("rebase location overflow"))?;
    let slot = memory
        .get_mut(location..end)
        .ok_or(LoadError::InvalidImage("rebase location exceeds image"))?;
    let original = u64::from_le_bytes(slot.try_into().expect("8-byte slot checked"));
    let rebased = i128::from(original)
        .checked_add(slide)
        .and_then(|value| u64::try_from(value).ok())
        .ok_or(LoadError::InvalidImage("rebased pointer overflow"))?;
    slot.copy_from_slice(&rebased.to_le_bytes());
    *segment_offset = checked_add(*segment_offset, POINTER_SIZE)?;
    Ok(())
}

#[derive(Default)]
struct BindState {
    dylib_ordinal: i64,
    symbol: Option<String>,
    weak: bool,
    bind_type: u8,
    addend: i64,
    segment_index: Option<usize>,
    segment_offset: u64,
}

impl BindState {
    /// dyld treats bind streams as pointer binds unless they say otherwise, and
    /// lazy streams often never emit SET_TYPE, so pointer is the starting type.
    fn fresh() -> Self {
        Self {
            bind_type: BIND_TYPE_POINTER,
            ..Self::default()
        }
    }
}

fn apply_binds(
    slice: &Slice,
    slice_bytes: &[u8],
    info: &DyldInfo,
    options: &LoadOptions,
    memory: &mut [u8],
    slots: &mut Vec<BindSlot>,
) -> Result<(Vec<ImportStub>, Vec<String>, usize), LoadError> {
    let mut stubs = Vec::new();
    let mut unresolved = Vec::new();
    let mut stub_addresses = BTreeMap::<(String, String), u64>::new();
    let mut count = 0usize;
    for (offset, size, lazy) in [
        (info.bind_off, info.bind_size, false),
        (info.weak_bind_off, info.weak_bind_size, false),
        (info.lazy_bind_off, info.lazy_bind_size, true),
    ] {
        let stream = stream_bytes(slice_bytes, offset, size, "bind")?;
        if stream.is_empty() {
            continue;
        }
        let mut state = BindState::fresh();
        let mut cursor = 0usize;
        while cursor < stream.len() {
            let byte = stream[cursor];
            cursor += 1;
            let opcode = byte & BIND_OPCODE_MASK;
            let immediate = byte & BIND_IMMEDIATE_MASK;
            match opcode {
                BIND_DONE => {
                    if lazy {
                        state = BindState::fresh();
                    } else {
                        break;
                    }
                }
                BIND_SET_DYLIB_ORDINAL_IMM => state.dylib_ordinal = i64::from(immediate),
                BIND_SET_DYLIB_ORDINAL_ULEB => {
                    state.dylib_ordinal = i64::try_from(read_uleb(stream, &mut cursor)?)
                        .map_err(|_| LoadError::InvalidImage("dylib ordinal overflow"))?;
                }
                BIND_SET_DYLIB_SPECIAL_IMM => {
                    state.dylib_ordinal = i64::from((immediate as i8) << 4 >> 4);
                }
                BIND_SET_SYMBOL_TRAILING_FLAGS_IMM => {
                    state.weak = immediate & BIND_SYMBOL_FLAGS_WEAK_IMPORT != 0;
                    let tail = stream
                        .get(cursor..)
                        .ok_or(LoadError::InvalidImage("symbol offset outside bind stream"))?;
                    let nul = tail
                        .iter()
                        .position(|byte| *byte == 0)
                        .ok_or(LoadError::InvalidImage("bind symbol is not terminated"))?;
                    state.symbol = Some(
                        std::str::from_utf8(&tail[..nul])
                            .map_err(|_| LoadError::InvalidImage("bind symbol is not UTF-8"))?
                            .to_owned(),
                    );
                    cursor = cursor
                        .checked_add(nul + 1)
                        .ok_or(LoadError::InvalidImage("bind stream offset overflow"))?;
                }
                BIND_SET_TYPE_IMM => state.bind_type = immediate,
                BIND_SET_ADDEND_SLEB => state.addend = read_sleb(stream, &mut cursor)?,
                BIND_SET_SEGMENT_AND_OFFSET_ULEB => {
                    state.segment_index = Some(immediate as usize);
                    state.segment_offset = read_uleb(stream, &mut cursor)?;
                }
                BIND_ADD_ADDR_ULEB => {
                    state.segment_offset =
                        checked_add(state.segment_offset, read_uleb(stream, &mut cursor)?)?;
                }
                BIND_DO_BIND => {
                    bind_one(
                        slice,
                        &state,
                        options,
                        memory,
                        &mut stubs,
                        &mut unresolved,
                        &mut stub_addresses,
                        slots,
                    )?;
                    state.segment_offset = checked_add(state.segment_offset, POINTER_SIZE)?;
                    count = checked_increment(count)?;
                }
                BIND_DO_BIND_ADD_ADDR_ULEB => {
                    bind_one(
                        slice,
                        &state,
                        options,
                        memory,
                        &mut stubs,
                        &mut unresolved,
                        &mut stub_addresses,
                        slots,
                    )?;
                    state.segment_offset = checked_add(
                        state.segment_offset,
                        POINTER_SIZE.wrapping_add(read_uleb(stream, &mut cursor)?),
                    )?;
                    count = checked_increment(count)?;
                }
                BIND_DO_BIND_ADD_ADDR_IMM_SCALED => {
                    bind_one(
                        slice,
                        &state,
                        options,
                        memory,
                        &mut stubs,
                        &mut unresolved,
                        &mut stub_addresses,
                        slots,
                    )?;
                    let skip = u64::from(immediate + 1)
                        .checked_mul(POINTER_SIZE)
                        .ok_or(LoadError::InvalidImage("bind offset overflow"))?;
                    state.segment_offset = checked_add(state.segment_offset, skip)?;
                    count = checked_increment(count)?;
                }
                BIND_DO_BIND_ULEB_TIMES_SKIPPING_ULEB => {
                    let repetitions = bounded_count(read_uleb(stream, &mut cursor)?)?;
                    let skip = read_uleb(stream, &mut cursor)?;
                    for _ in 0..repetitions {
                        bind_one(
                            slice,
                            &state,
                            options,
                            memory,
                            &mut stubs,
                            &mut unresolved,
                            &mut stub_addresses,
                            slots,
                        )?;
                        state.segment_offset = checked_add(state.segment_offset, POINTER_SIZE)?
                            .checked_add(skip)
                            .ok_or(LoadError::InvalidImage("bind offset overflow"))?;
                        count = checked_increment(count)?;
                        if count > MAX_FIXUPS {
                            return Err(LoadError::InvalidImage(
                                "bind stream exceeds the fixup limit",
                            ));
                        }
                    }
                }
                _ => return Err(LoadError::Unsupported("unknown dyld bind opcode")),
            }
            if count > MAX_FIXUPS {
                return Err(LoadError::InvalidImage(
                    "bind stream exceeds the fixup limit",
                ));
            }
        }
    }
    Ok((stubs, unresolved, count))
}

fn bind_one(
    slice: &Slice,
    state: &BindState,
    options: &LoadOptions,
    memory: &mut [u8],
    stubs: &mut Vec<ImportStub>,
    unresolved: &mut Vec<String>,
    stub_addresses: &mut BTreeMap<(String, String), u64>,
    slots: &mut Vec<BindSlot>,
) -> Result<(), LoadError> {
    if state.bind_type != BIND_TYPE_POINTER {
        return Err(LoadError::Unsupported("non-pointer bind type"));
    }
    let symbol = state
        .symbol
        .as_ref()
        .ok_or(LoadError::InvalidImage("bind opcode has no symbol"))?;
    let library = library_for_ordinal(slice, state.dylib_ordinal)?;
    let target = if let Some(address) = options.resolved_symbols.get(symbol) {
        *address
    } else {
        let key = (library.clone(), symbol.clone());
        if let Some(address) = stub_addresses.get(&key) {
            *address
        } else {
            let address = options
                .stub_base
                .checked_add(
                    u64::try_from(stubs.len())
                        .map_err(|_| LoadError::InvalidImage("too many import stubs"))?
                        .checked_mul(16)
                        .ok_or(LoadError::InvalidImage("stub address overflow"))?,
                )
                .ok_or(LoadError::InvalidImage("stub address overflow"))?;
            stub_addresses.insert(key, address);
            stubs.push(ImportStub {
                symbol: symbol.clone(),
                library: library.clone(),
                address,
                weak: state.weak,
            });
            unresolved.push(format!("{library}!{symbol}"));
            address
        }
    };
    let target = i128::from(target)
        .checked_add(i128::from(state.addend))
        .and_then(|value| u64::try_from(value).ok())
        .ok_or(LoadError::InvalidImage("bound pointer overflow"))?;
    let segment = indexed_segment(slice, state.segment_index)?;
    if state
        .segment_offset
        .checked_add(POINTER_SIZE)
        .filter(|end| *end <= segment.vmsize)
        .is_none()
    {
        return Err(LoadError::InvalidImage("bind location exceeds its segment"));
    }
    let location = segment_memory_offset(slice, segment, state.segment_offset)?;
    let end = location
        .checked_add(POINTER_SIZE as usize)
        .ok_or(LoadError::InvalidImage("bind location overflow"))?;
    let slot = memory
        .get_mut(location..end)
        .ok_or(LoadError::InvalidImage("bind location exceeds image"))?;
    slot.copy_from_slice(&target.to_le_bytes());
    slots.push(BindSlot {
        address: segment.vmaddr.wrapping_add(state.segment_offset),
        symbol: symbol.clone(),
        library: library.clone(),
        value: target,
    });
    Ok(())
}

fn library_for_ordinal(slice: &Slice, ordinal: i64) -> Result<String, LoadError> {
    match ordinal {
        0 => Ok("@self".to_owned()),
        -1 => Ok("@main-executable".to_owned()),
        -2 => Ok("@flat-lookup".to_owned()),
        -3 => Ok("@weak-lookup".to_owned()),
        value if value > 0 => {
            slice
                .dylibs
                .get((value - 1) as usize)
                .cloned()
                .ok_or(LoadError::InvalidImage(
                    "bind references a missing dylib ordinal",
                ))
        }
        _ => Err(LoadError::InvalidImage(
            "bind references an invalid special dylib ordinal",
        )),
    }
}

fn indexed_segment(slice: &Slice, index: Option<usize>) -> Result<&Segment, LoadError> {
    let index = index.ok_or(LoadError::InvalidImage(
        "fixup stream has no selected segment",
    ))?;
    slice.segments.get(index).ok_or(LoadError::InvalidImage(
        "fixup stream references a missing segment",
    ))
}

fn segment_memory_offset(
    slice: &Slice,
    segment: &Segment,
    segment_offset: u64,
) -> Result<usize, LoadError> {
    let preferred_base = slice
        .segments
        .iter()
        .filter(|segment| segment.name != "__PAGEZERO" && segment.vmsize > 0)
        .map(|segment| segment.vmaddr)
        .min()
        .ok_or(LoadError::InvalidImage("no mappable segments"))?;
    let relative = segment
        .vmaddr
        .checked_sub(preferred_base)
        .and_then(|base| base.checked_add(segment_offset))
        .ok_or(LoadError::InvalidImage("fixup memory offset overflow"))?;
    usize::try_from(relative)
        .map_err(|_| LoadError::InvalidImage("fixup offset does not fit memory"))
}

fn stream_bytes<'a>(
    bytes: &'a [u8],
    offset: u32,
    size: u32,
    description: &'static str,
) -> Result<&'a [u8], LoadError> {
    if size == 0 {
        return Ok(&[]);
    }
    let start = usize::try_from(offset)
        .map_err(|_| LoadError::InvalidImage("fixup stream offset overflow"))?;
    let length =
        usize::try_from(size).map_err(|_| LoadError::InvalidImage("fixup stream size overflow"))?;
    let end = start
        .checked_add(length)
        .ok_or(LoadError::InvalidImage("fixup stream range overflow"))?;
    bytes.get(start..end).ok_or_else(|| {
        LoadError::InvalidImageDetail(format!(
            "{description} stream {start:#x}..{end:#x} is outside the thin image"
        ))
    })
}

/// Segment offsets are unsigned and wrap modulo 2^64, as dyld's arithmetic does:
/// backward jumps are encoded as wrapped ULEB128 values. Each fixup's destination is
/// still checked against its segment, so a wrapped value that lands outside fails there.
fn checked_add(first: u64, second: u64) -> Result<u64, LoadError> {
    Ok(first.wrapping_add(second))
}

fn checked_increment(count: usize) -> Result<usize, LoadError> {
    count
        .checked_add(1)
        .ok_or(LoadError::InvalidImage("fixup count overflow"))
}

fn bounded_count(count: u64) -> Result<usize, LoadError> {
    let count =
        usize::try_from(count).map_err(|_| LoadError::InvalidImage("fixup count overflow"))?;
    if count > MAX_FIXUPS {
        return Err(LoadError::InvalidImage(
            "fixup stream exceeds the operation limit",
        ));
    }
    Ok(count)
}

fn read_uleb(bytes: &[u8], cursor: &mut usize) -> Result<u64, LoadError> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *bytes
            .get(*cursor)
            .ok_or(LoadError::InvalidImage("truncated ULEB128 value"))?;
        *cursor += 1;
        let payload = u64::from(byte & 0x7f);
        if shift >= 64 || (shift == 63 && payload > 1) {
            return Err(LoadError::InvalidImage("ULEB128 value overflow"));
        }
        value |= payload << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
    }
}

fn read_sleb(bytes: &[u8], cursor: &mut usize) -> Result<i64, LoadError> {
    let mut value = 0i64;
    let mut shift = 0u32;
    let mut byte;
    loop {
        byte = *bytes
            .get(*cursor)
            .ok_or(LoadError::InvalidImage("truncated SLEB128 value"))?;
        *cursor += 1;
        let payload = i64::from(byte & 0x7f);
        if shift >= 64 || (shift == 63 && payload != 0 && payload != 0x7f) {
            return Err(LoadError::InvalidImage("SLEB128 value overflow"));
        }
        value |= payload << shift;
        shift += 7;
        if byte & 0x80 == 0 {
            break;
        }
    }
    if shift < 64 && byte & 0x40 != 0 {
        value |= (!0i64) << shift;
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u64(bytes: &mut [u8], at: usize, value: u64) {
        bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn uleb(mut value: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            bytes.push(byte);
            if value == 0 {
                return bytes;
            }
        }
    }

    fn load_command(command: u32, mut payload: Vec<u8>) -> Vec<u8> {
        payload.resize(payload.len().next_multiple_of(8), 0);
        let mut bytes = Vec::with_capacity(payload.len() + 8);
        bytes.extend(command.to_le_bytes());
        bytes.extend(((payload.len() + 8) as u32).to_le_bytes());
        bytes.extend(payload);
        bytes
    }

    fn dylib_command(name: &str) -> Vec<u8> {
        let mut payload = vec![0; 16];
        payload[..4].copy_from_slice(&24u32.to_le_bytes());
        payload.extend(name.as_bytes());
        payload.push(0);
        load_command(0x0c, payload)
    }

    fn sample_image(rebase_stream: &[u8], bind_stream: &[u8]) -> Vec<u8> {
        let dylib = dylib_command("/usr/lib/libSystem.B.dylib");
        let segment_size = 72;
        let dyld_size = 48;
        let main_size = 24;
        let commands_size = segment_size + dyld_size + dylib.len() + main_size;
        let rebase_offset = 32 + commands_size;
        let bind_offset = rebase_offset + rebase_stream.len();
        let file_size = 0x1010usize;

        let mut segment = vec![0; segment_size];
        put_u32(&mut segment, 0, 0x19);
        put_u32(&mut segment, 4, segment_size as u32);
        segment[8..14].copy_from_slice(b"__TEXT");
        put_u64(&mut segment, 24, 0x1_0000_0000);
        put_u64(&mut segment, 32, 0x2000);
        put_u64(&mut segment, 40, 0);
        put_u64(&mut segment, 48, file_size as u64);
        put_u32(&mut segment, 56, 7);
        put_u32(&mut segment, 60, 5);

        let mut dyld = vec![0; dyld_size];
        put_u32(&mut dyld, 0, 0x8000_0022);
        put_u32(&mut dyld, 4, dyld_size as u32);
        put_u32(&mut dyld, 8, rebase_offset as u32);
        put_u32(&mut dyld, 12, rebase_stream.len() as u32);
        put_u32(&mut dyld, 16, bind_offset as u32);
        put_u32(&mut dyld, 20, bind_stream.len() as u32);

        let mut main = vec![0; main_size];
        put_u32(&mut main, 0, 0x8000_0028);
        put_u32(&mut main, 4, main_size as u32);
        put_u64(&mut main, 8, 0x200);

        let commands = [segment, dyld, dylib, main].concat();
        let mut file = vec![0; file_size];
        put_u32(&mut file, 0, 0xfeed_facf);
        put_u32(&mut file, 4, 0x0100_000c);
        put_u32(&mut file, 12, 2);
        put_u32(&mut file, 16, 4);
        put_u32(&mut file, 20, commands_size as u32);
        file[32..32 + commands.len()].copy_from_slice(&commands);
        file[rebase_offset..rebase_offset + rebase_stream.len()].copy_from_slice(rebase_stream);
        file[bind_offset..bind_offset + bind_stream.len()].copy_from_slice(bind_stream);
        put_u64(&mut file, 0x1000, 0x1_0000_0123);
        file
    }

    fn fat_slices(slices: &[Vec<u8>]) -> Vec<u8> {
        let table_end = 8 + slices.len() * 20;
        let mut offsets = Vec::with_capacity(slices.len());
        let mut file_size = table_end;
        for slice in slices {
            file_size = (file_size + 7) & !7;
            offsets.push(file_size);
            file_size += slice.len();
        }
        let mut file = vec![0; file_size];
        file[..4].copy_from_slice(&0xcafe_babeu32.to_be_bytes());
        file[4..8].copy_from_slice(&(slices.len() as u32).to_be_bytes());
        for (index, (slice, offset)) in slices.iter().zip(offsets).enumerate() {
            let entry = 8 + index * 20;
            let cpu_type = u32::from_le_bytes(slice[4..8].try_into().unwrap());
            file[entry..entry + 4].copy_from_slice(&cpu_type.to_be_bytes());
            file[entry + 4..entry + 8].copy_from_slice(&0u32.to_be_bytes());
            file[entry + 8..entry + 12].copy_from_slice(&(offset as u32).to_be_bytes());
            file[entry + 12..entry + 16].copy_from_slice(&(slice.len() as u32).to_be_bytes());
            file[entry + 16..entry + 20].copy_from_slice(&3u32.to_be_bytes());
            file[offset..offset + slice.len()].copy_from_slice(slice);
        }
        file
    }

    fn rebase_stream() -> Vec<u8> {
        let mut stream = vec![0x11, 0x20];
        stream.extend(uleb(0x1000));
        stream.extend([0x51, 0]);
        stream
    }

    fn bind_stream() -> Vec<u8> {
        let mut stream = vec![0x11, 0x40];
        stream.extend(b"_UIApplicationMain\0");
        stream.extend([0x51, 0x70]);
        stream.extend(uleb(0x1008));
        stream.extend([0x90, 0]);
        stream
    }

    fn overflowing_bind_stream() -> Vec<u8> {
        let mut stream = vec![0x11, 0x40];
        stream.extend(b"_UIApplicationMain\0");
        stream.extend([0x70]);
        stream.extend(uleb(0x1000));
        stream.push(0xc0);
        stream.extend(uleb(2));
        stream.extend(uleb(u64::MAX));
        stream.push(0);
        stream
    }

    #[test]
    fn maps_segments_slides_pointers_and_assigns_import_stub() {
        let bytes = sample_image(&rebase_stream(), &bind_stream());
        let options = LoadOptions {
            load_address: Some(0x1_0000_2000),
            stub_base: 0x7000_0000_0000,
            ..LoadOptions::default()
        };
        let image = map_arm64(&bytes, &options).unwrap();
        assert_eq!(image.preferred_base, 0x1_0000_0000);
        assert_eq!(image.load_base, 0x1_0000_2000);
        assert_eq!(image.entry_address, Some(0x1_0000_2200));
        assert_eq!(image.segments.len(), 1);
        assert_eq!(image.rebases_applied, 1);
        assert_eq!(image.binds_applied, 1);
        assert_eq!(image.stubs.len(), 1);
        assert_eq!(image.stubs[0].symbol, "_UIApplicationMain");
        assert_eq!(
            image.unresolved_symbols,
            ["/usr/lib/libSystem.B.dylib!_UIApplicationMain"]
        );
        assert_eq!(
            u64::from_le_bytes(image.memory[0x1000..0x1008].try_into().unwrap()),
            0x1_0000_2123
        );
        assert_eq!(
            u64::from_le_bytes(image.memory[0x1008..0x1010].try_into().unwrap()),
            options.stub_base
        );
    }

    #[test]
    fn uses_supplied_host_address_instead_of_allocating_a_stub() {
        let bytes = sample_image(&[], &bind_stream());
        let options = LoadOptions {
            resolved_symbols: HashMap::from([("_UIApplicationMain".to_owned(), 0x1234_5678)]),
            ..LoadOptions::default()
        };
        let image = map_arm64(&bytes, &options).unwrap();
        assert!(image.stubs.is_empty());
        assert!(image.unresolved_symbols.is_empty());
        assert_eq!(
            u64::from_le_bytes(image.memory[0x1008..0x1010].try_into().unwrap()),
            0x1234_5678
        );
    }

    #[test]
    fn selects_arm64_slice_from_a_fat_binary() {
        let arm64 = sample_image(&rebase_stream(), &[]);
        let mut x86_64 = arm64.clone();
        put_u32(&mut x86_64, 4, 0x0100_0007);
        let file = fat_slices(&[x86_64, arm64]);
        let image = map_arm64(&file, &LoadOptions::default()).unwrap();
        assert_eq!(image.rebases_applied, 1);
        assert_eq!(
            u64::from_le_bytes(image.memory[0x1000..0x1008].try_into().unwrap()),
            0x1_0000_0123
        );
    }


    #[test]
    fn rejects_malformed_rebase_opcodes_and_locations() {
        assert!(matches!(
            map_arm64(&sample_image(&[0x90], &[]), &LoadOptions::default()),
            Err(LoadError::Unsupported("unknown dyld rebase opcode"))
        ));

        let mut out_of_range = vec![0x11, 0x20];
        out_of_range.extend(uleb(0x2000));
        out_of_range.push(0x51);
        assert!(matches!(
            map_arm64(&sample_image(&out_of_range, &[]), &LoadOptions::default()),
            Err(LoadError::InvalidImage(
                "rebase location exceeds its segment"
            ))
        ));
    }

    #[test]
    fn rejects_bind_offset_overflow() {
        assert!(matches!(
            map_arm64(
                &sample_image(&[], &overflowing_bind_stream()),
                &LoadOptions::default()
            ),
            Err(LoadError::InvalidImage("bind offset overflow"))
        ));
    }

    #[test]
    fn rejects_encrypted_and_oversized_images() {
        let mut bytes = sample_image(&[], &[]);
        let mut encryption = vec![0; 24];
        put_u32(&mut encryption, 0, 0x2c);
        put_u32(&mut encryption, 4, 24);
        put_u32(&mut encryption, 16, 1);
        let command_start = 32 + 72 + 48 + dylib_command("/usr/lib/libSystem.B.dylib").len() + 24;
        bytes[command_start..command_start + encryption.len()].copy_from_slice(&encryption);
        put_u32(&mut bytes, 16, 5);
        put_u32(
            &mut bytes,
            20,
            (command_start + encryption.len() - 32) as u32,
        );
        assert_eq!(
            map_arm64(&bytes, &LoadOptions::default()),
            Err(LoadError::Encrypted { cryptid: 1 })
        );

        let bytes = sample_image(&[], &[]);
        let options = LoadOptions {
            max_image_size: 0x1000,
            ..LoadOptions::default()
        };
        assert!(matches!(
            map_arm64(&bytes, &options),
            Err(LoadError::InvalidImage(
                "contiguous mapped image exceeds the configured size limit"
            ))
        ));
    }

    #[test]
    fn decodes_leb128_values_with_bounds() {
        let encoded = uleb(0x1_0000);
        let mut cursor = 0;
        assert_eq!(read_uleb(&encoded, &mut cursor).unwrap(), 0x1_0000);
        let mut cursor = 0;
        assert_eq!(read_sleb(&[0x7f], &mut cursor).unwrap(), -1);
        let mut cursor = 0;
        assert!(read_uleb(&[0x80], &mut cursor).is_err());
        let mut cursor = 0;
        assert!(read_sleb(&[0x80], &mut cursor).is_err());
    }
}
