//! The DJ's page, its card on Home and in Search, and its button in the
//! player bar.

use egui::{Align2, Color32, Mesh, Rect, Sense, Shape, Vec2, pos2, vec2};

use crate::api::models::PlayableItem;
use crate::app::App;
use crate::backend::LocalPlayback;
use crate::dj::own::Theme;
use crate::i18n::{Locale, gettext};
use crate::model::{Action, Page};
use crate::theme::{self, Icon};

use super::collection::{Table, remember_table_items, table, table_items_hit};
use super::widgets;

const ORB: f32 = 212.0;

/// The DJ's likeness: three rings of green and blue light, each a slow wave.
/// They move while it speaks or thinks, and rest otherwise.
fn orb(ui: &egui::Ui, painter: &egui::Painter, rect: Rect, moving: bool) {
    let moving = moving && !crate::motion::reduced(ui.ctx());
    let time = if moving {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
        ui.input(|input| input.time) as f32
    } else {
        0.0
    };
    let layers = [
        (Color32::from_rgb(0x1e, 0x95, 0xd7), 0.50, 3.0, 0.9),
        (Color32::from_rgb(0x1e, 0xd7, 0xbc), 0.42, 4.0, -1.3),
        (Color32::from_rgb(0x19, 0xe6, 0x8c), 0.32, 3.0, 1.7),
    ];
    const POINTS: u32 = 96;
    for (color, size, waves, speed) in layers {
        let mut mesh = Mesh::default();
        mesh.colored_vertex(rect.center(), color);
        for point in 0..POINTS {
            let angle = std::f32::consts::TAU * point as f32 / POINTS as f32;
            let wave = 1.0 + 0.10 * (angle * waves + time * speed + size * 9.0).sin();
            let toward = Vec2::angled(angle) * rect.width() * size;
            mesh.colored_vertex(
                rect.center() + toward * wave * 0.72,
                color.gamma_multiply(0.85),
            );
            mesh.colored_vertex(rect.center() + toward * wave, Color32::TRANSPARENT);
        }
        for point in 0..POINTS {
            let (this, next) = (1 + 2 * point, 1 + 2 * ((point + 1) % POINTS));
            mesh.add_triangle(0, this, next);
            mesh.add_triangle(this, this + 1, next);
            mesh.add_triangle(this + 1, next + 1, next);
        }
        painter.add(Shape::mesh(mesh));
    }
}

/// The orb on its own dark ground, as a cover.
pub fn cover(ui: &egui::Ui, rect: Rect, radius: f32, moving: bool) {
    ui.painter()
        .rect_filled(rect, radius, Color32::from_rgb(0x06, 0x1b, 0x38));
    orb(ui, &ui.painter_at(rect), rect, moving);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "DJ",
        theme::bold(rect.width() * 0.2),
        Color32::WHITE,
    );
}

/// What a set put together here is about.
fn about(locale: Locale, theme: &Theme) -> String {
    match theme {
        Theme::Lately => gettext(locale, "What you keep coming back to these weeks.").into_owned(),
        Theme::Forgotten => gettext(
            locale,
            "You liked these once and have not played them for a while.",
        )
        .into_owned(),
        Theme::ThisHour => {
            gettext(locale, "What you usually play at this time of day.").into_owned()
        }
        Theme::Artist { name, .. } => {
            // Translators: {artist} is an artist's name.
            gettext(locale, "Songs that go with {artist}.").replace("{artist}", name)
        }
        Theme::New { name, .. } => {
            // Translators: {track} is a song's name.
            gettext(locale, "New to you, and close to “{track}”.").replace("{track}", name)
        }
    }
}

