use super::flags::{self, Flag};
use crate::wide;
use eframe::egui;
use std::{
    cell::{Cell, RefCell},
    collections::{hash_map::Entry, HashMap},
    io,
    mem::size_of,
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr::null,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, POINT, RECT},
    Graphics::Gdi::{
        ClientToScreen, CreateDIBSection, DeleteObject, GetMonitorInfoW, MonitorFromPoint,
        BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, MONITORINFO,
        MONITOR_DEFAULTTONEAREST,
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
        Threading::CreateMutexW,
    },
    UI::{HiDpi::GetDpiForWindow, Shell::*, WindowsAndMessaging::*},
};

#[derive(Clone, PartialEq)]
pub enum Choice {
    Profile(String),
    Automatic,
    Server(String),
}

struct SelectionMenu {
    anchor: RECT,
    items: Vec<(Choice, String)>,
    selected: Option<Choice>,
}

// A native popup owns its item strings, but only borrows its bitmaps.
struct MenuBitmap(HBITMAP);

impl MenuBitmap {
    fn new(flags: &[Flag], dpi: u32) -> io::Result<Self> {
        let scale = dpi.max(96) as usize;
        let width = 20 * scale / 96;
        let height = 15 * scale / 96;
        let gap = 2 * scale / 96;
        let strip = (width + gap) * flags.len() - gap;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: strip as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(
                std::ptr::null_mut(),
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if bitmap.is_null() {
                return Err(io::Error::last_os_error());
            }
            let pixels = std::slice::from_raw_parts_mut(bits.cast::<[u8; 4]>(), strip * height);
            pixels.fill([0; 4]);
            for (i, flag) in flags.iter().enumerate() {
                for y in 0..height {
                    for x in 0..width {
                        let [r, g, b, a] = flag.pixel(x, y, width, height);
                        let premul = |v| (v as u16 * a as u16 / 255) as u8;
                        pixels[y * strip + i * (width + gap) + x] =
                            [premul(b), premul(g), premul(r), a];
                    }
                }
            }
            Ok(Self(bitmap))
        }
    }
}

impl Drop for MenuBitmap {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.0);
        }
    }
}

impl SelectionMenu {
    fn track(&self, hwnd: HWND) -> io::Result<Option<Choice>> {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut bitmaps = HashMap::new();
            let dpi = GetDpiForWindow(hwnd);
            let result = (|| {
                for (index, (key, name)) in self.items.iter().enumerate() {
                    let mut countries = Vec::new();
                    let mut title = String::new();
                    let mut start = 0;
                    for (range, flag) in flags::in_text(name) {
                        countries.push(flag);
                        title.push_str(&name[start..range.start]);
                        start = range.end;
                    }
                    title.push_str(&name[start..]);
                    let label = title
                        .trim()
                        .replace('&', "&&")
                        .replace(char::is_control, " ");
                    let flags = if Some(key) == self.selected.as_ref() {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    };
                    let disabled = matches!(key, Choice::Automatic) && self.items.len() < 3;
                    let flags = flags | if disabled { MF_GRAYED } else { 0 };
                    if AppendMenuW(menu, MF_STRING | flags, index + 1, wide(label).as_ptr()) == 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if !countries.is_empty() {
                        let bitmap = match bitmaps.entry(countries) {
                            Entry::Occupied(entry) => entry.into_mut(),
                            Entry::Vacant(entry) => {
                                let bitmap = MenuBitmap::new(entry.key(), dpi)?;
                                entry.insert(bitmap)
                            }
                        };
                        let info = MENUITEMINFOW {
                            cbSize: size_of::<MENUITEMINFOW>() as u32,
                            fMask: MIIM_BITMAP,
                            hbmpItem: bitmap.0,
                            ..Default::default()
                        };
                        if SetMenuItemInfoW(menu, index as u32, 1, &info) == 0 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                }
                let params = TPMPARAMS {
                    cbSize: size_of::<TPMPARAMS>() as u32,
                    rcExclude: self.anchor,
                };
                SetForegroundWindow(hwnd);
                let id = TrackPopupMenuEx(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTALIGN | TPM_VERTICAL | TPM_WORKAREA,
                    self.anchor.right,
                    self.anchor.bottom,
                    hwnd,
                    &params,
                );
                PostMessageW(hwnd, WM_NULL, 0, 0);
                Ok(id
                    .checked_sub(1)
                    .and_then(|i| self.items.get(i as usize))
                    .map(|(key, _)| key.clone()))
            })();
            DestroyMenu(menu);
            result
        }
    }
}

