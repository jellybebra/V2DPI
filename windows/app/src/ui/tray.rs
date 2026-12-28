use super::flags::{self, Flag};
use crate::wide;
use std::{
    cell::Cell,
    collections::{hash_map::Entry, HashMap},
    io,
    mem::size_of,
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, Sender},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, POINT, RECT},
    Graphics::Gdi::{
        CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP,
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
    Toggle,
    Manage,
    Paste,
    Update,
    Quit,
    Profile(String),
    Automatic,
    Server(String),
}

struct MenuHandle(HMENU);

impl MenuHandle {
    fn new() -> io::Result<Self> {
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    fn append(&self, kind: u32, id: usize, title: &str) -> io::Result<()> {
        let label = wide(title.replace('&', "&&").replace(char::is_control, " "));
        if unsafe { AppendMenuW(self.0, kind, id, label.as_ptr()) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for MenuHandle {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.0);
        }
    }
}

struct TrayMenu {
    root: MenuHandle,
    commands: Vec<Choice>,
    bitmaps: HashMap<Vec<Flag>, MenuBitmap>,
    dpi: u32,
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

impl TrayMenu {
    fn build(app: &super::Desktop) -> io::Result<Self> {
        let mut menu = Self {
            root: MenuHandle::new()?,
            commands: Vec::new(),
            bitmaps: HashMap::new(),
            dpi: unsafe { GetDpiForWindow(app.tray.hwnd) },
        };
        let root = menu.root.0;
        let model = &app.model;
        let ready = !model.busy && !app.exiting;
        menu.root
            .append(MF_GRAYED, 0, &format!("V2DPI {}", app.updater.version()))?;
        menu.command(
            root,
            if model.recovering {
                "Отменить переподключение"
            } else if model.enabled {
                "Выключить прокси"
            } else {
                "Включить прокси"
            },
            Choice::Toggle,
            model.can_toggle(),
            false,
        )?;
        menu.root.append(MF_SEPARATOR, 0, "")?;
        let settings = &model.settings;
        let profiles = model.profile_choices();
        let name = settings.current_profile().map_or("Выбрать профиль", |p| {
            if model.is_recommended(&p.key) {
                "Встроенный профиль"
            } else {
                &p.name
            }
        });
        let sub = menu.submenu(&format!("Профиль: {name}"), ready && !profiles.is_empty())?;
        for (key, name) in profiles {
            let checked = key == settings.profile;
            menu.command(sub, &name, Choice::Profile(key), true, checked)?;
        }
        let current = settings.selected.and_then(|i| settings.servers.get(i));
        let automatic = settings.cascade.enabled;
        let name = if automatic {
            "Автопереключение"
        } else {
            current.map_or("Нет серверов", |s| s.name.as_str())
        };
        let sub = menu.submenu(
            &format!("Сервер: {name}"),
            ready && !settings.servers.is_empty(),
        )?;
        menu.command(
            sub,
            "Автопереключение",
            Choice::Automatic,
            settings.servers.len() >= 2,
            automatic,
        )?;
        if automatic {
            menu.named_item(
                sub,
                &app.reserve_status(),
                MENUITEMINFOW {
                    fMask: MIIM_STATE,
                    fState: MFS_GRAYED,
                    ..Default::default()
                },
            )?;
        }
        for (i, server) in settings.servers.iter().enumerate() {
            let title = match model.probe(i) {
                super::Probe::Success(ms) => format!("{} · {ms} мс", server.name),
                super::Probe::Failure(_) => format!("{} · Ошибка", server.name),
                super::Probe::Checking => format!("{} · Проверка…", server.name),
                super::Probe::None => server.name.clone(),
            };
            menu.command(
                sub,
                &title,
                Choice::Server(server.uri.clone()),
                true,
                !automatic && settings.selected == Some(i),
            )?;
        }
        if app.updater.download_failed {
            menu.root.append(MF_GRAYED, 0, &app.updater.status)?;
        }
        if let Some(message) = &app.window_error {
            menu.root.append(MF_GRAYED, 0, message)?;
        }
        if let Some(message) = &model.notice {
            menu.root.append(MF_GRAYED, 0, message)?;
        }
        menu.root.append(MF_SEPARATOR, 0, "")?;
        menu.command(root, "Открыть V2DPI", Choice::Manage, true, false)?;
        menu.command(root, "Вставить ссылку", Choice::Paste, ready, false)?;
        if let Some(version) = app.updater.available() {
            let title = if app.updater.downloading {
                app.updater.status.clone()
            } else {
                format!("Обновить до {version}")
            };
            menu.command(root, &title, Choice::Update, !app.updater.working(), false)?;
        }
        menu.root.append(MF_SEPARATOR, 0, "")?;
        menu.command(root, "Выйти", Choice::Quit, !app.exiting, false)?;
        Ok(menu)
    }

