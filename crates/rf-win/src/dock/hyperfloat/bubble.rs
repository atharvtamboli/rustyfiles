//! A real Windows button for each edge handle, with an icon and a native context menu. The window region also
//! clips input, including on the neighboring display when two monitors touch on this edge.

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateRectRgn, CreateSolidBrush, DeleteObject, EndPaint, FillRect,
    HDC, InvalidateRect, PAINTSTRUCT, SetWindowRgn,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::{Edge, Labels, Rect, h, post};

pub(super) const PRESS: u32 = WM_APP + 3;
pub(super) const RELEASE: u32 = WM_APP + 4;
pub(super) const EXPAND: u32 = WM_APP + 5;
pub(super) const MENU: u32 = WM_APP + 6;
pub(super) const CANCEL: u32 = WM_APP + 7;
const SUBCLASS: usize = 1;

pub(super) struct Bubble {
    pub hwnd: HWND,
    pub rect: Rect,
    pub edge: Edge,
    icon: HICON,
    visible: bool,
    progress: f64,
    top: i32,
    travel: Option<(std::time::Instant, i32)>,
    transition: Option<(std::time::Instant, f64, f64)>,
}

impl Bubble {
    pub fn open(host: HWND, source: isize, label: &str, rect: Rect, edge: Edge) -> Option<Self> {
        let title: Vec<u16> = label.encode_utf16().chain([0]).collect();
        let instance = unsafe { GetModuleHandleW(None).ok()? };
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("BUTTON"),
                PCWSTR(title.as_ptr()), WS_POPUP | WINDOW_STYLE(BS_ICON as u32), rect.left, rect.top, rect.width(), rect.height(),
                None, None, Some(instance.into()), None).ok()?
        };
        let icon = super::super::icons::borrowed_window_icon(source)
            .and_then(|icon| unsafe { CopyIcon(icon).ok() })
            .or_else(|| unsafe { LoadIconW(None, IDI_APPLICATION).ok().and_then(|i| CopyIcon(i).ok()) })
            .unwrap_or_default();
        let mut bubble = Self { hwnd, rect, edge, icon, visible: false, top: rect.top, travel: None, progress: 0.0, transition: None };
        // BUTTON retains its normal accessible role/name and sends BM_CLICK when invoked by assistive tools.
        if !unsafe { SetWindowSubclass(hwnd, Some(proc), SUBCLASS, host.0 as usize).as_bool() } {
            return None;
        }
        unsafe { let _ = SendMessageW(hwnd, BM_SETIMAGE, Some(WPARAM(IMAGE_ICON.0 as usize)), Some(LPARAM(icon.0 as isize))); }
        if !bubble.move_to(rect, edge) {
            return None;
        }
        // The worker shows the icon only when there is no visible control strip.
        Some(bubble)
    }

    pub fn move_to(&mut self, rect: Rect, edge: Edge) -> bool {
        self.top = rect.top;
        self.travel = None;
        self.rect = rect;
        self.edge = edge;
        self.render()
    }

    pub fn reorder(&mut self, pos: Rect, instant: bool) {
        if instant || !self.visible || self.rect.width() != pos.width() {
            self.move_to(pos, self.edge);
        } else {
            self.travel = Some((std::time::Instant::now(), self.top));
            self.rect = pos;
        }
    }

    pub fn animating(&self) -> bool { self.transition.is_some() || self.travel.is_some() }

    pub fn reveal(&mut self, hovered: bool, instant: bool, now: std::time::Instant) {
        let goal = if hovered { 1.0 } else { 0.0 };
        if instant {
            self.transition = None;
            if self.progress != goal {
                self.progress = goal;
                self.render();
            }
        } else if self.transition.map_or(self.progress, |(_, _, end)| end) != goal {
            self.transition = Some((now, self.progress, goal));
        }
    }

    pub fn frame(&mut self, now: std::time::Instant) {
        if let Some((start, from)) = self.travel {
            let t = (now.saturating_duration_since(start).as_secs_f64() / 0.21).min(1.0);
            self.top = from + (f64::from(self.rect.top - from) * (1.0 - (1.0 - t).powi(3))).round() as i32;
            if t >= 1.0 { self.travel = None; }
            if self.transition.is_none() { self.render(); }
        }
        if let Some((start, from, to)) = self.transition {
            let t = (now.saturating_duration_since(start).as_secs_f64() / 0.13).min(1.0);
            self.progress = from + (to - from) * t * t * (3.0 - 2.0 * t);
            if t >= 1.0 { self.transition = None; self.progress = to; }
            self.render();
        }
    }

    fn render(&self) -> bool {
        let d = self.rect.width();
        let offset = (f64::from(d / 2) * self.progress).round() as i32;
        let (left, right, x) = match self.edge {
            Edge::Left => (d / 2 - offset, d, self.rect.left + offset),
            Edge::Right => (0, d / 2 + offset, self.rect.left - offset),
        };
        unsafe {
            let clip = CreateRectRgn(left, 0, right, d);
            if SetWindowRgn(self.hwnd, Some(clip), true) == 0 {
                let _ = DeleteObject(clip.into());
                return false;
            }
            let alpha = (217.0 + 38.0 * self.progress).round() as u8;
            if SetLayeredWindowAttributes(self.hwnd, COLORREF(0x010201), alpha, LWA_COLORKEY | LWA_ALPHA).is_err()
                || SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, self.top, d, d, SWP_NOACTIVATE).is_err()
            { return false; }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        true
    }

    pub fn show(&mut self, visible: bool) {
        if self.visible != visible {
            unsafe { let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE }); }
            self.visible = visible;
        }
    }

    pub fn menu(&self, labels: &Labels, collapsed: bool, pinned: bool, anchor: Option<HWND>) -> i32 {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return 0 };
            let rows = [(1, if collapsed { labels.expand } else { labels.tuck }),
                (2, if pinned { labels.unpin } else { labels.pin }), (3, labels.opposite), (4, labels.restore)];
            for (id, label) in rows {
                let text: Vec<u16> = label.encode_utf16().chain([0]).collect();
                let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(text.as_ptr()));
            }
            let mut point = POINT::default();
            let _ = GetCursorPos(&mut point);
            let anchor = anchor.unwrap_or(self.hwnd);
            let _ = SetForegroundWindow(anchor);
            crate::menu_theme::apply();
            let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, Some(0), anchor, None).0;
            let _ = DestroyMenu(menu);
            id
        }
    }
}