/// What the DJ says or its set is about.
fn caption(app: &App) -> String {
    let locale = app.locale;
    if let Some(error) = &app.dj.failed {
        return error.clone();
    }
    if app.dj.waiting && app.dj.set.picks.is_empty() {
        return gettext(locale, "Picking your first songs…").into_owned();
    }
    if let Some(theme) = &app.dj.set.theme {
        return about(locale, theme);
    }
    app.dj_words().unwrap_or_else(|| {
        gettext(
            locale,
            "Songs picked for you, a few at a time. Press DJ whenever you want something else.",
        )
        .into_owned()
    })
}

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let width = ui.available_width();
    let busy = app.dj.waiting || app.local.dj_speaking;
    let size = if width < 640.0 { 160.0 } else { ORB };
    ui.add_space(12.0);
    let (hero, _) = ui.allocate_exact_size(vec2(width, size), Sense::hover());
    let art = Rect::from_min_size(hero.min, Vec2::splat(size));
    cover(ui, art, 8.0, busy);
    let left = art.right() + 24.0;
    let room = (hero.right() - left).max(1.0);
    let words = widgets::ellipsized(
        ui,
        &caption(app),
        theme::medium(16.0),
        palette.text,
        room,
        4,
    );
    let source = (!app.dj.set.picks.is_empty()).then(|| {
        if app.dj.own {
            gettext(
                locale,
                "Put together on this computer from what you play and like",
            )
        } else {
            gettext(locale, "From Spotify's DJ")
        }
    });
    let mut bottom = hero.bottom() - 4.0;
    if let Some(source) = source {
        let line = widgets::ellipsized(
            ui,
            &source,
            theme::regular(13.0),
            palette.secondary,
            room,
            1,
        );
        bottom -= line.size().y;
        ui.painter()
            .galley(pos2(left, bottom), line, palette.secondary);
        bottom -= 8.0;
    }
    let at = pos2(left, bottom - words.size().y);
    ui.painter().galley(at, words, palette.text);
    ui.painter().text(
        at - vec2(3.0, 2.0),
        Align2::LEFT_BOTTOM,
        gettext(locale, "DJ"),
        theme::bold(if size < ORB { 56.0 } else { 96.0 }),
        palette.text,
    );

    ui.add_space(20.0);
    let active = app.dj_active();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        if app.dj.waiting || app.play_pending(crate::dj::CONTEXT) {
            theme::circle_spinner(
                ui,
                56.0,
                palette.accent,
                palette.on_accent,
                &gettext(locale, "Starting…"),
            );
        } else {
            let playing = active && app.believed_playing();
            let (icon, label) = if playing {
                (Icon::PauseFilled, gettext(locale, "Pause"))
            } else {
                (Icon::PlayFilled, gettext(locale, "Play"))
            };
            if theme::circle_button(
                ui,
                icon,
                56.0,
                palette.accent,
                palette.accent_hover,
                palette.on_accent,
                &label,
            )
            .clicked()
            {
                app.actions.push(if active {
                    Action::TogglePlay
                } else {
                    Action::StartDj
                });
            }
        }
        if active
            && theme::pill_button(ui, &palette, &gettext(locale, "Something else"), false).clicked()
        {
            app.actions.push(Action::NextDjSet);
        }
    });
    ui.add_space(16.0);
    if app.dj.set.picks.is_empty() {
        if app.dj.waiting {
            if matches!(
                app.local_playback,
                LocalPlayback::Unavailable | LocalPlayback::Failed(_)
            ) {
                return;
            }
            widgets::skeleton_rows(ui, &palette, locale, 5);
        }
        return;
    }
    songs(app, ui);
}

/// The set, as a playlist's songs.
fn songs(app: &mut App, ui: &mut egui::Ui) {
    let key = Page::Dj;
    let revision = app.dj.revision;
    let names = app.user_names_revision;
    let items = match table_items_hit(app, &key, revision, revision, names) {
        Some(items) => items,
        None => {
            let rows = app
                .dj
                .set
                .picks
                .iter()
                .map(|pick| (PlayableItem::Track(pick.track.clone()), None, None))
                .collect();
            remember_table_items(app, key.clone(), revision, revision, names, rows)
        }
    };
    let context = app.dj_context();
    table(
        app,
        ui,
        Table {
            items: &items,
            row_offset: 0,
            pagination: None,
            context,
            editable_playlist_name: None,
            show_album: true,
            show_cover: true,
            show_added: false,
            show_added_by: false,
            show_plays: false,
            page: key,
            loading: false,
            error: None,
            can_load_more: false,
            filter: "",
            items_revision: revision,
            plays_shown_rows: false,
        },
    );
}

