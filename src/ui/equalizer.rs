//! The equalizer's controls, in Settings and in a popup over the player bar.

use egui::{Align, CornerRadius, Frame, Layout, Margin, Rect, Vec2, pos2};

use super::widgets;
use crate::app::App;
use crate::i18n::{gettext, pgettext};
use crate::model::{Action, Page};
use crate::theme::{self, Icon, Palette};

pub const BUTTON_RECT_ID: &str = "equalizer-button-rect";
/// Room for the preamp and ten bands side by side.
const POPUP_WIDTH: f32 = 484.0;

/// The popup over the player bar's equalizer button.
#[cfg(all(windows, feature = "soloist-native-audio"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum CableCheck {
    Pending,
    Ready,
    Failed,
}

#[cfg(all(windows, feature = "soloist-native-audio"))]
pub(crate) fn windows_route(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette;
    let ctx = ui.ctx().clone();
    let chosen = app.settings.soloist_cable;
    let native = app.settings.soloist_session_eq;
    let active = app.audio_processing_available();
    let status = if native && active {
        "Soloist · обработка WASAPI активна"
    } else if chosen && active {
        "Soloist · VB-CABLE → эквалайзер → основной выход Windows"
    } else if native {
        "WASAPI · ожидаю звук локального Soloist. При пропадании звука верни прямой вывод."
    } else if chosen {
        "VB-CABLE · ожидаю звук локального Soloist. Отключи мониторинг кабеля, чтобы избежать эха."
    } else {
        "Для EQ без кабеля Spotirust ослабляет прямой звук своего Soloist и выводит обработанный сигнал на основное устройство Windows. Возможна задержка."
    };
    theme::paragraph(ui, status, p.secondary);
    let key = egui::Id::unique("eq-cable-check");
    let state = ctx.data(|d| d.get_temp::<CableCheck>(key));
    let mut next = None;
    ui.horizontal_wrapped(|ui| {
        if theme::pill_button(ui, &p, "WASAPI · без кабеля", native).clicked() && !native
        {
            next = Some((true, false));
        }
        if native || chosen {
            if theme::pill_button(ui, &p, "Вернуть прямой звук", false).clicked() {
                next = Some((false, false));
            }
        } else if state == Some(CableCheck::Ready) {
            next = Some((false, true));
        } else if state == Some(CableCheck::Pending) {
            theme::spinner(ui, 18., p.text);
        } else if theme::pill_button(ui, &p, "Подключить VB-CABLE", false).clicked() {
            ctx.data_mut(|d| d.insert_temp(key, CableCheck::Pending));
            let gui = ctx.clone();
            std::thread::spawn(move || {
                let result = if crate::soloist::cable_available() {
                    CableCheck::Ready
                } else {
                    CableCheck::Failed
                };
                gui.data_mut(|d| {
                    if d.get_temp::<CableCheck>(key) == Some(CableCheck::Pending) {
                        d.insert_temp(key, result);
                    }
                });
                gui.request_repaint();
            });
        }
    });
    if let Some((session, cable)) = next {
        app.settings.soloist_cable = cable;
        app.settings.soloist_session_eq = session;
        app.backend.soloist_output_volume.set_cable(cable);
        app.backend.soloist_output_volume.set_session_eq(session);
        app.soloist_prefs_changed = Some(std::time::Instant::now());
        app.actions.push(Action::SettingsChanged);
        ctx.data_mut(|d| d.remove::<CableCheck>(key));
    }
    theme::subtle(ui, &p, "Смена режима перезапустит Soloist.");
    if state == Some(CableCheck::Failed) {
        theme::paragraph(
            ui,
            "Не удалось открыть CABLE Input или основной выход Windows.",
            p.secondary,
        );
    }
    if !native && !chosen {
        theme::paragraph(
            ui,
            "При выборе VB-CABLE другие приложения смогут слушать CABLE Output.",
            p.secondary,
        );
    }
}

