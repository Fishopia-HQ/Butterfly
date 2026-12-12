//! Read-only IPA archive inspection.
//!
//! This module never extracts or executes archive contents. Its returned
//! executable bytes are intended for static inspection only.

use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::io::Read;
use zip::ZipArchive;

const MAX_INFO_PLIST_SIZE: u64 = 4 * 1024 * 1024;
const MAX_EXECUTABLE_SIZE: u64 = 512 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 100_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveMetadata {
    pub app_name: Option<String>,
    pub bundle_identifier: String,
    pub version: Option<String>,
    pub build_version: Option<String>,
    /// Archive-relative executable path, such as `Payload/Demo.app/Demo`.
    pub executable_path: String,
    pub executable_bytes: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct IpaError(pub String);

impl fmt::Display for IpaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for IpaError {}

fn err<T>(message: impl Into<String>) -> Result<T, IpaError> {
    Err(IpaError(message.into()))
}

/// Validate a ZIP member name without normalizing it. The scanner doesn't
/// extract members, but rejects unsafe or ambiguous paths before using them.
fn validate_member_path(name: &str, is_dir: bool) -> Result<(), IpaError> {
    if name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name.contains('\0')
        || name
            .split('/')
            .next()
            .is_some_and(|part| part.contains(':'))
    {
        return err(format!("unsafe IPA archive path: {name:?}"));
    }
    let body = if is_dir {
        name.strip_suffix('/').unwrap_or(name)
    } else {
        name
    };
    if body.is_empty()
        || body
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return err(format!("unsafe IPA archive path: {name:?}"));
    }
    Ok(())
}

fn valid_bundle_executable(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value.contains('/')
        && !value.contains('\\')
        && !value.contains('\0')
}

/// Inspects an IPA from disk and returns its app metadata and executable bytes.
/// Mach-O binaries in the app's Frameworks folder, as (path in the archive, bytes).
/// Covers `Frameworks/<Name>.framework/<Name>` and `Frameworks/<Name>.dylib`.
pub fn embedded_frameworks(path: impl AsRef<std::path::Path>) -> Result<Vec<(String, Vec<u8>)>, IpaError> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| IpaError(format!("cannot open archive: {e}")))?;
    let mut archive = ZipArchive::new(file).map_err(|e| IpaError(format!("not a valid archive: {e}")))?;
    let mut found = Vec::new();
    for index in 0..archive.len() {
        let name = match archive.name_for_index(index) {
            Some(name) => name.to_string(),
            None => continue,
        };
        if !is_embedded_binary(&name) {
            continue;
        }
        let mut entry = archive
            .by_index(index)
            .map_err(|e| IpaError(format!("cannot read {name}: {e}")))?;
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|e| IpaError(format!("cannot read {name}: {e}")))?;
        found.push((name, bytes));
    }
    Ok(found)
}

fn is_embedded_binary(name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    if parts.len() < 4 || parts[0] != "Payload" || !parts[1].ends_with(".app") || parts[2] != "Frameworks" {
        return false;
    }
    match parts.as_slice() {
        [_, _, _, dylib] => dylib.ends_with(".dylib"),
        [_, _, _, framework, binary] => {
            framework.strip_suffix(".framework").is_some_and(|stem| stem == *binary)
        }
        _ => false,
    }
}

#[cfg(test)]
mod embedded_name_tests {
    use super::is_embedded_binary;

    #[test]
    fn recognizes_framework_and_dylib_binaries() {
        assert!(is_embedded_binary("Payload/App.app/Frameworks/Demo.framework/Demo"));
        assert!(is_embedded_binary("Payload/App.app/Frameworks/libHelper.dylib"));
        assert!(!is_embedded_binary("Payload/App.app/Frameworks/Demo.framework/Info.plist"));
        assert!(!is_embedded_binary("Payload/App.app/App"));
        assert!(!is_embedded_binary("Payload/App.app/Frameworks/Demo.framework/Demo/extra"));
    }
}

pub fn inspect_file(path: impl AsRef<std::path::Path>) -> Result<ArchiveMetadata, IpaError> {
    let path = path.as_ref();
    let file = std::fs::File::open(path)
        .map_err(|e| IpaError(format!("cannot open {}: {e}", path.display())))?;
    let archive = ZipArchive::new(file)
        .map_err(|e| IpaError(format!("{} is not a readable ZIP IPA: {e}", path.display())))?;
    inspect_archive(archive)
}