impl Drop for Bubble {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            if !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, host: usize) -> LRESULT {
    let notify = |msg| post(h(host as isize), msg, hwnd.0 as usize, 0);
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            unsafe { SetCapture(hwnd); }
            notify(PRESS);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            notify(RELEASE);
            unsafe { let _ = ReleaseCapture(); }
            LRESULT(0)
        }
        BM_CLICK => {
            notify(EXPAND);
            LRESULT(0)
        }
        WM_RBUTTONUP | WM_CONTEXTMENU => {
            notify(MENU);
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            notify(CANCEL);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            unsafe {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                draw(hwnd, dc);
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_PRINTCLIENT => {
            draw(hwnd, HDC(w.0 as *mut _));
            LRESULT(0)
        }
        _ => unsafe { DefSubclassProc(hwnd, msg, w, l) },
    }
}

fn draw(hwnd: HWND, dc: HDC) {
    unsafe {
        let mut rect = RECT::default();
        if GetClientRect(hwnd, &mut rect).is_ok() {
            let d = rect.right;
            let brush = CreateSolidBrush(COLORREF(0x010201));
            FillRect(dc, &rect, brush);
            let _ = DeleteObject(brush.into());
            let icon = SendMessageW(hwnd, BM_GETIMAGE, Some(WPARAM(IMAGE_ICON.0 as usize)), None);
            let _ = DrawIconEx(dc, 0, 0, HICON(icon.0 as *mut _), d, d, 0, None, DI_NORMAL);
        }
    }
}
