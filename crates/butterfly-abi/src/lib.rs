//! C ABI for Butterfly. Swift (ButterflyKit) and C apps call these functions.
//! All handles are plain u32 ids into one process-wide ViewTree.
//! Failures return BF_INVALID for handles or -1 for status codes.

use butterfly_core::{
    Accessory, Backend, Event, LayoutAttribute, Rect, StackAxis, TableRow, ViewKind, ViewTree,
    WebPage,
};
use butterfly_sdl::{SdlBackend, DEFAULT_FONT};
use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock};

pub const BF_INVALID: u32 = u32::MAX;

/// Called on the UI thread when a button is tapped. `view` is the button's handle.
pub type TapCallback = extern "C" fn(view: u32, ctx: *mut c_void);

/// Called on the UI thread when a table row is tapped.
pub type SelectCallback = extern "C" fn(view: u32, row: u32, ctx: *mut c_void);

fn tree() -> &'static Mutex<ViewTree> {
    static TREE: OnceLock<Mutex<ViewTree>> = OnceLock::new();
    TREE.get_or_init(|| Mutex::new(ViewTree::new()))
}

fn with_tree<R>(f: impl FnOnce(&mut ViewTree) -> R) -> R {
    let mut guard = tree().lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

unsafe fn cstr<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok()
}

#[no_mangle]
pub extern "C" fn bf_view_create(kind: u32) -> u32 {
    let kind = match kind {
        0 => ViewKind::Container,
        1 => ViewKind::Label {
            text: String::new(),
        },
        2 => ViewKind::Button {
            title: String::new(),
        },
        3 => ViewKind::Table {
            rows: Vec::new(),
            selected: None,
        },
        4 => ViewKind::Stack {
            axis: StackAxis::Vertical,
            spacing: 0.0,
        },
        5 => ViewKind::WebView {
            page: WebPage::Blank,
        },
        6 => ViewKind::Canvas {
            width: 0,
            height: 0,
            pixels: Vec::new(),
        },
        _ => return BF_INVALID,
    };
    with_tree(|t| t.create(kind).0)
}

/// # Safety
/// `text` must be a valid NUL-terminated UTF-8 string or null.
#[no_mangle]
pub unsafe extern "C" fn bf_view_set_text(view: u32, text: *const c_char) -> i32 {
    let Some(text) = cstr(text) else { return -1 };
    with_tree(|t| match t.set_text(butterfly_core::ViewId(view), text) {
        Ok(()) => 0,
        Err(_) => -1,
    })
}

#[no_mangle]
pub extern "C" fn bf_stack_configure(view: u32, axis: u32, spacing: f32) -> i32 {
    let axis = match axis {
        0 => StackAxis::Vertical,
        1 => StackAxis::Horizontal,
        _ => return -1,
    };
    with_tree(
        |tree| match tree.set_stack_config(butterfly_core::ViewId(view), axis, spacing) {
            Ok(()) => 0,
            Err(_) => -1,
        },
    )
}

#[no_mangle]
pub extern "C" fn bf_view_set_constraint(view: u32, attribute: u32, constant: f32) -> i32 {
    let Some(attribute) = layout_attribute(attribute) else {
        return -1;
    };
    with_tree(
        |tree| match tree.set_constraint(butterfly_core::ViewId(view), attribute, constant) {
            Ok(()) => 0,
            Err(_) => -1,
        },
    )
}

