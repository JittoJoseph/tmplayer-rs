//! The window and its event loop: the one place where the video, the UI and Windows meet.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::ViewportId;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::windows::{CornerPreference, IconExtWindows, WindowAttributesExtWindows, WindowExtWindows};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Fullscreen, Icon, Theme, Window, WindowId};

use crate::bench::Bench;
use crate::core::{Core, Places};
use crate::gfx::Gfx;
use crate::mpv::Mpv;
use crate::store::Settings;
use crate::ui::{theme, Move, Screens};
use crate::update::Updates;

/// Something changed on another thread. One is in the queue at most, however much there is.
#[derive(Clone)]
struct Wake {
    proxy: EventLoopProxy<()>,
    sent: Arc<AtomicBool>,
}

impl Wake {
    fn send(&self) {
        if !self.sent.swap(true, Ordering::AcqRel) {
            let _ = self.proxy.send_event(());
        }
    }
}

struct Live {
    window: Arc<Window>,
    gfx: Gfx,
    input: egui_winit::State,
    egui: egui::Context,
    mpv: Mpv,
    screens: Screens,
    core: Arc<Core>,
    swapchain: i64,
    /// While mpv takes a new size, its picture is stretched to the window's.
    settling: Option<Instant>,
    repaint_at: Option<Instant>,
    ticked: Instant,
    monitor: Option<String>,
    awake: bool,
    leaving: bool,
    again: bool,
    normal: Option<(i32, i32, u32, u32)>,
}

struct App {
    wake: Wake,
    args: Args,
    bench: Option<Bench>,
    live: Option<Live>,
    error: Option<String>,
    /// Starts again once it has ended, as the version that is ready.
    again: bool,
}

#[derive(Default)]
struct Args {
    home: Option<PathBuf>,
    own_session: bool,
    offline: bool,
    /// Opens out of sight and takes no focus, to be tested while someone uses the computer.
    aside: bool,
    /// Off for tests of anything else, and where releases come from in place of GitHub.
    no_updates: bool,
    updates: Option<PathBuf>,
    file: Option<String>,
    mpv: Vec<(String, String)>,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let value = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
    let has = |n: &str| args.iter().any(|a| a == n);
    let bench = value("--bench").map(|what| {
        let seconds = value("--seconds").and_then(|s| s.parse().ok()).unwrap_or(5.0);
        Bench::new(what, seconds, has("--overlay"), value("--from").and_then(|s| s.parse().ok()).unwrap_or(0))
    });
    let updating = has("--updates") || !(bench.is_some() || has("--offline"));
    if updating && crate::update::at_start(args) {
        return Ok(());
    }
    let parsed = Args {
        home: value("--home").map(PathBuf::from),
        own_session: has("--own-session"),
        offline: has("--offline"),
        aside: has("--aside"),
        no_updates: !updating,
        updates: value("--updates").map(PathBuf::from),
        file: args.first().filter(|a| !a.starts_with("--")).cloned(),
        mpv: args.iter().filter_map(|a| a.strip_prefix("--mpv-")?.split_once('=')).map(|(a, b)| (a.into(), b.into())).collect(),
    };
    let event_loop = EventLoop::with_user_event().build().map_err(|e| e.to_string())?;
    let wake = Wake { proxy: event_loop.create_proxy(), sent: Default::default() };
    let mut app = App { wake, args: parsed, bench, live: None, error: None, again: false };
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    if let Some(e) = app.error {
        return Err(e);
    }
    crate::update::ended_well();
    if app.again {
        crate::update::restart(args);
    }
    Ok(())
}

/// The folder with libmpv and TDLib: beside the program, or the repository's while developing.
fn natives() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    exe.ancestors()
        .skip(1)
        .map(|d| d.join("natives"))
        .find(|d| d.join("libmpv-2.dll").is_file())
        .ok_or_else(|| "The natives folder is missing beside TMPlayer. Install it again, or run scripts\\fetch-natives.ps1.".into())
}

