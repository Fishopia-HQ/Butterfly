//! Safe parsing of 64-bit Mach-O and FAT/FAT64 binaries.
//!
//! Use [`parse`] to inspect architecture, file type, linked dylibs, segments,
//! encryption, and dyld metadata. [`loader::map_arm64`] can statically map an
//! unencrypted arm64 executable and apply classic pointer fixups into an owned,
//! non-executable buffer. Neither operation executes code.
//!
//! ```
//! # fn inspect(bytes: &[u8]) -> Result<(), butterfly_macho::ParseError> {
//! let binary = butterfly_macho::parse(bytes)?;
//! for slice in &binary.slices {
//!     println!("{:?}: {:?}", slice.architecture, slice.file_type);
//! }
//! # Ok(())
//! # }
//! ```

use std::fmt;

pub mod loader;
mod chained;
pub mod exports;

const MH_MAGIC_64: u32 = 0xfeed_facf;
const FAT_MAGIC: u32 = 0xcafe_babe;
const FAT_MAGIC_64: u32 = 0xcafe_babf;
const HEADER_64_SIZE: usize = 32;
const FAT_ARCH_SIZE: usize = 20;
const FAT_ARCH_64_SIZE: usize = 32;
const SEGMENT_64_SIZE: usize = 72;
const SECTION_64_SIZE: usize = 80;

const LC_SYMTAB: u32 = 0x0000_0002;
const LC_SEGMENT_64: u32 = 0x0000_0019;
const LC_DYLD_INFO: u32 = 0x0000_0022;
const LC_DYLD_INFO_ONLY: u32 = 0x8000_0022;
const LC_MAIN: u32 = 0x8000_0028;
const LC_DYLD_EXPORTS_TRIE: u32 = 0x8000_0033;
const LC_LOAD_DYLIB: u32 = 0x0000_000c;
const LC_LOAD_WEAK_DYLIB: u32 = 0x8000_0018;
const LC_REEXPORT_DYLIB: u32 = 0x8000_001f;
const LC_LAZY_LOAD_DYLIB: u32 = 0x0000_0020;
const LC_LOAD_UPWARD_DYLIB: u32 = 0x8000_0023;
const LC_ENCRYPTION_INFO: u32 = 0x0000_0021;
const LC_ENCRYPTION_INFO_64: u32 = 0x0000_002c;
const LC_DYLD_CHAINED_FIXUPS: u32 = 0x8000_0034;

/// Errors returned when a Mach-O or universal-binary structure is malformed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The input does not begin with a recognized 64-bit Mach-O/FAT magic.
    InvalidMagic,
    /// The input ended before the named structure was complete.
    Truncated(&'static str),
    /// A FAT/FAT64 table or slice declaration is invalid.
    InvalidFat(&'static str),
    /// A load command or one of its recognized payloads is invalid.
    InvalidLoadCommand(&'static str),
    /// A recognized dylib name is not valid UTF-8.
    InvalidDylibName,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => f.write_str("unrecognized Mach-O/FAT magic"),
            Self::Truncated(what) => write!(f, "truncated {what}"),
            Self::InvalidFat(what) => write!(f, "invalid FAT binary: {what}"),
            Self::InvalidLoadCommand(what) => write!(f, "invalid load command: {what}"),
            Self::InvalidDylibName => f.write_str("dylib name is not valid UTF-8"),
        }
    }
}

impl std::error::Error for ParseError {}

/// CPU family identified by a Mach-O header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Architecture {
    Arm64,
    Arm64_32,
    X86_64,
    Arm,
    X86,
    /// An architecture whose CPU type is not recognized by this crate.
    Unknown(u32),
}

impl Architecture {
    fn from_cpu_type(cpu_type: u32) -> Self {
        match cpu_type {
            0x0100_000c => Self::Arm64,
            0x0200_000c => Self::Arm64_32,
            0x0100_0007 => Self::X86_64,
            12 => Self::Arm,
            7 => Self::X86,
            other => Self::Unknown(other),
        }
    }
}

/// Mach-O file type from the 64-bit header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileType {
    Object,
    Execute,
    FixedVmLibrary,
    Core,
    Preload,
    Dylib,
    Dylinker,
    Bundle,
    DylibStub,
    Dsym,
    KextBundle,
    Fileset,
    /// A file type not listed in this crate's known constants.
    Unknown(u32),
}

impl FileType {
    fn from_raw(value: u32) -> Self {
        match value {
            1 => Self::Object,
            2 => Self::Execute,
            3 => Self::FixedVmLibrary,
            4 => Self::Core,
            5 => Self::Preload,
            6 => Self::Dylib,
            7 => Self::Dylinker,
            8 => Self::Bundle,
            9 => Self::DylibStub,
            10 => Self::Dsym,
            11 => Self::KextBundle,
            12 => Self::Fileset,
            other => Self::Unknown(other),
        }
    }
}

