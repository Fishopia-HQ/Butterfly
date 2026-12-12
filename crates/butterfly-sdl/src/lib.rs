//! SDL2 backend: draws the view tree into a window and turns mouse input
//! into core events (taps, row selection, and table scrolling).

use butterfly_core::{
    Accessory, Backend, Event, Rect, TableRow, ViewId, ViewKind, ViewTree, WebPage,
    TABLE_ROW_HEIGHT,
};
mod webkit;

use sdl2::pixels::{Color, PixelFormatEnum};
use sdl2::rect::Rect as SdlRect;
use sdl2::render::{Canvas, Texture, TextureCreator};
use sdl2::surface::Surface;
use sdl2::ttf::{Font, Sdl2TtfContext};
use sdl2::video::{Window, WindowContext};
use sdl2::{sys, Sdl};
use std::collections::HashMap;
use std::error::Error;
use std::os::raw::c_int;
use webkit::WebKitView;

/// A pointer action that is forwarded into a web view.
#[derive(Clone, Copy)]
enum WebAction {
    /// Click the element under the pointer.
    Click,
    /// Scroll the page by this many points (positive scrolls down).
    Scroll(f32),
}

pub const DEFAULT_FONT: &str = "/usr/share/fonts/TTF/DejaVuSans.ttf";

const BACKGROUND: Color = Color::RGB(255, 255, 255);
const LABEL_TEXT: Color = Color::RGB(0, 0, 0);
const BUTTON_FILL: Color = Color::RGB(0, 122, 255);
const BUTTON_TEXT: Color = Color::RGB(255, 255, 255);
const TABLE_BORDER: Color = Color::RGB(200, 200, 200);
const TABLE_SELECTED: Color = Color::RGB(220, 235, 255);
const TABLE_SEPARATOR: Color = Color::RGB(225, 225, 225);
const TABLE_HEADER_FILL: Color = Color::RGB(242, 242, 247);
const TABLE_HEADER_TEXT: Color = Color::RGB(109, 109, 114);
const TABLE_DETAIL_TEXT: Color = Color::RGB(142, 142, 147);
const TABLE_ACCESSORY: Color = Color::RGB(199, 199, 204);
const TABLE_CHECK: Color = Color::RGB(0, 122, 255);

/// Left and right padding inside a table row, in points.
const ROW_PADDING: i32 = 16;
/// Width reserved for an accessory icon at the right edge of a row.
const ACCESSORY_WIDTH: i32 = 20;

/// Points scrolled per mouse-wheel notch.
const WHEEL_STEP: f32 = 24.0;

pub struct SdlBackend {
    _sdl: Sdl,
    webviews: HashMap<ViewId, WebKitView>,
    webview_textures: HashMap<ViewId, Texture<'static>>,
    canvas_textures: HashMap<ViewId, (u32, u32, Texture<'static>)>,
    canvas: Canvas<Window>,
    creator: &'static TextureCreator<WindowContext>,
    font: Font<'static, 'static>,
}

impl SdlBackend {
    pub fn new(
        title: &str,
        width: u32,
        height: u32,
        font_path: &str,
        font_size: u16,
    ) -> Result<Self, Box<dyn Error>> {
        let sdl = sdl2::init()?;
        let video = sdl.video()?;
        let window = video
            .window(title, width, height)
            .position_centered()
            .resizable()
            .build()?;
        let canvas = window.into_canvas().accelerated().present_vsync().build()?;
        // Canvas pixels stay sharp when scaled up, so use nearest-neighbour filtering.
        sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", "0");
        // Cached textures borrow this creator, which lives for the process lifetime.
        let creator: &'static TextureCreator<WindowContext> =
            Box::leak(Box::new(canvas.texture_creator()));

        // The font borrows the TTF context for its whole life, and the backend
        // lives for the whole process, so the context is intentionally leaked.
        let ttf: &'static Sdl2TtfContext = Box::leak(Box::new(sdl2::ttf::init()?));
        let font = ttf.load_font(font_path, font_size)?;

        Ok(Self {
            _sdl: sdl,
            canvas,
            creator,
            font,
            webviews: HashMap::new(),
            webview_textures: HashMap::new(),
            canvas_textures: HashMap::new(),
        })
    }