fn mpv_options(s: &Settings, size: PhysicalSize<u32>) -> Vec<(&'static str, String)> {
    let mut o: Vec<(&str, String)> = [
        // mpv draws into a swap chain of its own, which `gfx` puts under the UI.
        ("vo", "gpu-next"),
        ("gpu-api", "d3d11"),
        ("gpu-context", "d3d11"),
        ("d3d11-output-mode", "composition"),
        ("force-window", "yes"),
        ("idle", "yes"),
        // Nothing of mpv's own face or habits.
        ("config", "no"),
        ("osd-level", "0"),
        ("input-default-bindings", "no"),
        ("input-vo-keyboard", "no"),
        ("keep-open", "no"),
        ("audio-client-name", "TMPlayer"),
        // The stream is a download: read ahead in memory, and start again soon after a stall.
        ("cache", "yes"),
        ("demuxer-max-bytes", "96MiB"),
        ("demuxer-max-back-bytes", "48MiB"),
        ("demuxer-readahead-secs", "30"),
        ("cache-pause-wait", "1.5"),
        ("volume-max", "130"),
        ("sub-auto", "no"),
        ("audio-file-auto", "no"),
    ]
    .map(|(a, b)| (a, b.to_string()))
    .into();
    o.push(("d3d11-composition-size", format!("{}x{}", size.width.max(1), size.height.max(1))));
    o.push(("volume", s.volume.to_string()));
    o
}

/// What Settings say, sent before every video.
pub fn configure(mpv: &Mpv, s: &Settings) {
    mpv.set("hwdec", if s.software_decoding { "no" } else { "d3d11va,auto-safe" });
    mpv.set("video-sync", if s.match_refresh { "display-resample" } else { "audio" });
    mpv.set("sub-scale", &format!("{:.2}", s.subtitle_scale));
    mpv.set("alang", &s.audio_languages.replace(' ', ""));
    mpv.set("slang", &s.subtitle_languages.replace(' ', ""));
    mpv.set("sub-delay", "0");
}

fn keep_screen_on(on: bool) {
    use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
    unsafe { SetThreadExecutionState(if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }) };
}

/// Whether the window is fullscreen or about to be.
static FULL: AtomicBool = AtomicBool::new(false);

/// The one way into fullscreen and out of it.
pub fn fill_screen(window: &Window, to: Option<Fullscreen>) {
    FULL.store(to.is_some(), Ordering::Relaxed);
    window.set_fullscreen(to);
}

/// A maximised window that goes fullscreen still counts as maximised, and winit then leaves the
/// room of the taskbar empty. In fullscreen the picture is to have the whole window.
fn whole_when_full(window: &Window) {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::WM_NCCALCSIZE;
    unsafe extern "system" fn answer(h: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        if message == WM_NCCALCSIZE && w.0 != 0 && FULL.load(Ordering::Relaxed) {
            return LRESULT(0);
        }
        unsafe { DefSubclassProc(h, message, w, l) }
    }
    if let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) {
        let set = unsafe { SetWindowSubclass(HWND(h.hwnd.get() as *mut c_void), Some(answer), 1, 0) };
        if !set.as_bool() {
            log::warn!("the window could not be subclassed");
        }
    }
}

