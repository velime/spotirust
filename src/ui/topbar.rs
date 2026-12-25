//! Navigation arrows, search, and the account menu above every page.

use std::sync::Arc;

use egui::{Align, CornerRadius, Galley, Layout, Sense, Vec2, pos2, vec2};

use crate::api::models::pick_image;
use crate::app::App;
use crate::i18n::gettext;
use crate::model::{Action, BackgroundActivity, Page};
use crate::theme::{self, Icon, Palette};

const AVATAR_SIZE: f32 = 48.0;
const ICON_BUTTON_ICON: f32 = 18.0;
const ICON_BUTTON_SIZE: f32 = 30.0;
const SPINNER_SIZE: f32 = 15.0;
/// A badge is as tall as its text plus this, and as wide as its text plus
/// the icon and matching padding at both ends.
const BADGE_PADDING_Y: f32 = 12.0;
const BADGE_ICON_CENTER: f32 = 14.0;
const BADGE_TEXT_LEFT: f32 = 24.0;
/// The text starts 24 px in; leave 8 px after it to match the space before
/// the icon.
const BADGE_PADDING_X: f32 = BADGE_TEXT_LEFT + 8.0;

/// The minimum usable content column, independent of the window caption.
pub fn least_width(_ctx: &egui::Context) -> f32 {
    384.0
}

/// Keep Home and the field centred until a group of tools would collide.
fn search_bounds(width: f32, start: f32, end: f32) -> (f32, f32) {
    let length = (end - start).clamp(0.0, 530.0);
    (
        ((width - length) * 0.5).clamp(start, (end - length).max(start)),
        length,
    )
}

/// The account menu's width inside its hairline edge.
const ACCOUNT_MENU_WIDTH: f32 = 200.0;

/// Where the account menu's left edge goes so that it ends at the avatar's
/// right edge: `avatar` with its left moved there, on a whole pixel.
/// Lined up by its end, the menu was placed from the width it measured on
/// the last frame, and at a zoom such as 90% that width depends on where
/// the menu sits on the pixel grid, so each repaint moved it a pixel and
/// back. From its start, its place no longer depends on its width.
fn account_menu_anchor(avatar: egui::Rect, pixels_per_point: f32) -> egui::Rect {
    // The hairline edge takes a point on each side.
    let left = avatar.right() - ACCOUNT_MENU_WIDTH - 2.0;
    let left = (left * pixels_per_point).round() / pixels_per_point;
    egui::Rect::from_min_max(egui::pos2(left, avatar.top()), avatar.max)
}

/// A pill at the right end of the bar: an icon with its label, or the icon
/// alone once the bar is too narrow to spare the room for words.
fn badge(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    galley: Arc<Galley>,
    labels: bool,
) -> egui::Response {
    let height = galley.size().y + BADGE_PADDING_Y;
    let size = if labels {
        vec2(galley.size().x + BADGE_PADDING_X, height)
    } else {
        Vec2::splat(height)
    };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    // Collapsed to its icon the badge has no text on screen, so its label
    // reaches a screen reader as the widget's name.
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), galley.text())
    });
    ui.painter()
        .rect_filled(rect, CornerRadius::same(14), palette.surface_hover);
    let icon_center = if labels {
        pos2(rect.left() + BADGE_ICON_CENTER, rect.center().y)
    } else {
        rect.center()
    };
    icon.image(palette.accent, 13.0).paint_at(
        ui,
        egui::Rect::from_center_size(icon_center, Vec2::splat(13.0)),
    );
    if labels {
        ui.painter().galley(
            pos2(
                rect.left() + BADGE_TEXT_LEFT,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            palette.accent,
        );
    }
    response
}

fn nav_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::splat(32.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tooltip));
    if ui.is_rect_visible(rect) {
        let fill = if palette.dark {
            egui::Color32::from_black_alpha(90)
        } else {
            egui::Color32::from_black_alpha(20)
        };
        ui.painter().circle_filled(rect.center(), 16.0, fill);
        let color = if !enabled {
            palette.dim
        } else if response.hovered() || response.has_focus() {
            palette.text
        } else {
            palette.secondary
        };
        theme::paint_icon(ui, icon, rect, 20.0, color);
    }
    theme::focus_ring(ui, &response);
    if enabled {
        response.on_hover_text(tooltip)
    } else {
        response
    }
}