fn inspect_archive<R: Read + std::io::Seek>(
    mut archive: ZipArchive<R>,
) -> Result<ArchiveMetadata, IpaError> {
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return err("IPA contains too many ZIP entries to inspect safely");
    }
    let mut info_indexes = Vec::new();
    let mut entry_names = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|e| IpaError(format!("cannot read ZIP directory entry {index}: {e}")))?;
        let name = std::str::from_utf8(entry.name_raw())
            .map_err(|_| IpaError(format!("ZIP entry {index} has a non-UTF-8 path")))?;
        validate_member_path(name, entry.is_dir())?;
        if is_app_info_path(name) {
            info_indexes.push(index);
        }
        entry_names.push(name.to_owned());
    }

    if info_indexes.len() != 1 {
        return err(if info_indexes.is_empty() {
            "IPA has no Payload/<app>.app/Info.plist"
        } else {
            "IPA contains multiple Payload app Info.plist files; refusing an ambiguous archive"
        });
    }
    let info_index = info_indexes[0];
    let info_path = &entry_names[info_index];
    let app_prefix = info_path
        .strip_suffix("Info.plist")
        .expect("recognized Info.plist path");
    let info_entry = archive
        .by_index(info_index)
        .map_err(|e| IpaError(format!("cannot open {info_path}: {e}")))?;
    if info_entry.is_dir() {
        return err(format!("IPA Info.plist path is a directory: {info_path}"));
    }
    if info_entry.size() > MAX_INFO_PLIST_SIZE {
        return err("Info.plist exceeds the 4 MiB inspection limit");
    }
    let info_bytes = read_entry_bounded(info_entry, MAX_INFO_PLIST_SIZE, info_path)?;
    let plist = parse_info_plist(&info_bytes)?;

    let executable = plist
        .get("CFBundleExecutable")
        .filter(|value| valid_bundle_executable(value))
        .ok_or_else(|| IpaError("Info.plist has a missing or invalid CFBundleExecutable".into()))?;
    let bundle_identifier = plist
        .get("CFBundleIdentifier")
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .ok_or_else(|| IpaError("Info.plist has a missing CFBundleIdentifier".into()))?;
    let executable_path = format!("{app_prefix}{executable}");

    let matches: Vec<usize> = entry_names
        .iter()
        .enumerate()
        .filter_map(|(index, name)| (name == &executable_path).then_some(index))
        .collect();
    if matches.len() != 1 {
        return err(if matches.is_empty() {
            format!("IPA executable entry not found: {executable_path}")
        } else {
            format!("IPA contains duplicate executable entries: {executable_path}")
        });
    }
    let executable_entry = archive
        .by_index(matches[0])
        .map_err(|e| IpaError(format!("cannot open {executable_path}: {e}")))?;
    if executable_entry.is_dir() {
        return err(format!(
            "IPA executable path is a directory: {executable_path}"
        ));
    }
    if executable_entry.size() > MAX_EXECUTABLE_SIZE {
        return err("app executable exceeds the 512 MiB inspection limit");
    }
    let executable_bytes =
        read_entry_bounded(executable_entry, MAX_EXECUTABLE_SIZE, &executable_path)?;

    Ok(ArchiveMetadata {
        app_name: plist.get("CFBundleName").cloned(),
        bundle_identifier,
        version: plist.get("CFBundleShortVersionString").cloned(),
        build_version: plist.get("CFBundleVersion").cloned(),
        executable_path,
        executable_bytes,
    })
}

fn is_app_info_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("Payload/") else {
        return false;
    };
    let mut parts = rest.split('/');
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(app), Some("Info.plist"), None)
            if app.ends_with(".app") && app.len() > ".app".len()
    )
}

fn read_entry_bounded<R: Read>(
    entry: zip::read::ZipFile<'_, R>,
    limit: u64,
    path: &str,
) -> Result<Vec<u8>, IpaError> {
    if entry.size() > limit {
        return err(format!("archive entry exceeds the size limit: {path}"));
    }
    let capacity = usize::try_from(entry.size().min(1024 * 1024))
        .map_err(|_| IpaError(format!("archive entry is too large: {path}")))?;
    let mut bytes = Vec::with_capacity(capacity);
    entry
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| IpaError(format!("cannot decompress archive entry {path}: {e}")))?;
    if bytes.len() as u64 > limit {
        return err(format!("archive entry exceeds the size limit: {path}"));
    }
    Ok(bytes)
}