impl Live {
    fn new(el: &ActiveEventLoop, wake: &Wake, args: &Args, quiet: bool) -> Result<Live, String> {
        let natives = natives()?;
        let places = Places::find(natives.clone(), args.home.clone(), args.own_session, args.offline);
        std::fs::create_dir_all(&places.home).map_err(|e| format!("{}: {e}", places.home.display()))?;
        crate::logs::start(&places.home.join("tmplayer.log"));
        log::info!("TMPlayer {} starts", env!("CARGO_PKG_VERSION"));
        let core = {
            let wake = wake.clone();
            Core::start(places, move || wake.send())
        };
        let settings = core.store.get().settings.clone();

        let mut look = Window::default_attributes()
            .with_title("TMPlayer")
            .with_theme(Some(Theme::Dark))
            .with_visible(false)
            .with_min_inner_size(PhysicalSize::new(760, 520))
            .with_inner_size(LogicalSize::new(1320.0, 820.0))
            .with_window_icon(Icon::from_resource(1, None).ok())
            // The artwork goes up to the edge. Windows still does its shadow, corners and snapping.
            .with_decorations(false)
            .with_undecorated_shadow(true)
            .with_corner_preference(CornerPreference::Round)
            .with_no_redirection_bitmap(true);
        if let Some((x, y, w, h, max)) = settings.window {
            // Only where a screen still is.
            let seen = el.available_monitors().any(|m| {
                let (p, s) = (m.position(), m.size());
                x + 100 >= p.x && x + 100 < p.x + s.width as i32 && y >= p.y - 10 && y + 40 < p.y + s.height as i32
            });
            look = look.with_inner_size(PhysicalSize::new(w.max(640), h.max(420))).with_maximized(max);
            if seen {
                look = look.with_position(PhysicalPosition::new(x, y));
            }
        }
        if args.aside {
            look = look.with_active(false).with_skip_taskbar(true).with_maximized(false).with_position(PhysicalPosition::new(20_000, 200));
        }
        let window = Arc::new(el.create_window(look).map_err(|e| e.to_string())?);
        // A line in any colour would stand out against the artwork.
        window.set_border_color(None);
        whole_when_full(&window);
        let size = window.inner_size();
        let gfx = make_gfx(&window)?;
        let (egui, input) = make_egui(&window, wake);

        let mut options = mpv_options(&settings, size);
        if quiet {
            options.push(("mute", "yes".into()));
        }
        for (a, b) in &args.mpv {
            options.push((a, b.clone()));
        }
        let mpv = {
            let wake = wake.clone();
            // The clock alone wakes nothing: controls on screen ask for their own repaints.
            Mpv::new(&natives, &options, move |clock| {
                if !clock {
                    wake.send();
                }
            })?
        };
        // The hub stays for as long as the process: mpv may still call into it while it shuts down.
        let hub = Arc::into_raw(core.hub.clone()) as *mut c_void;
        unsafe { mpv.add_protocol("tg", hub, crate::stream::cb_open)? };

        let screens = {
            let wake = wake.clone();
            let updates = {
                let wake = wake.clone();
                Updates::start(args.no_updates, args.updates.clone(), move || wake.send())
            };
            Screens::new(core.clone(), updates, move || wake.send())
        };
        let mut live = Live {
            window,
            gfx,
            input,
            egui,
            mpv,
            screens,
            core,
            swapchain: 0,
            settling: None,
            repaint_at: None,
            ticked: Instant::now(),
            monitor: None,
            awake: false,
            leaving: false,
            again: false,
            normal: None,
        };
        live.moved();
        live.draw(wake);
        live.window.set_visible(true);
        Ok(live)
    }

    fn resized(&mut self, wake: &Wake) {
        let s = self.window.inner_size();
        if s.width == 0 || s.height == 0 {
            return;
        }
        if let Err(e) = self.gfx.resize(s.width, s.height) {
            log::error!("resize: {e}");
            self.rebuild(wake);
        }
        self.mpv.set("d3d11-composition-size", &format!("{}x{}", s.width, s.height));
        self.settling = Some(Instant::now() + Duration::from_millis(700));
        self.moved();
        // Now and not on the next turn of the loop: while a border is dragged there is none.
        self.draw(wake);
    }

    /// Tells mpv which screen it is on, whose refresh rate paces the picture.
    fn moved(&mut self) {
        if self.window.fullscreen().is_none() && !self.window.is_maximized() && !self.window.is_minimized().unwrap_or(false) {
            if let Ok(p) = self.window.outer_position() {
                let s = self.window.inner_size();
                self.normal = Some((p.x, p.y, s.width, s.height));
            }
        }
        let Some(m) = self.window.current_monitor() else { return };
        if self.monitor != m.name() {
            self.monitor = m.name();
            if let Some(hz) = m.refresh_rate_millihertz() {
                self.mpv.set("display-fps-override", &format!("{:.3}", hz as f64 / 1000.0));
            }
        }
    }

