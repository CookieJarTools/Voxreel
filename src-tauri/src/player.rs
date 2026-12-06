//! Video playback: libmpv draws into a GTK GL surface that sits underneath the
//! (transparent) web view, so the web UI can draw its own controls on top.

use crate::{db, AppState};
use gtk::glib;
use gtk::prelude::*;
use libmpv2::render::{OpenGLInitParams, RenderContext, RenderParam, RenderParamApiType};
use libmpv2::Mpv;
use serde::Serialize;
use std::cell::RefCell;
use std::ffi::{c_char, c_void, CString};
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
const STATE_INTERVAL: Duration = Duration::from_millis(250);
const SAVE_EVERY_TICKS: u32 = 20;
const NO_FILE: i64 = 0;

type GetProcAddress = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type GetIntegerv = unsafe extern "C" fn(u32, *mut i32);

static MPV: OnceLock<&'static Mpv> = OnceLock::new();
static CURRENT_FILE: AtomicI64 = AtomicI64::new(NO_FILE);
static TICKS: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static RENDER: RefCell<Option<RenderContext<'static>>> = const { RefCell::new(None) };
    static AREA: RefCell<Option<gtk::GLArea>> = const { RefCell::new(None) };
    static GL: RefCell<Option<GlLoader>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy)]
struct GlLoader {
    get_proc_address: GetProcAddress,
}

impl GlLoader {
    /// GTK uses EGL on Wayland and GLX on X11; pick whichever has a live context.
    fn detect() -> Option<Self> {
        unsafe {
            if let Ok(egl) = libloading::Library::new("libEGL.so.1") {
                let current = egl.get::<unsafe extern "C" fn() -> *mut c_void>(b"eglGetCurrentContext\0");
                let lookup = egl.get::<GetProcAddress>(b"eglGetProcAddress\0");
                if let (Ok(current), Ok(lookup)) = (current, lookup) {
                    if !current().is_null() {
                        let get_proc_address = *lookup;
                        std::mem::forget(egl);
                        return Some(Self { get_proc_address });
                    }
                }
            }
            let glx = libloading::Library::new("libGL.so.1").ok()?;
            let get_proc_address = *glx.get::<GetProcAddress>(b"glXGetProcAddressARB\0").ok()?;
            std::mem::forget(glx);
            Some(Self { get_proc_address })
        }
    }

    fn symbol(&self, name: &str) -> *mut c_void {
        let Ok(name) = CString::new(name) else {
            return std::ptr::null_mut();
        };
        unsafe { (self.get_proc_address)(name.as_ptr()) }
    }
}

fn proc_address(loader: &GlLoader, name: &str) -> *mut c_void {
    loader.symbol(name)
}

#[derive(Serialize, Clone)]
struct Track {
    id: i64,
    label: String,
    selected: bool,
}

#[derive(Serialize, Clone)]
struct Chapter {
    title: String,
    start: f64,
}

#[derive(Serialize, Clone)]
struct PlayerState {
    file_id: i64,
    position: f64,
    duration: f64,
    paused: bool,
    ended: bool,
    volume: f64,
    muted: bool,
    audio: Vec<Track>,
    subtitles: Vec<Track>,
    /// The file's own chapter marks, used to offer skipping the intro and credits.
    chapters: Vec<Chapter>,
}

fn create_mpv() -> libmpv2::Result<Mpv> {
    // mpv refuses to start unless numbers are formatted the C way; GTK
    // switches the process to the user's locale, so switch this part back.
    unsafe { libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr()) };
    Mpv::with_initializer(|init| {
        init.set_property("vo", "libmpv")?;
        init.set_property("hwdec", "auto-safe")?;
        init.set_property("keep-open", "yes")?;
        init.set_property("idle", "yes")?;
        init.set_property("audio-display", "no")?;
        init.set_property("sub-auto", "fuzzy")?;
        Ok(())
    })
}

fn request_redraw() {
    glib::idle_add_once(|| {
        AREA.with(|area| {
            if let Some(area) = area.borrow().as_ref() {
                area.queue_render();
            }
        });
    });
}

fn on_realize(area: &gtk::GLArea) {
    area.make_current();
    if let Some(error) = area.error() {
        eprintln!("player: GL surface unavailable: {error}");
        return;
    }
    let Some(loader) = GlLoader::detect() else {
        eprintln!("player: no OpenGL loader found");
        return;
    };
    let mpv = match MPV.get() {
        Some(mpv) => *mpv,
        None => match create_mpv() {
            Ok(mpv) => *MPV.get_or_init(|| Box::leak(Box::new(mpv))),
            Err(error) => {
                eprintln!("player: mpv failed to start: {error}");
                return;
            }
        },
    };
    let context = mpv.create_render_context(vec![
        RenderParam::ApiType(RenderParamApiType::OpenGl),
        RenderParam::InitParams(OpenGLInitParams { get_proc_address: proc_address, ctx: loader }),
    ]);
    match context {
        Ok(mut context) => {
            context.set_update_callback(request_redraw);
            GL.with(|gl| *gl.borrow_mut() = Some(loader));
            RENDER.with(|render| *render.borrow_mut() = Some(context));
        }
        Err(error) => eprintln!("player: render context failed: {error}"),
    }
}

