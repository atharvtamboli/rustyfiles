//! HyperFloat keeps the application's own top-level window and its normal input path. Its edge button belongs
//! to RustyFiles. The application can still be reached from the taskbar after a process crash because a tucked
//! window is minimized through Windows; it is never hidden, reparented, or moved onto another desktop.

mod bubble;
mod placement;
mod strip;

use std::sync::{Arc, atomic::{AtomicIsize, Ordering}, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, IsWindowEnabled, LASTINPUTINFO, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::layout::Rect;
use super::system::MonitorInfo;
use super::winmove::{fitted_rect, screen_to_workspace, workspace_to_screen};
use super::winops::{Win32, WinApi, WinRef};
use placement::{Dwell, Motion, bubble_rect, device_px, expanded_rect, initial_rect, slide, snap_edge};

pub use placement::Edge;

const WAKE: u32 = WM_APP + 1;
const MOVED: u32 = WM_APP + 2;
const TICK: usize = 1;
const FRAME: usize = 2;
const HOTKEY: i32 = 1;
static KEY_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn shortcut_failed() -> bool { KEY_FAILED.load(Ordering::Relaxed) }

pub fn parse_shortcut(keys: &str) -> Option<(windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS, u32)> {
    // The shared parser uses hyphens, while HyperFloat displays Ctrl+Alt+F.
    crate::hotkey::parse(&keys.split('+').map(str::trim).collect::<Vec<_>>().join("-"))
}

const MARK: windows::core::PCWSTR = w!("rustyfiles.HyperFloat.Owner");
const HOST: windows::core::PCWSTR = w!("rustyfiles.HyperFloat.Host");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub hover: bool,
    pub retract: bool,
    pub hover_delay: Duration,
    pub retract_delay: Duration,
    pub animation: Duration,
    pub size: u8,
    pub bubble_size: i32,
    pub edge: Edge,
    pub bar: bool,
    pub pin: bool,
    pub magnet: bool,
    pub stack: bool,
    pub remember: bool,
    pub opacity: u8,
    pub inactive: u8,
    pub width: u8,
    pub height: u8,
    pub exclude: String,
    pub shortcut: String,
    pub yield_fullscreen: bool,
}

#[derive(Clone)]
pub struct Labels {
    pub controls: [&'static str; 3],
    pub title: &'static str,
    pub expand: &'static str,
    pub tuck: &'static str,
    pub pin: &'static str,
    pub unpin: &'static str,
    pub opposite: &'static str,
    pub restore: &'static str,
}

enum Command {
    Configure(Option<Options>),
    Open(WinRef),
    Stop,
}

pub struct HyperFloat {
    tx: mpsc::Sender<Command>,
    host: Arc<AtomicIsize>,
    ended: mpsc::Receiver<()>,
}

impl HyperFloat {
    pub fn start(options: Options, labels: Labels) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (done, ended) = mpsc::channel();
        let host = Arc::new(AtomicIsize::new(0));
        let worker_host = host.clone();
        std::thread::Builder::new().name("rf-hyperfloat".into()).spawn(move || {
            run(&worker_host, rx, options, labels);
            let _ = done.send(());
        })?;
        Ok(Self { tx, host, ended })
    }

    fn send(&self, command: Command) {
        if self.tx.send(command).is_ok() {
            let hwnd = self.host.load(Ordering::Acquire);
            if hwnd != 0 {
                post(h(hwnd), WAKE, 0, 0);
            }
        }
    }

    pub fn configure(&self, options: Option<Options>) {
        self.send(Command::Configure(options));
    }

    pub fn open(&self, window: WinRef) {
        self.send(Command::Open(window));
    }

    /// Called when the Dock is shutting down, so the worker can return the windows before the process exits.
    pub fn stop(&self) {
        self.send(Command::Stop);
        let _ = self.ended.recv_timeout(Duration::from_millis(500));
    }
}

impl Drop for HyperFloat {
    fn drop(&mut self) {
        self.send(Command::Stop);
    }
}

fn h(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

fn post(hwnd: HWND, msg: u32, w: usize, l: isize) {
    unsafe { let _ = PostMessageW(Some(hwnd), msg, WPARAM(w), LPARAM(l)); }
}

fn screen_rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

fn native_rect(r: Rect) -> RECT {
    RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

fn read_rect(hwnd: HWND) -> Option<Rect> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect).ok()?; }
    Some(screen_rect(rect))
}