/// Parses the string-valued keys used for identity from an XML or binary plist.
fn parse_info_plist(data: &[u8]) -> Result<HashMap<String, String>, IpaError> {
    if data.starts_with(b"bplist00") {
        return parse_binary_plist(data);
    }
    let text = std::str::from_utf8(data).map_err(|_| {
        IpaError("Info.plist is neither UTF-8 XML nor a supported binary plist".into())
    })?;
    if text.contains("<!ENTITY") || has_internal_doctype_subset(text) {
        return err("Info.plist entity declarations and internal DTD subsets are not accepted");
    }
    let mut values = HashMap::new();
    let keys = [
        "CFBundleName",
        "CFBundleIdentifier",
        "CFBundleExecutable",
        "CFBundleShortVersionString",
        "CFBundleVersion",
    ];
    for key in keys {
        if let Some(value) = xml_dict_string(text, key)? {
            values.insert(key.to_owned(), value);
        }
    }
    Ok(values)
}

fn has_internal_doctype_subset(text: &str) -> bool {
    let Some(start) = text.find("<!DOCTYPE") else {
        return false;
    };
    let declaration = text[start..].split_once('>').map(|(head, _)| head);
    declaration.is_none_or(|head| head.contains('[') || head.contains(']'))
}

/// Reads a top-level `<key>name</key><string>value</string>` plist pair.
fn xml_dict_string(xml: &str, wanted: &str) -> Result<Option<String>, IpaError> {
    let mut cursor = 0;
    let mut dict_depth = 0usize;
    let mut plist_dict_depth = None;
    let mut waiting_for_value = false;
    while let Some((token, next)) = next_xml_token(xml, cursor)? {
        cursor = next;
        match token {
            XmlToken::Start(name) if name == "dict" => {
                dict_depth += 1;
                if plist_dict_depth.is_none() {
                    plist_dict_depth = Some(dict_depth);
                }
            }
            XmlToken::End(name) if name == "dict" => {
                if plist_dict_depth == Some(dict_depth) {
                    return Ok(None);
                }
                dict_depth = dict_depth.saturating_sub(1);
            }
            XmlToken::Start(name)
                if plist_dict_depth == Some(dict_depth) && name == "key" && !waiting_for_value =>
            {
                let (key, next) = read_xml_text(xml, cursor, "key")?;
                cursor = next;
                if key == wanted {
                    waiting_for_value = true;
                }
            }
            XmlToken::Start(name) if waiting_for_value && plist_dict_depth == Some(dict_depth) => {
                if name == "string" {
                    let (value, _next) = read_xml_text(xml, cursor, "string")?;
                    return Ok(Some(value));
                }
                // A non-string value means this key does not provide a usable
                // identity field; continue scanning subsequent top-level keys.
                waiting_for_value = false;
            }
            XmlToken::Empty(name) if waiting_for_value => {
                if name == "string" && plist_dict_depth == Some(dict_depth) {
                    return Ok(Some(String::new()));
                }
                waiting_for_value = false;
            }
            XmlToken::Start(name) if waiting_for_value && name != "key" => {
                waiting_for_value = false;
            }
            _ => {}
        }
    }
    Ok(None)
}