fn on_render(area: &gtk::GLArea) {
    let Some(loader) = GL.with(|gl| *gl.borrow()) else {
        return;
    };
    let get_integer = loader.symbol("glGetIntegerv");
    if get_integer.is_null() {
        return;
    }
    let get_integer: GetIntegerv = unsafe { std::mem::transmute(get_integer) };
    let mut framebuffer = 0;
    unsafe { get_integer(GL_FRAMEBUFFER_BINDING, &mut framebuffer) };

    let scale = area.scale_factor();
    let width = area.allocated_width() * scale;
    let height = area.allocated_height() * scale;
    RENDER.with(|render| {
        if let Some(context) = render.borrow().as_ref() {
            if let Err(error) = context.render::<GlLoader>(framebuffer, width, height, true) {
                eprintln!("player: render failed: {error}");
            }
        }
    });
}

/// Re-parents the web view into an overlay above a GL surface. Main thread only.
pub fn install(window: &tauri::WebviewWindow) -> anyhow::Result<()> {
    let vbox = window.default_vbox()?;
    let webview = vbox
        .children()
        .into_iter()
        .find(|child| child.type_().name().contains("WebKit"))
        .ok_or_else(|| anyhow::anyhow!("web view widget not found"))?;

    let area = gtk::GLArea::new();
    area.set_has_alpha(false);
    area.set_auto_render(false);
    area.connect_realize(on_realize);
    area.connect_unrealize(|_| {
        RENDER.with(|render| render.borrow_mut().take());
    });
    area.connect_render(|area, _| {
        on_render(area);
        glib::Propagation::Stop
    });

    // Mouse back/forward buttons (8 and 9 on Linux) never reach the page, so
    // they are passed on from here.
    let navigator = window.app_handle().clone();
    webview.connect_button_press_event(move |_, event| {
        let direction = match event.button() {
            8 => "back",
            9 => "forward",
            _ => return glib::Propagation::Proceed,
        };
        let _ = tauri::Emitter::emit(&navigator, "mouse-nav", direction);
        glib::Propagation::Stop
    });

    let overlay = gtk::Overlay::new();
    vbox.remove(&webview);
    overlay.add(&area);
    overlay.add_overlay(&webview);
    vbox.pack_start(&overlay, true, true, 0);
    overlay.show_all();
    webview.grab_focus();
    AREA.with(|slot| *slot.borrow_mut() = Some(area));

    let app = window.app_handle().clone();
    glib::timeout_add_local(STATE_INTERVAL, move || {
        tick(&app);
        glib::ControlFlow::Continue
    });
    Ok(())
}

fn mpv() -> Result<&'static Mpv, String> {
    MPV.get().copied().ok_or_else(|| "The video player is not available".to_string())
}

fn tracks(mpv: &Mpv, kind: &str) -> Vec<Track> {
    let count = mpv.get_property::<i64>("track-list/count").unwrap_or(0);
    let mut out = Vec::new();
    for index in 0..count {
        let prop = |field: &str| format!("track-list/{index}/{field}");
        if mpv.get_property::<String>(&prop("type")).ok().as_deref() != Some(kind) {
            continue;
        }
        let id = mpv.get_property::<i64>(&prop("id")).unwrap_or(0);
        let title = mpv.get_property::<String>(&prop("title")).ok();
        let lang = mpv.get_property::<String>(&prop("lang")).ok();
        let label = match (title, lang) {
            (Some(title), Some(lang)) => format!("{title} ({lang})"),
            (Some(only), None) | (None, Some(only)) => only,
            (None, None) => format!("Track {id}"),
        };
        let selected = mpv.get_property::<bool>(&prop("selected")).unwrap_or(false);
        out.push(Track { id, label, selected });
    }
    out
}

fn chapters(mpv: &Mpv) -> Vec<Chapter> {
    let count = mpv.get_property::<i64>("chapter-list/count").unwrap_or(0);
    (0..count)
        .map(|index| Chapter {
            title: mpv.get_property::<String>(&format!("chapter-list/{index}/title")).unwrap_or_default(),
            start: mpv.get_property::<f64>(&format!("chapter-list/{index}/time")).unwrap_or(0.0),
        })
        .collect()
}