pub enum Event {
    Select(Choice),
    MenuError(String),
    Open,
    Hide,
    Exit,
}
const SELECTION_MENU: u32 = WM_APP + 186;
const MESSAGE: u32 = WM_APP + 185;
fn reopen_message() -> u32 {
    unsafe { RegisterWindowMessageW(wide("V2DPI.Windows.OpenPanel").as_ptr()) }
}
pub fn singleton() -> Result<Option<OwnedHandle>, String> {
    unsafe {
        let handle = CreateMutexW(null(), 0, wide(r"Local\V2DPI.Windows.Desktop").as_ptr());
        if handle.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        let existing = GetLastError() == ERROR_ALREADY_EXISTS;
        let guard = OwnedHandle::from_raw_handle(handle);
        if existing {
            PostMessageW(HWND_BROADCAST, reopen_message(), 0, 0);
            return Ok(None);
        }
        Ok(Some(guard))
    }
}

pub struct Tray {
    pub hwnd: HWND,
    pub events: Receiver<Event>,
    // Owns the callback data until RemoveWindowSubclass in Drop.
    callback_state: Box<State>,
}
struct State {
    tx: Sender<Event>,
    ctx: egui::Context,
    created: u32,
    reopen: u32,
    hidden: Cell<Option<Instant>>,
    pending_menu: RefCell<Option<SelectionMenu>>,
    tracking_menu: Cell<bool>,
}
unsafe fn icon(hwnd: HWND, command: u32) -> bool {
    let mut light = 0u32;
    let mut bytes = 4;
    RegGetValueW(
        HKEY_CURRENT_USER,
        wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize").as_ptr(),
        wide("SystemUsesLightTheme").as_ptr(),
        RRF_RT_REG_DWORD,
        std::ptr::null_mut(),
        (&mut light as *mut u32).cast(),
        &mut bytes,
    );
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
        uCallbackMessage: MESSAGE,
        hIcon: LoadIconW(
            GetModuleHandleW(null()),
            if light != 0 { 103usize } else { 104usize } as *const u16,
        ),
        ..Default::default()
    };
    data.szTip[..6].copy_from_slice(&wide("V2DPI"));
    Shell_NotifyIconW(command, &data) != 0
}
unsafe extern "system" fn procedure(
    hwnd: HWND,
    msg: u32,
    w: usize,
    l: isize,
    _id: usize,
    data: usize,
) -> isize {
    let state = &*(data as *const State);
    let send = |event| {
        let _ = state.tx.send(event);
        state.ctx.request_repaint();
    };
    // TrackPopupMenuEx runs a nested message loop. Open it after egui finishes
    // the frame, so native callbacks can still poll the connection model.
    if msg == SELECTION_MENU {
        let pending = state.pending_menu.take();
        if let Some(menu) = pending.filter(|_| IsWindowVisible(hwnd) != 0) {
            state.tracking_menu.set(true);
            let result = menu.track(hwnd);
            state.tracking_menu.set(false);
            match result {
                Ok(Some(key)) => send(Event::Select(key)),
                Err(e) => send(Event::MenuError(e.to_string())),
                Ok(None) => {}
            }
            if GetForegroundWindow() != hwnd {
                ShowWindow(hwnd, SW_HIDE);
            }
        }
        return 0;
    }
    if msg == WM_TIMER && w == 185 {
        super::with_ui(|app| app.poll());
        return 0;
    }
    if msg == state.created {
        icon(hwnd, NIM_ADD);
    }
    if msg == WM_SETTINGCHANGE {
        icon(hwnd, NIM_MODIFY);
    }
    if msg == WM_ACTIVATE
        && !state.tracking_menu.get()
        && w as u16 == WA_INACTIVE as u16
        && IsWindowVisible(hwnd) != 0
    {
        state.hidden.set(Some(Instant::now()));
        ShowWindow(hwnd, SW_HIDE);
    }
    if msg == MESSAGE && matches!(l as u32, WM_LBUTTONUP | WM_RBUTTONUP) {
        if IsWindowVisible(hwnd) != 0
            || state
                .hidden
                .take()
                .is_some_and(|t| t.elapsed() < Duration::from_millis(230))
        {
            ShowWindow(hwnd, SW_HIDE);
            send(Event::Hide);
        } else {
            reveal(hwnd);
            send(Event::Open);
        }
        return 0;
    }
    if msg == state.reopen {
        reveal(hwnd);
        send(Event::Open);
        return 0;
    }
    if msg == WM_QUERYENDSESSION {
        send(Event::Exit);
    }
    DefSubclassProc(hwnd, msg, w, l)
}
unsafe fn reveal(hwnd: HWND) {
    ShowWindow(hwnd, SW_SHOWNORMAL);
    SetForegroundWindow(hwnd);
}
impl Tray {
    pub fn new(hwnd: HWND, ctx: egui::Context) -> Result<Self, String> {
        let (tx, events) = mpsc::channel();
        let state = Box::new(State {
            tx,
            ctx,
            created: unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
            reopen: reopen_message(),
            hidden: Cell::new(None),
            pending_menu: RefCell::new(None),
            tracking_menu: Cell::new(false),
        });
        unsafe {
            if SetWindowSubclass(hwnd, Some(procedure), 1, &*state as *const _ as usize) == 0 {
                return Err(io::Error::last_os_error().to_string());
            }
            if !icon(hwnd, NIM_ADD) {
                RemoveWindowSubclass(hwnd, Some(procedure), 1);
                return Err("Не удалось добавить V2DPI в область уведомлений".into());
            }
        }
        unsafe {
            SetTimer(hwnd, 185, 250, None);
        }
        Ok(Self {
            hwnd,
            events,
            callback_state: state,
        })
    }
    pub fn show_choices(
        &self,
        rect: egui::Rect,
        scale: f32,
        items: Vec<(Choice, String)>,
        selected: Option<Choice>,
    ) -> io::Result<()> {
        let mut origin = POINT::default();
        unsafe {
            if ClientToScreen(self.hwnd, &mut origin) == 0 {
                return Err(io::Error::last_os_error());
            }
            let anchor = RECT {
                left: origin.x + (rect.left() * scale).floor() as i32,
                top: origin.y + (rect.top() * scale).floor() as i32,
                right: origin.x + (rect.right() * scale).ceil() as i32,
                bottom: origin.y + (rect.bottom() * scale).ceil() as i32,
            };
            self.callback_state
                .pending_menu
                .replace(Some(SelectionMenu {
                    anchor,
                    items,
                    selected,
                }));
            if PostMessageW(self.hwnd, SELECTION_MENU, 0, 0) == 0 {
                self.callback_state.pending_menu.take();
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
    pub fn open(&self) {
        unsafe {
            PostMessageW(self.hwnd, reopen_message(), 0, 0);
        }
    }
    pub fn hide(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
    }
    pub fn position(&self, size: egui::Vec2) {
        unsafe {
            let mut point = POINT::default();
            GetCursorPos(&mut point);
            let mut rect = RECT::default();
            let id = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                ..Default::default()
            };
            let anchored = Shell_NotifyIconGetRect(&id, &mut rect) >= 0;
            if anchored {
                point.x = (rect.left + rect.right) / 2;
                point.y = (rect.top + rect.bottom) / 2;
            }
            let mut monitor = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(
                MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            ) == 0
            {
                return;
            }
            let bounds = monitor.rcWork;

            let (w, h) = (
                (size.x as i32).min((bounds.right - bounds.left - 16).max(1)),
                (size.y as i32).min((bounds.bottom - bounds.top - 16).max(1)),
            );
            let clamp = |v: i32, a: i32, b: i32| v.clamp(a, b.max(a));
            let (x, y) = if anchored {
                let y = if point.y < (bounds.top + bounds.bottom) / 2 {
                    rect.bottom + 6
                } else {
                    rect.top - h - 6
                };
                (
                    clamp(point.x - w / 2, bounds.left + 4, bounds.right - w - 4),
                    clamp(y, bounds.top + 4, bounds.bottom - h - 4),
                )
            } else {
                (bounds.right - w - 8, bounds.bottom - h - 8)
            };
            SetWindowPos(
                self.hwnd,
                std::ptr::null_mut(),
                x,
                y,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.hwnd, 185);
            icon(self.hwnd, NIM_DELETE);
            RemoveWindowSubclass(self.hwnd, Some(procedure), 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::{GetObjectW, DIBSECTION};

    #[test]
    fn native_menu_bitmap_scales_and_preserves_flag_colors() {
        let flags: Vec<_> = flags::in_text("🇩🇪 🇫🇮").map(|(_, f)| f).collect();
        let image = MenuBitmap::new(&flags, 192).unwrap();
        let mut info = DIBSECTION::default();
        unsafe {
            let bytes = size_of::<DIBSECTION>() as i32;
            assert_eq!(
                GetObjectW(image.0, bytes, (&mut info as *mut DIBSECTION).cast()),
                bytes
            );
            let bitmap = info.dsBm;
            assert_eq!((bitmap.bmWidth, bitmap.bmHeight), (84, 30));
            let pixels = std::slice::from_raw_parts(bitmap.bmBits.cast::<[u8; 4]>(), 84 * 30);
            let band = pixels[84 * 15 + 5];
            let cross = pixels[84 * 15 + 49];
            assert!(band[2] > 200 && band[0] < 60);
            assert!(cross[0] > cross[2] && cross[3] == 255);
            assert_eq!(pixels[84 * 15 + 42], [0; 4]);
        }
    }
}
