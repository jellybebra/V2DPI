use eframe::egui::*;
use serde::Deserialize;
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};

#[derive(Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    light: Option<Palette>,
    dark: Option<Palette>,
}

#[derive(Deserialize)]
pub struct Palette {
    #[serde(deserialize_with = "color")]
    surface: Color32,
    #[serde(deserialize_with = "color")]
    ink: Color32,
    #[serde(deserialize_with = "color")]
    accent: Color32,
}

fn color<'de, D: serde::Deserializer<'de>>(source: D) -> Result<Color32, D::Error> {
    let hex = String::deserialize(source)?;
    let value = hex
        .strip_prefix('#')
        .filter(|s| s.len() == 6)
        .and_then(|s| u32::from_str_radix(s, 16).ok())
        .ok_or_else(|| serde::de::Error::custom("invalid palette color"))?;
    Ok(Color32::from_rgb(
        (value >> 16) as u8,
        (value >> 8) as u8,
        value as u8,
    ))
}

impl Preset {
    pub fn colors(&self, dark: bool) -> Option<&Palette> {
        if dark {
            self.dark.as_ref()
        } else {
            self.light.as_ref()
        }
    }
}

pub fn presets() -> &'static [Preset] {
    static ALL: OnceLock<Vec<Preset>> = OnceLock::new();
    ALL.get_or_init(|| {
        serde_json::from_str(include_str!(
            "../../../../resources/interface-palettes.json"
        ))
        .expect("bundled interface palettes")
    })
}

pub fn preset(id: &str, dark: bool) -> &'static Preset {
    presets()
        .iter()
        .find(|p| p.id == id && p.colors(dark).is_some())
        .unwrap_or(&presets()[0])
}

pub fn accent(ui: &Ui) -> Color32 {
    ui.visuals().hyperlink_color
}
pub fn strong(text: &str, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, FontFamily::Name("Semibold".into())))
}
pub fn sheet_frame(style: &Style) -> Frame {
    let v = &style.visuals;
    Frame::window(style)
        .fill(v.panel_fill)
        .corner_radius(15.)
        .inner_margin(16)
}

pub fn accent_button(ui: &Ui, label: &str) -> Button<'static> {
    let fill = accent(ui);
    let ink = if fill.intensity() > 0.6 {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    Button::new(RichText::new(label.to_owned()).color(ink)).fill(fill)
}

pub fn picker_chevron(ui: &Ui, rect: Rect, visuals: &style::WidgetVisuals, _: bool) {
    draw(
        ui,
        Icon::ChevronDown,
        rect.center(),
        10.,
        visuals.fg_stroke.color,
    );
}
pub fn setup(ctx: &Context, light: &str, dark: &str) {
    let mut fonts = FontDefinitions::default();
    let directory =
        PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()))
            .join("Fonts");
    for (key, file, family) in [
        ("regular", "segoeui.ttf", FontFamily::Proportional),
        ("code", "consola.ttf", FontFamily::Monospace),
    ] {
        if let Ok(data) = std::fs::read(directory.join(file)) {
            fonts
                .font_data
                .insert(key.into(), Arc::new(FontData::from_owned(data)));
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, key.into());
        }
    }
    let mut bold = fonts.families[&FontFamily::Proportional].clone();
    if let Ok(data) = std::fs::read(directory.join("seguisb.ttf")) {
        fonts
            .font_data
            .insert("semibold".into(), Arc::new(FontData::from_owned(data)));
        bold.insert(0, "semibold".into());
    }
    fonts
        .families
        .insert(FontFamily::Name("Semibold".into()), bold);
    for (name, variant) in [
        (PHOSPHOR, egui_phosphor::Variant::Regular),
        (PHOSPHOR_FILL, egui_phosphor::Variant::Fill),
    ] {
        fonts
            .font_data
            .insert(name.into(), variant.font_data().into());
        fonts
            .families
            .insert(FontFamily::Name(name.into()), vec![name.into()]);
    }
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|style| {
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(14.0));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(14.0));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(11.0));
        style.spacing.button_padding = vec2(9.0, 4.0);
        style.spacing.interact_size = vec2(24.0, 24.0);
        style.spacing.item_spacing = vec2(7.0, 7.0);
    });
    apply_palettes(ctx, light, dark);
}