// Moving an already-sized window must not resend its size on every animation frame.
fn move_only(hwnd: HWND, r: Rect) {
    unsafe {
        let _ = SetWindowPos(hwnd, None, r.left, r.top, 0, 0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    }
}

fn application_style(ex_style: u32) -> bool {
    ex_style & WS_EX_TOOLWINDOW.0 == 0 || ex_style & WS_EX_APPWINDOW.0 != 0
}

// WM_NULL checks the window's message queue without sending input or changing focus.
// This runs on the worker, with a bounded timeout for unresponsive applications.
fn responsive(hwnd: HWND) -> bool {
    unsafe {
        SendMessageTimeoutW(hwnd, WM_NULL, WPARAM(0), LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK, 150, None).0 != 0
    }
}

fn explain_failure(message: &'static str) {
    // A dialog on its own thread keeps the Dock and the HyperFloat worker responsive.
    let _ = std::thread::Builder::new().name("hyperfloat-notice".into()).spawn(move || unsafe {
        let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
        let _ = MessageBoxW(None, windows::core::PCWSTR(text.as_ptr()), w!("HyperFloat"), MB_OK | MB_ICONINFORMATION);
    });
}

fn place(hwnd: HWND, r: Rect, z: Option<HWND>) -> bool {
    let flags = if z.is_none() { SWP_NOZORDER } else { SET_WINDOW_POS_FLAGS(0) };
    unsafe { SetWindowPos(hwnd, z, r.left, r.top, r.width(), r.height(), flags | SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOOWNERZORDER).is_ok() }
}

fn set_topmost(hwnd: HWND, on: bool) {
    set_z(hwnd, if on { HWND_TOPMOST } else { HWND_NOTOPMOST });
}

fn set_z(hwnd: HWND, after: HWND) {
    unsafe {
        let _ = SetWindowPos(hwnd, Some(after), 0, 0, 0, 0,
            SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER);
    }
}

fn belongs(hwnd: HWND, root: HWND) -> bool {
    hwnd == root || (!hwnd.0.is_null() && unsafe { GetAncestor(hwnd, GA_ROOTOWNER) } == root)
}

fn display_for(window: isize, displays: &[MonitorInfo]) -> Option<MonitorInfo> {
    let monitor = super::monitors::monitor_of_window(window);
    displays.iter().find(|d| Some(d.handle) == monitor).or_else(|| displays.first()).copied()
}

struct Original {
    placement: WINDOWPLACEMENT,
    monitor: MonitorInfo,
    topmost: bool,
    workspace: bool,
}

impl Original {
    fn read(hwnd: HWND, monitor: MonitorInfo) -> Option<Self> {
        let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe { GetWindowPlacement(hwnd, &mut placement).ok()?; }
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        Some(Self { placement, monitor, topmost: style & WS_EX_TOPMOST.0 != 0, workspace: style & WS_EX_TOOLWINDOW.0 == 0 })
    }

    fn normal_rect(&self) -> Rect {
        let r = screen_rect(self.placement.rcNormalPosition);
        if self.workspace { workspace_to_screen(r, self.monitor.rect, self.monitor.work) } else { r }
    }

    fn restore(&self, hwnd: HWND, displays: &[MonitorInfo]) {
        let mut saved = self.placement_on(displays);
        saved.flags |= WPF_ASYNCWINDOWPLACEMENT;
        let normal = saved.showCmd == SW_SHOWNORMAL.0 as u32;
        let tucked = unsafe { IsIconic(hwnd).as_bool() };
        unsafe {
            // Restore a minimized external window on its own queue before applying
            // its desktop bounds. Leave originally minimized/maximized states alone.
            if tucked && normal { let _ = ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE); }
            let _ = SetWindowPlacement(hwnd, &saved);
        }
        if tucked && normal {
            let monitor = displays.iter().find(|m| m.handle == self.monitor.handle).or_else(|| displays.first());
            let mut r = screen_rect(saved.rcNormalPosition);
            if self.workspace && let Some(d) = monitor {
                r = workspace_to_screen(r, d.rect, d.work);
            }
            let _ = place(hwnd, r, None);
        }
        set_topmost(hwnd, self.topmost);
    }

    fn placement_on(&self, displays: &[MonitorInfo]) -> WINDOWPLACEMENT {
        let mut saved = self.placement;
        // True even when the same display is present but its resolution or available work area changed.
        if let Some(m) = displays.iter().find(|d| d.handle == self.monitor.handle).or_else(|| displays.first())
            && (m.handle, m.rect, m.work) != (self.monitor.handle, self.monitor.rect, self.monitor.work)
        {
            let r = fitted_rect(self.normal_rect(), m.work);
            saved.rcNormalPosition = native_rect(if self.workspace { screen_to_workspace(r, m.rect, m.work) } else { r });
        }
        saved
    }
}

fn executable(pid: u32) -> Option<String> {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT};
    let mut buf = [0u16; 4096];
    let mut len = buf.len() as u32;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let result = QueryFullProcessImageNameW(process, PROCESS_NAME_FORMAT(0), windows::core::PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = windows::Win32::Foundation::CloseHandle(process);
        result.ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]).to_lowercase())
}

// Never replace a layered application's own alpha, color key or per-pixel composition.
#[derive(Default)]
struct Tint {
    alpha: Option<u8>,
    unsupported: bool,
}

impl Tint {
    fn apply(&mut self, hwnd: HWND, percent: u8) {
        let alpha = (u16::from(percent.clamp(40, 100)) * 255 / 100) as u8;
        if self.unsupported || self.alpha.unwrap_or(255) == alpha { return; }
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let layer = WS_EX_LAYERED.0 as isize;
            if self.alpha.is_none() {
                if style & layer != 0 || style & WS_EX_NOREDIRECTIONBITMAP.0 as isize != 0 {
                    self.unsupported = true;
                    return;
                }
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | layer);
                if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & layer == 0 {
                    self.unsupported = true;
                    return;
                }
            }
            if alpha == 255 || SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), alpha, LWA_ALPHA).is_err() {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & !layer);
                self.alpha = None;
                self.unsupported = alpha != 255;
            } else {
                self.alpha = Some(alpha);
            }
        }
    }
}

struct Float {
    app: Option<String>,
    tint: Tint,
    opacity: Option<u8>,
    strip: Option<strip::Strip>,
    moving: Option<(POINT, Rect, Option<Edge>)>,
    window: WinRef,
    owner: HWND,
    original: Original,
    floating: Rect,
    display: isize,
    edge: Edge,
    center: i32,
    bubble: Option<bubble::Bubble>,
    motion: Motion,
    pinned: bool,
    yielded: bool,
    visited: bool,
    must_leave: bool,
    dwell: Dwell,
    ignore_visibility_until: Instant,
    placement_check: Option<Instant>,
}

impl Float {
    fn hwnd(&self) -> HWND { h(self.window.hwnd) }