/// Whether a search is for the DJ.
pub fn searched_for(query: &str) -> bool {
    let query = query.trim().to_lowercase();
    matches!(
        query.as_str(),
        "dj" | "dj x" | "djx" | "ai dj" | "spotify dj" | "диджей" | "ди-джей" | "діджей"
    )
}

/// The DJ above the results of a search for it.
pub fn result(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let width = ui.available_width().min(520.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 88.0), Sense::click());
    let name = gettext(locale, "DJ");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &name));
    let lit = widgets::hover_fade(ui, response.id, response.hovered());
    let fill = palette.surface.lerp_to_gamma(palette.surface_hover, lit);
    ui.painter().rect_filled(rect, theme::RADIUS as f32, fill);
    let art = Rect::from_min_size(rect.min + Vec2::splat(12.0), Vec2::splat(64.0));
    cover(ui, art, 6.0, false);
    let left = art.right() + 16.0;
    ui.painter().text(
        pos2(left, rect.top() + 22.0),
        Align2::LEFT_TOP,
        &name,
        theme::bold(18.0),
        palette.text,
    );
    let line = widgets::ellipsized(
        ui,
        &gettext(locale, "Songs picked for you, a few at a time"),
        theme::regular(13.0),
        palette.subtext(),
        rect.right() - left - 76.0,
        1,
    );
    ui.painter()
        .galley(pos2(left, rect.top() + 48.0), line, palette.subtext());
    let button = Rect::from_center_size(
        pos2(rect.right() - 40.0, rect.center().y),
        Vec2::splat(48.0),
    );
    let play = play_button(app, ui, response.id.with("play"), button);
    if !play && response.clicked() {
        app.actions.push(Action::Open(Page::Dj));
    }
    theme::focus_ring(ui, &response);
    ui.add_space(20.0);
}

/// Starts, pauses or resumes the DJ from a card. Whether it was pressed.
pub fn play_button(app: &mut App, ui: &egui::Ui, id: egui::Id, cell: Rect) -> bool {
    let palette = app.palette;
    let active = app.dj_active();
    let playing = active && app.believed_playing();
    let pressed = theme::circle_button_in_cell(
        ui,
        id,
        cell,
        if playing {
            Icon::PauseFilled
        } else {
            Icon::PlayFilled
        },
        cell.width(),
        palette.text,
        palette.text_hover(),
        palette.window,
        &gettext(app.locale, if playing { "Pause" } else { "Play" }),
    )
    .clicked();
    if pressed && active {
        app.actions.push(Action::TogglePlay);
    } else if pressed {
        app.actions.push(Action::StartDj);
        app.actions.push(Action::Open(Page::Dj));
    }
    pressed
}

/// The DJ button beside the playing song: another set.
pub fn button(app: &mut App, ui: &egui::Ui, cell: Rect) {
    let label = gettext(app.locale, "Something else from the DJ");
    let response = ui.interact(cell, ui.scope_id().with("player-dj"), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label));
    if ui.opacity() > 0.0 {
        let busy = app.dj.waiting || app.local.dj_speaking;
        orb(ui, ui.painter(), cell.expand(3.0), busy);
        ui.painter().text(
            cell.center(),
            Align2::CENTER_CENTER,
            "DJ",
            theme::bold(11.0),
            if response.hovered() {
                Color32::WHITE
            } else {
                Color32::from_white_alpha(230)
            },
        );
    }
    theme::focus_ring(ui, &response);
    if response.clicked() {
        app.actions.push(Action::NextDjSet);
    }
    response.on_hover_text(label.as_ref());
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_dj_is_found_by_its_names_only() {
        for query in ["dj", " DJ X ", "Диджей"] {
            assert!(super::searched_for(query), "{query}");
        }
        for query in ["", "dj shadow", "adj"] {
            assert!(!super::searched_for(query), "{query}");
        }
    }
}