/// Encryption load-command information, when an encryption marker exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncryptionInfo {
    /// The `cryptid` value from the encryption-info command.
    pub cryptid: u32,
}

impl EncryptionInfo {
    /// Whether the encryption command marks this slice as encrypted.
    pub const fn is_encrypted(self) -> bool {
        self.cryptid != 0
    }
}

/// One LC_SEGMENT_64 load command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub name: String,
    pub vmaddr: u64,
    pub vmsize: u64,
    pub fileoff: u64,
    pub filesize: u64,
    pub maxprot: u32,
    pub initprot: u32,
}

/// One section declared inside an `LC_SEGMENT_64` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub segment_name: String,
    pub address: u64,
    pub size: u64,
}

/// Opcode-stream locations from LC_DYLD_INFO / LC_DYLD_INFO_ONLY.
/// Offsets are relative to the start of the thin image, like `fileoff`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DyldInfo {
    pub rebase_off: u32,
    pub rebase_size: u32,
    pub bind_off: u32,
    pub bind_size: u32,
    pub weak_bind_off: u32,
    pub weak_bind_size: u32,
    pub lazy_bind_off: u32,
    pub lazy_bind_size: u32,
    /// Data range for LC_DYLD_CHAINED_FIXUPS, unsupported by this loader phase.
    pub chained_fixups: Option<(u32, u32)>,
}

/// Metadata parsed from one thin Mach-O image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slice {
    /// Architecture reported by the Mach-O header.
    pub architecture: Architecture,
    /// Raw CPU type from the Mach-O header.
    pub cpu_type: u32,
    /// Raw CPU subtype from the Mach-O header.
    pub cpu_subtype: u32,
    /// Mach-O file type.
    pub file_type: FileType,
    /// Names of linked dylibs found in dependency load commands.
    pub dylibs: Vec<String>,
    /// Encryption metadata, if an encryption-info command is present.
    pub encryption: Option<EncryptionInfo>,
    /// Undefined external symbols this image expects from other images
    /// (for example `_OBJC_CLASS_$_UIView` or `_UIApplicationMain`).
    pub imports: Vec<String>,
    /// Segments in load-command order (the order dyld fixup opcodes index into).
    pub segments: Vec<Segment>,
    /// Sections in load-command order, including Objective-C metadata sections.
    pub sections: Vec<Section>,
    /// Rebase and bind opcode streams, if the image uses LC_DYLD_INFO(_ONLY).
    pub dyld_info: Option<DyldInfo>,
    /// Data range for LC_DYLD_EXPORTS_TRIE, when present.
    pub exports_trie: Option<(u32, u32)>,
    /// Entry point offset from LC_MAIN, relative to the __TEXT segment's vmaddr.
    pub entry_offset: Option<u64>,
    /// Where this slice starts in the input file (0 for thin files).
    pub offset: usize,
    /// Length of this slice in the input file.
    pub size: usize,
}

impl Slice {
    /// Whether this slice has a nonzero encryption `cryptid`.
    pub fn is_encrypted(&self) -> bool {
        self.encryption.is_some_and(EncryptionInfo::is_encrypted)
    }
}

/// Parsed metadata from a thin Mach-O image or a FAT/FAT64 collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binary {
    /// Thin Mach-O slices. A thin input has one slice; FAT inputs have one per
    /// declared architecture.
    pub slices: Vec<Slice>,
}

impl Binary {
    /// Returns the architectures of the contained slices, in input order.
    pub fn architectures(&self) -> impl Iterator<Item = Architecture> + '_ {
        self.slices.iter().map(|slice| slice.architecture)
    }
}

#[derive(Clone, Copy)]
enum Endian {
    Little,
    Big,
}

impl Endian {
    fn u32(self, bytes: &[u8]) -> Result<u32, ParseError> {
        let bytes: [u8; 4] = bytes
            .get(..4)
            .ok_or(ParseError::Truncated("32-bit integer"))?
            .try_into()
            .expect("slice length was checked");
        Ok(match self {
            Self::Little => u32::from_le_bytes(bytes),
            Self::Big => u32::from_be_bytes(bytes),
        })
    }

    fn u64(self, bytes: &[u8]) -> Result<u64, ParseError> {
        let bytes: [u8; 8] = bytes
            .get(..8)
            .ok_or(ParseError::Truncated("64-bit integer"))?
            .try_into()
            .expect("slice length was checked");
        Ok(match self {
            Self::Little => u64::from_le_bytes(bytes),
            Self::Big => u64::from_be_bytes(bytes),
        })
    }
}

