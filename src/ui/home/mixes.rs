//! Personal playlists and top mixes. The visible cover begins at the same
//! inset as the quick tiles. Only the hover background extends into the margin.

use super::*;
use egui::{Frame, Id, Margin, ScrollArea, Ui, scroll_area::ScrollBarVisibility};

const PAD: f32 = 12.0;
const ART: f32 = widgets::CARD_ART;
const CARD: f32 = widgets::CARD_WIDTH;
const HEIGHT: f32 = CARD + 52.0;

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let palette = app.palette;
    let saved = app.library.playlists.get().into_iter().flatten();
    let mut personal = app.home.made_for_you.get().cloned().unwrap_or_default();
    let mut top = app.home.top_mixes.get().cloned().unwrap_or_default();
    let mut ids = personal
        .iter()
        .chain(&top)
        .map(|p| p.id.clone())
        .collect::<std::collections::HashSet<_>>();
    for playlist in saved {
        if ids.contains(&playlist.id) {
            continue;
        }
        let name = playlist.name.to_lowercase();
        let daily = [
            "daily mix",
            "микс дня",
            "радар новинок",
            "release radar",
            "discover weekly",
            "открытия недели",
            "on repeat",
            "на повторе",
            "repeat rewind",
        ]
        .iter()
        .any(|key| name.contains(key));
        let mix = name.contains("mix") || name.contains("микс");
        if !daily && !mix {
            continue;
        }
        ids.insert(playlist.id.clone());
        if daily {
            personal.push(playlist.clone());
        } else {
            top.push(playlist.clone());
        }
    }
    let display = if personal.is_empty() || matches!(app.home.made_for_you, Loadable::Loading) {
        app.home.made_for_you.clone()
    } else {
        Loadable::Loaded(personal)
    };
    match display {
        Loadable::Loaded(playlists) => {
            shelf(app, ui, "made-for-you", &playlists, true);
        }
        Loadable::Failed(error) => {
            theme::section_title(ui, &palette, &gettext(app.locale, "Made for you"));
            widgets::error_row(ui, app, &error, Some(Page::Home));
            ui.add_space(16.0);
        }
        Loadable::Loading | Loadable::NotLoaded => {
            heading(app, ui, "made-for-you", true, 0);
            ScrollArea::horizontal()
                .id_salt("made-for-you-loading")
                .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        widgets::skeleton_cards(ui, &palette, app.locale, 7, false);
                    });
                });
            ui.add_space(24.0);
        }
    }

    if !top.is_empty() {
        shelf(app, ui, "top-mixes", &top, false);
    }
    if app.home.made_for_you.get().is_none_or(|v| v.is_empty())
        || app.home.top_mixes.get().is_none_or(|v| v.is_empty())
    {
        let local: Vec<_> = app
            .library
            .playlists
            .get()
            .into_iter()
            .flatten()
            .filter(|p| !ids.contains(&p.id))
            .take(20)
            .cloned()
            .collect();
        if !local.is_empty() {
            shelf(app, ui, "personal-library", &local, false);
        }
    }
}

fn heading(app: &App, ui: &mut Ui, id: &str, personal: bool, count: usize) -> bool {
    let palette = app.palette;
    let locale = app.locale;
    let name = app
        .user
        .as_ref()
        .map(|user| user.name())
        .filter(|name| !name.is_empty());
    let title = if id == "personal-library" {
        std::borrow::Cow::Borrowed("Твои плейлисты")
    } else {
        match (personal, name) {
            (true, Some(name)) => {
                let (line, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                crate::bidi::paint_line(
                    ui.painter(),
                    line.left(),
                    line.right(),
                    line.center().y,
                    &gettext(locale, "Made for you,"),
                    theme::medium(12.0),
                    palette.text,
                );
                std::borrow::Cow::Borrowed(name)
            }
            (true, None) => gettext(locale, "Made for you"),
            (false, _) => gettext(locale, "Your top mixes"),
        }
    };
    let key = ui.make_persistent_id((id, "expanded"));
    let mut expanded = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(key))
        .unwrap_or_default();
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(width, 32.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            if width + 2.0 * PAD < count as f32 * CARD {
                let action = if expanded {
                    gettext(locale, "Show less")
                } else {
                    gettext(locale, "Show all")
                };
                ui.add_space(8.0);
                if theme::link(ui, action, theme::bold(14.0), palette.text).clicked() {
                    expanded = !expanded;
                    ui.ctx().data_mut(|data| data.insert_temp(key, expanded));
                }
            } else {
                expanded = false;
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                theme::text(ui, title, theme::bold(24.0), palette.text);
            });
        },
    );
    ui.add_space(6.0);
    expanded
}