fn snapshot(mpv: &Mpv, file_id: i64) -> PlayerState {
    PlayerState {
        file_id,
        position: mpv.get_property("time-pos").unwrap_or(0.0),
        duration: mpv.get_property("duration").unwrap_or(0.0),
        paused: mpv.get_property("pause").unwrap_or(false),
        ended: mpv.get_property("eof-reached").unwrap_or(false),
        volume: mpv.get_property("volume").unwrap_or(100.0),
        muted: mpv.get_property("mute").unwrap_or(false),
        audio: tracks(mpv, "audio"),
        subtitles: tracks(mpv, "sub"),
        chapters: chapters(mpv),
    }
}

fn save(app: &AppHandle, state: &PlayerState) {
    let app_state = app.state::<AppState>();
    let Ok(conn) = app_state.db.lock() else {
        return;
    };
    if let Err(error) = db::save_progress(&conn, state.file_id, state.position, state.duration) {
        eprintln!("player: could not save progress: {error}");
    }
}

fn tick(app: &AppHandle) {
    let file_id = CURRENT_FILE.load(Ordering::Relaxed);
    let Some(mpv) = MPV.get() else {
        return;
    };
    if file_id == NO_FILE {
        return;
    }
    let state = snapshot(mpv, file_id);
    if TICKS.fetch_add(1, Ordering::Relaxed) % SAVE_EVERY_TICKS == SAVE_EVERY_TICKS - 1 {
        save(app, &state);
    }
    let _ = app.emit("player-state", state);
}

pub fn open(app: &AppHandle, file_id: i64, restart: bool) -> Result<(), String> {
    let mpv = mpv()?;
    let file = {
        let state = app.state::<AppState>();
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        db::file(&conn, file_id).map_err(|e| e.to_string())?
    }
    .ok_or("That file is no longer in the library")?;
    if !std::path::Path::new(&file.path).exists() {
        return Err(format!("File not found: {}", file.path));
    }

    stop(app);
    let start = if restart || file.position < 5.0 { 0.0 } else { file.position };
    mpv.set_property("start", format!("{start:.1}").as_str()).map_err(|e| e.to_string())?;
    mpv.set_property("pause", false).map_err(|e| e.to_string())?;
    mpv.command("loadfile", &[&file.path, "replace"]).map_err(|e| e.to_string())?;
    CURRENT_FILE.store(file_id, Ordering::Relaxed);
    Ok(())
}

/// Loads a subtitle file into the video and shows it, if that video is the one playing.
pub fn add_subtitle(file_id: i64, path: &str) {
    if CURRENT_FILE.load(Ordering::Relaxed) != file_id {
        return;
    }
    if let Some(mpv) = MPV.get() {
        let _ = mpv.command("sub-add", &[path, "select"]);
    }
}

pub fn stop(app: &AppHandle) {
    let file_id = CURRENT_FILE.swap(NO_FILE, Ordering::Relaxed);
    let Some(mpv) = MPV.get() else {
        return;
    };
    if file_id == NO_FILE {
        return;
    }
    save(app, &snapshot(mpv, file_id));
    crate::playback_saved(app, file_id);
    let _ = mpv.command("stop", &[]);
}

pub fn control(action: &str, value: Option<f64>) -> Result<(), String> {
    let mpv = mpv()?;
    let number = value.unwrap_or(0.0);
    let result = match action {
        "toggle_pause" => {
            let paused: bool = mpv.get_property("pause").unwrap_or(false);
            let ended: bool = mpv.get_property("eof-reached").unwrap_or(false);
            if ended {
                mpv.command("seek", &["0", "absolute"])
                    .and_then(|_| mpv.set_property("pause", false))
            } else {
                mpv.set_property("pause", !paused)
            }
        }
        "seek" => mpv.command("seek", &[&format!("{number:.2}"), "absolute"]),
        "skip" => mpv.command("seek", &[&format!("{number:.2}"), "relative"]),
        "volume" => mpv.set_property("volume", number.clamp(0.0, 130.0)),
        "mute" => mpv.set_property("mute", number != 0.0),
        "audio" => mpv.set_property("aid", number as i64),
        "subtitle" if number <= 0.0 => mpv.set_property("sid", "no"),
        "subtitle" => mpv.set_property("sid", number as i64),
        // 0 fits the whole frame; 1 enlarges by a third, which is what hides the
        // black bars of a wide film stored in a 16:9 frame; 2 fills the window,
        // cropping whatever does not fit.
        "zoom" => {
            let (zoom, panscan) = match number as i64 {
                1 => (0.415, 0.0),
                2 => (0.0, 1.0),
                _ => (0.0, 0.0),
            };
            mpv.set_property("video-zoom", zoom).and_then(|_| mpv.set_property("panscan", panscan))
        }
        other => return Err(format!("Unknown player action: {other}")),
    };
    result.map_err(|e| e.to_string())
}