#[no_mangle]
pub extern "C" fn bf_view_add_relative_constraint(
    view: u32,
    attribute: u32,
    related_view: u32,
    related_attribute: u32,
    constant: f32,
) -> i32 {
    let Some(attribute) = layout_attribute(attribute) else {
        return -1;
    };
    let Some(related_attribute) = layout_attribute(related_attribute) else {
        return -1;
    };
    with_tree(|tree| {
        match tree.set_relative_constraint(
            butterfly_core::ViewId(view),
            attribute,
            butterfly_core::ViewId(related_view),
            related_attribute,
            constant,
        ) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}

fn layout_attribute(attribute: u32) -> Option<LayoutAttribute> {
    match attribute {
        0 => Some(LayoutAttribute::Leading),
        1 => Some(LayoutAttribute::Trailing),
        2 => Some(LayoutAttribute::Top),
        3 => Some(LayoutAttribute::Bottom),
        4 => Some(LayoutAttribute::CenterX),
        5 => Some(LayoutAttribute::CenterY),
        6 => Some(LayoutAttribute::Width),
        7 => Some(LayoutAttribute::Height),
        _ => None,
    }
}

/// # Safety
/// `url` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn bf_webview_load_url(view: u32, url: *const c_char) -> i32 {
    let Some(url) = cstr(url) else { return -1 };
    with_tree(|tree| {
        match tree.set_webview_page(butterfly_core::ViewId(view), WebPage::Url(url.to_string())) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}

/// # Safety
/// `html` must be valid NUL-terminated UTF-8; `base_url` may be null or valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn bf_webview_load_html(
    view: u32,
    html: *const c_char,
    base_url: *const c_char,
) -> i32 {
    let Some(html) = cstr(html) else { return -1 };
    let base_url = if base_url.is_null() {
        None
    } else {
        let Some(base_url) = cstr(base_url) else {
            return -1;
        };
        Some(base_url.to_string())
    };
    with_tree(|tree| {
        match tree.set_webview_page(
            butterfly_core::ViewId(view),
            WebPage::Html {
                html: html.to_string(),
                base_url,
            },
        ) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}

/// Called once per frame with the milliseconds since the previous frame.
pub type FrameCallback = extern "C" fn(dt_ms: f32, ctx: *mut c_void);

/// Called when a key is pressed (`down` = 1) or released (`down` = 0).
pub type KeyCallback = extern "C" fn(code: u32, down: u8, ctx: *mut c_void);

static FRAME_HOOK: Mutex<Option<(FrameCallback, usize)>> = Mutex::new(None);
static KEY_HOOK: Mutex<Option<(KeyCallback, usize)>> = Mutex::new(None);

/// Replaces a canvas's pixels. `pixels` must hold `width * height * 4` RGBA bytes.
///
/// # Safety
/// `pixels` must point to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn bf_canvas_set_pixels(
    view: u32,
    width: u32,
    height: u32,
    pixels: *const u8,
    len: usize,
) -> i32 {
    if pixels.is_null() {
        return -1;
    }
    let data = std::slice::from_raw_parts(pixels, len).to_vec();
    with_tree(
        |t| match t.set_canvas_pixels(butterfly_core::ViewId(view), width, height, data) {
            Ok(()) => 0,
            Err(_) => -1,
        },
    )
}

/// Sets the per-frame callback. Pass null to clear it.
#[no_mangle]
pub extern "C" fn bf_set_frame_callback(callback: Option<FrameCallback>, ctx: *mut c_void) {
    let mut hook = FRAME_HOOK.lock().unwrap_or_else(|e| e.into_inner());
    *hook = callback.map(|cb| (cb, ctx as usize));
}

/// Sets the key callback. Pass null to clear it.
#[no_mangle]
pub extern "C" fn bf_set_key_callback(callback: Option<KeyCallback>, ctx: *mut c_void) {
    let mut hook = KEY_HOOK.lock().unwrap_or_else(|e| e.into_inner());
    *hook = callback.map(|cb| (cb, ctx as usize));
}

/// Removes every row from a table and scrolls it to the top.
#[no_mangle]
pub extern "C" fn bf_table_clear(view: u32) -> i32 {
    with_tree(|t| match t.clear_table_rows(butterfly_core::ViewId(view)) {
        Ok(()) => 0,
        Err(_) => -1,
    })
}

/// Adds one row to the end of a table.
///
/// `title` is required. `detail` may be null for no detail text.
/// `is_header` non-zero makes the row a non-selectable section header.
/// `accessory` is 0 for none, 1 for a disclosure chevron, or 2 for a check mark.
///
/// # Safety
/// `title` must be a valid NUL-terminated UTF-8 string. `detail` must be null or
/// a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn bf_table_append_row(
    view: u32,
    title: *const c_char,
    detail: *const c_char,
    is_header: u8,
    accessory: u32,
) -> i32 {
    let Some(title) = cstr(title) else { return -1 };
    let detail = cstr(detail).unwrap_or("");
    let accessory = match accessory {
        0 => Accessory::None,
        1 => Accessory::Disclosure,
        2 => Accessory::Checkmark,
        _ => return -1,
    };
    let row = TableRow {
        title: title.to_string(),
        detail: detail.to_string(),
        is_header: is_header != 0,
        accessory,
    };
    with_tree(
        |t| match t.append_table_row(butterfly_core::ViewId(view), row) {
            Ok(()) => 0,
            Err(_) => -1,
        },
    )
}

#[no_mangle]
pub extern "C" fn bf_view_add_subview(parent: u32, child: u32) -> i32 {
    with_tree(|t| {
        match t.add_subview(
            butterfly_core::ViewId(parent),
            butterfly_core::ViewId(child),
        ) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}

#[no_mangle]
pub extern "C" fn bf_set_root(view: u32) -> i32 {
    with_tree(|t| match t.set_root(butterfly_core::ViewId(view)) {
        Ok(()) => 0,
        Err(_) => -1,
    })
}

#[no_mangle]
pub extern "C" fn bf_layout(width: f32, height: f32) -> i32 {
    with_tree(|t| {
        match t.layout(Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        }) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}

/// Writes a text dump of the current tree into `buf` (NUL-terminated).
/// Returns the number of bytes needed excluding the NUL; if it is >= `len`,
/// the output was truncated.
///
/// # Safety
/// `buf` must point to at least `len` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn bf_dump(buf: *mut c_char, len: usize) -> usize {
    use butterfly_core::TextBackend;
    let mut backend = TextBackend::default();
    let text = with_tree(|t| {
        let _ = backend.present(t);
        backend.output.clone()
    });
    if !buf.is_null() && len > 0 {
        let n = text.len().min(len - 1);
        std::ptr::copy_nonoverlapping(text.as_ptr(), buf as *mut u8, n);
        *buf.add(n) = 0;
    }
    text.len()
}

/// Opens a window and runs the event loop until the window closes.
/// Each frame: lay the tree out to the window size, draw it, then deliver events.
/// The tree lock is released before callbacks run, so a callback may call
/// bf_view_* functions. Returns 0 on clean exit, -1 if the window could not open.
///
/// # Safety
/// `title` must be a valid NUL-terminated string or null. The callbacks and
/// `ctx` must stay valid for the whole call.
#[no_mangle]
pub unsafe extern "C" fn bf_run(
    title: *const c_char,
    width: u32,
    height: u32,
    on_tap: Option<TapCallback>,
    on_select: Option<SelectCallback>,
    ctx: *mut c_void,
) -> i32 {
    let title = cstr(title).unwrap_or("Butterfly");
    let mut backend = match SdlBackend::new(title, width, height, DEFAULT_FONT, 18) {
        Ok(b) => b,
        Err(_) => return -1,
    };
    let mut last_frame = std::time::Instant::now();
    loop {
        let now = std::time::Instant::now();
        let dt_ms = now.duration_since(last_frame).as_secs_f32() * 1000.0;
        last_frame = now;
        // Run the frame hook outside the tree lock, so it can call bf_canvas_set_pixels.
        let frame_hook = *FRAME_HOOK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cb, ctx)) = frame_hook {
            cb(dt_ms, ctx as *mut c_void);
        }
        let frame = with_tree(|tree| -> Result<Vec<Event>, Box<dyn std::error::Error>> {
            tree.layout(Rect {
                x: 0.0,
                y: 0.0,
                width: width as f32,
                height: height as f32,
            })?;
            backend.present(tree)?;
            Ok(backend.poll_events(tree))
        });
        let events = match frame {
            Ok(events) => events,
            Err(_) => return -1,
        };
        for event in events {
            match event {
                Event::Quit => return 0,
                Event::Key { code, down } => {
                    let hook = *KEY_HOOK.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some((cb, ctx)) = hook {
                        cb(code, down as u8, ctx as *mut c_void);
                    }
                }
                Event::Tap(id) => {
                    if let Some(cb) = on_tap {
                        cb(id.0, ctx);
                    }
                }
                Event::Text(_) => {}
                Event::Select { view, row } => {
                    if let Some(cb) = on_select {
                        cb(view.0, row as u32, ctx);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    /// Reads the current tree through the same `bf_dump` the Swift side uses.
    fn dump_text() -> String {
        let mut buf = vec![0 as c_char; 4096];
        // SAFETY: `buf` is valid for `buf.len()` bytes, and bf_dump NUL-terminates it.
        unsafe { bf_dump(buf.as_mut_ptr(), buf.len()) };
        // SAFETY: bf_dump wrote a NUL terminator inside the buffer.
        unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    }

    /// Headless check of the table path: rows go in through the C ABI, a tap is
    /// routed to the core, and the selection shows up in the dump. Nothing opens a window.
    #[test]
    fn table_selection_is_reported_and_shown_in_dump() {
        let table = bf_view_create(3);
        assert_ne!(table, BF_INVALID);

        let fruits = CString::new("Fruits").unwrap();
        let apple = CString::new("Apple").unwrap();
        let red = CString::new("red").unwrap();
        let banana = CString::new("Banana").unwrap();
        // SAFETY: every pointer comes from a live CString, and null is allowed for detail.
        unsafe {
            assert_eq!(bf_table_clear(table), 0);
            assert_eq!(
                bf_table_append_row(table, fruits.as_ptr(), std::ptr::null(), 1, 0),
                0
            );
            assert_eq!(
                bf_table_append_row(table, apple.as_ptr(), red.as_ptr(), 0, 1),
                0
            );
            assert_eq!(
                bf_table_append_row(table, banana.as_ptr(), std::ptr::null(), 0, 0),
                0
            );
            // Unknown accessory codes are rejected.
            assert_eq!(
                bf_table_append_row(table, apple.as_ptr(), red.as_ptr(), 0, 9),
                -1
            );
        }
        assert_eq!(bf_set_root(table), 0);
        assert_eq!(bf_layout(390.0, 844.0), 0);

        // The header (row 0, y in [0, 44)) cannot be selected.
        assert_eq!(with_tree(|t| t.pointer_up(10.0, 10.0)), None);

        // Apple (row 1, y in [44, 88)) can be.
        let tap = with_tree(|t| t.pointer_up(10.0, 60.0));
        assert_eq!(
            tap,
            Some(Event::Select {
                view: butterfly_core::ViewId(table),
                row: 1
            })
        );

        let dump = dump_text();
        assert!(
            dump.contains("Table 3 rows, 1 headers, selected 1"),
            "dump was: {dump}"
        );
    }
}

/// Plays a 16-bit PCM WAV file through the default audio device and returns when it has
/// finished. Returns 0 on success, -1 if the file cannot be read or played.
///
/// # Safety
/// `path` must be a valid NUL-terminated string or null.
#[no_mangle]
pub unsafe extern "C" fn bf_audio_play_wav(path: *const c_char) -> i32 {
    let Some(path) = cstr(path) else { return -1 };
    match butterfly_sdl::play_wav(path) {
        Ok(()) => 0,
        Err(_) => -1,
    }
}
