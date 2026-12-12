//! LC_DYLD_CHAINED_FIXUPS: decodes the per-page pointer chains that iOS 15+ binaries use
//! in place of dyld opcodes. Decoding only reads; the loader applies the results.
//!
//! Layout (all little-endian, offsets relative to the start of the fixups header):
//!   dyld_chained_fixups_header   { version, starts_offset, imports_offset,
//!                                  symbols_offset, imports_count, imports_format,
//!                                  symbols_format }
//!   dyld_chained_starts_in_image { seg_count, seg_info_offset[seg_count] }
//!   dyld_chained_starts_in_segment { size, page_size, pointer_format,
//!                                    segment_offset, max_valid_pointer,
//!                                    page_count, page_start[page_count] }

use crate::loader::LoadError;
use crate::Segment;

/// Pointers store an absolute unslid address for rebases.
const POINTER_FORMAT_PTR_64: u16 = 2;
/// Pointers store an offset from the preferred image base for rebases.
const POINTER_FORMAT_PTR_64_OFFSET: u16 = 6;
const PAGE_START_NONE: u16 = 0xffff;
const IMPORT_FORMAT_PLAIN: u32 = 1;
const IMPORT_FORMAT_ADDEND: u32 = 2;
/// Upper bound on one pointer chain, so a cyclic chain cannot loop forever.
const MAX_CHAIN_LENGTH: usize = 1 << 20;

/// One fixup decoded from a chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChainedFixup {
    /// The pointer must hold `target`, an absolute address in the preferred image.
    Rebase { address: u64, target: u64 },
    /// The pointer must hold the address of an imported symbol plus `addend`.
    Bind {
        address: u64,
        segment_index: usize,
        symbol: String,
        library_ordinal: i64,
        weak: bool,
        addend: i64,
    },
}

#[derive(Debug, Clone, Copy)]
struct Header {
    starts_offset: usize,
    imports_offset: usize,
    symbols_offset: usize,
    imports_count: usize,
    imports_format: u32,
}

#[derive(Debug, Clone)]
struct Import {
    library_ordinal: i64,
    weak: bool,
    name: String,
    addend: i64,
}

fn truncated() -> LoadError {
    LoadError::InvalidImage("chained fixups are truncated")
}

