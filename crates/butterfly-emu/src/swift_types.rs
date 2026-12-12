//! Reads Swift nominal type descriptors from a loaded image, using its `__swift5_types`
//! section. Each entry is a 32-bit offset to a descriptor. A descriptor starts with a
//! 32-bit flags word (the low five bits give the kind), then a parent offset, then a
//! name offset for nominal types.

use butterfly_macho::loader::LoadedImage;
use butterfly_macho::Section;

const KIND_MASK: u32 = 0x1f;
const KIND_CLASS: u32 = 16;
const KIND_STRUCT: u32 = 17;
const KIND_ENUM: u32 = 18;
const NAME_OFFSET_FIELD: u64 = 8;
const MAX_NAME: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeKind {
    Class,
    Struct,
    Enum,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDescriptor {
    pub address: u64,
    pub kind: TypeKind,
    pub name: String,
}

/// Decodes every nominal type in the image's `__swift5_types` section. Other descriptor
/// kinds (protocols, extensions, modules) are skipped.
pub fn type_descriptors(image: &LoadedImage, sections: &[Section]) -> Result<Vec<TypeDescriptor>, String> {
    let Some(section) = sections.iter().find(|s| s.name == "__swift5_types") else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for index in 0..section.size / 4 {
        let field = section.address + index * 4;
        let descriptor = relative(image, field)?;
        let flags = read_u32(image, descriptor)?;
        let kind = match flags & KIND_MASK {
            KIND_CLASS => TypeKind::Class,
            KIND_STRUCT => TypeKind::Struct,
            KIND_ENUM => TypeKind::Enum,
            _ => continue,
        };
        let name_address = relative(image, descriptor + NAME_OFFSET_FIELD)?;
        let name = read_cstring(image, name_address)?;
        found.push(TypeDescriptor {
            address: descriptor,
            kind,
            name,
        });
    }
    Ok(found)
}

/// Follows a 32-bit offset stored at `field`, relative to the field's own address.
fn relative(image: &LoadedImage, field: u64) -> Result<u64, String> {
    let offset = read_u32(image, field)? as i32;
    Ok(field.wrapping_add_signed(i64::from(offset)))
}

fn bytes_at(image: &LoadedImage, address: u64, len: usize) -> Result<&[u8], String> {
    let offset = address
        .checked_sub(image.load_base)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| format!("address 0x{address:x} is outside the image"))?;
    image
        .memory
        .get(offset..offset + len)
        .ok_or_else(|| format!("address 0x{address:x} is outside the image"))
}

fn read_u32(image: &LoadedImage, address: u64) -> Result<u32, String> {
    let bytes = bytes_at(image, address, 4)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_cstring(image: &LoadedImage, address: u64) -> Result<String, String> {
    let mut name = Vec::new();
    for index in 0..MAX_NAME as u64 {
        let byte = bytes_at(image, address + index, 1)?[0];
        if byte == 0 {
            return String::from_utf8(name).map_err(|_| "type name is not UTF-8".into());
        }
        name.push(byte);
    }
    Err("type name is too long".into())
}
