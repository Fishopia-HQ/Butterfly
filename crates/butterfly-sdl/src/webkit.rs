use butterfly_core::WebPage;
use std::env;
use std::error::Error;
use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(100);

#[link(name = "gtk-3")]
extern "C" {
    fn gtk_init_check(argc: *mut c_int, argv: *mut *mut *mut c_char) -> c_int;
    fn gtk_offscreen_window_new() -> *mut c_void;
    fn gtk_offscreen_window_get_pixbuf(window: *mut c_void) -> *mut c_void;
    fn gtk_container_add(container: *mut c_void, widget: *mut c_void);
    fn gtk_widget_set_size_request(widget: *mut c_void, width: c_int, height: c_int);
    fn gtk_widget_show_all(widget: *mut c_void);
    fn gtk_widget_destroy(widget: *mut c_void);
    fn gtk_window_resize(window: *mut c_void, width: c_int, height: c_int);
}

#[link(name = "webkit2gtk-4.1")]
extern "C" {
    fn webkit_web_view_new() -> *mut c_void;
    fn webkit_web_view_load_uri(view: *mut c_void, uri: *const c_char);
    fn webkit_web_view_load_html(view: *mut c_void, html: *const c_char, base_uri: *const c_char);
    fn webkit_web_view_evaluate_javascript(
        view: *mut c_void,
        script: *const c_char,
        length: isize,
        world_name: *const c_char,
        source_uri: *const c_char,
        cancellable: *mut c_void,
        callback: *mut c_void,
        user_data: *mut c_void,
    );
}

#[link(name = "gdk_pixbuf-2.0")]
extern "C" {
    fn gdk_pixbuf_get_width(pixbuf: *mut c_void) -> c_int;
    fn gdk_pixbuf_get_height(pixbuf: *mut c_void) -> c_int;
    fn gdk_pixbuf_get_rowstride(pixbuf: *mut c_void) -> c_int;
    fn gdk_pixbuf_get_n_channels(pixbuf: *mut c_void) -> c_int;
    fn gdk_pixbuf_get_pixels(pixbuf: *mut c_void) -> *const u8;
}

#[link(name = "gobject-2.0")]
extern "C" {
    fn g_object_unref(object: *mut c_void);
}

#[link(name = "glib-2.0")]
extern "C" {
    fn g_main_context_iteration(context: *mut c_void, may_block: c_int) -> c_int;
}

pub(super) struct Snapshot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

struct Pixbuf(*mut c_void);

impl Drop for Pixbuf {
    fn drop(&mut self) {
        unsafe { g_object_unref(self.0) };
    }
}

pub(super) struct WebKitView {
    window: *mut c_void,
    view: *mut c_void,
    page: WebPage,
    size: (u32, u32),
    last_snapshot: Option<Instant>,
}

impl WebKitView {
    pub(super) fn new(page: &WebPage, width: u32, height: u32) -> Result<Self, Box<dyn Error>> {
        initialize_gtk()?;
        let window = unsafe { gtk_offscreen_window_new() };
        let view = unsafe { webkit_web_view_new() };
        if window.is_null() || view.is_null() {
            return Err("WebKitGTK could not create an offscreen web view".into());
        }
        unsafe {
            gtk_container_add(window, view);
            gtk_widget_set_size_request(view, dimension(width), dimension(height));
            gtk_widget_show_all(window);
            gtk_window_resize(window, dimension(width), dimension(height));
        }
        let mut webview = Self {
            window,
            view,
            page: WebPage::Blank,
            size: (width, height),
            last_snapshot: None,
        };
        webview.load(page)?;
        webview.pump_events();
        Ok(webview)
    }

    pub(super) fn render(
        &mut self,
        page: &WebPage,
        width: u32,
        height: u32,
    ) -> Result<Option<Snapshot>, Box<dyn Error>> {
        let mut refresh = false;
        if self.size != (width, height) {
            self.size = (width, height);
            refresh = true;
            unsafe {
                gtk_widget_set_size_request(self.view, dimension(width), dimension(height));
                gtk_window_resize(self.window, dimension(width), dimension(height));
            }
        }
        if &self.page != page {
            self.load(page)?;
            refresh = true;
        }
        self.pump_events();
        if refresh
            || self
                .last_snapshot
                .is_none_or(|last| last.elapsed() >= SNAPSHOT_INTERVAL)
        {
            if let Some(snapshot) = self.snapshot()? {
                self.last_snapshot = Some(Instant::now());
                return Ok(Some(snapshot));
            }
        }
        Ok(None)
    }