fn parse_binary_plist(data: &[u8]) -> Result<HashMap<String, String>, IpaError> {
    if data.len() < 40 {
        return err("truncated binary Info.plist");
    }
    let trailer = &data[data.len() - 32..];
    let offset_size = trailer[6] as usize;
    let ref_size = trailer[7] as usize;
    let object_count = usize_from_u64(read_be_uint(trailer, 8, 8)?, "object count")?;
    let root_object = usize_from_u64(read_be_uint(trailer, 16, 8)?, "root object")?;
    let offset_table = usize_from_u64(read_be_uint(trailer, 24, 8)?, "offset table")?;
    if offset_size == 0
        || offset_size > 8
        || ref_size == 0
        || ref_size > 8
        || object_count == 0
        || object_count > 100_000
        || root_object >= object_count
    {
        return err("invalid binary Info.plist trailer");
    }
    let table_size = object_count
        .checked_mul(offset_size)
        .and_then(|size| offset_table.checked_add(size))
        .filter(|end| *end <= data.len() - 32)
        .ok_or_else(|| IpaError("invalid binary Info.plist offset table".into()))?;
    let _ = table_size;
    let mut offsets = Vec::with_capacity(object_count);
    for index in 0..object_count {
        let start = offset_table + index * offset_size;
        let offset = usize_from_u64(read_be_uint(data, start, offset_size)?, "object offset")?;
        if offset < 8 || offset >= offset_table {
            return err("binary Info.plist object offset is out of bounds");
        }
        offsets.push(offset);
    }

    let root_offset = offsets[root_object];
    let marker = *data
        .get(root_offset)
        .ok_or_else(|| IpaError("truncated binary Info.plist object".into()))?;
    if marker >> 4 != 0xD {
        return err("binary Info.plist root is not a dictionary");
    }
    let (count, refs_offset) = binary_object_length(data, root_offset, marker)?;
    if count > 100_000 {
        return err("binary Info.plist dictionary is too large");
    }
    let all_refs_size = count
        .checked_mul(2)
        .and_then(|n| n.checked_mul(ref_size))
        .ok_or_else(|| IpaError("binary Info.plist dictionary size overflow".into()))?;
    let refs_end = refs_offset
        .checked_add(all_refs_size)
        .filter(|end| *end <= offset_table)
        .ok_or_else(|| IpaError("truncated binary Info.plist dictionary".into()))?;
    let _ = refs_end;

    let mut values = HashMap::new();
    for index in 0..count {
        let key_ref = usize_from_u64(
            read_be_uint(data, refs_offset + index * ref_size, ref_size)?,
            "dictionary key reference",
        )?;
        let value_ref = usize_from_u64(
            read_be_uint(data, refs_offset + (count + index) * ref_size, ref_size)?,
            "dictionary value reference",
        )?;
        if key_ref >= object_count || value_ref >= object_count {
            return err("binary Info.plist contains an invalid object reference");
        }
        let key = binary_string(data, offsets[key_ref], offset_table)?;
        if let Some(value) = binary_string_if_string(data, offsets[value_ref], offset_table)? {
            values.insert(key, value);
        }
    }
    Ok(values)
}

fn binary_string_if_string(
    data: &[u8],
    offset: usize,
    object_end: usize,
) -> Result<Option<String>, IpaError> {
    let marker = *data
        .get(offset)
        .ok_or_else(|| IpaError("truncated binary Info.plist object".into()))?;
    match marker >> 4 {
        0x5..=0x7 => Ok(Some(binary_string(data, offset, object_end)?)),
        _ => Ok(None),
    }
}

fn binary_string(data: &[u8], offset: usize, object_end: usize) -> Result<String, IpaError> {
    let marker = *data
        .get(offset)
        .ok_or_else(|| IpaError("truncated binary Info.plist string".into()))?;
    let kind = marker >> 4;
    if !(0x5..=0x7).contains(&kind) {
        return err("binary Info.plist dictionary key is not a string");
    }
    let (length, start) = binary_object_length(data, offset, marker)?;
    let byte_length = if kind == 0x6 {
        length
            .checked_mul(2)
            .ok_or_else(|| IpaError("binary Info.plist string size overflow".into()))?
    } else {
        length
    };
    let end = start
        .checked_add(byte_length)
        .filter(|end| *end <= object_end)
        .ok_or_else(|| IpaError("truncated binary Info.plist string".into()))?;
    if kind == 0x6 {
        let units: Vec<u16> = data[start..end]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        String::from_utf16(&units)
            .map_err(|_| IpaError("invalid UTF-16 string in binary Info.plist".into()))
    } else {
        String::from_utf8(data[start..end].to_vec())
            .map_err(|_| IpaError("invalid string in binary Info.plist".into()))
    }
}

fn binary_object_length(
    data: &[u8],
    offset: usize,
    marker: u8,
) -> Result<(usize, usize), IpaError> {
    let short_length = (marker & 0x0F) as usize;
    if short_length != 0x0F {
        return Ok((short_length, offset + 1));
    }
    let integer_offset = offset + 1;
    let integer_marker = *data
        .get(integer_offset)
        .ok_or_else(|| IpaError("truncated binary Info.plist object length".into()))?;
    if integer_marker >> 4 != 0x1 || integer_marker & 0x0F > 3 {
        return err("invalid extended length in binary Info.plist");
    }
    let integer_size = 1usize << (integer_marker & 0x0F);
    let length = usize_from_u64(
        read_be_uint(data, integer_offset + 1, integer_size)?,
        "object length",
    )?;
    Ok((length, integer_offset + 1 + integer_size))
}

