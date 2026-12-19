//! Keep the strip outside the client and caption. Chromium and other custom frames
//! can put tabs, navigation or unsaved-document controls in either region.
use super::{Rect, device_px, h, post, read_rect};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

pub(super) const INPUT: u32 = WM_APP + 8;
pub(super) const CLOSE: isize = 1;
pub(super) const TUCK: isize = 2;
pub(super) const RESTORE: isize = 3;
pub(super) const START: isize = 4;
pub(super) const MOVE: isize = 5;
pub(super) const END: isize = 6;
pub(super) const CANCEL: isize = 7;
pub(super) const LIGHTER: isize = 8;
pub(super) const DARKER: isize = 9;
pub(super) const MENU: isize = 10;

pub(super) struct Strip {
    pub hwnd: HWND,
    rect: Option<Rect>,
    hover: isize,
    controls: [&'static str; 3],
}

impl Strip {
    pub fn open(host: HWND, controls: [&'static str; 3]) -> Option<Self> {
        unsafe {
            let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                w!("BUTTON"), w!("HyperFloat"), WS_POPUP, 0, 0, 0, 0, None, None, None, None).ok()?;
            let strip = Self { hwnd, controls, rect: None, hover: 0 };
            if !SetWindowSubclass(hwnd, Some(proc), 1, host.0 as usize).as_bool() { return None; }
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 242, LWA_ALPHA).ok()?;
            Some(strip)
        }
    }

    pub fn visible(&self) -> bool { self.rect.is_some() }

    pub fn sync(&mut self, target: Option<Rect>, work: Rect, dpi: u32) {
        let height = device_px(26, dpi);
        let next = target.filter(|r| r.top - height >= work.top && r.width() >= 5 * height)
            .map(|r| Rect::from_xywh(r.left, r.top - height, r.width(), height));
        unsafe {
            if next != self.rect {
                if let Some(r) = next {
                    let region = CreateRoundRectRgn(0, 0, r.width() + 1, 2 * height, height, height);
                    if SetWindowRgn(self.hwnd, Some(region), true) == 0 { let _ = DeleteObject(region.into()); }
                    let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), r.left, r.top, r.width(), height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                } else {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.rect = next;
            }
            let hot = hit(self.hwnd);
            if hot != self.hover {
                self.hover = hot;
                let hint = self.controls.get(hot.wrapping_sub(1) as usize).copied().unwrap_or("HyperFloat");
                let text: Vec<_> = hint.encode_utf16().chain([0]).collect();
                let _ = SetWindowTextW(self.hwnd, windows::core::PCWSTR(text.as_ptr()));
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }
}

impl Drop for Strip {
    fn drop(&mut self) { unsafe { let _ = DestroyWindow(self.hwnd); } }
}

fn hit(hwnd: HWND) -> isize {
    let Some(r) = read_rect(hwnd) else { return 0 };
    let p = super::cursor();
    if !r.contains(p.x, p.y) { return 0; }
    let unit = r.height().max(1);
    let slot = ((p.x - r.left - unit / 4).max(0) * 26) / (18 * unit);
    (1 + slot).min(4) as isize
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, host: usize) -> LRESULT {
    let send = |code| post(h(host as isize), INPUT, hwnd.0 as usize, code);
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, hit(hwnd));
                SetCapture(hwnd);
                if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == START { send(START); }
            }
        }
        WM_LBUTTONDBLCLK if hit(hwnd) == START => send(RESTORE),
        WM_MOUSEMOVE => unsafe {
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == START { send(MOVE); }
        },
        WM_LBUTTONUP => unsafe {
            let pressed = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if pressed == START { send(END); }
            else if pressed != 0 && hit(hwnd) == pressed { send(pressed); }
            let _ = ReleaseCapture();
        },
        WM_CAPTURECHANGED => unsafe {
            if SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) == START { send(CANCEL); }
        },
        WM_RBUTTONUP | WM_CONTEXTMENU => send(MENU),
        WM_MOUSEWHEEL if wp.0 & 8 != 0 => send(if (wp.0 >> 16) as i16 > 0 { LIGHTER } else { DARKER }),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            let px = |n: i32| n * r.bottom / 26;
            let fill = |x, y, width, height, radius, color| {
                let region = CreateRoundRectRgn(x, y, x + width + 1, y + height + 1, radius, radius);
                let brush = CreateSolidBrush(COLORREF(color));
                let _ = FillRgn(dc, region, brush);
                let _ = DeleteObject(brush.into());
                let _ = DeleteObject(region.into());
            };
            fill(0, 0, r.right, r.bottom, 0, 0x28221c);
            let hot = hit(hwnd);
            for (i, color) in [0x575fff, 0x2ebcfe, 0x40c828].into_iter().enumerate() {
                let x = px(15 + 18 * i as i32);
                let y = px(13);
                fill(x - px(5), y - px(5), px(10), px(10), px(10), color);
                if hot == i as isize + 1 {
                    for j in -px(3)..=px(3) {
                        let dy = if i == 0 { j } else { 0 };
                        fill(x + j, y + dy, 1, 1, 0, 0x202020);
                        if i != 1 { fill(x - dy, y + j, 1, 1, 0, 0x202020); }
                    }
                }
            }
            if (CLOSE..=RESTORE).contains(&hot) {
                let mut name = [0u16; 128];
                let len = GetWindowTextW(hwnd, &mut name).max(0) as usize;
                let mut tip = RECT { left: px(72), right: r.right - px(8), ..r };
                let _ = SetBkMode(dc, TRANSPARENT);
                let _ = SetTextColor(dc, COLORREF(0xf1efec));
                DrawTextW(dc, &mut name[..len], &mut tip, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
            } else {
                fill(r.right / 2 - px(20), px(11), px(40), px(4), px(4), if hot == START { 0xe8e8e8 } else { 0x918b85 });
            }
            let _ = EndPaint(hwnd, &ps);
        },
        _ => return unsafe { DefSubclassProc(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}