/// Parse a 64-bit Mach-O or FAT/FAT64 byte slice into metadata.
///
/// The function validates every header, load-command, and FAT-slice boundary
/// before reading it. It does not map or execute any file contents.
pub fn parse(bytes: &[u8]) -> Result<Binary, ParseError> {
    let magic = bytes.get(..4).ok_or(ParseError::Truncated("magic"))?;
    let big_magic = u32::from_be_bytes(magic.try_into().expect("four bytes checked"));
    let little_magic = u32::from_le_bytes(magic.try_into().expect("four bytes checked"));

    match (big_magic, little_magic) {
        (MH_MAGIC_64, _) => Ok(Binary {
            slices: vec![parse_thin(bytes, Endian::Big)?],
        }),
        (_, MH_MAGIC_64) => Ok(Binary {
            slices: vec![parse_thin(bytes, Endian::Little)?],
        }),
        (FAT_MAGIC, _) => parse_fat(bytes, Endian::Big, false),
        (_, FAT_MAGIC) => parse_fat(bytes, Endian::Little, false),
        (FAT_MAGIC_64, _) => parse_fat(bytes, Endian::Big, true),
        (_, FAT_MAGIC_64) => parse_fat(bytes, Endian::Little, true),
        _ => Err(ParseError::InvalidMagic),
    }
}

fn parse_fat(bytes: &[u8], endian: Endian, is_64: bool) -> Result<Binary, ParseError> {
    if bytes.len() < 8 {
        return Err(ParseError::Truncated("FAT header"));
    }
    let count = usize::try_from(endian.u32(&bytes[4..8])?)
        .map_err(|_| ParseError::InvalidFat("architecture count overflow"))?;
    if count == 0 {
        return Err(ParseError::InvalidFat("no architectures declared"));
    }
    let entry_size = if is_64 {
        FAT_ARCH_64_SIZE
    } else {
        FAT_ARCH_SIZE
    };
    let table_size = count
        .checked_mul(entry_size)
        .ok_or(ParseError::InvalidFat("architecture table overflow"))?;
    let table_end = 8usize
        .checked_add(table_size)
        .ok_or(ParseError::InvalidFat("architecture table overflow"))?;
    if table_end > bytes.len() {
        return Err(ParseError::Truncated("FAT architecture table"));
    }

    let mut slices = Vec::with_capacity(count);
    for index in 0..count {
        let entry_start = 8 + index * entry_size;
        let entry = &bytes[entry_start..entry_start + entry_size];
        let declared_cpu = endian.u32(&entry[0..4])?;
        let declared_subtype = endian.u32(&entry[4..8])?;
        let (offset, size) = if is_64 {
            (endian.u64(&entry[8..16])?, endian.u64(&entry[16..24])?)
        } else {
            (
                u64::from(endian.u32(&entry[8..12])?),
                u64::from(endian.u32(&entry[12..16])?),
            )
        };
        let start =
            usize::try_from(offset).map_err(|_| ParseError::InvalidFat("slice offset overflow"))?;
        let size =
            usize::try_from(size).map_err(|_| ParseError::InvalidFat("slice size overflow"))?;
        let end = start
            .checked_add(size)
            .ok_or(ParseError::InvalidFat("slice bounds overflow"))?;
        if start < table_end || end > bytes.len() || size == 0 {
            return Err(ParseError::InvalidFat("slice is outside the file"));
        }

        let slice_bytes = &bytes[start..end];
        if is_32bit_macho(slice_bytes) {
            // 32-bit slices (for example armv7) are not supported. Skip them so the
            // arm64 slice in the same FAT file can still be inspected.
            continue;
        }
        let mut slice = parse_thin(slice_bytes, endian_of_macho(slice_bytes)?)?;
        slice.offset = start;
        slice.size = size;
        if declared_cpu != slice.cpu_type
            || subtype_base(declared_subtype) != subtype_base(slice.cpu_subtype)
        {
            return Err(ParseError::InvalidFat(
                "slice CPU metadata does not match its header",
            ));
        }
        slices.push(slice);
    }
    if slices.is_empty() {
        return Err(ParseError::InvalidFat("no 64-bit Mach-O slice"));
    }
    Ok(Binary { slices })
}

/// Reads the nlist_64 table and returns undefined external symbols (imports).
/// Defined symbols and local symbols are skipped.
fn collect_imports(
    bytes: &[u8],
    endian: Endian,
    symoff: usize,
    nsyms: usize,
    stroff: usize,
    strsize: usize,
) -> Result<Vec<String>, ParseError> {
    const NLIST_64_SIZE: usize = 16;
    const N_TYPE_MASK: u8 = 0x0e;
    const N_UNDF: u8 = 0x00;
    const N_EXT: u8 = 0x01;

    let table_end = nsyms
        .checked_mul(NLIST_64_SIZE)
        .and_then(|size| size.checked_add(symoff))
        .ok_or(ParseError::InvalidLoadCommand("symbol table overflow"))?;
    let strings_end = stroff
        .checked_add(strsize)
        .ok_or(ParseError::InvalidLoadCommand("string table overflow"))?;
    if table_end > bytes.len() || strings_end > bytes.len() {
        return Err(ParseError::Truncated("symbol or string table"));
    }
    let strings = &bytes[stroff..strings_end];

    let mut imports = Vec::new();
    for index in 0..nsyms {
        let entry = symoff + index * NLIST_64_SIZE;
        let string_index = usize::try_from(endian.u32(&bytes[entry..entry + 4])?)
            .map_err(|_| ParseError::InvalidLoadCommand("symbol name offset overflow"))?;
        let kind = bytes[entry + 4];
        let undefined_external = kind & N_TYPE_MASK == N_UNDF && kind & N_EXT != 0;
        if !undefined_external || string_index == 0 {
            continue;
        }
        let tail = strings
            .get(string_index..)
            .ok_or(ParseError::InvalidLoadCommand(
                "symbol name outside string table",
            ))?;
        let nul = tail
            .iter()
            .position(|byte| *byte == 0)
            .ok_or(ParseError::InvalidLoadCommand(
                "symbol name is not terminated",
            ))?;
        let name = std::str::from_utf8(&tail[..nul])
            .map_err(|_| ParseError::InvalidLoadCommand("symbol name is not UTF-8"))?;
        imports.push(name.to_owned());
    }
    Ok(imports)
}