    fn owned(&self) -> bool {
        Win32.owner(self.window.hwnd) == Some(self.window.pid) && unsafe { GetPropW(self.hwnd(), MARK) }.0 == self.owner.0
    }

    fn restore(&mut self, displays: &[MonitorInfo]) {
        if self.owned() {
            let hwnd = self.hwnd();
            self.tint.apply(hwnd, 100);
            self.original.restore(hwnd, displays);
            unsafe { let _ = RemovePropW(self.hwnd(), MARK); }
        }
    }

    fn expand(&mut self, options: &Options, display: MonitorInfo, now: Instant, activate: bool) {
        if !self.owned() {
            return;
        }
        let hwnd = self.hwnd();
        let to = expanded_rect(self.floating, display.work, self.edge, display.dpi);
        let shift = device_px(28, display.dpi) * if self.edge == Edge::Left { -1 } else { 1 };
        let from = Rect::from_xywh(to.left + shift, to.top, to.width(), to.height());
        // Explicit click may take focus. Hover keeps keyboard focus on the application in front.
        unsafe { let _ = ShowWindowAsync(hwnd, if activate { SW_RESTORE } else { SW_SHOWNOACTIVATE }); }
        let _ = place(hwnd, if options.animation.is_zero() { to } else { from }, Some(HWND_TOPMOST));
        self.floating = to;
        if activate { unsafe { let _ = SetForegroundWindow(hwnd); } }
        self.visited = true;
        self.motion = if options.animation.is_zero() { Motion::Expanded } else {
            Motion::Sliding { from, to, start: now, retract: false, interruptible: false }
        };
        self.ignore_visibility_until = now + Duration::from_millis(400);
        self.dwell = Dwell::default();
    }

    fn tuck(&mut self, options: &Options, display: MonitorInfo, now: Instant, interruptible: bool) {
        if self.bubble.is_none() || !self.owned() || self.motion == Motion::Collapsed {
            return;
        }
        let hwnd = self.hwnd();
        let from = read_rect(hwnd).unwrap_or(self.floating);
        self.floating = from;
        // Keep the real window on its own monitor even during the animation. Its minimize is the last step.
        let step = device_px(44, display.dpi);
        let x = match self.edge {
            Edge::Left => (from.left - step).max(display.work.left),
            Edge::Right => (from.left + step).min(display.work.right - from.width()).max(display.work.left),
        };
        let to = Rect::from_xywh(x, from.top, from.width(), from.height());
        self.dwell = Dwell::default();
        if options.animation.is_zero() || from == to {
            self.minimize(now);
        } else {
            self.motion = Motion::Sliding { from, to, start: now, retract: true, interruptible };
        }
    }

    fn minimize(&mut self, now: Instant) {
        unsafe { let _ = ShowWindowAsync(self.hwnd(), SW_SHOWMINNOACTIVE); }
        self.motion = Motion::Collapsed;
        self.must_leave = true;
        self.ignore_visibility_until = now + Duration::from_millis(400);
    }

    fn animate(&mut self, options: &Options, now: Instant) {
        let Motion::Sliding { from, to, start, retract, .. } = self.motion else { return };
        if let Some(frame) = slide(from, to, start, now, options.animation) {
            move_only(self.hwnd(), frame);
        } else if retract {
            self.minimize(now);
        } else {
            move_only(self.hwnd(), to);
            self.motion = Motion::Expanded;
        }
    }
}

fn guarded(hwnd: HWND, foreground: HWND) -> bool {
    let thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
    let mut gui = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    let blocked = unsafe { GetGUIThreadInfo(thread, &mut gui).is_ok() }
        && ((gui.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)).0 != 0
            || !gui.hwndCapture.0.is_null());
    if blocked || (foreground != hwnd && belongs(foreground, hwnd)) {
        return true;
    }
    let mut input = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    belongs(foreground, hwnd) && unsafe { GetLastInputInfo(&mut input).as_bool() && GetTickCount().wrapping_sub(input.dwTime) < 500 }
}

struct Worker {
    host: HWND,
    options: Option<Options>,
    labels: Labels,
    floats: Vec<Float>,
    sizes: std::collections::HashMap<String, (i32, i32)>,
    displays: Vec<MonitorInfo>,
    refreshed: Instant,
    drag: Option<(HWND, i32, i32, bool)>,
    tick_armed: bool,
    frame_armed: bool,
}

impl Worker {
    fn configure(&mut self, options: Option<Options>) {
        if options == self.options && !shortcut_failed() {
            return;
        }
        let shortcut = |o: &Option<Options>| o.as_ref().map(|p| p.shortcut.clone());
        if shortcut(&options) != shortcut(&self.options) || shortcut_failed() {
            KEY_FAILED.store(false, Ordering::Relaxed);
            unsafe { let _ = UnregisterHotKey(Some(self.host), HOTKEY); }
            if let Some(keys) = shortcut(&options).filter(|s| !s.trim().is_empty()) {
                match parse_shortcut(&keys) {
                    Some((mods, key)) => {
                        if let Err(err) = unsafe { RegisterHotKey(Some(self.host), HOTKEY, mods | MOD_NOREPEAT, key) } {
                            KEY_FAILED.store(true, Ordering::Relaxed);
                            log::warn!("HyperFloat: cannot register {keys}: {err}");
                        }
                    }
                    None => KEY_FAILED.store(true, Ordering::Relaxed),
                }
            }
        }
        if !options.as_ref().is_some_and(|o| o.remember) { self.sizes.clear(); }
        self.options = options;
        if self.options.is_none() {
            self.restore_all();
        } else {
            self.refresh();
        }
    }