fn disc(ui: &mut egui::Ui, palette: &Palette, icon: Icon, label: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let hovered = response.hovered() || response.has_focus();
    ui.painter().circle_filled(
        rect.center(),
        24.0,
        if hovered {
            palette.surface_active
        } else {
            palette.surface_hover
        },
    );
    theme::paint_icon(
        ui,
        icon,
        rect,
        if hovered { 25.0 } else { 24.0 },
        palette.text,
    );
    theme::focus_ring(ui, &response);
    response
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn menu(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette;
    let locale = app.locale;
    let more = nav_button(ui, &p, Icon::Ellipsis, true, &gettext(locale, "Menu"));
    fastframe_ui::Menu::new()
        .min_width(208.0)
        .show(&more, |menu| {
            let toggle = if app.settings.sidebar_visible {
                gettext(locale, "Hide sidebar (Ctrl+B)")
            } else {
                gettext(locale, "Show sidebar (Ctrl+B)")
            };
            for (icon, label, action) in [
                (Icon::PanelLeft, toggle, Action::ToggleSidebar),
                (
                    Icon::Shrink,
                    gettext(locale, "Mini player (Ctrl+M)"),
                    Action::ToggleWinampWindow,
                ),
                (
                    Icon::Keyboard,
                    gettext(locale, "Keyboard shortcuts"),
                    Action::ShowDialog(crate::model::Dialog::Shortcuts),
                ),
                (Icon::Radio, gettext(locale, "DJ"), Action::Open(Page::Dj)),
                (
                    Icon::Download,
                    gettext(locale, "Downloads"),
                    Action::Open(Page::Downloads),
                ),
                (
                    Icon::ChartColumn,
                    gettext(locale, "Listening stats"),
                    Action::Open(Page::Stats),
                ),
                (
                    Icon::Settings,
                    gettext(locale, "Settings"),
                    Action::Open(Page::Settings),
                ),
            ] {
                if super::widgets::menu_item(menu, &p, Some(icon), &label) {
                    app.actions.push(action);
                }
            }
        });
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let width = ui.available_width();
    let footprint = fastframe_titlebar::footprint(ui.ctx(), theme::CUSTOM_TOP_BAR_HEIGHT);
    let left = ui.max_rect().left();
    let inset = theme::titlebar_inset(ui.ctx());
    ui.add_space(inset);
    ui.allocate_ui_with_layout(
        vec2(width, theme::top_bar_height()),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(19.0 + footprint.left);
            menu(app, ui);
            ui.add_space(19.0);
            if nav_button(
                ui,
                &palette,
                Icon::ChevronLeft,
                app.can_go_back(),
                &gettext(locale, "Back"),
            )
            .clicked()
            {
                app.actions.push(Action::Back);
            }
            if nav_button(
                ui,
                &palette,
                Icon::ChevronRight,
                app.can_go_forward(),
                &gettext(locale, "Forward"),
            )
            .clicked()
            {
                app.actions.push(Action::Forward);
            }
            ui.add_space(21.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            if width >= 1100.0 {
                if disc(
                    ui,
                    &palette,
                    Icon::Keyboard,
                    &gettext(locale, "Keyboard shortcuts"),
                )
                .clicked()
                {
                    app.actions
                        .push(Action::ShowDialog(crate::model::Dialog::Shortcuts));
                }
                if app.visualizers_available() {
                    if disc(
                        ui,
                        &palette,
                        Icon::AudioLines,
                        &gettext(locale, "MilkDrop visualiser (Ctrl+Shift+K)"),
                    )
                    .clicked()
                    {
                        app.actions.push(Action::ToggleWinampMilkdrop);
                    }
                } else if disc(
                    ui,
                    &palette,
                    Icon::AudioLines,
                    &gettext(locale, "Your top songs"),
                )
                .clicked()
                {
                    app.actions.push(Action::Open(Page::TopSongs));
                }
                if disc(
                    ui,
                    &palette,
                    Icon::ChartColumn,
                    &gettext(locale, "Listening stats"),
                )
                .clicked()
                {
                    app.actions.push(Action::Open(Page::Stats));
                }
                if disc(ui, &palette, Icon::Mic, &gettext(locale, "Lyrics")).clicked() {
                    app.actions.push(Action::ToggleLyricsPanel);
                }
                if disc(
                    ui,
                    &palette,
                    Icon::Library,
                    &gettext(locale, "Your Library"),
                )
                .clicked()
                {
                    app.actions.push(Action::ToggleSidebar);
                }
            } else if !app.settings.sidebar_visible
                && nav_button(
                    ui,
                    &palette,
                    Icon::PanelLeft,
                    true,
                    &gettext(locale, "Show sidebar (Ctrl+B)"),
                )
                .clicked()
            {
                app.actions.push(Action::ToggleSidebar);
            }

            let remote_now = app
                .now_playing()
                .filter(|now| !now.local && !app.targets_own_soloist());
            let device_icon = remote_now
                .as_ref()
                .and_then(|now| now.device_kind.as_deref())
                .map_or(Icon::Speaker, crate::ui::devices::device_icon);
            let device_galley = remote_now.map(|now| {
                let label = match now.device_name {
                    Some(device) => {
                        // Translators: {device} is the name of the device playing the music.
                        gettext(locale, "Playing on {device}").replace("{device}", &device)
                    }
                    None => gettext(locale, "Playing on another device").into_owned(),
                };
                ui.painter()
                    .layout_no_wrap(label, theme::medium(12.5), palette.accent)
            });
            let update = app.update.clone();
            let update_galley = update.as_ref().map(|update| {
                let label = match &app.update_download {
                    crate::updates::DownloadState::Ready(_) => {
                        gettext(locale, "Update ready").into_owned()
                    }
                    crate::updates::DownloadState::Downloading { .. } => {
                        gettext(locale, "Downloading update…").into_owned()
                    }
                    _ => {
                        // Translators: {version} is a version number such as 1.2.0.
                        gettext(locale, "Update to {version}").replace("{version}", &update.version)
                    }
                };
                ui.painter()
                    .layout_no_wrap(label, theme::medium(12.5), palette.accent)
            });
            // Ask once, so the bar reserves room for exactly the spinner it
            // then draws.
            let activity = app.background_activity();
            let downloads = !app.downloads.entries().is_empty() || app.downloads.reading > 0;
            // Account, friends and notifications remain on the far right.
            let right_inset = if footprint.right > 0.0 {
                footprint.right + 37.0
            } else {
                16.0
            };
            let controls = right_inset
                + 144.0
                + if app.network_reachable { 0.0 } else { 42.0 }
                + if activity.is_some() { 24.0 } else { 0.0 }
                + if downloads { 36.0 } else { 0.0 };
            let labels_width = device_galley
                .as_ref()
                .map_or(0.0, |g| g.size().x + BADGE_PADDING_X + 8.0)
                + update_galley
                    .as_ref()
                    .map_or(0.0, |g| g.size().x + BADGE_PADDING_X + 8.0);
            let labels = width * 0.5 - 265.0 >= controls + labels_width;
            let badges = if labels {
                labels_width
            } else {
                40.0 * (usize::from(device_galley.is_some()) + usize::from(update_galley.is_some()))
                    as f32
            };
            let start = ui.cursor().left() - left;
            let (x, length) = search_bounds(width, start, width - controls - badges);
            ui.add_space(x - start);
            if disc(
                ui,
                &palette,
                if matches!(app.page(), Page::Home) {
                    Icon::HomeSolid
                } else {
                    Icon::House
                },
                &gettext(locale, "Home"),
            )
            .clicked()
            {
                app.actions.push(Action::Open(Page::Home));
            }
            let search_width = (length - 56.0).max(86.0);
            let search_x = ui.cursor().left();
            let id = egui::Id::unique("global-search");
            let before = app.search.query.clone();
            if app.search.focus_requested {
                app.search.focus_requested = false;
                // As in browsers, select the query on focus so typing replaces
                // it. Apply the selection before the field draws: egui handles
                // typed text inside `TextEdit::show`, so a character arriving
                // this frame must already see the selection.
                let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                let end = app.search.query.chars().count();
                if end > 0 {
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(end),
                        )));
                    state.store(ui.ctx(), id);
                }
                ui.memory_mut(|memory| memory.request_focus(id));
            }
            let selected = egui::TextEdit::load_state(ui.ctx(), id)
                .and_then(|state| state.cursor.char_range())
                .is_some_and(|range| !range.is_empty());
            let response = super::widgets::search_field(
                ui,
                &palette,
                app.locale,
                id,
                &mut app.search.query,
                &gettext(locale, "What do you want to play?"),
                search_width,
            );
            // Clear empties the field and hands it focus in the same frame.
            // Neither should leave the page: only typing a query does.
            let cleared = app.search.query.is_empty() && !before.is_empty();
            if response.gained_focus() && !cleared && !matches!(app.page(), Page::Search) {
                app.actions.push(Action::Open(Page::Search));
            }
            if app.search.query != before {
                // Typing over a selection, or emptying the field, starts a
                // new query rather than editing the last one.
                if selected || app.search.query.is_empty() {
                    app.actions.push(Action::EndSearchRun);
                }
                app.search.typed_at = Some(std::time::Instant::now());
                if !cleared && !matches!(app.page(), Page::Search) {
                    app.actions.push(Action::Open(Page::Search));
                }
            }
            if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                let query = app.search.query.clone();
                app.actions.push(Action::Search(query));
            }
            if response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                response.surrender_focus();
            }

            if search_width >= 240.0 {
                let x = search_x + search_width - 53.0;
                let cy = ui.max_rect().center().y;
                ui.painter().vline(
                    x,
                    (cy - 12.0)..=(cy + 12.0),
                    egui::Stroke::new(1.0, palette.dim),
                );
                let cell = egui::Rect::from_center_size(pos2(x + 25.0, cy), Vec2::splat(40.0));
                if theme::icon_button_in_cell(
                    ui,
                    id.with("browse"),
                    cell,
                    Icon::Browse,
                    24.0,
                    palette.text,
                    palette.secondary,
                    false,
                    &gettext(locale, "Browse"),
                )
                .clicked()
                {
                    app.actions.push(Action::Open(Page::Search));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(right_inset);
                // Account.
                let (name, avatar) = app
                    .user
                    .as_ref()
                    .map(|user| {
                        (
                            user.name().to_string(),
                            pick_image(&user.images, app.art_px(32.0)).map(str::to_string),
                        )
                    })
                    .unwrap_or_default();
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::splat(AVATAR_SIZE), Sense::click());
                let account_label = if name.is_empty() {
                    gettext(locale, "Account")
                } else {
                    name.as_str().into()
                };
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &account_label)
                });
                if ui.is_rect_visible(rect) {
                    let fill = if response.hovered() || response.has_focus() {
                        palette.surface_active
                    } else {
                        palette.surface_hover
                    };
                    ui.painter().circle_filled(rect.center(), 24.0, fill);
                    let inner = egui::Rect::from_center_size(rect.center(), Vec2::splat(32.0));
                    match avatar.as_deref() {
                        Some(url) => super::widgets::paint_cover(
                            ui,
                            &palette,
                            Some(url),
                            inner,
                            16.0,
                            Icon::User,
                            Some(app.backend.art()),
                        ),
                        None => {
                            let initial = name
                                .chars()
                                .next()
                                .unwrap_or('?')
                                .to_uppercase()
                                .to_string();
                            ui.painter()
                                .circle_filled(inner.center(), 16.0, palette.accent);
                            ui.painter().text(
                                inner.center(),
                                egui::Align2::CENTER_CENTER,
                                initial,
                                theme::bold(13.0),
                                palette.on_accent,
                            );
                        }
                    }
                }
                theme::focus_ring(ui, &response);
                let response = response.on_hover_text(&name);
                let anchor = account_menu_anchor(response.rect, ui.ctx().pixels_per_point());
                fastframe_ui::Menu::new()
                    .min_width(ACCOUNT_MENU_WIDTH)
                    .max_width(ACCOUNT_MENU_WIDTH)
                    .placement(fastframe_ui::PopoverPlacement::BottomStart)
                    .show_beside(&response, anchor, |menu| {
                        let ui = menu.ui();
                        ui.add_space(4.0);
                        // The plan sits right under the name, as one block:
                        // a row of its own each would put a control's height
                        // between them (#1038).
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                theme::text(ui, &name, theme::semibold(14.0), palette.text);
                                if let Some(product) =
                                    app.user.as_ref().and_then(|user| user.product.clone())
                                {
                                    theme::text(
                                        ui,
                                        capitalize(&product),
                                        theme::regular(12.0),
                                        palette.secondary,
                                    );
                                }
                            });
                        });
                        let ui = menu;
                        super::widgets::menu_separator(ui, &palette);
                        if super::widgets::menu_item(
                            ui,
                            &palette,
                            Some(Icon::Settings),
                            &gettext(locale, "Settings"),
                        ) {
                            app.actions.push(Action::Open(Page::Settings));
                        }
                        if super::widgets::menu_item(
                            ui,
                            &palette,
                            Some(Icon::Info),
                            &gettext(locale, "Keyboard shortcuts"),
                        ) {
                            app.actions
                                .push(Action::ShowDialog(crate::model::Dialog::Shortcuts));
                        }
                        super::widgets::menu_separator(ui, &palette);
                        if super::widgets::menu_item(
                            ui,
                            &palette,
                            Some(Icon::LogOut),
                            &gettext(locale, "Sign out"),
                        ) {
                            app.actions.push(Action::SignOut);
                        }
                    });
                if !app.network_reachable {
                    ui.add_space(4.0);
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::splat(ICON_BUTTON_SIZE), Sense::hover());
                    if ui.is_rect_visible(rect) {
                        let fill = if response.hovered() {
                            if palette.dark {
                                egui::Color32::from_rgb(38, 110, 205)
                            } else {
                                egui::Color32::from_rgb(66, 133, 244)
                            }
                        } else if palette.dark {
                            egui::Color32::from_rgb(28, 92, 178)
                        } else {
                            egui::Color32::from_rgb(41, 121, 255)
                        };
                        ui.painter().circle_filled(rect.center(), 14.5, fill);
                        theme::paint_icon(
                            ui,
                            Icon::WifiOff,
                            rect,
                            ICON_BUTTON_ICON,
                            egui::Color32::WHITE,
                        );
                    }
                    response.on_hover_text(gettext(
                        locale,
                        "Spotifast is offline. Reconnecting automatically when connection returns.",
                    ));
                }
                if theme::icon_button(
                    ui,
                    Icon::Users,
                    ICON_BUTTON_ICON,
                    palette.text,
                    palette.secondary,
                    &gettext(locale, "Listening activity"),
                )
                .clicked()
                {
                    app.actions.push(Action::ToggleFriendsPanel);
                }
                if theme::icon_button(
                    ui,
                    Icon::Bell,
                    ICON_BUTTON_ICON,
                    palette.text,
                    palette.secondary,
                    &gettext(locale, "New releases"),
                )
                .clicked()
                {
                    app.actions.push(Action::Open(Page::NewReleases));
                }
                // Shown once something was downloaded; the menu has it always.
                if downloads {
                    let response = theme::icon_button(
                        ui,
                        Icon::Download,
                        ICON_BUTTON_ICON,
                        palette.text,
                        palette.secondary,
                        &gettext(locale, "Downloads"),
                    );
                    if app.downloads.unfinished() > 0 {
                        ui.painter().circle_filled(
                            response.rect.center_bottom() + vec2(0.0, 1.0),
                            2.5,
                            palette.accent,
                        );
                    }
                    if response.clicked() {
                        app.actions.push(Action::Open(Page::Downloads));
                    }
                }
                // A quiet spinner once the app has been at something in the
                // background for a while, long enough that fast requests
                // never flash it.
                if let Some(activity) = activity {
                    let hint = match activity {
                        BackgroundActivity::Library => gettext(locale, "Updating your library…"),
                        BackgroundActivity::Updates => gettext(locale, "Checking for updates…"),
                        BackgroundActivity::Spotify => gettext(locale, "Waiting for Spotify…"),
                    };
                    theme::spinner(ui, SPINNER_SIZE, palette.secondary)
                        .on_hover_text(hint.as_ref());
                }
                // Where playback is.
                if let Some(galley) = device_galley {
                    let device = galley.text().to_owned();
                    let response = badge(ui, &palette, device_icon, galley, labels);
                    // Without its label the badge still has to say where
                    // playback went.
                    let response = if labels {
                        response
                    } else {
                        response.on_hover_text(device)
                    };
                    if response.clicked() {
                        app.actions.push(Action::ToggleDevicesPopup);
                    }
                }
                // A newer release. Most people never visit a releases page,
                // so the app says so, quietly, until they do.
                if let (Some(galley), Some(update)) = (update_galley, update)
                    && badge(ui, &palette, Icon::Info, galley, labels)
                        .on_hover_text(
                            // Translators: {version} is a version number such as 1.2.0.
                            gettext(locale, "Version {version} is available.")
                                .replace("{version}", &update.version),
                        )
                        .clicked()
                {
                    app.actions.push(Action::ShowUpdate);
                }
            });
        },
    );
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_is_centred_on_the_desktop_and_respects_both_tool_groups() {
        assert_eq!(search_bounds(1920.0, 379.0, 1626.0), (695.0, 530.0));
        for w in 760..2200 {
            let start = if w >= 1100 { 379.0 } else { 195.0 };
            let end = w as f32 - 440.0;
            let (x, size) = search_bounds(w as f32, start, end);
            assert!(x >= start && x + size <= end && size <= 530.0);
        }
    }

    #[test]
    fn badge_leaves_matching_end_padding() {
        let ctx = egui::Context::default();
        let palette = Palette::dark();
        let mut rect = egui::Rect::NOTHING;
        let mut text_width = 0.0;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let galley = ui.painter().layout_no_wrap(
                "Playing on ZenbookS16".into(),
                theme::medium(12.5),
                palette.accent,
            );
            text_width = galley.size().x;
            rect = badge(ui, &palette, Icon::Laptop, galley, true).rect;
        });
        output.textures_delta.clear();
        let right_padding = rect.width() - (BADGE_TEXT_LEFT + text_width);
        let left_icon_box_padding = BADGE_ICON_CENTER - 13.0 / 2.0;
        assert_eq!(right_padding, 8.0);
        assert!((right_padding - left_icon_box_padding).abs() <= 0.5);
    }
}
