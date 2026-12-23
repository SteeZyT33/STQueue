//! Small Win32 host for exactly the same Ratatui buffer as stq.exe.
//! All GDI objects and message processing stay on the creating thread.
use crate::ui::{Headline, Ui};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier},
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    io,
    ptr::{null, null_mut},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::*, Input::KeyboardAndMouse::*, Shell::SetCurrentProcessExplicitAppUserModelID,
            WindowsAndMessaging::*,
        },
    },
};

thread_local! {
    static KEYS:RefCell<VecDeque<Event>>=const{RefCell::new(VecDeque::new())};
    static FRAME:RefCell<Option<Buffer>>=const{RefCell::new(None)};
    static HEADLINE:RefCell<Option<Headline>>=const{RefCell::new(None)};
    static SIZE:Cell<(i32,i32)>=const{Cell::new((9,20))};
    static ZOOM:Cell<i32>=const{Cell::new(0)};
    static TEXT_INPUT:Cell<bool>=const{Cell::new(false)};
}
fn send(e: Event) {
    KEYS.with_borrow_mut(|q| q.push_back(e))
}
fn changed() {
    send(Event::Resize(0, 0))
}
fn color(c: Color) -> u32 {
    match c {
        Color::Rgb(r, g, b) => r as u32 | ((g as u32) << 8) | ((b as u32) << 16),
        _ => 0,
    }
}
const PAD: i32 = 9;
unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let target = BeginPaint(hwnd, &mut ps);
    let mut rect = RECT::default();
    GetClientRect(hwnd, &mut rect);
    if rect.right > 0 && rect.bottom > 0 && !target.is_null() {
        let dc = CreateCompatibleDC(target);
        let bmp = CreateCompatibleBitmap(target, rect.right, rect.bottom);
        let old_bmp = SelectObject(dc, bmp);
        render(dc, rect);
        BitBlt(target, 0, 0, rect.right, rect.bottom, dc, 0, 0, SRCCOPY);
        SelectObject(dc, old_bmp);
        DeleteObject(bmp);
        DeleteDC(dc);
    }
    EndPaint(hwnd, &ps);
}
unsafe fn render(dc: HDC, rect: RECT) {
    let brush = GetStockObject(DC_BRUSH);
    SetDCBrushColor(dc, 0);
    FillRect(dc, &rect, brush);
    let (cw, ch) = SIZE.get();
    let font = |height: i32, weight| {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            49,
            w!("Consolas"),
        )
    };
    let fonts = [font(ch - 4, 400), font(ch - 4, 700), font(2 * ch - 6, 700)];
    let old_font = SelectObject(dc, fonts[0]);
    SetBkMode(dc, TRANSPARENT as i32);
    FRAME.with_borrow(|frame| {
        let Some(frame) = frame else { return };
        let width = frame.area.width;
        for y in 0..frame.area.height {
            let top = PAD + i32::from(y) * ch;
            let mut x = 0;
            while x < width {
                let cell = &frame[(x, y)];
                let start = x;
                let bold = cell.modifier.contains(Modifier::BOLD);
                let mut run = String::new();
                // Meters and rules are drawn as shapes. Font glyphs leave gaps between cells.
                let shape = |s: &str| matches!(s, "▰" | "▱" | "─" | "│");
                let bar = shape(cell.symbol());
                while x < width {
                    let cur = &frame[(x, y)];
                    if cur.fg != cell.fg
                        || cur.bg != cell.bg
                        || cur.modifier != cell.modifier
                        || (bar && cur.symbol() != cell.symbol())
                        || (!bar && shape(cur.symbol()))
                    {
                        break;
                    }
                    // Consolas covers the horizontal arrow but lacks the diagonal link glyph.
                    run.push_str(if cur.symbol() == "↗" {
                        "→"
                    } else {
                        cur.symbol()
                    });
                    x += 1;
                }
                let left = PAD + i32::from(start) * cw;
                let mut area = RECT {
                    left,
                    top,
                    right: PAD + i32::from(x) * cw,
                    bottom: top + ch,
                };
                SetDCBrushColor(dc, color(cell.bg));
                FillRect(dc, &area, brush);
                if bar {
                    SetDCBrushColor(dc, color(cell.fg));
                    let middle = top + ch / 2;
                    match cell.symbol() {
                        "─" => {
                            (area.top, area.bottom) = (middle, middle + 1);
                            FillRect(dc, &area, brush);
                        }
                        "│" => {
                            area.left += cw / 2;
                            area.right = area.left + 1;
                            FillRect(dc, &area, brush);
                        }
                        // One block per cell, like the meters in the web app.
                        _ => {
                            (area.top, area.bottom) = (middle - ch / 4, middle + ch / 4);
                            for i in 0..i32::from(x - start) {
                                area.left = left + i * cw;
                                area.right = area.left + cw - (cw / 5).max(1);
                                FillRect(dc, &area, brush);
                            }
                        }
                    }
                } else if !run.trim().is_empty() {
                    SelectObject(dc, fonts[bold as usize]);
                    SetTextColor(dc, color(cell.fg));
                    let chars: Vec<u16> = run.encode_utf16().collect();
                    let advance = vec![cw; chars.len()];
                    ExtTextOutW(
                        dc,
                        left,
                        top + 1,
                        ETO_CLIPPED,
                        &area,
                        chars.as_ptr(),
                        chars.len() as u32,
                        advance.as_ptr(),
                    );
                }
            }
        }
    });
    HEADLINE.with_borrow(|headline| {
        let Some(h) = headline else { return };
        SelectObject(dc, fonts[2]);
        SetTextColor(dc, color(h.color));
        let chars: Vec<u16> = h.text.encode_utf16().collect();
        let advance = vec![2 * cw; chars.len()];
        let top = PAD + h.row as i32 * ch;
        let area = RECT {
            left: PAD,
            top,
            right: rect.right,
            bottom: top + 2 * ch,
        };
        ExtTextOutW(
            dc,
            PAD + cw,
            top,
            ETO_CLIPPED,
            &area,
            chars.as_ptr(),
            chars.len() as u32,
            advance.as_ptr(),
        );
    });
    SelectObject(dc, old_font);
    for f in fonts {
        DeleteObject(f);
    }
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return 1,
        WM_DESTROY => PostQuitMessage(0),
        WM_SIZE => changed(),
        WM_DPICHANGED => {
            let r = &*(lp as *const RECT);
            SetWindowPos(
                hwnd,
                null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            changed();
        }
        WM_LBUTTONDOWN | WM_MOUSEWHEEL => {
            let (cw, ch) = SIZE.get();
            let kind = if msg == WM_LBUTTONDOWN {
                MouseEventKind::Down(MouseButton::Left)
            } else if ((wp >> 16) as i16) > 0 {
                MouseEventKind::ScrollUp
            } else {
                MouseEventKind::ScrollDown
            };
            let x = (lp as i16 as i32 - PAD).max(0) / cw;
            let y = ((lp >> 16) as i16 as i32 - PAD).max(0) / ch;
            send(Event::Mouse(MouseEvent {
                kind,
                column: x as u16,
                row: y as u16,
                modifiers: KeyModifiers::NONE,
            }));
        }
        WM_CHAR if TEXT_INPUT.get() => {
            if let Some(c) = char::from_u32(wp as u32).filter(|c| !c.is_control()) {
                send(Event::Key(KeyEvent::new(
                    KeyCode::Char(c),
                    KeyModifiers::NONE,
                )));
            }
        }
        WM_KEYDOWN => {
            let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
            let shift = GetKeyState(VK_SHIFT as i32) < 0;
            let key = wp as u16;
            if ctrl
                && matches!(
                    key,
                    VK_OEM_PLUS | VK_ADD | VK_OEM_MINUS | VK_SUBTRACT | 0x30
                )
            {
                ZOOM.set(match key {
                    0x30 => 0,
                    VK_ADD | VK_OEM_PLUS => (ZOOM.get() + 1).min(8),
                    _ => (ZOOM.get() - 1).max(-4),
                });
                changed();
                return 0;
            }
            let key = match key {
                VK_F2 => KeyCode::F(2),
                VK_F3 => KeyCode::F(3),
                VK_BACK => KeyCode::Backspace,
                VK_ESCAPE => KeyCode::Esc,
                VK_RETURN => KeyCode::Enter,
                VK_DOWN => KeyCode::Down,
                VK_UP => KeyCode::Up,
                VK_TAB if shift => KeyCode::BackTab,
                VK_TAB => KeyCode::Tab,
                VK_RIGHT => KeyCode::Right,
                VK_LEFT => KeyCode::Left,
                VK_HOME => KeyCode::Home,
                VK_END => KeyCode::End,
                VK_NEXT => KeyCode::PageDown,
                VK_PRIOR => KeyCode::PageUp,
                VK_OEM_2 | VK_F1 if !TEXT_INPUT.get() => KeyCode::Char('?'),
                VK_ADD | VK_OEM_PLUS if !TEXT_INPUT.get() => KeyCode::Char('+'),
                _ if TEXT_INPUT.get() && !ctrl => return 0,
                0x41..=0x5a | 0x30..=0x39 => KeyCode::Char((wp as u8 as char).to_ascii_lowercase()),
                _ => return 0,
            };
            send(Event::Key(KeyEvent::new(
                key,
                if ctrl {
                    KeyModifiers::CONTROL
                } else {
                    KeyModifiers::NONE
                },
            )));
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}
pub struct Window(HWND);
impl Window {
    pub fn new() -> io::Result<Self> {
        // All strings are static UTF-16, and the icons are shared module resources.
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            SetCurrentProcessExplicitAppUserModelID(w!("STaylorLabs.STQueue"));
            let module = GetModuleHandleW(null());
            let icon = |s| LoadImageW(module, 101usize as *const u16, IMAGE_ICON, s, s, LR_SHARED);
            let class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc),
                hInstance: module,
                hIcon: icon(32),
                hIconSm: icon(16),
                lpszClassName: w!("STQueueWindow"),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                ..Default::default()
            };
            if class.hIcon.is_null() || class.hIconSm.is_null() || RegisterClassExW(&class) == 0 {
                return Err(io::Error::last_os_error());
            }
            let dpi = GetDpiForSystem() as i32;
            let width = (1490 * dpi / 96).min(GetSystemMetrics(SM_CXSCREEN) - 50);
            let height = (820 * dpi / 96).min(GetSystemMetrics(SM_CYSCREEN) - 90);
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                class.lpszClassName,
                w!("STQueue   /   CI monitor"),
                WS_OVERLAPPEDWINDOW,
                (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
                (GetSystemMetrics(SM_CYSCREEN) - height) / 2 - 16,
                width,
                height,
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            let dark: i32 = 1;
            DwmSetWindowAttribute(hwnd, 20, (&dark as *const i32).cast(), 4);
            ShowWindow(hwnd, SW_SHOW);
            Ok(Self(hwnd))
        }
    }
    pub fn draw(&mut self, ui: &mut Ui) {
        TEXT_INPUT.set(ui.palette.is_some());
        unsafe {
            if IsIconic(self.0) != 0 {
                return;
            }
            let mut r = RECT::default();
            GetClientRect(self.0, &mut r);
            let dpi = GetDpiForWindow(self.0).max(96) as i32;
            let ch = ((20 + ZOOM.get() * 2) * dpi / 96).max(13);
            let cw = (ch * 45 + 50) / 100;
            SIZE.set((cw, ch));
            let w = ((r.right - 2 * PAD) / cw).clamp(1, 1000) as u16;
            let h = ((r.bottom - 2 * PAD) / ch).clamp(1, 500) as u16;
            let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
            ui.large = true;
            ui.render(&mut buf);
            FRAME.with_borrow_mut(|f| *f = Some(buf));
            HEADLINE.with_borrow_mut(|h| *h = ui.headline.take());
            InvalidateRect(self.0, null(), 0);
        }
    }
    pub fn next(&self) -> Option<Event> {
        unsafe {
            if KEYS.with_borrow(|q| q.is_empty()) {
                MsgWaitForMultipleObjectsEx(0, null(), 150, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
            let mut m = MSG::default();
            while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if m.message == WM_QUIT {
                    return Some(Event::Key(KeyEvent::new(
                        KeyCode::Char('c'),
                        KeyModifiers::CONTROL,
                    )));
                }
                if TEXT_INPUT.get() {
                    TranslateMessage(&m);
                }
                DispatchMessageW(&m);
            }
        }
        KEYS.with_borrow_mut(|q| q.pop_front())
    }
}
#[cfg(test)]
#[test]
fn desktop_renderer_draws_to_a_memory_surface() {
    // No window or message loop is needed to exercise the actual desktop painter.
    // STQ_TEST_BOARD can name a saved board snapshot to draw instead of the fixture.
    let board = std::env::var_os("STQ_TEST_BOARD").map_or_else(crate::tests::problem_board, |p| {
        serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
    });
    let mut ui = Ui {
        tab: crate::ui::BOARD,
        web_active: true,
        large: true,
        ..Ui::default()
    };
    ui.receive(board);
    ui.host.sample();
    let mut buf = Buffer::empty(Rect::new(0, 0, 161, 38));
    ui.render(&mut buf);
    assert!(ui.headline.is_some());
    FRAME.with_borrow_mut(|f| *f = Some(buf));
    HEADLINE.with_borrow_mut(|h| *h = ui.headline.take());
    let (width, height) = (1467, 778);
    let rect = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        let mut pixels = null_mut();
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: 40,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
        assert!(!bmp.is_null() && !pixels.is_null());
        let old = SelectObject(dc, bmp);
        render(dc, rect);
        GdiFlush();
        let data = std::slice::from_raw_parts(pixels.cast::<u8>(), (width * height * 4) as usize);
        assert!(data
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[..3] == [36, 178, 255]));
        if std::env::var_os("STQ_TEST_RENDER").is_some() {
            let mut file = b"BM".to_vec();
            for word in [
                data.len() as i32 + 54,
                0,
                54,
                40,
                width,
                -height,
                0x200001,
                0,
                data.len() as i32,
                0,
                0,
                0,
                0,
            ] {
                file.extend(word.to_le_bytes());
            }
            file.extend(data);
            std::fs::write("target/stqueue-layout.bmp", file).unwrap();
        }
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(self.0) != 0 {
                DestroyWindow(self.0);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn windows_mouse_presses_open_the_runner_attempt() {
    let mut ui = Ui::default();
    ui.receive(crate::tests::board());
    let area = Rect::new(0, 0, 142, 34);
    ui.render(&mut Buffer::empty(area));
    // Default Win32 window class delivers two presses, in pixel coordinates.
    let (cw, ch) = SIZE.get();
    let point = ((PAD + 8 * ch) << 16) | (PAD + 5 * cw);
    for _ in 0..2 {
        unsafe {
            proc(null_mut(), WM_LBUTTONDOWN, 0, point as LPARAM);
        }
        let Some(Event::Mouse(m)) = KEYS.with_borrow_mut(|q| q.pop_front()) else {
            panic!("missing mouse event")
        };
        assert_eq!(m.kind, MouseEventKind::Down(MouseButton::Left));
        ui.click(m.column as usize, m.row as usize);
    }
    let mut buf = Buffer::empty(area);
    ui.render(&mut buf);
    let first: String = (0..area.width).map(|x| buf[(x, 0)].symbol()).collect();
    assert!(first.contains("RUN DETAILS") && first.contains("42"));
    assert!(ui.detail_key(KeyCode::Esc));
}

pub(crate) fn paste_line() -> Option<String> {
    use windows_sys::Win32::System::{
        DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    };
    // Read plain text only, in response to an explicit Ctrl+V. Never simulate Enter.
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        let h = GetClipboardData(13);
        let mut result = None;
        if !h.is_null() {
            let p = GlobalLock(h) as *const u16;
            if !p.is_null() {
                let buf = std::slice::from_raw_parts(p, (GlobalSize(h) / 2).min(1026));
                if let Some(n) = buf.iter().position(|c| *c == 0) {
                    result = String::from_utf16(&buf[..n]).ok()
                }
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        result
    }
}