    fn load(&mut self, page: &WebPage) -> Result<(), Box<dyn Error>> {
        match page {
            WebPage::Blank => {
                let html = CString::new("")?;
                unsafe { webkit_web_view_load_html(self.view, html.as_ptr(), ptr::null()) };
            }
            WebPage::Url(url) => {
                let url = CString::new(url.as_str())?;
                unsafe { webkit_web_view_load_uri(self.view, url.as_ptr()) };
            }
            WebPage::Html { html, base_url } => {
                let html = CString::new(html.as_str())?;
                let base_url = base_url.as_deref().map(CString::new).transpose()?;
                unsafe {
                    webkit_web_view_load_html(
                        self.view,
                        html.as_ptr(),
                        base_url.as_ref().map_or(ptr::null(), |uri| uri.as_ptr()),
                    )
                };
            }
        }
        self.page = page.clone();
        Ok(())
    }

    fn pump_events(&self) {
        for _ in 0..8 {
            if unsafe { g_main_context_iteration(ptr::null_mut(), 0) } == 0 {
                break;
            }
        }
    }

    /// Clicks the element under (x, y), in points from the top-left of the web view.
    /// Links and buttons get a click, so navigation works. Videos toggle play and pause.
    /// The page sees an untrusted click, so browsers may block autoplay with sound.
    pub(super) fn click(&self, x: f32, y: f32) {
        let script = format!(
            "(function(){{var el=document.elementFromPoint({x:.1},{y:.1});if(!el){{return;}}\
             var video=el.closest?el.closest('video'):null;\
             if(video){{if(video.paused){{video.play();}}else{{video.pause();}}return;}}\
             var target=el.closest?el.closest('a,button,[role=button]'):null;\
             (target||el).click();}})();"
        );
        let _ = self.run_script(&script);
    }

    /// Scrolls the page by `dy` points (positive scrolls down).
    pub(super) fn scroll_by(&self, dy: f32) {
        let _ = self.run_script(&format!("window.scrollBy(0,{dy:.1});"));
    }

    fn run_script(&self, script: &str) -> Result<(), Box<dyn Error>> {
        let script = CString::new(script)?;
        unsafe {
            webkit_web_view_evaluate_javascript(
                self.view,
                script.as_ptr(),
                -1,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        Ok(())
    }

    fn snapshot(&self) -> Result<Option<Snapshot>, Box<dyn Error>> {
        let pixbuf = unsafe { gtk_offscreen_window_get_pixbuf(self.window) };
        if pixbuf.is_null() {
            return Ok(None);
        }
        let pixbuf = Pixbuf(pixbuf);
        let width = unsafe { gdk_pixbuf_get_width(pixbuf.0) };
        let height = unsafe { gdk_pixbuf_get_height(pixbuf.0) };
        let rowstride = unsafe { gdk_pixbuf_get_rowstride(pixbuf.0) };
        let channels = unsafe { gdk_pixbuf_get_n_channels(pixbuf.0) };
        let pixels = unsafe { gdk_pixbuf_get_pixels(pixbuf.0) };
        if width <= 0 || height <= 0 || rowstride <= 0 || channels < 3 || pixels.is_null() {
            return Ok(None);
        }
        let width = width as usize;
        let height = height as usize;
        let rowstride = rowstride as usize;
        let channels = channels as usize;
        let length = width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or("WebKit snapshot dimensions overflow")?;
        let mut rgba = vec![0; length];
        for y in 0..height {
            for x in 0..width {
                let source = y * rowstride + x * channels;
                let target = (y * width + x) * 4;
                unsafe {
                    rgba[target] = *pixels.add(source);
                    rgba[target + 1] = *pixels.add(source + 1);
                    rgba[target + 2] = *pixels.add(source + 2);
                    rgba[target + 3] = if channels >= 4 {
                        *pixels.add(source + 3)
                    } else {
                        255
                    };
                }
            }
        }
        Ok(Some(Snapshot {
            width: width as u32,
            height: height as u32,
            rgba,
        }))
    }
}

impl Drop for WebKitView {
    fn drop(&mut self) {
        if !self.window.is_null() {
            unsafe { gtk_widget_destroy(self.window) };
        }
    }
}

fn initialize_gtk() -> Result<(), Box<dyn Error>> {
    static INITIALIZED: OnceLock<bool> = OnceLock::new();
    let initialized = INITIALIZED.get_or_init(|| {
        env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
        env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        unsafe { gtk_init_check(ptr::null_mut(), ptr::null_mut()) != 0 }
    });
    if *initialized {
        Ok(())
    } else {
        Err("GTK could not connect to a display for WebKit".into())
    }
}

fn dimension(value: u32) -> c_int {
    value.clamp(1, c_int::MAX as u32) as c_int
}