fn read_be_uint(data: &[u8], offset: usize, size: usize) -> Result<u64, IpaError> {
    let end = offset
        .checked_add(size)
        .ok_or_else(|| IpaError("binary Info.plist integer range overflow".into()))?;
    let bytes = data
        .get(offset..end)
        .ok_or_else(|| IpaError("truncated binary Info.plist integer".into()))?;
    if size > 8 {
        return err("binary Info.plist integer is too large");
    }
    Ok(bytes
        .iter()
        .fold(0u64, |value, byte| (value << 8) | u64::from(*byte)))
}

fn usize_from_u64(value: u64, description: &str) -> Result<usize, IpaError> {
    usize::try_from(value)
        .map_err(|_| IpaError(format!("binary Info.plist {description} is too large")))
}

enum XmlToken {
    Start(String),
    End(String),
    Empty(String),
    Other,
}

fn next_xml_token(xml: &str, from: usize) -> Result<Option<(XmlToken, usize)>, IpaError> {
    let Some(relative) = xml[from..].find('<') else {
        return Ok(None);
    };
    let start = from + relative;
    let end = xml[start..]
        .find('>')
        .map(|n| start + n)
        .ok_or_else(|| IpaError("malformed Info.plist XML tag".into()))?;
    let raw = xml[start + 1..end].trim();
    let token = if let Some(name) = raw.strip_prefix('/') {
        XmlToken::End(name.trim().to_owned())
    } else if raw.starts_with('?') || raw.starts_with('!') {
        XmlToken::Other
    } else if let Some(name) = raw.strip_suffix('/') {
        XmlToken::Empty(name.trim().to_owned())
    } else {
        XmlToken::Start(raw.split_whitespace().next().unwrap_or("").to_owned())
    };
    Ok(Some((token, end + 1)))
}

fn read_xml_text(xml: &str, from: usize, tag: &str) -> Result<(String, usize), IpaError> {
    let end_tag = format!("</{tag}>");
    let relative_end = xml[from..]
        .find(&end_tag)
        .ok_or_else(|| IpaError(format!("unterminated Info.plist <{tag}> value")))?;
    let raw = xml[from..from + relative_end].trim();
    Ok((decode_xml_text(raw)?, from + relative_end + end_tag.len()))
}