fn is_32bit_macho(bytes: &[u8]) -> bool {
    const MH_MAGIC: u32 = 0xfeed_face;
    let Some(magic) = bytes.get(..4) else {
        return false;
    };
    let big = u32::from_be_bytes(magic.try_into().expect("four bytes checked"));
    let little = u32::from_le_bytes(magic.try_into().expect("four bytes checked"));
    big == MH_MAGIC || little == MH_MAGIC
}

fn subtype_base(cpu_subtype: u32) -> u32 {
    cpu_subtype & 0x00ff_ffff
}

fn validate_command_data_range(
    bytes: &[u8],
    offset: u32,
    size: u32,
    description: &'static str,
) -> Result<(), ParseError> {
    if size == 0 {
        return Ok(());
    }
    let start = usize::try_from(offset)
        .map_err(|_| ParseError::InvalidLoadCommand("data offset overflow"))?;
    let length =
        usize::try_from(size).map_err(|_| ParseError::InvalidLoadCommand("data size overflow"))?;
    let end = start
        .checked_add(length)
        .ok_or(ParseError::InvalidLoadCommand("data range overflow"))?;
    if end > bytes.len() {
        return Err(ParseError::InvalidLoadCommand(match description {
            "dyld opcode" => "dyld opcode range is outside the Mach-O image",
            "chained fixups" => "chained fixups range is outside the Mach-O image",
            _ => "load-command data range is outside the Mach-O image",
        }));
    }
    Ok(())
}

fn endian_of_macho(bytes: &[u8]) -> Result<Endian, ParseError> {
    let magic = bytes
        .get(..4)
        .ok_or(ParseError::Truncated("Mach-O magic"))?;
    let big = u32::from_be_bytes(magic.try_into().expect("four bytes checked"));
    let little = u32::from_le_bytes(magic.try_into().expect("four bytes checked"));
    if big == MH_MAGIC_64 {
        Ok(Endian::Big)
    } else if little == MH_MAGIC_64 {
        Ok(Endian::Little)
    } else {
        Err(ParseError::InvalidFat("slice is not a 64-bit Mach-O image"))
    }
}