    fn submenu(&mut self, title: &str, enabled: bool) -> io::Result<HMENU> {
        let child = MenuHandle::new()?;
        let handle = child.0;
        self.named_item(
            self.root.0,
            title,
            MENUITEMINFOW {
                fMask: MIIM_SUBMENU | MIIM_STATE,
                hSubMenu: handle,
                fState: if enabled { MFS_ENABLED } else { MFS_GRAYED },
                ..Default::default()
            },
        )?;
        std::mem::forget(child); // The parent menu now owns the submenu.
        Ok(handle)
    }

    fn command(
        &mut self,
        parent: HMENU,
        name: &str,
        choice: Choice,
        enabled: bool,
        checked: bool,
    ) -> io::Result<()> {
        self.named_item(
            parent,
            name,
            MENUITEMINFOW {
                fMask: MIIM_ID | MIIM_STATE,
                wID: (self.commands.len() + 1) as u32,
                fState: (if enabled { MFS_ENABLED } else { MFS_GRAYED })
                    | (if checked { MFS_CHECKED } else { MFS_UNCHECKED }),
                ..Default::default()
            },
        )?;
        self.commands.push(choice);
        Ok(())
    }

    fn named_item(&mut self, parent: HMENU, name: &str, mut info: MENUITEMINFOW) -> io::Result<()> {
        let mut countries = Vec::new();
        let mut title = String::new();
        let mut start = 0;
        for (range, flag) in flags::in_text(name) {
            countries.push(flag);
            title.push_str(&name[start..range.start]);
            start = range.end;
        }
        title.push_str(&name[start..]);
        let mut label = wide(
            title
                .trim()
                .replace('&', "&&")
                .replace(char::is_control, " "),
        );
        info.cbSize = size_of::<MENUITEMINFOW>() as u32;
        info.fMask |= MIIM_STRING;
        info.dwTypeData = label.as_mut_ptr();
        if !countries.is_empty() {
            let bitmap = match self.bitmaps.entry(countries) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let bitmap = MenuBitmap::new(entry.key(), self.dpi)?;
                    entry.insert(bitmap)
                }
            };
            info.fMask |= MIIM_BITMAP;
            info.hbmpItem = bitmap.0;
        }
        let position = unsafe { GetMenuItemCount(parent) };
        if position < 0 || unsafe { InsertMenuItemW(parent, position as u32, 1, &info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn track(&self, hwnd: HWND) -> Option<Choice> {
        unsafe {
            let mut point = POINT::default();
            let mut rect = RECT::default();
            let icon = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: hwnd,
                uID: 1,
                ..Default::default()
            };
            if Shell_NotifyIconGetRect(&icon, &mut rect) >= 0 {
                point.x = rect.right;
                point.y = rect.bottom;
            } else {
                GetCursorPos(&mut point);
            }
            let params = TPMPARAMS {
                cbSize: size_of::<TPMPARAMS>() as u32,
                rcExclude: rect,
            };
            SetForegroundWindow(hwnd);
            let id = TrackPopupMenuEx(
                self.root.0,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTALIGN | TPM_VERTICAL | TPM_WORKAREA,
                point.x,
                point.y,
                hwnd,
                &params,
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            id.checked_sub(1)
                .and_then(|i| self.commands.get(i as usize))
                .cloned()
        }
    }
}

pub enum Event {
    Select(Choice),
    MenuError(String),
    Exit,
}
const POLL: u32 = WM_APP + 187;
const TIMER: usize = 185;
const MESSAGE: u32 = WM_APP + 185;
fn reopen_message() -> u32 {
    unsafe { RegisterWindowMessageW(wide("V2DPI.Windows.OpenPanel").as_ptr()) }
}
pub fn singleton(background: bool) -> Result<Option<OwnedHandle>, String> {
    unsafe {
        let handle = CreateMutexW(null(), 0, wide(r"Local\V2DPI.Windows.Desktop").as_ptr());
        if handle.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        let existing = GetLastError() == ERROR_ALREADY_EXISTS;
        let guard = OwnedHandle::from_raw_handle(handle);
        if existing {
            if !background {
                PostMessageW(HWND_BROADCAST, reopen_message(), 0, 0);
            }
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
    created: u32,
    reopen: u32,
    tracking_menu: Cell<bool>,
    pending_menu: Cell<bool>,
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
        Wake(hwnd as isize).notify();
    };
    let tick = msg == WM_TIMER && w == TIMER;
    if msg == POLL || tick {
        super::with_ui(super::Desktop::poll);
        if !tick || !state.pending_menu.get() {
            return 0;
        }
    }
    if tick || (msg == MESSAGE && l as u32 == WM_RBUTTONUP) {
        state.pending_menu.set(false);
        if state.tracking_menu.replace(true) {
            EndMenu();
            return 0;
        }
        let result = super::with_ui(|app| TrayMenu::build(app));
        // Release the model borrow before entering Win32's nested menu loop.
        match result {
            Some(Ok(menu)) => {
                if let Some(choice) = menu.track(hwnd) {
                    send(Event::Select(choice));
                }
            }
            Some(Err(error)) => send(Event::MenuError(error.to_string())),
            // Retry after a modal dialog releases the model without flooding its message loop.
            None => state.pending_menu.set(true),
        }
        state.tracking_menu.set(false);
        return 0;
    }
    if msg == state.created {
        icon(hwnd, NIM_ADD);
    }
    if msg == WM_SETTINGCHANGE {
        icon(hwnd, NIM_MODIFY);
    }
    if msg == state.reopen || (msg == MESSAGE && l as u32 == WM_LBUTTONUP) {
        if state.tracking_menu.get() {
            EndMenu();
        }
        send(Event::Select(Choice::Manage));
        return 0;
    }
    if msg == WM_QUERYENDSESSION {
        send(Event::Exit);
        super::with_ui(super::Desktop::poll);
    }
    if msg == WM_CLOSE {
        // This hidden window belongs to the tray for the entire session.
        return 0;
    }
    DefSubclassProc(hwnd, msg, w, l)
}
// Only post a notification across threads. All model access stays on the tray thread.
pub(super) struct Wake(isize);

impl Wake {
    pub(super) fn notify(&self) {
        unsafe {
            PostMessageW(self.0 as HWND, POLL, 0, 0);
        }
    }
}

pub(super) fn run() -> Result<(), String> {
    let mut msg = MSG::default();
    unsafe {
        loop {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => return Err(io::Error::last_os_error().to_string()),
                0 => return Ok(()),
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

impl Tray {
    pub fn new() -> Result<Self, String> {
        let tray = Self::create_window()?;
        if !unsafe { icon(tray.hwnd, NIM_ADD) } {
            return Err("Не удалось добавить V2DPI в область уведомлений".into());
        }
        Ok(tray)
    }

    fn create_window() -> Result<Self, String> {
        let (tx, events) = mpsc::channel();
        let state = Box::new(State {
            tx,
            created: unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
            reopen: reopen_message(),
            tracking_menu: Cell::new(false),
            pending_menu: Cell::new(false),
        });
        // Use a hidden top-level window, not HWND_MESSAGE: Explorer restart and
        // second-instance activation both arrive via HWND_BROADCAST.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                windows_sys::w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error().to_string());
            }
            let tray = Self {
                hwnd,
                events,
                callback_state: state,
            };
            let data = &*tray.callback_state as *const State as usize;
            if SetWindowSubclass(hwnd, Some(procedure), 1, data) == 0
                || SetTimer(hwnd, TIMER, 250, None) == 0
            {
                return Err(io::Error::last_os_error().to_string());
            }
            Ok(tray)
        }
    }

    pub(super) fn waker(&self) -> Wake {
        Wake(self.hwnd as isize)
    }

    pub(super) fn quit(&self) {
        unsafe {
            if self.callback_state.tracking_menu.get() {
                EndMenu();
            }
            PostQuitMessage(0);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.hwnd, TIMER);
            icon(self.hwnd, NIM_DELETE);
            RemoveWindowSubclass(self.hwnd, Some(procedure), 1);
            DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::{GetObjectW, DIBSECTION};

    #[test]
    fn left_click_opens_management_and_right_click_requests_the_menu() {
        let tray = Tray::create_window().unwrap();
        unsafe {
            SendMessageW(tray.hwnd, MESSAGE, 1, WM_LBUTTONUP as isize);
            assert!(matches!(
                tray.events.try_recv(),
                Ok(Event::Select(Choice::Manage))
            ));
            assert!(!tray.callback_state.pending_menu.get());
            // No model is installed on this thread, so opening the menu is deferred.
            SendMessageW(tray.hwnd, MESSAGE, 1, WM_RBUTTONUP as isize);
            assert!(tray.callback_state.pending_menu.get());
            assert!(matches!(
                tray.events.try_recv(),
                Err(mpsc::TryRecvError::Empty)
            ));
        }
    }

    #[test]
    fn hidden_tray_window_handles_wake_reopen_and_shutdown() {
        let tray = Tray::create_window().unwrap();
        let hwnd = tray.hwnd;
        let wake = tray.waker();
        std::thread::spawn(move || wake.notify()).join().unwrap();
        unsafe {
            assert_eq!(IsWindowVisible(hwnd), 0);
            assert!(GetParent(hwnd).is_null());
            SendMessageW(hwnd, WM_CLOSE, 0, 0);
            assert_ne!(IsWindow(hwnd), 0);
            let mut msg = MSG::default();
            assert_ne!(PeekMessageW(&mut msg, hwnd, POLL, POLL, PM_REMOVE), 0);
            assert_ne!(tray.callback_state.reopen, 0);
            assert_ne!(PostMessageW(hwnd, tray.callback_state.reopen, 0, 0), 0);
            tray.quit();
            run().unwrap();
            assert!(matches!(
                tray.events.try_recv(),
                Ok(Event::Select(Choice::Manage))
            ));
            drop(tray);
            assert_eq!(IsWindow(hwnd), 0);
        }
    }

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
