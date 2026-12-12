//! Export trie decoding (LC_DYLD_EXPORTS_TRIE).
//!
//! A dylib lists its exported symbols in a compressed prefix trie. Each node has
//! optional terminal information (flags and an address) followed by child edges, and
//! each edge carries a label and the offset of the child node.

use crate::loader::LoadError;

const EXPORT_SYMBOL_FLAGS_REEXPORT: u64 = 0x08;
const EXPORT_SYMBOL_FLAGS_STUB_AND_RESOLVER: u64 = 0x10;
/// Bounds the walk, so a malformed trie cannot recurse without limit.
const MAX_DEPTH: usize = 128;
const MAX_EXPORTS: usize = 1 << 16;

/// What an exported name refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportKind {
    /// A definition at `address`, an offset from the image's preferred base.
    Regular { address: u64 },
    /// A definition whose address is computed by a resolver function.
    StubAndResolver { resolver: u64 },
    /// The symbol comes from another dylib (`library_ordinal`, under `name`).
    Reexport { library_ordinal: u64, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    pub name: String,
    pub kind: ExportKind,
}

fn truncated() -> LoadError {
    LoadError::InvalidImage("export trie is truncated")
}

/// Reads a ULEB128 at `*pos`, advancing it.
fn uleb(trie: &[u8], pos: &mut usize) -> Result<u64, LoadError> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *trie.get(*pos).ok_or_else(truncated)?;
        *pos += 1;
        if shift < 64 {
            value |= u64::from(byte & 0x7f) << shift;
        }
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift >= 64 + 7 {
            return Err(LoadError::InvalidImage("export trie value is too long"));
        }
    }
}

fn cstring(trie: &[u8], pos: &mut usize) -> Result<String, LoadError> {
    let tail = trie.get(*pos..).ok_or_else(truncated)?;
    let end = tail
        .iter()
        .position(|byte| *byte == 0)
        .ok_or(LoadError::InvalidImage("export trie label is not terminated"))?;
    let text = String::from_utf8_lossy(&tail[..end]).into_owned();
    *pos += end + 1;
    Ok(text)
}

/// Decodes every exported symbol in a trie.
///
/// `trie` is the LC_DYLD_EXPORTS_TRIE data. Node offsets inside the trie are relative
/// to its start.
pub fn decode(trie: &[u8]) -> Result<Vec<Export>, LoadError> {
    let mut exports = Vec::new();
    if trie.is_empty() {
        return Ok(exports);
    }
    walk(trie, 0, String::new(), 0, &mut exports)?;
    Ok(exports)
}

fn walk(
    trie: &[u8],
    node: usize,
    prefix: String,
    depth: usize,
    exports: &mut Vec<Export>,
) -> Result<(), LoadError> {
    if depth > MAX_DEPTH {
        return Err(LoadError::InvalidImage("export trie is nested too deeply"));
    }

    let mut pos = node;
    let terminal_size = uleb(trie, &mut pos)? as usize;
    if terminal_size > 0 {
        let mut info = pos;
        let flags = uleb(trie, &mut info)?;
        let kind = if flags & EXPORT_SYMBOL_FLAGS_REEXPORT != 0 {
            let library_ordinal = uleb(trie, &mut info)?;
            let original = cstring(trie, &mut info)?;
            ExportKind::Reexport {
                library_ordinal,
                name: if original.is_empty() { prefix.clone() } else { original },
            }
        } else if flags & EXPORT_SYMBOL_FLAGS_STUB_AND_RESOLVER != 0 {
            ExportKind::StubAndResolver {
                resolver: uleb(trie, &mut info)?,
            }
        } else {
            ExportKind::Regular {
                address: uleb(trie, &mut info)?,
            }
        };
        if exports.len() >= MAX_EXPORTS {
            return Err(LoadError::InvalidImage("export trie has too many symbols"));
        }
        exports.push(Export {
            name: prefix.clone(),
            kind,
        });
    }

    // Children start right after the terminal information.
    let mut children = pos
        .checked_add(terminal_size)
        .ok_or_else(truncated)?;
    let child_count = *trie.get(children).ok_or_else(truncated)?;
    children += 1;
    for _ in 0..child_count {
        let label = cstring(trie, &mut children)?;
        let child = uleb(trie, &mut children)? as usize;
        walk(
            trie,
            child,
            format!("{prefix}{label}"),
            depth + 1,
            exports,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_uleb(out: &mut Vec<u8>, mut value: u64) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    /// Trie for `_foo` at 0x1000, `_bar` at 0x2000, and a re-export `_baz` from library 2.
    /// Layout: root (one child "_"), then "_" node with three children, then leaves.
    fn sample_trie() -> Vec<u8> {
        // Leaves are small, so their offsets are known once the earlier parts are sized.
        let leaf = |flags: u64, values: &[u64]| {
            let mut info = Vec::new();
            push_uleb(&mut info, flags);
            for v in values {
                push_uleb(&mut info, *v);
            }
            let mut node = Vec::new();
            push_uleb(&mut node, info.len() as u64);
            node.extend(info);
            node.push(0); // no children
            node
        };
        let foo = leaf(0, &[0x1000]);
        let bar = leaf(0, &[0x2000]);
        let mut baz_info = Vec::new();
        push_uleb(&mut baz_info, EXPORT_SYMBOL_FLAGS_REEXPORT);
        push_uleb(&mut baz_info, 2);
        baz_info.push(0); // empty original name: same as the export name
        let mut baz = Vec::new();
        push_uleb(&mut baz, baz_info.len() as u64);
        baz.extend(baz_info);
        baz.push(0);

        // Underscore node: no terminal info, three children.
        // Node = terminal size byte + child count byte + per child (label + NUL + 1-byte offset).
        let underscore_len = 2 + ["foo", "bar", "baz"].iter().map(|l| l.len() + 2).sum::<usize>();
        // Root = terminal size + child count + "_\0" + 1-byte offset.
        let root_len = 1 + 1 + 2 + 1;
        let underscore_at = root_len;
        let foo_at = underscore_at + underscore_len;
        let bar_at = foo_at + foo.len();
        let baz_at = bar_at + bar.len();

        let mut trie = Vec::new();
        trie.push(0); // root: no terminal info
        trie.push(1); // one child
        trie.extend_from_slice(b"_\0");
        push_uleb(&mut trie, underscore_at as u64);

        trie.push(0); // underscore node: no terminal info
        trie.push(3);
        for (label, at) in [("foo", foo_at), ("bar", bar_at), ("baz", baz_at)] {
            trie.extend_from_slice(label.as_bytes());
            trie.push(0);
            push_uleb(&mut trie, at as u64);
        }
        trie.extend(foo);
        trie.extend(bar);
        trie.extend(baz);
        trie
    }

    #[test]
    fn decodes_regular_and_reexported_exports() {
        let exports = decode(&sample_trie()).unwrap();
        assert_eq!(
            exports,
            vec![
                Export {
                    name: "_foo".into(),
                    kind: ExportKind::Regular { address: 0x1000 },
                },
                Export {
                    name: "_bar".into(),
                    kind: ExportKind::Regular { address: 0x2000 },
                },
                Export {
                    name: "_baz".into(),
                    kind: ExportKind::Reexport {
                        library_ordinal: 2,
                        name: "_baz".into(),
                    },
                },
            ]
        );
    }

    #[test]
    fn empty_trie_has_no_exports() {
        assert_eq!(decode(&[]).unwrap(), Vec::new());
    }

    #[test]
    fn truncated_trie_is_an_error() {
        let trie = sample_trie();
        assert!(decode(&trie[..trie.len() - 3]).is_err());
    }
}
