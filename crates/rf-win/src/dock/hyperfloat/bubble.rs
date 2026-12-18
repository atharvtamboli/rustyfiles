//! A real Windows button for each edge handle, with an icon and a native context menu. The window region also
//! clips input, including on the neighboring display when two monitors touch on this edge.

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CombineRgn, CreateEllipticRgn, CreateRectRgn, CreateSolidBrush, DeleteObject, EndPaint, FillRect,
    HDC, InvalidateRect, PAINTSTRUCT, RGN_AND, SetWindowRgn,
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
}

impl Bubble {
    pub fn open(host: HWND, source: isize, label: &str, rect: Rect, edge: Edge) -> Option<Self> {
        let title: Vec<u16> = label.encode_utf16().chain([0]).collect();
        let instance = unsafe { GetModuleHandleW(None).ok()? };
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("BUTTON"),
                PCWSTR(title.as_ptr()), WS_POPUP | WINDOW_STYLE(BS_ICON as u32), rect.left, rect.top, rect.width(), rect.height(),
                None, None, Some(instance.into()), None).ok()?
        };
        let icon = super::super::icons::borrowed_window_icon(source)
            .and_then(|icon| unsafe { CopyIcon(icon).ok() })
            .or_else(|| unsafe { LoadIconW(None, IDI_APPLICATION).ok().and_then(|i| CopyIcon(i).ok()) })
            .unwrap_or_default();
        let mut bubble = Self { hwnd, rect, edge, icon, visible: false };
        // BUTTON retains its normal accessible role/name and sends BM_CLICK when invoked by assistive tools.
        if !unsafe { SetWindowSubclass(hwnd, Some(proc), SUBCLASS, host.0 as usize).as_bool() } {
            return None;
        }
        unsafe { let _ = SendMessageW(hwnd, BM_SETIMAGE, Some(WPARAM(IMAGE_ICON.0 as usize)), Some(LPARAM(icon.0 as isize))); }
        if !bubble.move_to(rect, edge) {
            return None;
        }
        bubble.show(true);
        Some(bubble)
    }

    pub fn move_to(&mut self, rect: Rect, edge: Edge) -> bool {
        let d = rect.width();
        unsafe {
            let side = if edge == Edge::Left { 1 } else { -1 };
            if SetPropW(self.hwnd, w!("rustyfiles.HyperFloat.Edge"), Some(windows::Win32::Foundation::HANDLE(side as *mut _))).is_err() {
                return false;
            }
            let round = CreateEllipticRgn(0, 0, d, d);
            let (left, right) = if edge == Edge::Left { (d / 2, d) } else { (0, d / 2) };
            let half = CreateRectRgn(left, 0, right, d);
            let result = CombineRgn(Some(round), Some(round), Some(half), RGN_AND);
            let _ = DeleteObject(half.into());
            if result.0 == 0 || SetWindowRgn(self.hwnd, Some(round), true) == 0 {
                let _ = DeleteObject(round.into());
                return false;
            }
            if SetWindowPos(self.hwnd, Some(HWND_TOPMOST), rect.left, rect.top, d, d, SWP_NOACTIVATE).is_err() {
                return false;
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.rect = rect;
        self.edge = edge;
        true
    }

    pub fn show(&mut self, visible: bool) {
        if self.visible != visible {
            unsafe { let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE }); }
            self.visible = visible;
        }
    }

    pub fn menu(&self, labels: &Labels, collapsed: bool, pinned: bool) -> i32 {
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
            let _ = SetForegroundWindow(self.hwnd);
            crate::menu_theme::apply();
            let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, Some(0), self.hwnd, None).0;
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
            let dark = crate::accent::system_is_dark();
            let background = if dark { 0x302622 } else { 0xfcf1e8 };
            let brush = CreateSolidBrush(COLORREF(background));
            FillRect(dc, &rect, brush);
            let _ = DeleteObject(brush.into());
            let left = GetPropW(hwnd, w!("rustyfiles.HyperFloat.Edge")).0 as isize == 1;
            let s = (d * 2 / 5).max(1);
            let x = (if left { 3 * d / 4 } else { d / 4 }) - s / 2;
            let icon = SendMessageW(hwnd, BM_GETIMAGE, Some(WPARAM(IMAGE_ICON.0 as usize)), None);
            let _ = DrawIconEx(dc, x, (d - s) / 2, HICON(icon.0 as *mut _), s, s, 0, None, DI_NORMAL);
        }
    }
}