    fn refresh(&mut self) {
        let Some(options) = self.options.clone() else { return };
        let screens = super::monitors::displays().into_iter().map(|d| d.info).collect::<Vec<_>>();
        if screens.is_empty() {
            return;
        }
        self.refreshed = Instant::now();
        self.displays = screens;
        for i in 0..self.floats.len() {
            if !self.floats[i].owned() {
                continue;
            }
            let display = self.display(i);
            let f = &mut self.floats[i];
            if let Some(d) = display {
                let moved = d.handle != f.display || f.bubble.as_ref().is_some_and(|b| b.rect.top < d.work.top || b.rect.bottom > d.work.bottom
                    || b.rect.left + b.rect.width() / 2 != if f.edge == Edge::Left { d.work.left } else { d.work.right });
                f.display = d.handle;
                if moved && f.motion == Motion::Expanded {
                    f.floating = fitted_rect(f.floating, d.work);
                    let _ = place(f.hwnd(), f.floating, None);
                }
                if f.bubble.is_some() && (moved || !options.stack || f.bubble.as_ref().is_some_and(|b| b.rect.width() != device_px(options.bubble_size, d.dpi))) {
                    let (edge, center) = (f.edge, f.center);
                    if !self.put_bubble(i, edge, center) {
                        // If the work area no longer has room, give the original window back.
                        self.floats[i].restore(&self.displays);
                    }
                }
            }
        }
    }

    fn display(&self, index: usize) -> Option<MonitorInfo> {
        let f = &self.floats[index];
        self.displays.iter().find(|m| m.handle == f.display).copied().or_else(|| display_for(f.window.hwnd, &self.displays))
    }

    fn restore_all(&mut self) {
        self.drag = None;
        for mut f in self.floats.drain(..) {
            f.restore(&self.displays);
        }
    }

