use eframe::egui::{self, *};
use std::{path::PathBuf, sync::Arc};

pub const BLUE: Color32 = Color32::from_rgb(0, 119, 247);
pub fn accent(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(63, 157, 255)
    } else {
        BLUE
    }
}
pub fn strong(text: &str, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, FontFamily::Name("Semibold".into())))
}
pub fn setup(ctx: &Context) {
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
        let dark = style.visuals.dark_mode;
        let gray = |light, darkgray| Color32::from_gray(if dark { darkgray } else { light });
        let ink = gray(29, 239);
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
        let visuals = &mut style.visuals;
        visuals.window_fill = gray(248, 43);
        visuals.panel_fill = gray(248, 43);
        visuals.faint_bg_color = gray(239, 49);
        visuals.extreme_bg_color = gray(255, 35);
        visuals.window_corner_radius = CornerRadius::same(9);
        visuals.window_stroke = Stroke::new(1., gray(201, 76));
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
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1., gray(213, 68));
        visuals.widgets.inactive.weak_bg_fill = gray(235, 57);
        visuals.widgets.inactive.bg_fill = gray(252, 52);
        visuals.widgets.inactive.bg_stroke = Stroke::new(1., gray(214, 72));
        visuals.widgets.hovered.weak_bg_fill = gray(226, 66);
        visuals.widgets.hovered.bg_fill = gray(245, 60);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1., gray(183, 90));
        visuals.widgets.active.weak_bg_fill = gray(215, 77);
        visuals.selection.bg_fill = if dark {
            Color32::from_rgb(28, 78, 127)
        } else {
            Color32::from_rgb(208, 228, 252)
        };
        visuals.selection.stroke = Stroke::new(1.5, if dark { Color32::LIGHT_BLUE } else { BLUE });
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
    ui.painter().circle_filled(knob, 7.4, Color32::WHITE);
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
    Plus,
    Copy,
    Edit,
    More,
    Close,
    Check,
    Network,
    Profiles,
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
        Icon::Plus => {
            line(v(-6., 0.), v(6., 0.));
            line(v(0., -6.), v(0., 6.));
        }
        Icon::Close => {
            line(v(-4.5, -4.5), v(4.5, 4.5));
            line(v(-4.5, 4.5), v(4.5, -4.5));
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
        Icon::Copy => {
            frame(-6., -6., 3., 3.);
            p.rect_filled(
                Rect::from_two_pos(v(-3., -3.), v(6., 6.)),
                2.,
                ui.visuals().panel_fill,
            );
            frame(-3., -3., 6., 6.);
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
        Icon::Profiles => {
            for (y, x) in [(-5., -3.), (0., 4.), (5., 0.)] {
                line(v(-7., y), v(7., y));
                p.circle_filled(v(x, y), size / 10., color);
            }
        }
        Icon::Network => {
            p.circle_stroke(center, size * 0.38, stroke);
            p.add(Shape::ellipse_stroke(
                center,
                vec2(size * 0.165, size * 0.38),
                stroke,
            ));
            line(v(-7., 0.), v(7., 0.));
        }
    }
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

pub fn profile_button(ui: &mut Ui, name: &str) -> Response {
    let label_width = ui
        .painter()
        .layout_no_wrap(
            name.to_owned(),
            FontId::proportional(13.),
            ui.visuals().text_color(),
        )
        .size()
        .x;
    let (r, response) = ui.allocate_exact_size(
        vec2((label_width + 35.).ceil().clamp(82., 190.), 24.),
        Sense::click(),
    );
    response.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::ComboBox,
            ui.is_enabled(),
            format!("Профиль: {name}"),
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