    fn draw_text(
        &mut self,
        text: &str,
        x: i32,
        y: i32,
        color: Color,
    ) -> Result<(), Box<dyn Error>> {
        if text.is_empty() {
            return Ok(());
        }
        let surface = self.font.render(text).blended(color)?;
        let texture = self.creator.create_texture_from_surface(&surface)?;
        let q = texture.query();
        self.canvas
            .copy(&texture, None, SdlRect::new(x, y, q.width, q.height))?;
        Ok(())
    }

    /// Splits text into lines that fit `width`, breaking at spaces. A single word wider
    /// than the width gets its own line.
    fn wrap_text(&self, text: &str, width: u32) -> Result<Vec<String>, Box<dyn Error>> {
        let mut lines = Vec::new();
        let mut current = String::new();
        for word in text.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            let (fits, _) = self.text_size(&candidate)?;
            if fits <= width || current.is_empty() {
                current = candidate;
            } else {
                lines.push(std::mem::take(&mut current));
                current = word.to_string();
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
        Ok(lines)
    }

    fn text_size(&self, text: &str) -> Result<(u32, u32), Box<dyn Error>> {
        Ok(self.font.size_of(text)?)
    }

    /// Draws one row's accessory icon, centred vertically, with its right edge at `right`.
    fn draw_accessory(
        &mut self,
        accessory: Accessory,
        right: i32,
        top: i32,
        row_h: i32,
    ) -> Result<(), Box<dyn Error>> {
        match accessory {
            Accessory::None => {}
            Accessory::Disclosure => {
                let (w, h) = self.text_size(">")?;
                let y = top + (row_h - h as i32) / 2;
                self.draw_text(">", right - w as i32, y, TABLE_ACCESSORY)?;
            }
            Accessory::Checkmark => {
                let (w, h) = self.text_size("\u{2713}")?;
                let y = top + (row_h - h as i32) / 2;
                self.draw_text("\u{2713}", right - w as i32, y, TABLE_CHECK)?;
            }
        }
        Ok(())
    }

    fn draw_table(
        &mut self,
        rows: &[TableRow],
        selected: Option<usize>,
        area: SdlRect,
        scroll: f32,
    ) -> Result<(), Box<dyn Error>> {
        self.canvas.set_draw_color(BACKGROUND);
        self.canvas.fill_rect(area)?;

        // Rows outside the table's frame are clipped, so partial rows scroll cleanly.
        self.canvas.set_clip_rect(area);
        let row_h = TABLE_ROW_HEIGHT as i32;
        for (i, row) in rows.iter().enumerate() {
            let top = area.y() + (i as i32 * row_h) - scroll as i32;
            if top + row_h < area.y() || top > area.y() + area.height() as i32 {
                continue;
            }
            if row.is_header {
                self.canvas.set_draw_color(TABLE_HEADER_FILL);
                self.canvas
                    .fill_rect(SdlRect::new(area.x(), top, area.width(), row_h as u32))?;
            } else if selected == Some(i) {
                self.canvas.set_draw_color(TABLE_SELECTED);
                self.canvas
                    .fill_rect(SdlRect::new(area.x(), top, area.width(), row_h as u32))?;
            }

            let right_edge = area.x() + area.width() as i32 - ROW_PADDING;
            let accessory_space = if row.accessory == Accessory::None {
                0
            } else {
                ACCESSORY_WIDTH
            };
            self.draw_accessory(row.accessory, right_edge, top, row_h)?;

            let (_, th) = self.text_size(&row.title)?;
            let ty = top + (row_h - th as i32) / 2;
            let title_color = if row.is_header {
                TABLE_HEADER_TEXT
            } else {
                LABEL_TEXT
            };
            self.draw_text(&row.title, area.x() + ROW_PADDING, ty, title_color)?;

            if !row.detail.is_empty() && !row.is_header {
                let (dw, _) = self.text_size(&row.detail)?;
                let dx = right_edge - accessory_space - dw as i32;
                self.draw_text(&row.detail, dx, ty, TABLE_DETAIL_TEXT)?;
            }

            let line_y = top + row_h - 1;
            self.canvas.set_draw_color(TABLE_SEPARATOR);
            self.canvas
                .draw_line((area.x(), line_y), (area.x() + area.width() as i32, line_y))?;
        }
        self.canvas.set_clip_rect(None);

        self.canvas.set_draw_color(TABLE_BORDER);
        self.canvas.draw_rect(area)?;
        Ok(())
    }

    fn draw_webview(
        &mut self,
        id: ViewId,
        page: &WebPage,
        area: SdlRect,
    ) -> Result<(), Box<dyn Error>> {
        let width = area.width();
        let height = area.height();
        if width == 0 || height == 0 {
            return Ok(());
        }
        if !self.webviews.contains_key(&id) {
            let webview = WebKitView::new(page, width, height)?;
            self.webviews.insert(id, webview);
        }
        let Some(webview) = self.webviews.get_mut(&id) else {
            return Err("WebKit view was not retained by the SDL backend".into());
        };
        let snapshot = webview.render(page, width, height)?;
        if let Some(snapshot) = snapshot {
            let mut surface =
                Surface::new(snapshot.width, snapshot.height, PixelFormatEnum::RGBA32)?;
            let pitch = surface.pitch() as usize;
            surface.with_lock_mut(|pixels| {
                for y in 0..snapshot.height as usize {
                    let source = y * snapshot.width as usize * 4;
                    let target = y * pitch;
                    let row_length = snapshot.width as usize * 4;
                    pixels[target..target + row_length]
                        .copy_from_slice(&snapshot.rgba[source..source + row_length]);
                }
            });
            let texture = self.creator.create_texture_from_surface(&surface)?;
            self.webview_textures.insert(id, texture);
        }
        if let Some(texture) = self.webview_textures.get(&id) {
            self.canvas.copy(texture, None, area)?;
        }
        Ok(())
    }

    /// Sends a pointer action to the web view under (x, y), if that is what the pointer is over.
    fn forward_to_webview(&self, tree: &ViewTree, x: f32, y: f32, action: WebAction) {
        let Some(id) = tree.hit_test(x, y) else {
            return;
        };
        let Ok(view) = tree.get(id) else {
            return;
        };
        if !matches!(view.kind, ViewKind::WebView { .. }) {
            return;
        }
        let (local_x, local_y) = (x - view.frame.x, y - view.frame.y);
        if let Some(webview) = self.webviews.get(&id) {
            match action {
                WebAction::Click => webview.click(local_x, local_y),
                WebAction::Scroll(dy) => webview.scroll_by(dy),
            }
        }
    }

    /// Uploads a canvas's RGBA pixels and draws them scaled into `area`.
    /// The texture is reused across frames and recreated only when the size changes.
    fn draw_canvas(
        &mut self,
        id: ViewId,
        width: u32,
        height: u32,
        pixels: &[u8],
        area: SdlRect,
    ) -> Result<(), Box<dyn Error>> {
        let needs_new = match self.canvas_textures.get(&id) {
            Some((w, h, _)) => *w != width || *h != height,
            None => true,
        };
        if needs_new {
            let texture =
                self.creator
                    .create_texture_streaming(PixelFormatEnum::RGBA32, width, height)?;
            self.canvas_textures.insert(id, (width, height, texture));
        }
        let (_, _, texture) = self
            .canvas_textures
            .get_mut(&id)
            .ok_or("canvas texture missing")?;
        texture.update(None, pixels, (width * 4) as usize)?;
        self.canvas.copy(texture, None, area)?;
        Ok(())
    }

    fn draw_tree(&mut self, tree: &ViewTree) -> Result<(), Box<dyn Error>> {
        self.canvas.set_draw_color(BACKGROUND);
        self.canvas.clear();

        let mut items: Vec<(ViewId, ViewKind, Rect, f32)> = Vec::new();
        tree.walk(|view, _| items.push((view.id, view.kind.clone(), view.frame, view.scroll_y)))?;

        for (id, kind, frame, scroll) in items {
            let (x, y) = (frame.x as i32, frame.y as i32);
            let (w, h) = (frame.width as u32, frame.height as u32);
            match kind {
                ViewKind::Container => {}
                ViewKind::Stack { .. } => {}
                ViewKind::Label { text } => {
                    let line_height = self.font.height();
                    for (row, line) in self.wrap_text(&text, w)?.iter().enumerate() {
                        let ty = y + row as i32 * line_height;
                        self.draw_text(line, x, ty, LABEL_TEXT)?;
                    }
                }
                ViewKind::Button { title } => {
                    self.canvas.set_draw_color(BUTTON_FILL);
                    self.canvas.fill_rect(SdlRect::new(x, y, w, h))?;
                    let (tw, th) = self.text_size(&title)?;
                    let tx = x + (w as i32 - tw as i32) / 2;
                    let ty = y + (h as i32 - th as i32) / 2;
                    self.draw_text(&title, tx, ty, BUTTON_TEXT)?;
                }
                ViewKind::Table { rows, selected } => {
                    self.draw_table(&rows, selected, SdlRect::new(x, y, w, h), scroll)?;
                }
                ViewKind::WebView { page } => {
                    self.draw_webview(id, &page, SdlRect::new(x, y, w, h))?;
                }
                ViewKind::Canvas {
                    width,
                    height,
                    pixels,
                } => {
                    self.draw_canvas(id, width, height, &pixels, SdlRect::new(x, y, w, h))?;
                }
            }
        }
        Ok(())
    }
}

impl Backend for SdlBackend {
    fn present(&mut self, tree: &ViewTree) -> Result<(), Box<dyn Error>> {
        self.draw_tree(tree)?;
        self.canvas.present();
        Ok(())
    }