fn shelf(app: &mut App, ui: &mut Ui, id: &str, playlists: &[Playlist], personal: bool) {
    let count = playlists.len() + usize::from(personal);
    let expanded = heading(app, ui, id, personal, count);
    let gutter = (ui.clip_rect().right() - ui.max_rect().right()).clamp(PAD, 40.0);
    Frame::new()
        .outer_margin(Margin {
            left: -(PAD as i8),
            right: -(if expanded { PAD } else { gutter } as i8),
            ..Margin::ZERO
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            if expanded {
                ui.horizontal_wrapped(|ui| {
                    if personal {
                        dj_card(app, ui);
                    }
                    for playlist in playlists {
                        card(app, ui, id, playlist);
                    }
                });
            } else {
                carousel(app, ui, id, playlists, personal);
            }
        });
    ui.add_space(24.0);
}

fn carousel(app: &mut App, ui: &mut Ui, id: &str, playlists: &[Playlist], personal: bool) {
    let key = ui.make_persistent_id((id, "scroll-to"));
    let mut area = ScrollArea::horizontal()
        .auto_shrink([false, true])
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden);
    if let Some(x) = ui.ctx().data_mut(|data| data.remove_temp::<f32>(key)) {
        area = area.horizontal_scroll_offset(x);
    }
    let row = crate::autoscroll::show(ui, id, area, egui::Vec2b::new(true, false), |ui| {
        ui.horizontal(|ui| {
            if personal {
                dj_card(app, ui);
            }
            for playlist in playlists {
                card(app, ui, id, playlist);
            }
        });
    });
    let bounds = row.inner_rect;
    let limit = (row.content_size.x - bounds.width()).max(0.0);
    if limit <= 0.0 || !ui.is_rect_visible(bounds) {
        return;
    }
    let offset = row.state.clamped_offset().x;
    let step = (bounds.width() / CARD).floor().max(1.0) * CARD;
    for (forward, visible, x, icon, label) in [
        (
            false,
            offset > 0.5,
            bounds.left() + 24.0,
            Icon::ChevronLeft,
            gettext(app.locale, "Previous"),
        ),
        (
            true,
            offset < limit - 0.5,
            bounds.right() - 24.0,
            Icon::ChevronRight,
            gettext(app.locale, "Next"),
        ),
    ] {
        if !visible {
            continue;
        }
        let button = Rect::from_center_size(pos2(x, bounds.center().y), Vec2::splat(32.0));
        if shelf_arrow(ui, key.with(forward), app, button, icon, &label) {
            let x = (offset + if forward { step } else { -step }).clamp(0.0, limit);
            ui.ctx().data_mut(|data| data.insert_temp(key, x));
            ui.ctx().request_repaint();
        }
    }
}

fn shelf_arrow(ui: &Ui, id: Id, app: &App, button: Rect, icon: Icon, label: &str) -> bool {
    let palette = app.palette;
    theme::circle_button_in_cell(
        ui,
        id,
        button,
        icon,
        32.0,
        palette.surface_hover,
        palette.surface_active,
        palette.text,
        label,
    )
    .clicked()
}