pub fn apply_palettes(ctx: &Context, light: &str, dark: &str) {
    ctx.all_styles_mut(|style| {
        let is_dark = style.visuals.dark_mode;
        let palette = preset(if is_dark { dark } else { light }, is_dark)
            .colors(is_dark)
            .expect("preset has selected variant");
        let Palette {
            surface,
            ink,
            accent,
        } = *palette;
        let blend = |amount| surface.lerp_to_gamma(ink, amount);
        let visuals = &mut style.visuals;
        visuals.hyperlink_color = accent;
        visuals.window_fill = surface;
        visuals.panel_fill = blend(0.025);
        visuals.faint_bg_color = blend(0.09);
        visuals.extreme_bg_color = surface;
        visuals.window_corner_radius = CornerRadius::same(9);
        visuals.window_stroke = Stroke::new(1., blend(0.18));
        for widget in [
            &mut visuals.widgets.noninteractive,
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
            &mut visuals.widgets.open,
        ] {
            widget.fg_stroke = Stroke::new(1., ink);
            widget.corner_radius = CornerRadius::same(5);
            widget.expansion = 0.;
        }
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1., blend(0.18));
        visuals.widgets.inactive.weak_bg_fill = blend(if is_dark { 0.26 } else { 0.085 });
        visuals.widgets.inactive.bg_fill = blend(0.03);
        visuals.widgets.inactive.bg_stroke = Stroke::new(1., blend(0.15));
        visuals.widgets.hovered.weak_bg_fill = blend(if is_dark { 0.32 } else { 0.13 });
        visuals.widgets.hovered.bg_fill = blend(0.06);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1., blend(0.24));
        visuals.widgets.active.weak_bg_fill = blend(0.18);
        visuals.selection.bg_fill = blend(0.09);
        visuals.selection.stroke = Stroke::new(1.5_f32, accent);
    });
}

pub fn switch(ui: &mut Ui, mut on: bool, label: &str) -> Response {
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size.y = 17.;
            let accent = accent(ui);
            let visuals = ui.visuals_mut();
            let track = Color32::from_gray(if visuals.dark_mode { 98 } else { 158 });
            for state in [
                &mut visuals.widgets.inactive,
                &mut visuals.widgets.hovered,
                &mut visuals.widgets.active,
            ] {
                state.bg_fill = track;
                state.bg_stroke = Stroke::NONE;
                state.fg_stroke = Stroke::new(2., Color32::WHITE);
            }
            visuals.widgets.active.bg_stroke = Stroke::new(1.5, visuals.text_color());
            visuals.selection.bg_fill = accent;
            visuals.selection.stroke = Stroke::new(2., visuals.extreme_bg_color);
            egui_probe::toggle_switch(&mut on, ui)
        })
        .inner;
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    response.on_hover_text(label)
}

pub fn separator(ui: &mut Ui) {
    ui.add(Separator::default().horizontal().spacing(1.));
}
pub fn hover(ui: &Ui, r: &Response) {
    if r.is_pointer_button_down_on() || r.hovered() || r.has_focus() {
        ui.painter().rect_filled(
            r.rect,
            5.,
            ui.visuals()
                .text_color()
                .gamma_multiply(if r.is_pointer_button_down_on() {
                    0.14
                } else {
                    0.08
                }),
        );
        if r.has_focus() {
            ui.painter()
                .rect_stroke(r.rect, 5., Stroke::new(1., accent(ui)), StrokeKind::Inside);
        }
    }
}
pub fn menu_row(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        Button::new((RichText::new(text).size(13.), Atom::grow()))
            .min_size(vec2(ui.available_width(), 28.))
            .frame_when_inactive(false),
    )
}