fn parse_thin(bytes: &[u8], endian: Endian) -> Result<Slice, ParseError> {
    if bytes.len() < HEADER_64_SIZE {
        return Err(ParseError::Truncated("64-bit Mach-O header"));
    }
    let magic = endian.u32(&bytes[0..4])?;
    if magic != MH_MAGIC_64 {
        return Err(ParseError::InvalidMagic);
    }
    let cpu_type = endian.u32(&bytes[4..8])?;
    let cpu_subtype = endian.u32(&bytes[8..12])?;
    let file_type = endian.u32(&bytes[12..16])?;
    let ncmds = usize::try_from(endian.u32(&bytes[16..20])?)
        .map_err(|_| ParseError::InvalidLoadCommand("command count overflow"))?;
    let sizeofcmds = usize::try_from(endian.u32(&bytes[20..24])?)
        .map_err(|_| ParseError::InvalidLoadCommand("command size overflow"))?;
    let commands_start = HEADER_64_SIZE;
    let commands_end = commands_start
        .checked_add(sizeofcmds)
        .ok_or(ParseError::InvalidLoadCommand("command range overflow"))?;
    if commands_end > bytes.len() {
        return Err(ParseError::Truncated("load-command area"));
    }

    let mut cursor = commands_start;
    let mut dylibs = Vec::new();
    let mut encryption = None;
    let mut symtab: Option<(usize, usize, usize, usize)> = None;
    let mut segments = Vec::new();
    let mut sections = Vec::new();
    let mut dyld_info = None;
    let mut entry_offset = None;
    let mut exports_trie = None;
    for _ in 0..ncmds {
        if cursor
            .checked_add(8)
            .filter(|end| *end <= commands_end)
            .is_none()
        {
            return Err(ParseError::InvalidLoadCommand(
                "command header exceeds the command area",
            ));
        }
        let command = endian.u32(&bytes[cursor..cursor + 4])?;
        let command_size = usize::try_from(endian.u32(&bytes[cursor + 4..cursor + 8])?)
            .map_err(|_| ParseError::InvalidLoadCommand("command size overflow"))?;
        if command_size < 8 {
            return Err(ParseError::InvalidLoadCommand(
                "command is smaller than its header",
            ));
        }
        let command_end = cursor
            .checked_add(command_size)
            .ok_or(ParseError::InvalidLoadCommand("command range overflow"))?;
        if command_end > commands_end {
            return Err(ParseError::InvalidLoadCommand(
                "command extends beyond the command area",
            ));
        }
        let payload = &bytes[cursor..command_end];
        if is_dylib_command(command) {
            if command_size < 24 {
                return Err(ParseError::InvalidLoadCommand(
                    "dylib command is smaller than its fixed fields",
                ));
            }
            let name_offset = usize::try_from(endian.u32(&payload[8..12])?)
                .map_err(|_| ParseError::InvalidLoadCommand("dylib name offset overflow"))?;
            if name_offset < 24 || name_offset >= command_size {
                return Err(ParseError::InvalidLoadCommand(
                    "dylib name offset is out of bounds",
                ));
            }
            let name_bytes = &payload[name_offset..];
            let nul = name_bytes.iter().position(|byte| *byte == 0).ok_or(
                ParseError::InvalidLoadCommand("dylib name is not terminated"),
            )?;
            let name = std::str::from_utf8(&name_bytes[..nul])
                .map_err(|_| ParseError::InvalidDylibName)?;
            dylibs.push(name.to_owned());
        } else if command == LC_ENCRYPTION_INFO || command == LC_ENCRYPTION_INFO_64 {
            let minimum_size = if command == LC_ENCRYPTION_INFO_64 {
                24
            } else {
                20
            };
            if command_size < minimum_size {
                return Err(ParseError::InvalidLoadCommand(
                    "encryption-info command is too small",
                ));
            }
            if encryption.is_some() {
                return Err(ParseError::InvalidLoadCommand(
                    "multiple encryption-info commands",
                ));
            }
            encryption = Some(EncryptionInfo {
                cryptid: endian.u32(&payload[16..20])?,
            });
        }
        if command == LC_SEGMENT_64 {
            if command_size < SEGMENT_64_SIZE {
                return Err(ParseError::InvalidLoadCommand(
                    "segment command is smaller than its fixed fields",
                ));
            }
            let name_end = payload[8..24].iter().position(|b| *b == 0).unwrap_or(16);
            let vmaddr = endian.u64(&payload[24..32])?;
            let vmsize = endian.u64(&payload[32..40])?;
            let fileoff = endian.u64(&payload[40..48])?;
            let filesize = endian.u64(&payload[48..56])?;
            let section_count = usize::try_from(endian.u32(&payload[64..68])?)
                .map_err(|_| ParseError::InvalidLoadCommand("section count overflow"))?;
            let required_size = section_count
                .checked_mul(SECTION_64_SIZE)
                .and_then(|size| SEGMENT_64_SIZE.checked_add(size))
                .ok_or(ParseError::InvalidLoadCommand(
                    "section table size overflow",
                ))?;
            if required_size > command_size {
                return Err(ParseError::InvalidLoadCommand(
                    "section table extends beyond segment command",
                ));
            }
            let vm_end = vmaddr
                .checked_add(vmsize)
                .ok_or(ParseError::InvalidLoadCommand(
                    "segment virtual range overflow",
                ))?;
            let file_end = fileoff
                .checked_add(filesize)
                .ok_or(ParseError::InvalidLoadCommand(
                    "segment file range overflow",
                ))?;
            if file_end > bytes.len() as u64 {
                return Err(ParseError::InvalidLoadCommand(
                    "segment file range is outside the Mach-O image",
                ));
            }
            let segment_name = String::from_utf8_lossy(&payload[8..8 + name_end]).into_owned();
            for index in 0..section_count {
                let start = SEGMENT_64_SIZE + index * SECTION_64_SIZE;
                let section = &payload[start..start + SECTION_64_SIZE];
                let section_name_end = section[..16]
                    .iter()
                    .position(|byte| *byte == 0)
                    .unwrap_or(16);
                let section_segment_end = section[16..32]
                    .iter()
                    .position(|byte| *byte == 0)
                    .unwrap_or(16);
                let section_address = endian.u64(&section[32..40])?;
                let section_size = endian.u64(&section[40..48])?;
                let section_end = section_address.checked_add(section_size).ok_or(
                    ParseError::InvalidLoadCommand("section virtual range overflow"),
                )?;
                if section_address < vmaddr || section_end > vm_end {
                    return Err(ParseError::InvalidLoadCommand(
                        "section extends beyond its segment",
                    ));
                }
                sections.push(Section {
                    name: String::from_utf8_lossy(&section[..section_name_end]).into_owned(),
                    segment_name: String::from_utf8_lossy(&section[16..16 + section_segment_end])
                        .into_owned(),
                    address: section_address,
                    size: section_size,
                });
            }
            segments.push(Segment {
                name: segment_name,
                vmaddr,
                vmsize,
                fileoff,
                filesize,
                maxprot: endian.u32(&payload[56..60])?,
                initprot: endian.u32(&payload[60..64])?,
            });
        } else if command == LC_DYLD_INFO || command == LC_DYLD_INFO_ONLY {
            if command_size < 48 {
                return Err(ParseError::InvalidLoadCommand(
                    "dyld info command is smaller than its fixed fields",
                ));
            }
            if dyld_info.is_some() {
                return Err(ParseError::InvalidLoadCommand(
                    "multiple dyld info commands",
                ));
            }
            let chained_fixups = dyld_info
                .as_ref()
                .and_then(|previous: &DyldInfo| previous.chained_fixups);
            let info = DyldInfo {
                rebase_off: endian.u32(&payload[8..12])?,
                rebase_size: endian.u32(&payload[12..16])?,
                bind_off: endian.u32(&payload[16..20])?,
                bind_size: endian.u32(&payload[20..24])?,
                weak_bind_off: endian.u32(&payload[24..28])?,
                weak_bind_size: endian.u32(&payload[28..32])?,
                lazy_bind_off: endian.u32(&payload[32..36])?,
                lazy_bind_size: endian.u32(&payload[36..40])?,
                chained_fixups,
            };
            for (offset, size) in [
                (info.rebase_off, info.rebase_size),
                (info.bind_off, info.bind_size),
                (info.weak_bind_off, info.weak_bind_size),
                (info.lazy_bind_off, info.lazy_bind_size),
            ] {
                validate_command_data_range(bytes, offset, size, "dyld opcode")?;
            }
            dyld_info = Some(info);
        } else if command == LC_DYLD_CHAINED_FIXUPS {
            if command_size < 16 {
                return Err(ParseError::InvalidLoadCommand(
                    "chained-fixups command is smaller than its fixed fields",
                ));
            }
            let offset = endian.u32(&payload[8..12])?;
            let size = endian.u32(&payload[12..16])?;
            validate_command_data_range(bytes, offset, size, "chained fixups")?;
            let info = dyld_info.get_or_insert_with(DyldInfo::default);
            if info.chained_fixups.replace((offset, size)).is_some() {
                return Err(ParseError::InvalidLoadCommand(
                    "multiple chained-fixups commands",
                ));
            }
        } else if command == LC_DYLD_EXPORTS_TRIE {
            if command_size < 16 {
                return Err(ParseError::InvalidLoadCommand(
                    "exports trie command is smaller than its fixed fields",
                ));
            }
            let offset = endian.u32(&payload[8..12])?;
            let size = endian.u32(&payload[12..16])?;
            validate_command_data_range(bytes, offset, size, "exports trie")?;
            if exports_trie.replace((offset, size)).is_some() {
                return Err(ParseError::InvalidLoadCommand("multiple exports trie commands"));
            }
        } else if command == LC_MAIN {
            if command_size < 24 {
                return Err(ParseError::InvalidLoadCommand(
                    "main command is smaller than its fixed fields",
                ));
            }
            entry_offset = Some(endian.u64(&payload[8..16])?);
        }
        if command == LC_SYMTAB {
            if command_size < 24 {
                return Err(ParseError::InvalidLoadCommand(
                    "symtab command is smaller than its fixed fields",
                ));
            }
            let field = |at: usize| -> Result<usize, ParseError> {
                usize::try_from(endian.u32(&payload[at..at + 4])?)
                    .map_err(|_| ParseError::InvalidLoadCommand("symtab field overflow"))
            };
            symtab = Some((field(8)?, field(12)?, field(16)?, field(20)?));
        }
        cursor = command_end;
    }

    let imports = match symtab {
        Some((symoff, nsyms, stroff, strsize)) => {
            collect_imports(bytes, endian, symoff, nsyms, stroff, strsize)?
        }
        None => Vec::new(),
    };

    Ok(Slice {
        architecture: Architecture::from_cpu_type(cpu_type),
        cpu_type,
        cpu_subtype,
        file_type: FileType::from_raw(file_type),
        dylibs,
        encryption,
        imports,
        segments,
        sections,
        dyld_info,
        entry_offset,
        exports_trie,
        offset: 0,
        size: bytes.len(),
    })
}