/// The DJ, first among what is made for the listener.
fn dj_card(app: &mut App, ui: &mut Ui) {
    let (rect, response) = ui.allocate_exact_size(vec2(CARD, HEIGHT), Sense::click());
    let palette = app.palette;
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            ui.is_enabled(),
            gettext(app.locale, "DJ"),
        )
    });
    crate::autoscroll::row(ui, &response);
    theme::focus_ring(ui, &response);
    if !ui.is_rect_visible(rect) {
        return;
    }
    let hovered = ui.rect_contains_pointer(rect);
    let cover = Rect::from_min_size(rect.min + Vec2::splat(PAD), Vec2::splat(ART));
    if hovered {
        let fill = if palette.dark {
            palette.text.gamma_multiply(0.38)
        } else {
            palette.surface_hover
        };
        ui.painter().rect_filled(rect, 6.0, fill);
    }
    let busy = app.dj.waiting || app.local.dj_speaking;
    super::super::dj::cover(ui, cover, 6.0, busy || hovered);
    let ink = if palette.dark {
        palette.text.gamma_multiply(0.94)
    } else {
        palette.secondary
    };
    let caption = gettext(app.locale, "Songs picked for you, a few at a time");
    let text = widgets::ellipsized(ui, &caption, theme::medium(14.0), ink, ART, 2);
    let area = Rect::from_min_size(cover.left_bottom() + vec2(0.0, 12.0), vec2(ART, 42.0));
    let pos = crate::bidi::galley_pos(area, &text);
    ui.painter().with_clip_rect(area).galley(pos, text, ink);
    let button = Rect::from_center_size(cover.max - Vec2::splat(32.0), Vec2::splat(48.0));
    let play = hovered && super::super::dj::play_button(app, ui, response.id.with("play"), button);
    if !play && response.clicked() {
        app.actions.push(Action::Open(Page::Dj));
    }
}

fn card(app: &mut App, ui: &mut Ui, shelf: &str, playlist: &Playlist) {
    let (rect, response) = ui.allocate_exact_size(vec2(CARD, HEIGHT), Sense::click());
    let palette = app.palette;
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &playlist.name)
    });
    crate::autoscroll::row(ui, &response);
    theme::focus_ring(ui, &response);
    if !ui.is_rect_visible(rect) {
        return;
    }
    let hovered = ui.rect_contains_pointer(rect);
    let cover = Rect::from_min_size(rect.min + Vec2::splat(PAD), Vec2::splat(ART));
    if hovered {
        let fill = if palette.dark {
            palette.text.gamma_multiply(0.38)
        } else {
            palette.surface_hover
        };
        ui.painter().rect_filled(rect, 6.0, fill);
        widgets::paint_shadow(ui, &palette, cover, 6.0);
    }
    let image = pick_image(&playlist.images, app.art_px(ART));
    widgets::paint_cover(
        ui,
        &palette,
        image,
        cover,
        6.0,
        Icon::Music,
        Some(app.backend.art()),
    );

    // Spotify's artwork already carries the mix name. Leave the art intact
    // and use the two lines below it for the artists supplied with the mix.
    let caption = playlist
        .description
        .as_deref()
        .map(crate::util::strip_html)
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| playlist.name.clone());
    if caption != playlist.name {
        response.clone().on_hover_text(&playlist.name);
    }
    let ink = if palette.dark {
        palette.text.gamma_multiply(0.94)
    } else {
        palette.secondary
    };
    let text = widgets::ellipsized(ui, &caption, theme::medium(14.0), ink, ART, 2);
    let area = Rect::from_min_size(cover.left_bottom() + vec2(0.0, 12.0), vec2(ART, 42.0));
    let pos = crate::bidi::galley_pos(area, &text);
    ui.painter().with_clip_rect(area).galley(pos, text, ink);

    let current = app.playing_context_uri().as_deref() == Some(playlist.uri.as_str());
    let playing = current && app.believed_playing();
    let play = hovered
        && !playlist.uri.is_empty()
        && theme::circle_button_in_cell(
            ui,
            response.id.with("play"),
            Rect::from_center_size(cover.max - Vec2::splat(32.0), Vec2::splat(48.0)),
            if playing {
                Icon::PauseFilled
            } else {
                Icon::PlayFilled
            },
            48.0,
            palette.text,
            palette.text_hover(),
            palette.window,
            &gettext(app.locale, if playing { "Pause" } else { "Play" }),
        )
        .clicked();
    if play {
        app.actions.push(if current {
            Action::TogglePlay
        } else {
            Action::PlayContext {
                uri: playlist.uri.clone(),
                offset_uri: None,
                offset_index: None,
            }
        });
    } else if response.clicked() {
        app.actions
            .push(Action::Open(Page::Playlist(playlist.id.clone())));
    }
    fastframe_ui::Menu::new()
        .id(ui.make_persistent_id((shelf, &playlist.uri)))
        .show_context(&response, |ui| {
            let owned = app.user_id().is_some_and(|id| playlist.owned_by(id));
            widgets::context_menu_items(
                ui,
                app,
                &playlist.uri,
                &playlist.name,
                owned.then_some(playlist),
            );
        });
}