pub fn popup(app: &mut App, ctx: &egui::Context) {
    if !app.show_equalizer {
        return;
    }
    let palette = app.palette;
    let locale = app.locale;
    let screen = ctx.content_rect();
    let button = ctx
        .data(|data| data.get_temp::<Rect>(egui::Id::unique(BUTTON_RECT_ID)))
        .unwrap_or_else(|| Rect::from_min_size(screen.right_bottom(), Vec2::ZERO));
    let width = POPUP_WIDTH.min(screen.width() - 48.0);
    let position = pos2(
        (button.right() - width).max(8.0),
        (button.top() - 12.0).max(8.0),
    );
    let area = egui::Area::new(egui::Id::unique("equalizer-popup"))
        .order(egui::Order::Foreground)
        .fixed_pos(position)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .show(ctx, |ui| {
            widgets::menu_frame(&palette).show(ui, |ui| {
                ui.set_width(width);
                let title = gettext(locale, "Equalizer");
                let available = app.audio_processing_available()
                    || (cfg!(all(windows, feature = "soloist-native-audio")) && app.settings.soloist_enabled
                      && (app.settings.soloist_cable || app.settings.soloist_session_eq));
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    theme::text(ui, title.as_ref(), theme::bold(16.0), palette.text);
                    if available {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(6.0);
                            let mut on = app.settings.eq_on;
                            if widgets::switch(ui, &palette, &title, &mut on).changed() {
                                app.actions.push(Action::ToggleEq);
                            }
                        });
                    }
                });
                ui.add_space(6.0);
                #[cfg(all(windows,feature="soloist-native-audio"))]
                if app.settings.soloist_enabled {
                    windows_route(app,ui);
                    if !available && !app.settings.soloist_session_eq && !app.settings.soloist_cable {return;}
                }
                if !available {
                    // Settings leaves the section out then, so this is the
                    // only place that says why.
                    theme::paragraph(
                        ui,
                        &gettext(
                            locale,
                            "The equalizer works with the built-in player. To use it, turn off Soloist in Settings.",
                        ),
                        palette.secondary,
                    );
                    ui.add_space(8.0);
                    if theme::pill_button(ui, &palette, &gettext(locale, "Settings"), false)
                        .clicked()
                    {
                        app.show_equalizer = false;
                        app.actions.push(Action::Open(Page::Settings));
                    }
                    return;
                }
                // The sliders first, as the presets fill many rows and are
                // what may scroll in a low window.
                let room = (position.y - screen.top() - if app.settings.soloist_enabled {202.0} else {70.0}).max(120.0);
                egui::ScrollArea::vertical()
                    .min_scrolled_height(room)
                    .max_height(room)
                    .show(ui, |ui| {
                        sliders(app, ui);
                        ui.add_space(12.0);
                        presets(app, ui);
                    });
            });
        });
    let shown = area.response.rect;
    let clicked_outside = ctx.input(|input| {
        input.pointer.any_pressed()
            && input
                .pointer
                .interact_pos()
                .is_some_and(|pos| !shown.contains(pos) && !button.contains(pos))
    });
    if clicked_outside {
        app.show_equalizer = false;
    }
}

/// The presets, and saving one of your own.
pub fn presets(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    // The built-in presets, then the ones saved here (#702), which
    // carry their preamp too and are the current one when both match.
    let built_in = crate::eq::PRESETS.len();
    let user_presets = app.settings.eq_user_presets.clone();
    let names: Vec<(usize, &str)> = crate::eq::PRESETS
        .iter()
        .map(|preset| preset.name)
        .chain(user_presets.iter().map(|preset| preset.name.as_str()))
        .enumerate()
        .collect();
    let current_user = user_presets.iter().position(|preset| {
        preset.bands_db == app.settings.eq_bands_db && preset.preamp_db == app.settings.eq_preamp_db
    });
    let current = current_user
        .map(|index| built_in + index)
        .or_else(|| {
            crate::eq::PRESETS
                .iter()
                .position(|preset| preset.bands_db == app.settings.eq_bands_db)
        })
        .unwrap_or(usize::MAX);
    if let Some(picked) = widgets::wrapped_chips(ui, &palette, &names, current) {
        app.actions.push(match picked.checked_sub(built_in) {
            Some(user) => Action::ApplyUserEqPreset(user_presets[user].name.clone()),
            None => Action::ApplyEqPreset(picked),
        });
    }
    ui.add_space(8.0);
    preset_controls(
        app,
        ui,
        current_user.map(|index| user_presets[index].name.as_str()),
    );
}

/// The curve, and the sliders that shape it.
pub fn sliders(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    eq_curve(ui, &palette, &crate::app::eq_settings(&app.settings));
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let on = app.settings.eq_on;
        let mut preamp = app.settings.eq_preamp_db;
        if eq_slider(
            ui,
            &palette,
            // Translators: short label under the equalizer's preamplifier slider.
            &pgettext(locale, "equalizer", "Pre"),
            &mut preamp,
            on,
        ) {
            app.actions.push(Action::SetEqPreamp(preamp));
        }
        for (band, hz) in crate::eq::BANDS.iter().enumerate() {
            let mut gain = app.settings.eq_bands_db[band];
            if eq_slider(ui, &palette, &hertz(*hz), &mut gain, on) {
                app.actions.push(Action::SetEqBand(band, gain));
            }
        }
    });
}

/// Saving the equalizer as a named preset, and deleting the saved preset
/// that is in use (#702).
pub fn preset_controls(app: &mut App, ui: &mut egui::Ui, current: Option<&str>) {
    let palette = app.palette;
    let locale = app.locale;
    let name_id = ui.make_persistent_id("eq-preset-name");
    let mut name = ui.data(|data| data.get_temp::<String>(name_id).unwrap_or_default());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(8.0);
        let field = Frame::new()
            .fill(palette.surface)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                widgets::text_edit(
                    ui,
                    locale,
                    egui::TextEdit::singleline(&mut name)
                        .hint_text(gettext(locale, "Preset name"))
                        .font(theme::regular(14.0))
                        .frame(egui::Frame::NONE)
                        .desired_width(160.0),
                )
            })
            .inner;
        let entered = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let ready = !name.trim().is_empty();
        let saved = ui
            .add_enabled_ui(ready, |ui| {
                theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Plus),
                    &gettext(locale, "Save preset"),
                    false,
                )
            })
            .inner
            .clicked();
        if ready && (saved || entered) {
            app.actions
                .push(Action::SaveEqPreset(name.trim().to_string()));
            name.clear();
        }
        if let Some(current) = current
            && theme::soft_button(
                ui,
                &palette,
                Some(Icon::Trash),
                // Translators: {name} is the name of an equalizer preset the user saved.
                &gettext(locale, "Delete “{name}”").replace("{name}", current),
                false,
            )
            .clicked()
        {
            app.actions
                .push(Action::DeleteEqPreset(current.to_string()));
        }
    });
    ui.data_mut(|data| data.insert_temp(name_id, name));
}