fn is_dylib_command(command: u32) -> bool {
    matches!(
        command,
        LC_LOAD_DYLIB
            | LC_LOAD_WEAK_DYLIB
            | LC_REEXPORT_DYLIB
            | LC_LAZY_LOAD_DYLIB
            | LC_LOAD_UPWARD_DYLIB
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn thin(cpu: u32, file_type: u32, commands: &[u8], command_count: u32) -> Vec<u8> {
        let mut bytes = vec![0; HEADER_64_SIZE];
        put_u32(&mut bytes, 0, MH_MAGIC_64);
        put_u32(&mut bytes, 4, cpu);
        put_u32(&mut bytes, 8, 0);
        put_u32(&mut bytes, 12, file_type);
        put_u32(&mut bytes, 16, command_count);
        put_u32(&mut bytes, 20, commands.len() as u32);
        bytes.extend_from_slice(commands);
        bytes
    }

    fn dylib_command(name: &[u8]) -> Vec<u8> {
        let size = 24 + name.len() + 1;
        let mut command = vec![0; size];
        put_u32(&mut command, 0, LC_LOAD_DYLIB);
        put_u32(&mut command, 4, size as u32);
        put_u32(&mut command, 8, 24);
        command[24..24 + name.len()].copy_from_slice(name);
        command
    }

    fn fat(slices: &[Vec<u8>]) -> Vec<u8> {
        let table_end = 8 + slices.len() * FAT_ARCH_SIZE;
        let mut bytes = vec![0; table_end];
        bytes[..4].copy_from_slice(&FAT_MAGIC.to_be_bytes());
        bytes[4..8].copy_from_slice(&(slices.len() as u32).to_be_bytes());
        let mut offset = table_end;
        for (index, slice) in slices.iter().enumerate() {
            let entry = 8 + index * FAT_ARCH_SIZE;
            let cpu = u32::from_le_bytes(slice[4..8].try_into().unwrap());
            bytes[entry..entry + 4].copy_from_slice(&cpu.to_be_bytes());
            bytes[entry + 4..entry + 8].copy_from_slice(&0u32.to_be_bytes());
            bytes[entry + 8..entry + 12].copy_from_slice(&(offset as u32).to_be_bytes());
            bytes[entry + 12..entry + 16].copy_from_slice(&(slice.len() as u32).to_be_bytes());
            offset += slice.len();
            bytes.extend_from_slice(slice);
        }
        bytes
    }

    fn fat64(slice: &[u8]) -> Vec<u8> {
        let table_end = 8 + FAT_ARCH_64_SIZE;
        let mut bytes = vec![0; table_end];
        bytes[..4].copy_from_slice(&FAT_MAGIC_64.to_be_bytes());
        bytes[4..8].copy_from_slice(&1u32.to_be_bytes());
        let cpu = u32::from_le_bytes(slice[4..8].try_into().unwrap());
        bytes[8..12].copy_from_slice(&cpu.to_be_bytes());
        bytes[12..16].copy_from_slice(&0u32.to_be_bytes());
        bytes[16..24].copy_from_slice(&(table_end as u64).to_be_bytes());
        bytes[24..32].copy_from_slice(&(slice.len() as u64).to_be_bytes());
        bytes.extend_from_slice(slice);
        bytes
    }

    fn armv7_thin() -> Vec<u8> {
        let mut bytes = vec![0u8; HEADER_64_SIZE];
        bytes[..4].copy_from_slice(&[0xce, 0xfa, 0xed, 0xfe]); // 32-bit MH_MAGIC, little-endian
        bytes[4..8].copy_from_slice(&0xcu32.to_le_bytes()); // CPU_TYPE_ARM
        bytes
    }

    #[test]
    fn skips_32bit_slice_and_keeps_arm64_slice() {
        let arm64 = thin(0x0100_000c, 2, &[], 0);
        let parsed = parse(&fat(&[armv7_thin(), arm64])).unwrap();
        assert_eq!(parsed.slices.len(), 1);
        assert_eq!(parsed.slices[0].cpu_type, 0x0100_000c);
    }

    #[test]
    fn rejects_fat_file_with_only_32bit_slices() {
        assert_eq!(
            parse(&fat(&[armv7_thin()])),
            Err(ParseError::InvalidFat("no 64-bit Mach-O slice"))
        );
    }

    #[test]
    fn lists_undefined_external_symbols_as_imports() {
        // (name, n_type): undefined externals are imports; the defined `_main` is not.
        let symbols: [(&str, u8); 3] = [
            ("_UIApplicationMain", 0x01),
            ("_main", 0x0f),
            ("_OBJC_CLASS_$_UIView", 0x01),
        ];
        let symtab_cmd_size = 24usize;
        let symoff = HEADER_64_SIZE + symtab_cmd_size;
        let stroff = symoff + 16 * symbols.len();

        let mut strtab = vec![0u8];
        let mut string_indexes = Vec::new();
        for (name, _) in &symbols {
            string_indexes.push(strtab.len() as u32);
            strtab.extend_from_slice(name.as_bytes());
            strtab.push(0);
        }

        let mut symtab_cmd = Vec::new();
        symtab_cmd.extend_from_slice(&LC_SYMTAB.to_le_bytes());
        symtab_cmd.extend_from_slice(&(symtab_cmd_size as u32).to_le_bytes());
        symtab_cmd.extend_from_slice(&(symoff as u32).to_le_bytes());
        symtab_cmd.extend_from_slice(&(symbols.len() as u32).to_le_bytes());
        symtab_cmd.extend_from_slice(&(stroff as u32).to_le_bytes());
        symtab_cmd.extend_from_slice(&(strtab.len() as u32).to_le_bytes());

        let mut bytes = thin(0x0100_000c, 2, &symtab_cmd, 1);
        for ((_, kind), string_index) in symbols.iter().zip(&string_indexes) {
            bytes.extend_from_slice(&string_index.to_le_bytes());
            bytes.push(*kind); // n_type
            bytes.push(0); // n_sect
            bytes.extend_from_slice(&0u16.to_le_bytes()); // n_desc
            bytes.extend_from_slice(&0u64.to_le_bytes()); // n_value
        }
        bytes.extend_from_slice(&strtab);

        let parsed = parse(&bytes).unwrap();
        assert_eq!(
            parsed.slices[0].imports,
            vec![
                "_UIApplicationMain".to_string(),
                "_OBJC_CLASS_$_UIView".to_string()
            ]
        );
    }

    #[test]
    fn parses_arm64_thin_header_and_file_type() {
        let bytes = thin(0x0100_000c, 2, &[], 0);
        let parsed = parse(&bytes).unwrap();
        assert_eq!(
            parsed.architectures().collect::<Vec<_>>(),
            [Architecture::Arm64]
        );
        assert_eq!(parsed.slices[0].file_type, FileType::Execute);
        assert!(parsed.slices[0].dylibs.is_empty());
        assert_eq!(parsed.slices[0].encryption, None);
    }

    #[test]
    fn parses_fat_slices_and_dylib_names() {
        let dylib = dylib_command(b"/usr/lib/libSystem.B.dylib");
        let arm = thin(0x0100_000c, 6, &dylib, 1);
        let x86 = thin(0x0100_0007, 2, &[], 0);
        let parsed = parse(&fat(&[arm, x86])).unwrap();
        assert_eq!(
            parsed.architectures().collect::<Vec<_>>(),
            [Architecture::Arm64, Architecture::X86_64]
        );
        assert_eq!(parsed.slices[0].dylibs, ["/usr/lib/libSystem.B.dylib"]);
        assert_eq!(parsed.slices[0].file_type, FileType::Dylib);
        assert_eq!(parsed.slices[1].file_type, FileType::Execute);
    }

    #[test]
    fn parses_fat64_slice() {
        let parsed = parse(&fat64(&thin(0x0100_0007, 2, &[], 0))).unwrap();
        assert_eq!(
            parsed.architectures().collect::<Vec<_>>(),
            [Architecture::X86_64]
        );
    }

    #[test]
    fn reports_encryption_marker_and_cryptid() {
        let mut command = vec![0; 20];
        put_u32(&mut command, 0, LC_ENCRYPTION_INFO);
        put_u32(&mut command, 4, 20);
        put_u32(&mut command, 16, 1);
        let parsed = parse(&thin(0x0100_000c, 2, &command, 1)).unwrap();
        let encryption = parsed.slices[0].encryption.unwrap();
        assert_eq!(encryption.cryptid, 1);
        assert!(encryption.is_encrypted());
        assert!(parsed.slices[0].is_encrypted());
    }

    #[test]
    fn rejects_truncated_headers_and_invalid_magic() {
        assert_eq!(
            parse(&[0xcf, 0xfa]).unwrap_err(),
            ParseError::Truncated("magic")
        );
        assert_eq!(parse(&[0; 32]).unwrap_err(), ParseError::InvalidMagic);
        assert!(matches!(
            parse(&thin(0x0100_000c, 2, &[], 0)[..31]),
            Err(ParseError::Truncated("64-bit Mach-O header"))
        ));
    }

    #[test]
    fn rejects_load_commands_outside_declared_bounds() {
        let mut bytes = thin(0x0100_000c, 2, &[], 0);
        put_u32(&mut bytes, 16, 1);
        put_u32(&mut bytes, 20, 8);
        bytes.extend_from_slice(&[0; 8]);
        put_u32(&mut bytes, 36, 12);
        assert!(matches!(
            parse(&bytes),
            Err(ParseError::InvalidLoadCommand(
                "command extends beyond the command area"
            ))
        ));
    }

    #[test]
    fn rejects_truncated_fat_table_and_out_of_bounds_slice() {
        let mut bytes = vec![0; 8];
        bytes[..4].copy_from_slice(&FAT_MAGIC.to_be_bytes());
        bytes[4..8].copy_from_slice(&1u32.to_be_bytes());
        assert!(matches!(
            parse(&bytes),
            Err(ParseError::Truncated("FAT architecture table"))
        ));

        let mut bytes = fat(&[thin(0x0100_000c, 2, &[], 0)]);
        bytes[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(matches!(parse(&bytes), Err(ParseError::InvalidFat(_))));
    }
}