fn u16_at(bytes: &[u8], offset: usize) -> Result<u16, LoadError> {
    let raw = bytes.get(offset..offset.checked_add(2).ok_or_else(truncated)?).ok_or_else(truncated)?;
    Ok(u16::from_le_bytes([raw[0], raw[1]]))
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, LoadError> {
    let raw = bytes.get(offset..offset.checked_add(4).ok_or_else(truncated)?).ok_or_else(truncated)?;
    Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
}

fn u64_at(bytes: &[u8], offset: usize) -> Result<u64, LoadError> {
    let raw = bytes.get(offset..offset.checked_add(8).ok_or_else(truncated)?).ok_or_else(truncated)?;
    let mut array = [0u8; 8];
    array.copy_from_slice(raw);
    Ok(u64::from_le_bytes(array))
}

fn cstring_at(bytes: &[u8], offset: usize) -> Result<String, LoadError> {
    let tail = bytes.get(offset..).ok_or_else(truncated)?;
    let end = tail
        .iter()
        .position(|byte| *byte == 0)
        .ok_or(LoadError::InvalidImage("chained import name is not terminated"))?;
    Ok(String::from_utf8_lossy(&tail[..end]).into_owned())
}

fn read_header(blob: &[u8]) -> Result<Header, LoadError> {
    let to_usize = |value: u32| {
        usize::try_from(value).map_err(|_| LoadError::InvalidImage("chained fixups offset overflow"))
    };
    let version = u32_at(blob, 0)?;
    if version != 0 {
        return Err(LoadError::Unsupported("chained fixups version"));
    }
    let symbols_format = u32_at(blob, 24)?;
    if symbols_format != 0 {
        return Err(LoadError::Unsupported("compressed chained symbol table"));
    }
    Ok(Header {
        starts_offset: to_usize(u32_at(blob, 4)?)?,
        imports_offset: to_usize(u32_at(blob, 8)?)?,
        symbols_offset: to_usize(u32_at(blob, 12)?)?,
        imports_count: to_usize(u32_at(blob, 16)?)?,
        imports_format: u32_at(blob, 20)?,
    })
}

fn read_imports(blob: &[u8], header: Header) -> Result<Vec<Import>, LoadError> {
    let entry_size = match header.imports_format {
        IMPORT_FORMAT_PLAIN => 4,
        IMPORT_FORMAT_ADDEND => 8,
        _ => return Err(LoadError::Unsupported("chained import format")),
    };
    let mut imports = Vec::with_capacity(header.imports_count);
    for index in 0..header.imports_count {
        let at = header.imports_offset + index * entry_size;
        let raw = u32_at(blob, at)?;
        let library_ordinal = i64::from((raw & 0xff) as u8 as i8);
        let weak = (raw >> 8) & 1 == 1;
        let name_offset = (raw >> 9) as usize;
        let addend = if header.imports_format == IMPORT_FORMAT_ADDEND {
            i64::from(u32_at(blob, at + 4)? as i32)
        } else {
            0
        };
        let name = cstring_at(blob, header.symbols_offset + name_offset)?;
        imports.push(Import {
            library_ordinal,
            weak,
            name,
            addend,
        });
    }
    Ok(imports)
}

/// Decodes every fixup in the chained-fixups blob.
///
/// `blob` is the LC_DYLD_CHAINED_FIXUPS data. `memory` is the mapped image (pointers are
/// read from it, so segments must already be copied in), and `preferred_base` is the
/// address of `memory[0]`.
pub(crate) fn decode(
    blob: &[u8],
    memory: &[u8],
    preferred_base: u64,
    segments: &[Segment],
) -> Result<Vec<ChainedFixup>, LoadError> {
    let header = read_header(blob)?;
    let imports = read_imports(blob, header)?;
    let mut fixups = Vec::new();

    let starts = header.starts_offset;
    let seg_count = u32_at(blob, starts)? as usize;
    for segment_index in 0..seg_count {
        let info_offset = u32_at(blob, starts + 4 + 4 * segment_index)? as usize;
        if info_offset == 0 {
            continue;
        }
        if segment_index >= segments.len() {
            return Err(LoadError::InvalidImage("chained starts name a missing segment"));
        }
        let info = starts + info_offset;
        let page_size = usize::from(u16_at(blob, info + 4)?);
        let pointer_format = u16_at(blob, info + 6)?;
        let segment_offset = u64_at(blob, info + 8)?;
        let page_count = usize::from(u16_at(blob, info + 20)?);
        let offset_format = match pointer_format {
            POINTER_FORMAT_PTR_64 => false,
            POINTER_FORMAT_PTR_64_OFFSET => true,
            _ => return Err(LoadError::Unsupported("chained pointer format")),
        };

        for page in 0..page_count {
            let start = u16_at(blob, info + 22 + 2 * page)?;
            if start == PAGE_START_NONE {
                continue;
            }
            let mut offset = segment_offset
                .checked_add((page as u64).saturating_mul(page_size as u64))
                .and_then(|value| value.checked_add(u64::from(start)))
                .ok_or(LoadError::InvalidImage("chained fixup offset overflow"))?;

            for _ in 0..MAX_CHAIN_LENGTH {
                let address = preferred_base.wrapping_add(offset);
                let index = usize::try_from(offset)
                    .map_err(|_| LoadError::InvalidImage("chained fixup outside image"))?;
                let raw = u64_at(memory, index)?;
                let next = (raw >> 51) & 0xfff;
                let is_bind = raw >> 63 == 1;

                if is_bind {
                    let ordinal = usize::try_from(raw & 0xff_ffff)
                        .map_err(|_| LoadError::InvalidImage("chained import ordinal overflow"))?;
                    let import = imports
                        .get(ordinal)
                        .ok_or(LoadError::InvalidImage("chained bind names a missing import"))?;
                    let addend = ((raw >> 24) & 0xff) as i64;
                    fixups.push(ChainedFixup::Bind {
                        address,
                        segment_index,
                        symbol: import.name.clone(),
                        library_ordinal: import.library_ordinal,
                        weak: import.weak,
                        addend: addend.wrapping_add(import.addend),
                    });
                } else {
                    let high = (raw >> 36) & 0xff;
                    let mut target = (raw & 0xf_ffff_ffff) | (high << 56);
                    if offset_format {
                        target = preferred_base.wrapping_add(target);
                    }
                    fixups.push(ChainedFixup::Rebase { address, target });
                }

                if next == 0 {
                    break;
                }
                offset = offset
                    .checked_add(next * 4)
                    .ok_or(LoadError::InvalidImage("chained fixup offset overflow"))?;
            }
        }
    }
    Ok(fixups)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x1_0000_0000;

    fn segment(name: &str, vmaddr: u64, vmsize: u64) -> Segment {
        Segment {
            name: name.into(),
            vmaddr,
            vmsize,
            fileoff: 0,
            filesize: 0,
            initprot: 3,
            maxprot: 3,
        }
    }

    /// Builds a fixups blob with one data page holding a rebase and a bind.
    ///
    /// Page layout (segment offset 0x2000, page size 0x1000, first fixup at +0x10):
    ///   +0x10: rebase to BASE+0x2040, next = 2 (chain step 8 bytes)
    ///   +0x18: bind to import 0 (`_puts`), addend 0, next = 0
    fn blob() -> (Vec<u8>, Vec<u8>) {
        let mut b = Vec::new();
        let push32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
        // Header (28 bytes): version, starts, imports, symbols, count, imports_fmt, syms_fmt.
        let header_len = 28u32;
        let starts_offset = header_len;
        // starts_in_image: seg_count=2, seg 0 has no data, seg 1 has one page.
        let image_starts_len = 4 + 4 * 2;
        let segment_info_offset = image_starts_len; // relative to starts_in_image
        let segment_info_len = 22 + 2;
        let imports_offset = starts_offset + image_starts_len + segment_info_len;
        let imports_len = 4u32;
        let symbols_offset = imports_offset + imports_len;
        let symbol_name = b"_puts\0";

        for v in [0, starts_offset, imports_offset, symbols_offset, 1, IMPORT_FORMAT_PLAIN, 0] {
            push32(&mut b, v);
        }
        // starts_in_image
        push32(&mut b, 2);
        push32(&mut b, 0);
        push32(&mut b, segment_info_offset);
        // starts_in_segment: size, page_size, format, segment_offset, max, page_count, starts[1]
        push32(&mut b, segment_info_len);
        b.extend_from_slice(&0x1000u16.to_le_bytes());
        b.extend_from_slice(&POINTER_FORMAT_PTR_64.to_le_bytes());
        b.extend_from_slice(&0x2000u64.to_le_bytes());
        push32(&mut b, 0);
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&0x10u16.to_le_bytes());
        // import 0: lib ordinal 1, not weak, name at symbols+0
        push32(&mut b, 1);
        b.extend_from_slice(symbol_name);

        // Memory image: a 0x3000 region at BASE; the page sits at offset 0x2000.
        let mut memory = vec![0u8; 0x3000];
        let rebase_raw: u64 = (BASE + 0x2040) | (2u64 << 51);
        let bind_raw: u64 = 1u64 << 63; // ordinal 0, addend 0, next 0
        memory[0x2010..0x2018].copy_from_slice(&rebase_raw.to_le_bytes());
        memory[0x2018..0x2020].copy_from_slice(&bind_raw.to_le_bytes());
        (b, memory)
    }

    #[test]
    fn decodes_rebase_and_bind_from_a_page_chain() {
        let (blob, memory) = blob();
        let segments = vec![segment("__PAGEZERO", 0, 0x1_0000_0000), segment("__DATA", BASE + 0x2000, 0x1000)];
        // The bind chain step is in `memory` at +0x18; the chain walk reads memory at offset 0x2010.
        let fixups = decode(&blob, &memory, BASE, &segments).unwrap();
        assert_eq!(
            fixups,
            vec![
                ChainedFixup::Rebase {
                    address: BASE + 0x2010,
                    target: BASE + 0x2040,
                },
                ChainedFixup::Bind {
                    address: BASE + 0x2018,
                    segment_index: 1,
                    symbol: "_puts".into(),
                    library_ordinal: 1,
                    weak: false,
                    addend: 0,
                },
            ]
        );
    }

    #[test]
    fn rejects_unknown_pointer_format() {
        let (mut blob, memory) = blob();
        // starts_in_segment.pointer_format lives at starts + image_len + 6.
        let format_at = 28 + 12 + 6;
        blob[format_at..format_at + 2].copy_from_slice(&5u16.to_le_bytes());
        let segments = vec![segment("__PAGEZERO", 0, 0x1_0000_0000), segment("__DATA", BASE + 0x2000, 0x1000)];
        assert_eq!(
            decode(&blob, &memory, BASE, &segments),
            Err(LoadError::Unsupported("chained pointer format"))
        );
    }
}