fn hertz(hz: f32) -> String {
    if hz >= 1000.0 {
        format!("{}K", (hz / 1000.0).round() as u32)
    } else {
        format!("{}", hz.round() as u32)
    }
}

/// One vertical slider in the app's own style: the track filled from
/// 0 dB, the handle in the middle when flat, a double-click to put it
/// back there. Returns whether it moved.
fn eq_slider(ui: &mut egui::Ui, palette: &Palette, label: &str, value: &mut f32, on: bool) -> bool {
    use egui::{Rect, Stroke, pos2, vec2};
    let range = crate::eq::RANGE_DB;
    ui.vertical(|ui| {
        let (rect, response) =
            ui.allocate_exact_size(vec2(30.0, 118.0), egui::Sense::click_and_drag());
        let track = Rect::from_center_size(rect.center(), vec2(4.0, rect.height() - 20.0));
        let y_of = |db: f32| track.bottom() - (db + range) / (2.0 * range) * track.height();
        let mut changed = false;
        if response.double_clicked() {
            *value = 0.0;
            changed = true;
        } else if (response.dragged() || response.clicked())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let db = (track.bottom() - pos.y) / track.height() * 2.0 * range - range;
            let db = (db.clamp(-range, range) * 10.0).round() / 10.0;
            if db != *value {
                *value = db;
                changed = true;
            }
        }
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            painter.rect_filled(track, 2.0, palette.surface_active);
            let fill = if on { palette.accent } else { palette.dim };
            let (top, bottom) = (y_of(value.max(0.0)), y_of(value.min(0.0)));
            painter.rect_filled(
                Rect::from_min_max(pos2(track.left(), top), pos2(track.right(), bottom)),
                2.0,
                fill,
            );
            painter.hline(
                (track.left() - 3.0)..=(track.right() + 3.0),
                y_of(0.0),
                Stroke::new(1.0, palette.dim),
            );
            let handle = pos2(track.center().x, y_of(*value));
            painter.circle_filled(handle, 7.0, palette.text);
            if response.hovered() || response.dragged() {
                painter.text(
                    pos2(track.center().x, rect.top() + 2.0),
                    egui::Align2::CENTER_TOP,
                    format!("{value:+.1}"),
                    theme::regular(11.0),
                    palette.secondary,
                );
            }
        }
        theme::text(ui, label, theme::regular(11.5), palette.secondary);
        changed
    })
    .inner
}

/// The equalizer's response over the audible range, the bands marked on
/// it: the shape says what a row of numbers cannot.
fn eq_curve(ui: &mut egui::Ui, palette: &Palette, settings: &crate::eq::EqSettings) {
    use egui::{Shape, Stroke, pos2, vec2};
    let width = ui.available_width().min(720.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 120.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, theme::RADIUS as f32, palette.surface);
    let plot = rect.shrink2(vec2(10.0, 12.0));
    let (low, high) = (20f32.log10(), 20_000f32.log10());
    let x_of = |hz: f32| plot.left() + (hz.log10() - low) / (high - low) * plot.width();
    let y_of = |db: f32| {
        plot.center().y
            - db.clamp(-crate::eq::RANGE_DB, crate::eq::RANGE_DB) / crate::eq::RANGE_DB
                * plot.height()
                / 2.0
    };
    for db in [-12.0, -6.0, 0.0, 6.0, 12.0] {
        let color = if db == 0.0 {
            palette.dim
        } else {
            palette.outline
        };
        painter.hline(plot.x_range(), y_of(db), Stroke::new(1.0, color));
    }
    for hz in crate::eq::BANDS {
        painter.vline(x_of(hz), plot.y_range(), Stroke::new(1.0, palette.outline));
    }
    let curve = settings.curve();
    let points: Vec<egui::Pos2> = (0..=240)
        .map(|step| {
            let t = step as f32 / 240.0;
            let hz = 10f32.powf(low + t * (high - low));
            pos2(plot.left() + t * plot.width(), y_of(curve.db_at(hz)))
        })
        .collect();
    let color = if settings.on {
        palette.accent
    } else {
        palette.dim
    };
    painter.add(Shape::line(points, Stroke::new(2.0, color)));
    for (hz, db) in crate::eq::BANDS.iter().zip(settings.bands_db) {
        painter.circle_filled(pos2(x_of(*hz), y_of(db + settings.preamp_db)), 3.0, color);
    }
}