#[derive(Clone, Copy)]
pub enum Icon {
    Add,
    Priority,
    Pulse,
    Refresh,
    Sliders,
    Play,
    Stop,
    Back,
    Profiles,
    Server,
    Edit,
    More,
    Info,
    Check,
    Power,
    ChevronDown,
    ChevronRight,
    Warning,
    CheckCircle,
}

const PHOSPHOR: &str = "Phosphor Regular";
const PHOSPHOR_FILL: &str = "Phosphor Fill";

impl Icon {
    fn glyph(self) -> &'static str {
        use egui_phosphor::{fill, regular};
        match self {
            Self::Add => regular::PLUS,
            Self::Priority => regular::LIST_BULLETS,
            Self::Pulse => regular::PULSE,
            Self::Refresh => regular::ARROW_CLOCKWISE,
            Self::Sliders => regular::SLIDERS_HORIZONTAL,
            Self::Play => fill::PLAY,
            Self::Stop => fill::STOP,
            Self::Back => regular::CARET_LEFT,
            Self::Profiles => regular::STACK,
            Self::Server => regular::HARD_DRIVES,
            Self::Edit => regular::NOTE_PENCIL,
            Self::More => regular::DOTS_THREE,
            Self::Info => regular::INFO,
            Self::Check => regular::CHECK,
            Self::Power => regular::POWER,
            Self::ChevronDown => regular::CARET_DOWN,
            Self::ChevronRight => regular::CARET_RIGHT,
            Self::Warning => regular::WARNING,
            Self::CheckCircle => fill::CHECK_CIRCLE,
        }
    }

    fn font(self, size: f32) -> FontId {
        let family = match self {
            Self::Play | Self::Stop | Self::CheckCircle => PHOSPHOR_FILL,
            _ => PHOSPHOR,
        };
        FontId::new(size, FontFamily::Name(family.into()))
    }

    fn text(self, size: f32) -> RichText {
        RichText::new(self.glyph()).font(self.font(size))
    }
}

pub fn draw(ui: &Ui, icon: Icon, center: Pos2, size: f32, color: Color32) {
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        icon.glyph(),
        icon.font(size),
        color,
    );
}
pub(super) fn catalog_tile(ui: &Ui, row: Rect, icon: Icon, selected: bool) {
    let center = pos2(row.left() + 15., row.center().y);
    let tile = Rect::from_center_size(center, Vec2::splat(30.));
    let ink = if selected {
        accent(ui)
    } else {
        ui.visuals().weak_text_color()
    };
    ui.painter()
        .rect_filled(tile, 8., ui.visuals().faint_bg_color);
    draw(
        ui,
        if selected { Icon::CheckCircle } else { icon },
        center,
        17.,
        ink,
    );
}

pub const GROUP_INDENT: i8 = 30;

pub fn draw_group_guide(ui: &Ui, bounds: Rect) {
    ui.painter().vline(
        bounds.left() + f32::from(GROUP_INDENT) / 2.,
        bounds.y_range(),
        Stroke::new(1.0_f32, ui.visuals().text_color().gamma_multiply(0.13)),
    );
}

