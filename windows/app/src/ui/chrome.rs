use super::AppTheme;
use eframe::egui::{Color32, Context, Id, SystemTheme, ViewportCommand};
use std::mem::size_of;
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT,
        DWMWA_TEXT_COLOR,
    },
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::{
            EnumThreadWindows, GetClassLongW, GetWindowLongW, GetWindowThreadProcessId,
            IsWindowVisible, SystemParametersInfoW, GCW_ATOM, GWL_STYLE, SPI_GETHIGHCONTRAST,
            WS_CAPTION,
        },
    },
};

type Appearance = (SystemTheme, [u32; 3]);

pub(super) fn reset(ctx: &Context) {
    ctx.data_mut(|data| data.remove::<Appearance>(Id::new("management-chrome")));
}

// eframe exposes the HWND of the root tray panel, but not a deferred viewport.
// The manager is the only decorated winit window on this GUI thread.
fn manager_hwnd(root: HWND) -> Option<HWND> {
    struct Search {
        root: HWND,
        class: u32,
        window: HWND,
    }
    unsafe extern "system" fn visit(hwnd: HWND, data: isize) -> i32 {
        let search = &mut *(data as *mut Search);
        if hwnd != search.root
            && IsWindowVisible(hwnd) != 0
            && GetClassLongW(hwnd, GCW_ATOM) == search.class
            && GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION
        {
            search.window = hwnd;
            return 0;
        }
        1
    }
    unsafe {
        let mut search = Search {
            root,
            class: GetClassLongW(root, GCW_ATOM),
            window: std::ptr::null_mut(),
        };
        EnumThreadWindows(
            GetWindowThreadProcessId(root, std::ptr::null_mut()),
            Some(visit),
            (&mut search as *mut Search) as isize,
        );
        (!search.window.is_null()).then_some(search.window)
    }
}

fn caption_colors(ctx: &Context) -> [u32; 3] {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        if SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            (&mut contrast as *mut HIGHCONTRASTW).cast(),
            0,
        ) == 0
            || contrast.dwFlags & HCF_HIGHCONTRASTON != 0
        {
            return [DWMWA_COLOR_DEFAULT; 3];
        }
    }

    let style = ctx.style();
    let active = ctx.input(|i| i.focused) && ctx.memory(|m| m.top_modal_layer().is_none());
    let (caption, text) = match (style.visuals.dark_mode, active) {
        (true, true) => (Color32::from_rgb(56, 55, 60), Color32::from_gray(230)),
        (true, false) => (Color32::from_rgb(34, 34, 36), Color32::from_gray(148)),
        (false, true) => (Color32::from_rgb(241, 241, 243), Color32::from_gray(42)),
        (false, false) => (Color32::from_rgb(247, 247, 248), Color32::from_gray(112)),
    };
    [caption, text, caption.lerp_to_gamma(text, 0.18)]
        .map(|c| u32::from_le_bytes([c.r(), c.g(), c.b(), 0]))
}

pub(super) fn apply(ctx: &Context, root: HWND, preference: AppTheme) {
    let theme = match preference {
        AppTheme::System => SystemTheme::SystemDefault,
        AppTheme::Light => SystemTheme::Light,
        AppTheme::Dark => SystemTheme::Dark,
    };
    let id = Id::new("management-chrome");
    let previous = ctx.data(|d| d.get_temp::<Appearance>(id));
    let colors = caption_colors(ctx);
    if previous == Some((theme, colors)) {
        return;
    }
    let Some(hwnd) = manager_hwnd(root) else {
        return;
    };
    if previous.map(|(t, _)| t) != Some(theme) {
        ctx.send_viewport_cmd(ViewportCommand::SetTheme(theme));
    }
    // Windows 11 accepts these COLORREF attributes. Earlier versions retain
    // their standard caption and eframe's native light/dark theme.
    for (attribute, color) in [DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_BORDER_COLOR]
        .into_iter()
        .zip(colors)
    {
        unsafe {
            DwmSetWindowAttribute(hwnd, attribute as u32, (&color as *const u32).cast(), 4);
        }
    }
    ctx.data_mut(|d| d.insert_temp(id, (theme, colors)));
}