    fn poll_events(&mut self, tree: &mut ViewTree) -> Vec<Event> {
        // Read raw SDL events. The sdl2 crate's typed `poll_iter` panics on event
        // codes that sdl2-compat adds (for example 0x207), so we inspect the
        // raw type field and ignore anything we do not handle.
        const QUIT: u32 = sys::SDL_EventType::SDL_QUIT as u32;
        const MOUSE_UP: u32 = sys::SDL_EventType::SDL_MOUSEBUTTONUP as u32;
        const MOUSE_WHEEL: u32 = sys::SDL_EventType::SDL_MOUSEWHEEL as u32;
        const LEFT_BUTTON: u8 = sys::SDL_BUTTON_LEFT as u8;
        const TEXT_INPUT: u32 = sys::SDL_EventType::SDL_TEXTINPUT as u32;
const KEY_DOWN: u32 = sys::SDL_EventType::SDL_KEYDOWN as u32;
        const KEY_UP: u32 = sys::SDL_EventType::SDL_KEYUP as u32;

        let mut out = Vec::new();
        loop {
            let mut raw = std::mem::MaybeUninit::<sys::SDL_Event>::uninit();
            // SAFETY: SDL_PollEvent writes a full event into `raw` when it returns 1.
            let got = unsafe { sys::SDL_PollEvent(raw.as_mut_ptr()) };
            if got == 0 {
                break;
            }
            // SAFETY: the call above returned 1, so `raw` is initialized.
            let raw = unsafe { raw.assume_init() };
            // SAFETY: the `type_` field is valid for every event variant.
            let kind = unsafe { raw.type_ };

            if kind == QUIT {
                out.push(Event::Quit);
            } else if kind == MOUSE_UP {
                // SAFETY: for MOUSEBUTTONUP the `button` union member is the active one.
                let button = unsafe { raw.button };
                if button.button == LEFT_BUTTON {
                    let (x, y) = (button.x as f32, button.y as f32);
                    if let Some(ev) = tree.pointer_up(x, y) {
                        out.push(ev);
                    } else {
                        self.forward_to_webview(tree, x, y, WebAction::Click);
                    }
                }
            } else if kind == TEXT_INPUT {
                // SAFETY: for text-input events the `text` union member is the active one.
                let text = unsafe { raw.text };
                let bytes: Vec<u8> = text
                    .text
                    .iter()
                    .take_while(|byte| **byte != 0)
                    .map(|byte| *byte as u8)
                    .collect();
                for ch in String::from_utf8_lossy(&bytes).chars() {
                    out.push(Event::Text(ch));
                }
            } else if kind == KEY_DOWN || kind == KEY_UP {
                // SAFETY: for key events the `key` union member is the active one.
                let key = unsafe { raw.key };
                // SDL keycodes: arrows use SDL's SDLK_* values (SDLK_RIGHT is 0x4000004F).
                let code = match key.keysym.sym {
                    1073741904 => Some(butterfly_core::key::LEFT),
                    1073741903 => Some(butterfly_core::key::RIGHT),
                    1073741906 => Some(butterfly_core::key::UP),
                    1073741905 => Some(butterfly_core::key::DOWN),
                    32 => Some(butterfly_core::key::SPACE),
                    27 => Some(butterfly_core::key::ESCAPE),
                    13 => Some(butterfly_core::key::ENTER),
                    119 => Some(butterfly_core::key::W),
                    97 => Some(butterfly_core::key::A),
                    115 => Some(butterfly_core::key::S),
                    100 => Some(butterfly_core::key::D),
                    8 => Some(butterfly_core::key::BACKSPACE),
                    _ => None,
                };
                // Ignore key-repeat so holding a key sends one press, not a stream.
                let is_repeat = key.repeat != 0;
                if let Some(code) = code {
                    if !(is_repeat && kind == KEY_DOWN) {
                        out.push(Event::Key {
                            code,
                            down: kind == KEY_DOWN,
                        });
                    }
                }
            } else if kind == MOUSE_WHEEL {
                // SAFETY: for MOUSEWHEEL the `wheel` union member is the active one.
                let wheel = unsafe { raw.wheel };
                let (mut mx, mut my): (c_int, c_int) = (0, 0);
                // SAFETY: both pointers refer to valid local variables.
                unsafe { sys::SDL_GetMouseState(&mut mx, &mut my) };
                // Wheel up (positive y) scrolls content down, so the sign flips.
                let dy = -(wheel.y as f32) * WHEEL_STEP;
                if !tree.scroll_at(mx as f32, my as f32, dy) {
                    self.forward_to_webview(tree, mx as f32, my as f32, WebAction::Scroll(dy));
                }
            }
        }
        out
    }
}

/// Decoded 16-bit PCM audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WavAudio {
    pub channels: u8,
    pub sample_rate: u32,
    pub samples: Vec<i16>,
}

/// Parses a 16-bit PCM RIFF/WAVE file. Other formats are rejected with a reason.
pub fn parse_wav(bytes: &[u8]) -> Result<WavAudio, String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let mut format: Option<(u8, u32)> = None;
    let mut data: Option<&[u8]> = None;
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
        let start = pos + 8;
        let end = start.saturating_add(size).min(bytes.len());
        let body = &bytes[start..end];
        if id == b"fmt " {
            if body.len() < 16 {
                return Err("WAV format chunk is too short".into());
            }
            let tag = u16::from_le_bytes([body[0], body[1]]);
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            if tag != 1 || bits != 16 {
                return Err("only 16-bit PCM WAV files can be played".into());
            }
            if channels == 0 || channels > 2 {
                return Err("only mono and stereo WAV files can be played".into());
            }
            format = Some((channels as u8, rate));
        } else if id == b"data" {
            data = Some(body);
        }
        pos = start.saturating_add(size).saturating_add(size & 1);
    }
    let (channels, sample_rate) = format.ok_or("WAV file has no format chunk")?;
    let data = data.ok_or("WAV file has no data chunk")?;
    let samples = data
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    Ok(WavAudio {
        channels,
        sample_rate,
        samples,
    })
}