pub fn group_header(ui: &mut Ui, id: Id, title: &str, actions: impl FnOnce(&mut Ui)) -> bool {
    let mut expanded = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
    ui.add_space(6.);
    let fill = ui
        .visuals()
        .extreme_bg_color
        .lerp_to_gamma(ui.visuals().text_color(), 0.09);
    Frame::new()
        .fill(fill)
        .corner_radius(6)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 28.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.spacing_mut().button_padding = vec2(5., 3.);
                    actions(ui);
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::click());
                    response.widget_info(|| {
                        WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), title)
                    });
                    if response.clicked() {
                        expanded = !expanded;
                        ui.data_mut(|d| d.insert_temp(id, expanded));
                    }
                    let center = pos2(rect.left() + 7., rect.center().y);
                    draw(
                        ui,
                        if expanded {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        center,
                        10.,
                        ui.visuals().weak_text_color(),
                    );
                    let text = Rect::from_min_max(pos2(rect.left() + 22., rect.top()), rect.max);
                    catalog_name(ui, title, text, true, 1);
                },
            );
        });
    expanded
}
pub fn toolbar_button<'a>(
    icon: Icon,
    label: &'a str,
    compact: bool,
    help: Option<&'a str>,
) -> impl Widget + 'a {
    move |ui: &mut Ui| {
        let symbol = icon.text(15.);
        let button = if compact {
            Button::new(symbol)
        } else {
            Button::new((symbol, label))
        };
        let response = ui
            .scope(|ui| {
                ui.spacing_mut().interact_size.y = 21.;
                ui.spacing_mut().button_padding = vec2(9., 1.);
                ui.add(button.min_size(vec2(28., 21.)).corner_radius(5.))
            })
            .inner;
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
        match help.or(compact.then_some(label)) {
            Some(text) => response.on_hover_text(text),
            None => response,
        }
    }
}
pub fn icon_button(ui: &mut Ui, icon: Icon, help: &str) -> Response {
    let ink = match icon {
        Icon::More => accent(ui),
        Icon::Pulse | Icon::Refresh | Icon::Play | Icon::Stop | Icon::Sliders => {
            ui.visuals().text_color()
        }
        _ => ui.visuals().weak_text_color(),
    };
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding = Vec2::ZERO;
            ui.add(
                Button::new(icon.text(18.).color(ink))
                    .frame_when_inactive(false)
                    .min_size(Vec2::splat(24.)),
            )
        })
        .inner;
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), help));
    response.on_hover_text(help)
}
pub(super) fn catalog_name(ui: &Ui, text: &str, rect: Rect, semibold: bool, max_rows: usize) {
    let family = if semibold {
        FontFamily::Name("Semibold".into())
    } else {
        FontFamily::Proportional
    };
    super::flags::paint_name(ui, text, rect, FontId::new(14., family), max_rows);
}

// A pending selection owns the connection until the worker acknowledges it.
pub fn lock_during_switch(ui: &mut Ui, switching: bool) {
    if switching && ui.is_enabled() {
        let opacity = ui.opacity();
        ui.disable();
        ui.set_opacity(opacity);
    }
}

pub fn selection_caption(ui: &mut Ui, title: &str, switching: bool) {
    let id = ui.make_persistent_id(("switch-start", title));
    let now = ui.input(|input| input.time);
    let elapsed = ui.data_mut(|data| {
        if switching {
            now - *data.get_temp_mut_or_insert_with(id, || now)
        } else {
            data.remove::<f64>(id);
            0.0
        }
    });
    let label = ui.label(RichText::new(title).size(13.).weak());
    if elapsed >= 0.25 {
        let center = label.rect.right_center() + vec2(10., 0.);
        Spinner::new().paint_at(ui, Rect::from_center_size(center, Vec2::splat(12.)));
    }
}

pub fn selection_button(ui: &mut Ui, label: &str, name: &str) -> Response {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::click());
    response.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::ComboBox,
            ui.is_enabled(),
            format!("{label}: {name}"),
        )
    });
    let style = ui.style().interact(&response);
    ui.painter().rect(
        r,
        5.,
        style.weak_bg_fill,
        style.bg_stroke,
        StrokeKind::Inside,
    );
    let label = Rect::from_min_max(
        pos2(r.left() + 9., r.top()),
        pos2(r.right() - 23., r.bottom()),
    );
    catalog_name(ui, name, label, false, 1);
    draw(
        ui,
        Icon::ChevronDown,
        pos2(r.right() - 12., r.center().y),
        10.,
        style.fg_stroke.color,
    );
    response
}