    fn place_new(&mut self, window: WinRef) -> bool {
        let Some(options) = self.options.as_ref() else { return false };
        let hwnd = h(window.hwnd);
        if !window.is_still() || window.pid == unsafe { GetCurrentProcessId() }
            || unsafe { GetAncestor(hwnd, GA_ROOTOWNER) } != hwnd
            || unsafe { GetShellWindow() } == hwnd
        {
            return false;
        }
        let previous = HWND(unsafe { GetPropW(hwnd, MARK) }.0);
        if !previous.0.is_null() {
            let mut class = [0u16; 64];
            let n = unsafe { GetClassNameW(previous, &mut class) };
            if n > 0 && String::from_utf16_lossy(&class[..n as usize]) == "rustyfiles.HyperFloat.Host" {
                return false;
            }
        }
        // Chromium, Electron and other custom-frame apps may omit the standard
        // caption buttons. They can still be ordinary top-level application windows.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if !application_style(style) {
            return false;
        }
        if !responsive(hwnd) {
            explain_failure("This application is not responding. HyperFloat left its window unchanged. Wait for it to respond and try again.");
            return false;
        }
        let Some(d) = display_for(window.hwnd, &self.displays) else { return false };
        if options.yield_fullscreen && unsafe { GetForegroundWindow() } == hwnd
            && super::fullscreen::is_fullscreen(super::fullscreen::foreground().as_ref(), d.rect)
        {
            return false;
        }
        let app = executable(window.pid);
        if app.as_ref().is_some_and(|path| options.exclude.split(',').any(|name| {
            let name = name.trim().to_lowercase();
            let file = path.rsplit('\\').next().unwrap_or(path);
            !name.is_empty() && (name == file || Some(name.as_str()) == file.strip_suffix(".exe"))
        })) { return false; }
        let Some(original) = Original::read(hwnd, d) else { return false };
        // UIPI also rejects the property on elevated windows. Keeping the cookie on the HWND lets us
        // distinguish a recycled handle even when the replacement was created by the same process.
        if unsafe { SetPropW(hwnd, MARK, Some(HANDLE(self.host.0))) }.is_err() {
            return false;
        }
        let size = app.as_ref().and_then(|key| self.sizes.get(key)).copied()
            .unwrap_or_else(|| placement::preset(options.size, options.width, options.height));
        let occupied: Vec<_> = self.floats.iter().filter(|f| f.display == d.handle && f.motion != Motion::Collapsed)
            // SetWindowPos is asynchronous. Reserve the destination before the target
            // processes its first frame, otherwise simultaneous opens can reuse a slot.
            .map(|f| {
                if matches!(f.motion, Motion::Sliding { .. }) || Instant::now() < f.ignore_visibility_until {
                    f.floating
                } else {
                    read_rect(f.hwnd()).unwrap_or(f.floating)
                }
            }).collect();
        let pos = initial_rect(d.work, size, d.dpi, &occupied);
        if unsafe { IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() } {
            // SW_SHOWNORMAL also leaves a maximize-to-restore placement in its normal state.
            unsafe { let _ = ShowWindowAsync(hwnd, SW_SHOWNORMAL); }
        }
        let from = fitted_rect(Rect::from_xywh(pos.left, pos.top + device_px(18, d.dpi), pos.width(), pos.height()), d.work);
        let motion = if options.animation.is_zero() { Motion::Expanded } else {
            Motion::Sliding { from, to: pos, start: Instant::now(), retract: false, interruptible: false }
        };
        if !place(hwnd, if options.animation.is_zero() { pos } else { from }, Some(HWND_TOPMOST)) {
            original.restore(hwnd, &self.displays);
            unsafe { let _ = RemovePropW(hwnd, MARK); }
            return false;
        }
        let f = Float {
            app, tint: Tint::default(), opacity: None, strip: None, moving: None,
            window, owner: self.host, original, floating: pos, display: d.handle, edge: options.edge,
            center: pos.top + pos.height() / 2, bubble: None, motion, pinned: options.pin,
            yielded: false, visited: false, must_leave: false, dwell: Dwell::default(),
            ignore_visibility_until: Instant::now() + Duration::from_millis(400),
            placement_check: Some(Instant::now() + options.animation + Duration::from_millis(900)),
        };
        self.floats.push(f);
        let i = self.floats.len() - 1;
        if !self.put_bubble(i, self.floats[i].edge, self.floats[i].center) {
            self.floats.pop().unwrap().restore(&self.displays);
            return false;
        }
        unsafe { let _ = SetForegroundWindow(hwnd); }
        true
    }

    fn open(&mut self, window: WinRef, toggle: bool) {
        let Some(options) = &self.options else { return };
        if let Some(i) = self.floats.iter().position(|f| f.window == window && f.owned()) {
            if self.floats[i].motion == Motion::Collapsed {
                if let Some(d) = self.display(i) {
                    self.floats[i].expand(options, d, Instant::now(), true);
                }
            } else if toggle {
                self.floats.remove(i).restore(&self.displays);
            } else {
                unsafe { let _ = SetForegroundWindow(h(window.hwnd)); }
            }
        } else if !self.place_new(window) {
            log::info!("HyperFloat: this window could not enter floating mode");
        }
    }

    fn put_bubble(&mut self, i: usize, edge: Edge, center: i32) -> bool {
        let Some(d) = self.display(i) else { return false };
        let Some(opts) = self.options.as_ref() else { return false };
        let diameter = device_px(opts.bubble_size, d.dpi);
        let other = |side| self.floats.iter().enumerate().filter_map(|(j, f)| {
            let b = f.bubble.as_ref()?;
            if opts.stack && opts.bar && f.motion != Motion::Collapsed { return None; }
            (i != j && f.display == d.handle && b.edge == side).then_some(b.rect)
        }).collect::<Vec<_>>();
        let find = |side| bubble_rect(d.work, side, center, diameter, &other(side));
        let (side, pos) = if let Some(r) = find(edge) {
            (edge, r)
        } else if let Some(r) = find(opposite(edge)) {
            (opposite(edge), r)
        } else {
            return false;
        };
        let f = &mut self.floats[i];
        f.edge = side;
        f.center = center;
        if let Some(b) = f.bubble.as_mut() {
            (b.rect == pos && b.edge == side) || b.move_to(pos, side)
        } else {
            let title = format!("{}: {}", self.labels.title, super::winops::window_title(f.window.hwnd));
            f.bubble = bubble::Bubble::open(self.host, f.window.hwnd, &title, pos, side);
            f.bubble.is_some()
        }
    }

    fn moved(&mut self, window: isize) {
        let Some(i) = self.floats.iter().position(|f| f.window.hwnd == window && f.owned() && f.motion == Motion::Expanded) else { return };
        let Some(d) = display_for(window, &self.displays) else { return };
        let Some(r) = read_rect(h(window)) else { return };
        let f = &mut self.floats[i];
        if self.options.as_ref().is_some_and(|o| o.remember) && let Some(key) = &f.app
            && (r.width(), r.height()) != (f.floating.width(), f.floating.height())
        {
            let scale = d.dpi.max(96) as i32;
            self.sizes.insert(key.clone(), ((r.width() * 96 / scale).max(220), (r.height() * 96 / scale).max(330)));
        }
        f.floating = r;
        let new_display = f.display != d.handle;
        f.display = d.handle;
        let edge = snap_edge(r, d.work, d.dpi).filter(|_| !f.pinned && self.options.as_ref().is_some_and(|o| o.magnet));
        if (edge.is_some() || new_display) && !self.put_bubble(i, edge.unwrap_or(self.floats[i].edge), r.top + r.height() / 2) {
            self.floats.remove(i).restore(&self.displays);
            return;
        }
        if edge.is_some() && let Some(options) = &self.options {
            self.floats[i].tuck(options, d, Instant::now(), false);
        }
    }

    fn strip_input(&mut self, handle: HWND, code: isize) {
        let Some(i) = self.floats.iter().position(|f| f.owned() && f.strip.as_ref().is_some_and(|s| s.hwnd == handle)) else { return };
        let Some(options) = &self.options else { return };
        let Some(d) = self.display(i) else { return };
        let f = &mut self.floats[i];
        let hwnd = f.hwnd();
        match code {
            strip::MENU => {
                if let Some(b) = &f.bubble {
                    let handle = b.hwnd;
                    self.button(handle, bubble::MENU);
                }
            }
            strip::CLOSE => {
                // Give confirmation dialogs a normal desktop owner, even if the close is cancelled.
                let mut old = self.floats.remove(i);
                old.restore(&self.displays);
                if old.window.is_still() {
                    // A posted WM_CLOSE lets the application's window procedure cancel or prompt.
                    unsafe { let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)); }
                }
            }
            strip::TUCK => f.tuck(options, d, Instant::now(), false),
            strip::RESTORE => self.floats.remove(i).restore(&self.displays),
            strip::LIGHTER | strip::DARKER => {
                let alpha = f.opacity.unwrap_or(options.opacity).clamp(40, 100);
                f.opacity = Some(if code == strip::LIGHTER { (alpha + 5).min(100) } else { (alpha - 5).max(40) });
            }
            strip::START => {
                f.moving = Some((cursor(), read_rect(hwnd).unwrap_or(f.floating), None));
                f.motion = Motion::Expanded;
            }
            strip::CANCEL => f.moving = None,
            strip::MOVE | strip::END => {
                let Some((start, base, held)) = f.moving else { return };
                let p = cursor();
                let dest = self.displays.iter().find(|m| m.rect.contains(p.x, p.y)).copied().unwrap_or(d);
                let raw = Rect::from_xywh(base.left + p.x - start.x, base.top + p.y - start.y, base.width(), base.height());
                let (mut pos, side) = if options.magnet { placement::attract(raw, dest.work, dest.dpi, held) } else { (raw, None) };
                let end = code == strip::END;
                let collapse = !f.pinned && side.is_some() && (raw.left < dest.work.left || raw.right > dest.work.right);
                if end && side.is_some() && snap_edge(raw, dest.work, dest.dpi).is_some() {
                    let pad = device_px(12, dest.dpi);
                    let x = if side == Some(Edge::Left) { dest.work.left + pad } else { dest.work.right - pad - pos.width() };
                    pos = Rect::from_xywh(x, pos.top, pos.width(), pos.height());
                }
                let mut bounds = dest.work;
                bounds.top += device_px(26, dest.dpi);
                pos = fitted_rect(pos, bounds);
                f.moving = (!end).then_some((start, base, side));
                if !place(hwnd, pos, None) { return; }
                f.floating = pos;
                f.display = dest.handle;
                if let Some(bar) = &mut f.strip { bar.sync(Some(pos), dest.work, dest.dpi); }
                if end {
                    let edge = side.unwrap_or(f.edge);
                    if self.put_bubble(i, edge, pos.top + pos.height() / 2) && collapse
                        && let Some(options) = &self.options
                    {
                        self.floats[i].tuck(options, dest, Instant::now(), false);
                    }
                }
            }
            _ => {}
        }
    }

    fn keyboard(&mut self) {
        let active = unsafe { GetForegroundWindow() };
        if let Some(f) = self.floats.iter().rev().find(|f| f.bubble.as_ref().is_some_and(|b| b.hwnd == active)) {
            self.open(f.window, true);
        } else if let Some(window) = WinRef::of(active.0 as isize) {
            self.open(window, true);
        }
    }

    fn button(&mut self, hwnd: HWND, msg: u32) {
        if msg == bubble::CANCEL {
            if self.drag.is_some_and(|(target, _, _, _)| target == hwnd) {
                self.drag = None;
            }
            return;
        }
        let Some(i) = self.floats.iter().position(|f| f.owned() && f.bubble.as_ref().is_some_and(|b| b.hwnd == hwnd)) else { return };
        let Some(d) = self.display(i) else { return };
        if msg == bubble::PRESS {
            let p = cursor();
            self.drag = Some((hwnd, p.y, p.y, false));
            return;
        }
        if msg == bubble::RELEASE {
            let Some((target, start, center, moved)) = self.drag.take() else { return };
            if target != hwnd {
                return;
            }
            let dy = cursor().y - start;
            if moved || dy.abs() >= 4 {
                let edge = if cursor().x < d.work.left + d.work.width() / 2 { Edge::Left } else { Edge::Right };
                let _ = self.put_bubble(i, edge, (center + dy).clamp(d.work.top, d.work.bottom));
                return;
            }
        }
        let Some(options) = self.options.as_ref() else { return };
        let f = &mut self.floats[i];
        let collapsed = f.motion == Motion::Collapsed;
        let action = if msg == bubble::MENU {
            let anchor = f.strip.as_ref().filter(|s| s.visible()).map(|s| s.hwnd);
            f.bubble.as_ref().unwrap().menu(&self.labels, collapsed, f.pinned, anchor)
        } else { 1 };
        let now = Instant::now();
        match action {
            1 if collapsed => f.expand(options, d, now, true),
            1 if msg == bubble::MENU => f.tuck(options, d, now, false),
            1 => unsafe { let _ = SetForegroundWindow(f.hwnd()); },
            2 => {
                f.pinned = !f.pinned;
                if f.pinned && collapsed {
                    f.expand(options, d, now, true);
                }
            }
            3 => {
                let (edge, center) = (opposite(f.edge), f.center);
                let _ = self.put_bubble(i, edge, center);
            }
            4 => self.floats.remove(i).restore(&self.displays),
            _ => {}
        }
    }

    fn stack_icons(&mut self) {
        let Some(options) = self.options.as_ref().filter(|o| o.stack) else { return };
        if self.drag.is_some() { return; }
        for d in &self.displays {
            let diameter = device_px(options.bubble_size, d.dpi);
            let stride = diameter + (diameter / 8).max(1);
            for side in [Edge::Left, Edge::Right] {
                let mut group: Vec<_> = self.floats.iter_mut().filter(|f| f.display == d.handle && f.edge == side && f.bubble.is_some() && !f.strip.as_ref().is_some_and(|s| s.visible())).collect();
                group.sort_by_key(|f| f.center);
                let height = group.len() as i32 * stride;
                if height > d.work.height() || group.is_empty() { continue; }
                let midpoint = group[group.len() / 2].center;
                let y = (midpoint - height / 2 + (stride - diameter) / 2).clamp(d.work.top, d.work.bottom - height);
                for (index, f) in group.into_iter().enumerate() {
                    let b = f.bubble.as_mut().unwrap();
                    let pos = Rect::from_xywh(b.rect.left, y + index as i32 * stride, diameter, diameter);
                    if b.rect != pos {
                        b.reorder(pos, options.animation.is_zero());
                        f.must_leave = true;
                        f.dwell = Dwell::default();
                    }
                }
            }
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.refreshed) >= Duration::from_secs(1) {
            self.refresh();
        }
        let point = cursor();
        if let Some((h, start, center, moved)) = self.drag
            && let Some(i) = self.floats.iter().position(|f| f.bubble.as_ref().is_some_and(|b| b.hwnd == h))
            && (moved || (point.y - start).abs() >= 4)
        {
            let edge = self.floats[i].edge;
            let _ = self.put_bubble(i, edge, center + point.y - start);
            self.drag = Some((h, start, center, true));
        }
        self.stack_icons();
        let Some(options) = &self.options else { return };
        let front = unsafe { GetForegroundWindow() };
        let fullscreen = options.yield_fullscreen.then(super::fullscreen::foreground).flatten();
        let hit = unsafe { WindowFromPoint(point) };
        let down = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0 };
        let mut i = self.floats.len();
        while i > 0 {
            i -= 1;
            let Some(d) = self.display(i) else { continue };
            let f = &mut self.floats[i];
            if !f.owned() {
                self.floats.remove(i);
                continue;
            }
            let hwnd = f.hwnd();
            if f.placement_check.is_some_and(|at| now >= at) && f.motion == Motion::Expanded {
                f.placement_check = None;
                if !responsive(hwnd) {
                    let mut failed = self.floats.remove(i);
                    failed.restore(&self.displays);
                    explain_failure("This application stopped responding during floating. HyperFloat requested its original window placement.");
                    continue;
                }
                if let Some(actual) = read_rect(hwnd) {
                    // The application can enforce its own minimum dimensions. Track
                    // the accepted size so dragging, stacking and restoration agree.
                    if actual.width() > f.floating.width() + device_px(4, d.dpi)
                        || actual.height() > f.floating.height() + device_px(4, d.dpi)
                    {
                        let accepted = fitted_rect(actual, d.work);
                        move_only(hwnd, accepted);
                        f.floating = accepted;
                        f.center = accepted.top + accepted.height() / 2;
                        log::info!("HyperFloat: application accepted a larger native window");
                    }
                }
            }
            let iconic = unsafe { IsIconic(hwnd).as_bool() };
            if now >= f.ignore_visibility_until {
                // The taskbar and the application's own caption buttons still work while it floats.
                if unsafe { IsZoomed(hwnd).as_bool() } {
                    f.tint.apply(hwnd, 100);
                    set_topmost(hwnd, f.original.topmost);
                    unsafe { let _ = RemovePropW(hwnd, MARK); }
                    self.floats.remove(i);
                    continue;
                }
                match f.motion {
                    Motion::Collapsed if !iconic => f.motion = Motion::Expanded,
                    Motion::Expanded if iconic => {
                        f.motion = Motion::Collapsed;
                        f.must_leave = true;
                    }
                    _ => {}
                }
            }
            let yielded = !belongs(front, hwnd) && super::fullscreen::is_fullscreen(fullscreen.as_ref(), d.rect);
            if yielded != f.yielded {
                set_z(hwnd, if yielded { HWND_BOTTOM } else { HWND_TOPMOST });
                f.yielded = yielded;
            }
            let active = belongs(front, hwnd);
            let alpha = f.opacity.unwrap_or(options.opacity);
            f.tint.apply(hwnd, if yielded || iconic { 100 } else if active { alpha } else { alpha.min(options.inactive) });
            if options.bar && f.strip.is_none() { f.strip = strip::Strip::open(self.host, self.labels.controls); }
            if !options.bar { f.strip = None; f.moving = None; }
            let mut over_strip = false;
            if let Some(bar) = &mut f.strip {
                let visible = !yielded && !iconic && f.motion == Motion::Expanded && unsafe { IsWindowVisible(hwnd).as_bool() };
                bar.sync(if visible { read_rect(hwnd) } else { None }, d.work, d.dpi);
                over_strip = hit == bar.hwnd || f.moving.is_some();
            }
            let mut over_bubble = false;
            if let Some(b) = &mut f.bubble {
                b.show(!yielded && !f.strip.as_ref().is_some_and(|s| s.visible()));
                over_bubble = !yielded && hit == b.hwnd;
                b.reveal(over_bubble, options.animation.is_zero(), now);
            }
            if !over_bubble && !f.bubble.as_ref().is_some_and(|b| b.animating()) {
                f.must_leave = false;
            }
            match f.motion {
                Motion::Collapsed => {
                    if f.dwell.elapsed(options.hover && over_bubble && !f.must_leave && !down && self.drag.is_none(), options.hover_delay.max(if options.animation.is_zero() { Duration::ZERO } else { Duration::from_millis(150) }), now) {
                        f.expand(options, d, now, false);
                    }
                }
                Motion::Expanded => {
                    let over_window = belongs(hit, hwnd) || read_rect(hwnd).is_some_and(|r| r.contains(point.x, point.y));
                    f.visited |= over_window || over_bubble;
                    let idle = unsafe { IsWindowEnabled(hwnd).as_bool() } && !over_strip && !active && !down && self.drag.is_none() && !over_bubble && !over_window && !guarded(hwnd, front);
                    if f.dwell.elapsed(options.retract && f.visited && !f.pinned && !yielded && idle, options.retract_delay, now) {
                        f.tuck(options, d, now, true);
                    }
                }
                Motion::Sliding { .. } => {}
            }
        }
    }

    fn frames(&mut self) {
        let Some(options) = &self.options else { return };
        let now = Instant::now();
        let hit = unsafe { WindowFromPoint(cursor()) };
        let foreground = unsafe { GetForegroundWindow() };
        for f in self.floats.iter_mut().filter(|f| f.owned()) {
            if let Motion::Sliding { from, retract: true, interruptible: true, .. } = f.motion
                && (belongs(foreground, f.hwnd()) || belongs(hit, f.hwnd()) || guarded(f.hwnd(), foreground))
            {
                // A click, a drag, or a keyboard/menu interaction during the slide takes precedence.
                let current = read_rect(f.hwnd()).unwrap_or(from);
                f.motion = Motion::Sliding { from: current, to: from, start: now, retract: false, interruptible: false };
                continue;
            }
            if let Some(b) = &mut f.bubble { b.frame(now); }
            f.animate(options, now);
        }
    }

    fn timers(&mut self) {
        let tick = !self.floats.is_empty();
        let frame = self.floats.iter().any(|f| f.bubble.as_ref().is_some_and(|b| b.animating()) || matches!(f.motion, Motion::Sliding { .. }));
        for (want, armed, id, interval) in [(tick, &mut self.tick_armed, TICK, 60), (frame, &mut self.frame_armed, FRAME, 16)] {
            if want != *armed {
                unsafe {
                    if want {
                        *armed = SetTimer(Some(self.host), id, interval, None) != 0;
                    } else {
                        let _ = KillTimer(Some(self.host), id);
                        *armed = false;
                    }
                }
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.restore_all();
        unsafe { let _ = UnregisterHotKey(Some(self.host), HOTKEY); }
    }
}

fn opposite(edge: Edge) -> Edge {
    match edge {
        Edge::Left => Edge::Right,
        Edge::Right => Edge::Left,
    }
}

fn cursor() -> POINT {
    let mut p = POINT::default();
    unsafe { let _ = GetCursorPos(&mut p); }
    p
}

thread_local! { static EVENT_HOST: std::cell::Cell<isize> = const { std::cell::Cell::new(0) }; }

unsafe extern "system" fn move_event(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    EVENT_HOST.with(|host| post(h(host.get()), MOVED, 0, hwnd.0 as isize));
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // The worker handles its messages outside the window procedure, including messages that change other windows.
    // The popup menu runs a nested message loop. A command must also wake the worker from there.
    if msg == WAKE {
        unsafe { let _ = EndMenu(); }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn run(ready: &AtomicIsize, rx: mpsc::Receiver<Command>, options: Options, labels: Labels) {
    let _dpi = super::system::aware_thread();
    let Ok(instance) = (unsafe { GetModuleHandleW(None) }) else { return };
    let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance.into(), lpszClassName: HOST, ..Default::default() };
    unsafe { RegisterClassW(&class); }
    let Ok(host) = (unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, HOST, w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance.into()), None) })
        else { return };
    EVENT_HOST.with(|cell| cell.set(host.0 as isize));
    let hook = unsafe { SetWinEventHook(EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND, None, Some(move_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) };
    let mut worker = Worker {
        host, options: None, labels, floats: Vec::new(), sizes: Default::default(), displays: Vec::new(), refreshed: Instant::now(), drag: None,
        tick_armed: false, frame_armed: false,
    };
    worker.configure(Some(options));
    ready.store(host.0 as isize, Ordering::Release);
    let mut msg = MSG::default();
    'run: loop {
        while let Ok(command) = rx.try_recv() {
            match command {
                Command::Configure(options) => worker.configure(options),
                Command::Open(window) => worker.open(window, false),
                Command::Stop => break 'run,
            }
        }
        worker.timers();
        if unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 <= 0 {
            break;
        }
        if msg.hwnd == host {
            match msg.message {
                WAKE => continue,
                strip::INPUT => worker.strip_input(h(msg.wParam.0 as isize), msg.lParam.0),
                MOVED => worker.moved(msg.lParam.0),
                WM_HOTKEY => worker.keyboard(),
                WM_TIMER if msg.wParam.0 == TICK => worker.tick(),
                WM_TIMER if msg.wParam.0 == FRAME => worker.frames(),
                WM_DISPLAYCHANGE | WM_SETTINGCHANGE => worker.refresh(),
                bubble::PRESS | bubble::RELEASE | bubble::EXPAND | bubble::MENU | bubble::CANCEL => worker.button(h(msg.wParam.0 as isize), msg.message),
                _ => {}
            }
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    ready.store(0, Ordering::Release);
    drop(worker);
    unsafe {
        let _ = UnhookWinEvent(hook);
        let _ = DestroyWindow(host);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_frames_are_allowed_but_tool_windows_are_not() {
        assert!(application_style(0));
        assert!(application_style(WS_EX_APPWINDOW.0));
        assert!(!application_style(WS_EX_TOOLWINDOW.0));
        assert!(application_style(WS_EX_TOOLWINDOW.0 | WS_EX_APPWINDOW.0));
    }

    #[test]
    fn shortcut_accepts_the_shipped_default_and_legacy_syntax() {
        let parsed = parse_shortcut("Ctrl+Alt+F").unwrap();
        assert_eq!(parsed.1, 0x46);
        assert_eq!(Some(parsed), parse_shortcut("ctrl-alt-f"));
        assert!(parse_shortcut("F").is_none());
    }

    #[test]
    fn original_maximized_placement_survives_and_is_relocated_if_its_monitor_is_gone() {
        let original_screen = MonitorInfo {
            handle: 1, rect: Rect::new(-1920, 0, 0, 1080), work: Rect::new(-1920, 40, 0, 1080), dpi: 96,
        };
        let original = Original {
            placement: WINDOWPLACEMENT {
                showCmd: SW_MAXIMIZE.0 as u32, rcNormalPosition: native_rect(Rect::new(-1720, 120, -800, 660)),
                ..Default::default()
            },
            monitor: original_screen, topmost: false, workspace: true,
        };
        assert_eq!(screen_rect(original.placement_on(&[original_screen]).rcNormalPosition), screen_rect(original.placement.rcNormalPosition));
        let remaining = MonitorInfo {
            handle: 2, rect: Rect::new(0, 0, 1440, 900), work: Rect::new(0, 0, 1440, 860), dpi: 120,
        };
        let restored = original.placement_on(&[remaining]);
        assert_eq!(restored.showCmd, SW_MAXIMIZE.0 as u32);
        assert!(remaining.work.covers(&screen_rect(restored.rcNormalPosition)));
    }
}