/// Plays a WAV file through the default audio device and returns when it has finished.
pub fn play_wav(path: &str) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let wav = parse_wav(&bytes)?;
    let sdl = sdl2::init()?;
    let audio = sdl.audio()?;
    let desired = sdl2::audio::AudioSpecDesired {
        freq: Some(wav.sample_rate as i32),
        channels: Some(wav.channels),
        samples: None,
    };
    let queue: sdl2::audio::AudioQueue<i16> = audio.open_queue(None, &desired)?;
    queue.queue_audio(&wav.samples)?;
    queue.resume();
    while queue.size() > 0 {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Ok(())
}

#[cfg(test)]
mod audio_tests {
    use super::*;

    fn wav(channels: u16, rate: u32, bits: u16, samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 2 * channels as u32).to_le_bytes());
        out.extend_from_slice(&(2 * channels).to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn parses_16_bit_mono_pcm() {
        let parsed = parse_wav(&wav(1, 22050, 16, &[0, 1000, -1000])).unwrap();
        assert_eq!(parsed, WavAudio { channels: 1, sample_rate: 22050, samples: vec![0, 1000, -1000] });
    }

    #[test]
    fn rejects_other_sample_sizes_and_non_wav_input() {
        assert!(parse_wav(&wav(1, 8000, 8, &[0])).unwrap_err().contains("16-bit"));
        assert!(parse_wav(b"not audio at all").unwrap_err().contains("not a WAV"));
    }
}