fn decode_xml_text(text: &str) -> Result<String, IpaError> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let entity_end = rest[index..]
            .find(';')
            .map(|n| index + n)
            .ok_or_else(|| IpaError("unterminated XML entity in Info.plist".into()))?;
        let entity = &rest[index + 1..entity_end];
        let decoded = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ if entity.starts_with("#x") => char::from_u32(
                u32::from_str_radix(&entity[2..], 16)
                    .map_err(|_| IpaError("invalid numeric XML entity in Info.plist".into()))?,
            )
            .ok_or_else(|| IpaError("invalid numeric XML entity in Info.plist".into()))?,
            _ if entity.starts_with('#') => char::from_u32(
                entity[1..]
                    .parse()
                    .map_err(|_| IpaError("invalid numeric XML entity in Info.plist".into()))?,
            )
            .ok_or_else(|| IpaError("invalid numeric XML entity in Info.plist".into()))?,
            _ => return err("unsupported XML entity in Info.plist"),
        };
        out.push(decoded);
        rest = &rest[entity_end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    const PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Demo &amp; App</string>
<key>CFBundleIdentifier</key><string>com.example.demo</string>
<key>CFBundleExecutable</key><string>Demo</string>
<key>CFBundleShortVersionString</key><string>1.2</string>
<key>CFBundleVersion</key><string>34</string>
</dict></plist>"#;

    fn make_ipa(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let cursor = Cursor::new(Vec::new());
        let mut writer = zip::ZipWriter::new(cursor);
        for (name, data) in entries {
            writer
                .start_file(
                    *name,
                    SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated),
                )
                .unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn inspect_bytes(bytes: Vec<u8>) -> Result<ArchiveMetadata, IpaError> {
        inspect_archive(ZipArchive::new(Cursor::new(bytes)).unwrap())
    }

    #[test]
    fn locates_app_metadata_and_executable_without_extracting() {
        let bytes = make_ipa(&[
            ("Payload/Demo.app/Info.plist", PLIST.as_bytes()),
            ("Payload/Demo.app/Demo", b"macho bytes"),
        ]);
        let metadata = inspect_bytes(bytes).unwrap();
        assert_eq!(metadata.app_name.as_deref(), Some("Demo & App"));
        assert_eq!(metadata.bundle_identifier, "com.example.demo");
        assert_eq!(metadata.version.as_deref(), Some("1.2"));
        assert_eq!(metadata.build_version.as_deref(), Some("34"));
        assert_eq!(metadata.executable_path, "Payload/Demo.app/Demo");
        assert_eq!(metadata.executable_bytes, b"macho bytes");
    }

    #[test]
    fn accepts_the_standard_external_apple_plist_doctype() {
        let plist = PLIST.replace(
            "<plist version=",
            "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=",
        );
        assert_eq!(
            parse_info_plist(plist.as_bytes()).unwrap()["CFBundleIdentifier"],
            "com.example.demo"
        );
    }

    #[test]
    fn rejects_entity_declarations_and_internal_doctype_subsets() {
        let entity = PLIST.replace("<plist version=", "<!ENTITY x \"unsafe\">\n<plist version=");
        assert!(parse_info_plist(entity.as_bytes()).is_err());
        let subset = PLIST.replace(
            "<plist version=",
            "<!DOCTYPE plist [<!ELEMENT plist ANY>]>\n<plist version=",
        );
        assert!(parse_info_plist(subset.as_bytes()).is_err());
    }

    #[test]
    fn rejects_missing_or_ambiguous_info_plists() {
        let missing = make_ipa(&[("Payload/Demo.app/Demo", b"binary")]);
        assert!(inspect_bytes(missing).unwrap_err().0.contains("no Payload"));
        let duplicate = make_ipa(&[
            ("Payload/Demo.app/Info.plist", PLIST.as_bytes()),
            ("Payload/Other.app/Info.plist", PLIST.as_bytes()),
        ]);
        assert!(inspect_bytes(duplicate).unwrap_err().0.contains("multiple"));
    }

    #[test]
    fn rejects_unsafe_paths_and_executable_names() {
        assert!(validate_member_path("../Payload/Evil", false).is_err());
        assert!(validate_member_path("Payload\\Demo.app\\Info.plist", false).is_err());
        assert!(!valid_bundle_executable("../Demo"));
        let plist = PLIST.replace("<string>Demo</string>", "<string>../Demo</string>");
        let bytes = make_ipa(&[
            ("Payload/Demo.app/Info.plist", plist.as_bytes()),
            ("Payload/Demo.app/Demo", b"binary"),
        ]);
        assert!(inspect_bytes(bytes)
            .unwrap_err()
            .0
            .contains("invalid CFBundleExecutable"));
    }

    #[test]
    fn rejects_binary_plist_and_non_zip_input() {
        let mut malformed_binary = b"bplist00".to_vec();
        malformed_binary.extend([0u8; 32]);
        assert!(parse_info_plist(&malformed_binary).is_err());
        assert!(ZipArchive::new(Cursor::new(b"not a zip")).is_err());
    }

    #[test]
    fn reads_identity_from_binary_plist() {
        fn ascii_string(value: &str) -> Vec<u8> {
            // Lengths up to 14 fit in the marker's low nibble. Longer strings use
            // marker 0x5F followed by an integer object (0x10 = 1-byte int) holding the length.
            let len = value.len();
            let mut object = if len < 15 {
                vec![0x50 | len as u8]
            } else {
                vec![0x5F, 0x10, len as u8]
            };
            object.extend(value.as_bytes());
            object
        }

        let pairs = [
            ("CFBundleIdentifier", "com.example.binary"),
            ("CFBundleExecutable", "Binary"),
        ];
        let mut objects = vec![vec![0xD0 | pairs.len() as u8]];
        for (key, value) in pairs {
            objects.push(ascii_string(key));
            objects.push(ascii_string(value));
        }
        let mut bytes = b"bplist00".to_vec();
        let mut offsets = Vec::new();
        objects[0].extend([1, 3, 2, 4]);
        for object in &objects {
            offsets.push(bytes.len() as u8);
            bytes.extend(object);
        }
        let table_offset = bytes.len() as u64;
        bytes.extend(offsets);
        bytes.extend([0u8; 6]);
        bytes.push(1); // offset integer size
        bytes.push(1); // object reference size
        bytes.extend((objects.len() as u64).to_be_bytes());
        bytes.extend(0u64.to_be_bytes()); // root object
        bytes.extend(table_offset.to_be_bytes());

        let parsed = parse_info_plist(&bytes).unwrap();
        assert_eq!(parsed["CFBundleIdentifier"], "com.example.binary");
        assert_eq!(parsed["CFBundleExecutable"], "Binary");
    }
}