pub fn palette_row(
    ui: &mut Ui,
    preset: &Preset,
    dark: bool,
    selected: bool,
    trigger: bool,
) -> Response {
    let colors = preset.colors(dark).expect("preset has selected variant");
    let size = if trigger {
        vec2(156., 30.)
    } else {
        vec2(ui.available_width(), 34.)
    };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), &preset.name));
    let painter = ui.painter();
    let ink = ui.visuals().text_color();
    if trigger || response.hovered() || response.has_focus() {
        let fill = if response.hovered() || response.has_focus() {
            ui.visuals().widgets.hovered.weak_bg_fill
        } else {
            ui.visuals().selection.bg_fill
        };
        painter.rect_filled(rect, 6., fill);
    }
    let radius = if trigger { 10.5 } else { 12. };
    let center = pos2(rect.left() + 8. + radius, rect.center().y);
    painter.circle(
        center,
        radius,
        colors.surface,
        Stroke::new(1.0_f32, colors.surface.lerp_to_gamma(colors.ink, 0.18)),
    );
    painter.text(
        center,
        Align2::CENTER_CENTER,
        "Aa",
        FontId::new(radius, FontFamily::Name("Semibold".into())),
        colors.accent,
    );
    painter.text(
        pos2(center.x + radius + 9., center.y),
        Align2::LEFT_CENTER,
        &preset.name,
        FontId::proportional(13.),
        ink,
    );
    let end = pos2(rect.right() - 13., center.y);
    if trigger {
        draw(ui, Icon::ChevronDown, end, 10., ink);
    } else if selected {
        draw(ui, Icon::Check, end, 13., ink);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_exposes_its_name_and_toggles_from_the_keyboard() {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let label = "Автозапуск";
        let mut on = false;
        for key in [None, Some(Key::Space)] {
            let mut input = RawInput::default();
            if let Some(key) = key {
                input.events.push(Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
            let output = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let response = switch(ui, on, label);
                    if response.clicked() {
                        on = !on;
                    }
                    response.request_focus();
                });
            });
            assert_eq!(on, key.is_some());
            let update = output.platform_output.accesskit_update.unwrap();
            let node = update
                .nodes
                .iter()
                .map(|(_, node)| node)
                .find(|node| node.label() == Some(label))
                .expect("named switch");
            assert_eq!(node.role(), accesskit::Role::CheckBox);
            assert_eq!(
                node.toggled(),
                Some(if on {
                    accesskit::Toggled::True
                } else {
                    accesskit::Toggled::False
                })
            );
        }
    }

    #[test]
    fn bundled_phosphor_fonts_cover_all_controls() {
        let ctx = Context::default();
        setup(&ctx, "codex", "codex");
        let icons = [
            Icon::Add,
            Icon::Priority,
            Icon::Pulse,
            Icon::Refresh,
            Icon::Sliders,
            Icon::Play,
            Icon::Stop,
            Icon::Back,
            Icon::Profiles,
            Icon::Server,
            Icon::Edit,
            Icon::More,
            Icon::Info,
            Icon::Check,
            Icon::Power,
            Icon::ChevronDown,
            Icon::ChevronRight,
            Icon::Warning,
            Icon::CheckCircle,
        ];
        let _ = ctx.run(Default::default(), |ctx| {
            ctx.fonts_mut(|f| {
                for icon in icons {
                    assert!(
                        f.has_glyphs(&icon.font(16.), icon.glyph()),
                        "Missing bundled Phosphor glyph {}",
                        icon.glyph()
                    );
                }
            });
        });
    }

    #[test]
    fn catalog_headers_keep_their_height_in_a_scrolling_list() {
        for height in [480., 960.] {
            let ctx = Context::default();
            setup(&ctx, "codex", "codex");
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(520., height))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    ScrollArea::vertical().show(ui, |ui| {
                        for title in ["Подписка", "Бесплатные серверы"] {
                            let before = ui.next_widget_position().y;
                            group_header(ui, ui.make_persistent_id(title), title, |ui| {
                                let _ = ui.button("Пинг");
                            });
                            let used = ui.next_widget_position().y - before;
                            assert!((36. ..=60.).contains(&used), "header used {used} points");
                        }
                    });
                });
            });
        }
    }
}

pub(super) fn server_label(ui: &mut Ui, name: &str, size: Vec2, selected: bool) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, ui.is_enabled(), name));
    catalog_name(ui, name, rect, selected, 1);
}