    fn take_video(&mut self) {
        let s = self.mpv.state();
        if s.swapchain != self.swapchain {
            self.swapchain = s.swapchain;
            // mpv holds its chain until it reports another, and the layer takes its own reference.
            if let Err(e) = unsafe { self.gfx.set_video(s.swapchain) } {
                log::error!("video layer: {e}");
            }
        }
        let playing = self.screens.player.is_some() && s.loaded && !s.paused;
        if playing != self.awake {
            self.awake = playing;
            keep_screen_on(playing);
        }
    }

    fn draw(&mut self, wake: &Wake) {
        if self.window.is_minimized().unwrap_or(false) {
            return;
        }
        self.take_video();
        let raw = self.input.take_egui_input(&self.window);
        let full = self.window.fullscreen().is_some();
        let max = self.window.is_maximized();
        let mut drawn = None;
        let (screens, mpv) = (&mut self.screens, &self.mpv);
        let mut out = self.egui.run_ui(raw, |ui| drawn = Some(screens.frame(ui, mpv, full, max)));
        let drawn = drawn.expect("a frame");
        self.input.handle_platform_output(&self.window, out.platform_output);
        self.repaint_at = out
            .viewport_output
            .get(&ViewportId::ROOT)
            .and_then(|v| Instant::now().checked_add(v.repaint_delay))
            .filter(|t| *t < Instant::now() + Duration::from_secs(3600));

        let painted = if drawn.visible {
            let shapes = self.egui.tessellate(out.shapes, out.pixels_per_point);
            let back = if drawn.video { egui::Color32::TRANSPARENT } else { drawn.back };
            self.gfx.paint(back, out.pixels_per_point, &shapes, &out.textures_delta)
        } else {
            self.gfx.keep_textures(&out.textures_delta)
        };
        out.textures_delta.clear();
        // Shown only once it is painted, so an old frame never flashes up.
        if let Err(e) = painted.and_then(|()| self.gfx.show_ui(drawn.visible)) {
            log::error!("the graphics device was lost: {e}");
            self.rebuild(wake);
        }
        if drawn.toggle_fullscreen {
            fill_screen(&self.window, (!full).then_some(Fullscreen::Borderless(None)));
        } else if drawn.leave_fullscreen && full {
            fill_screen(&self.window, None);
        }
        match drawn.window {
            Some(Move::Drag) => drop(self.window.drag_window()),
            Some(Move::Resize(to)) => drop(self.window.drag_resize_window(to)),
            Some(Move::Minimise) => self.window.set_minimized(true),
            Some(Move::Maximise) => self.window.set_maximized(!max),
            Some(Move::Close) => self.leaving = true,
            Some(Move::Restart) => (self.leaving, self.again) = (true, true),
            None => {}
        }
    }

    /// Starts the UI's graphics over, after a driver update or a graphics chip that went away.
    fn rebuild(&mut self, wake: &Wake) {
        match make_gfx(&self.window) {
            Ok(g) => {
                self.gfx = g;
                (self.egui, self.input) = make_egui(&self.window, wake);
                self.screens.forget_textures(wake.clone());
                self.swapchain = 0;
                wake.send();
            }
            Err(e) => {
                log::error!("{e}");
                self.repaint_at = Some(Instant::now() + Duration::from_secs(1));
            }
        }
    }

    fn close(&mut self) {
        let max = self.window.is_maximized();
        if let Some((x, y, w, h)) = self.normal {
            self.core.store.edit(|d| d.settings.window = Some((x, y, w, h, max)));
        }
        self.window.set_visible(false);
        self.screens.close(&self.mpv);
        keep_screen_on(false);
        let _ = unsafe { self.gfx.set_video(0) };
    }
}

impl Screens {
    fn forget_textures(&mut self, wake: Wake) {
        self.reset_images(move || wake.send());
    }
}

