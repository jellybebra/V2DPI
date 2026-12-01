use eframe::egui::{self, *};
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
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|style| {
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(13.0));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(13.0));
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
        visuals.faint_bg_color = blend(0.05);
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
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1., blend(0.14));
        visuals.widgets.inactive.weak_bg_fill = blend(0.07);
        visuals.widgets.inactive.bg_fill = blend(0.03);
        visuals.widgets.inactive.bg_stroke = Stroke::new(1., blend(0.15));
        visuals.widgets.hovered.weak_bg_fill = blend(0.12);
        visuals.widgets.hovered.bg_fill = blend(0.06);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1., blend(0.24));
        visuals.widgets.active.weak_bg_fill = blend(0.18);
        visuals.selection.bg_fill = blend(0.09);
        visuals.selection.stroke = Stroke::new(1.5_f32, accent);
    });
}

pub fn switch(ui: &mut Ui, on: bool, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(32., 20.), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), on, label));
    let factor = ui.ctx().animate_bool(response.id, on);
    let track = Rect::from_center_size(rect.center(), vec2(31., 18.));
    let fill = if on {
        accent(ui)
    } else if ui.visuals().dark_mode {
        Color32::from_gray(98)
    } else {
        Color32::from_gray(181)
    };
    ui.painter().rect_filled(track, 9., fill);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.),
            12.,
            Stroke::new(1.5, accent(ui)),
            StrokeKind::Outside,
        );
    }
    let knob = pos2(
        egui::lerp(track.left() + 9.0..=track.right() - 9.0, factor),
        track.center().y,
    );
    ui.painter()
        .circle_filled(knob + vec2(0., 0.8), 7.6, Color32::from_black_alpha(31));
    let knob_color = if on {
        ui.visuals().extreme_bg_color
    } else {
        Color32::WHITE
    };
    ui.painter().circle_filled(knob, 7.4, knob_color);
    response.on_hover_text(label)
}

pub fn separator(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
    ui.painter().hline(
        r.x_range(),
        r.center().y,
        ui.visuals().widgets.noninteractive.bg_stroke,
    );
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
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), text));
    hover(ui, &response);
    ui.painter().text(
        pos2(r.left() + 6., r.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(13.),
        ui.visuals().text_color(),
    );
    response
}

#[derive(Clone, Copy)]
pub enum Icon {
    Profiles,
    Server,
    Edit,
    More,
    Check,
}
pub fn draw(ui: &Ui, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let p = ui.painter();
    let v = |x: f32, y: f32| center + vec2(x, y) * size / 20.;
    let stroke = Stroke::new((size / 15.).clamp(1.3, 2.), color);
    let line = |a, b| p.line_segment([a, b], stroke);
    let frame = |x, y, x2, y2| {
        p.rect_stroke(
            Rect::from_two_pos(v(x, y), v(x2, y2)),
            2.,
            stroke,
            StrokeKind::Middle,
        )
    };
    match icon {
        Icon::Profiles => {
            frame(-7., -7., 5., 3.);
            line(v(-4., 7.), v(8., 7.));
            line(v(8., 7.), v(8., -3.));
        }
        Icon::Server => {
            frame(-8., -7., 8., 7.);
            line(v(-8., 0.), v(8., 0.));
            for y in [-3.5, 3.5] {
                p.circle_filled(v(4., y), size / 16., color);
            }
        }
        Icon::Check => {
            line(v(-5., 0.), v(-1., 4.));
            line(v(-1., 4.), v(6., -4.));
        }
        Icon::More => {
            for x in [-5., 0., 5.] {
                p.circle_filled(v(x, 0.), size / 12., color);
            }
        }
        Icon::Edit => {
            line(v(-6., -5.), v(-6., 6.));
            line(v(-6., 6.), v(5., 6.));
            line(v(5., 6.), v(5., 1.));
            line(v(-6., -5.), v(-1., -5.));
            line(v(-1., 1.), v(5., -5.));
            line(v(0., 2.), v(6., -4.));
            line(v(-2., 3.), v(0., 2.));
        }
    }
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
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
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
                let stroke = Stroke::new(1.5_f32, ui.visuals().weak_text_color());
                let (a, b, c) = if expanded {
                    (vec2(-4., -2.), vec2(0., 2.), vec2(4., -2.))
                } else {
                    (vec2(-2., -4.), vec2(2., 0.), vec2(-2., 4.))
                };
                ui.painter().line_segment([center + a, center + b], stroke);
                ui.painter().line_segment([center + b, center + c], stroke);
                let text = Rect::from_min_max(pos2(rect.left() + 22., rect.top()), rect.max);
                row_name(ui, title, text, true);
            });
        });
    expanded
}
pub fn icon_button(ui: &mut Ui, icon: Icon, help: &str) -> Response {
    let (r, response) = ui.allocate_exact_size(vec2(24., 24.), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), help));
    hover(ui, &response);
    draw(ui, icon, r.center(), 18., ui.visuals().weak_text_color());
    response.on_hover_text(help)
}
pub fn row_name(ui: &Ui, text: &str, rect: Rect, selected: bool) {
    let family = if selected {
        FontFamily::Name("Semibold".into())
    } else {
        FontFamily::Proportional
    };
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.into(),
        FontId::new(13., family),
        ui.visuals().text_color(),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: rect.width().max(1.),
        max_rows: 1,
        ..Default::default()
    };
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        pos2(rect.left(), rect.center().y - galley.size().y / 2.),
        galley,
        ui.visuals().text_color(),
    );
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
    let label = ui.small(title);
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
    row_name(ui, name, label, false);
    let c = pos2(r.right() - 12., r.center().y);
    ui.painter().add(Shape::line(
        vec![c + vec2(-4., -2.), c + vec2(0., 2.), c + vec2(4., -2.)],
        style.fg_stroke,
    ));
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
        painter.rect_filled(rect, 6., ui.visuals().widgets.hovered.weak_bg_fill);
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
    let stroke = Stroke::new(1.5_f32, ink);
    if trigger {
        painter.line_segment([end + vec2(-3.5, -1.5), end + vec2(0., 2.)], stroke);
        painter.line_segment([end + vec2(0., 2.), end + vec2(3.5, -1.5)], stroke);
    } else if selected {
        painter.line_segment([end + vec2(-4., 0.), end + vec2(-1., 3.)], stroke);
        painter.line_segment([end + vec2(-1., 3.), end + vec2(5., -4.)], stroke);
    }
    response
}