fn make_gfx(window: &Window) -> Result<Gfx, String> {
    let RawWindowHandle::Win32(h) = window.window_handle().map_err(|e| e.to_string())?.as_raw() else {
        return Err("This is not a Windows window.".into());
    };
    let s = window.inner_size();
    Gfx::new(h.hwnd.get(), s.width, s.height).map_err(|e| format!("Direct3D could not start: {e}"))
}

fn make_egui(window: &Window, wake: &Wake) -> (egui::Context, egui_winit::State) {
    let egui = egui::Context::default();
    theme::apply(&egui);
    let wake = wake.clone();
    egui.set_request_repaint_callback(move |r| {
        if r.delay.is_zero() {
            wake.send();
        }
    });
    let input = egui_winit::State::new(egui.clone(), ViewportId::ROOT, window, Some(window.scale_factor() as f32), None, Some(8192));
    (egui, input)
}

impl ApplicationHandler<()> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.live.is_some() {
            return;
        }
        match Live::new(el, &self.wake, &self.args, self.bench.is_some()) {
            Ok(mut live) => {
                let file = self.bench.as_ref().map(|b| b.file.clone()).filter(|f| f != "telegram").or(self.args.file.take());
                if let Some(f) = file {
                    live.screens.play_file(&live.mpv, &f);
                    self.wake.send();
                }
                self.live = Some(live);
            }
            Err(e) => {
                log::error!("{e}");
                rfd::MessageDialog::new().set_title("TMPlayer could not start").set_description(&e).set_level(rfd::MessageLevel::Error).show();
                self.error = Some(e);
                el.exit();
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, _: ()) {
        self.wake.sent.store(false, Ordering::Release);
        if let Some(live) = &mut self.live {
            live.take_video();
            live.window.request_redraw();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(live) = &mut self.live else { return };
        // The real pointer is never over a window out of sight, and Windows keeps saying so.
        if self.args.aside && matches!(event, WindowEvent::CursorLeft { .. }) {
            return;
        }
        let response = live.input.on_window_event(&live.window, &event);
        match &event {
            WindowEvent::CloseRequested => {
                live.close();
                el.exit();
                return;
            }
            WindowEvent::Resized(_) => return live.resized(&self.wake),
            WindowEvent::Moved(_) => live.moved(),
            WindowEvent::DroppedFile(path) if live.screens.player.is_some() => {
                live.mpv.command(&["sub-add", &path.to_string_lossy(), "select"]);
            }
            WindowEvent::RedrawRequested => return live.draw(&self.wake),
            _ => {}
        }
        if response.repaint {
            live.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let Some(live) = &mut self.live else { return };
        if live.leaving {
            self.again = live.again;
            live.close();
            el.exit();
            return;
        }
        let now = Instant::now();
        let mut next = now + Duration::from_secs(1);
        if let Some(until) = live.settling {
            if let Err(e) = live.gfx.fit_video() {
                log::warn!("video layer: {e}");
            }
            if now > until {
                live.settling = None;
            } else {
                next = now + Duration::from_millis(4);
            }
        }
        if let Some(t) = live.repaint_at {
            if t <= now {
                live.repaint_at = None;
                live.window.request_redraw();
            } else {
                next = next.min(t);
            }
        }
        if now - live.ticked > Duration::from_millis(900) {
            live.ticked = now;
            if live.screens.tick(&live.mpv) {
                live.window.request_redraw();
            }
        }
        if let Some(b) = &mut self.bench {
            if b.file == "telegram" {
                live.screens.play_any();
            }
            live.screens.pin_controls(b.overlay);
            b.tick(&live.window, &live.mpv);
            if b.done {
                live.normal = None;
                live.close();
                el.exit();
            }
            next = next.min(now + Duration::from_millis(30));
        }
        el.set_control_flow(ControlFlow::WaitUntil(next));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(live) = self.live.take() {
            let core = live.core.clone();
            // mpv first, which may be reading from TDLib's files; then TDLib writes itself down.
            drop(live);
            core.close();
            log::info!("TMPlayer ends");
        }
    }
}
