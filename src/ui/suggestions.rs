//! Suggestions use loaded data only. Enter is the only catalogue request.
use super::widgets;
use crate::{
    app::App,
    model::{Action, Page},
    theme::{self, Icon},
};
use egui::{Align2, Key, Rect, Sense, Ui, pos2, vec2};
#[derive(Clone)]
struct Hit {
    title: String,
    detail: String,
    url: Option<String>,
    page: Page,
    uri: String,
    artist: bool,
}

fn rows(app: &App, query: &str) -> Vec<Hit> {
    let needle = query.trim().to_lowercase();
    let mut list = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |hit: Hit| {
        if seen.insert(hit.uri.clone()) {
            list.push(hit);
        }
    };
    let results = app.search.results.get();
    let tracks = app
        .plays
        .plays()
        .iter()
        .chain(app.recents.items.iter())
        .chain(app.home.recently_played.get().into_iter().flatten())
        .map(|r| &r.track)
        .chain(app.library.liked.items.iter().map(|s| &s.track))
        .chain(app.home.top_tracks.get().into_iter().flatten())
        .chain(
            results
                .and_then(|r| r.tracks.as_ref())
                .into_iter()
                .flat_map(|t| t.items.iter()),
        );
    for t in tracks
        .filter(|t| {
            !t.uri.is_empty()
                && (needle.is_empty()
                    || t.name.to_lowercase().contains(&needle)
                    || t.artists
                        .iter()
                        .any(|a| a.name.to_lowercase().contains(&needle)))
        })
        .take(20)
    {
        let Some(album) = t.album.as_ref().filter(|a| !a.id.is_empty()) else {
            continue;
        };
        add(Hit {
            title: t.name.clone(),
            detail: format!("Трек · {}", t.artist_names()),
            url: t.image(96).map(str::to_owned),
            page: Page::Album(album.id.clone()),
            uri: t.uri.clone(),
            artist: false,
        });
    }
    for a in app
        .library
        .artists
        .items
        .iter()
        .chain(app.home.top_artists.get().into_iter().flatten())
        .chain(
            results
                .and_then(|r| r.artists.as_ref())
                .into_iter()
                .flat_map(|a| a.items.iter()),
        )
        .filter(|a| a.name.to_lowercase().contains(&needle))
        .take(8)
    {
        add(Hit {
            title: a.name.clone(),
            detail: "Исполнитель".into(),
            url: crate::api::models::pick_image(&a.images, 96).map(str::to_owned),
            page: Page::Artist(a.id.clone()),
            uri: a.uri.clone(),
            artist: true,
        });
    }
    for a in app
        .library
        .playlists
        .get()
        .into_iter()
        .flatten()
        .filter(|a| a.name.to_lowercase().contains(&needle))
        .take(8)
    {
        add(Hit {
            title: a.name.clone(),
            detail: "Плейлист".into(),
            url: crate::api::models::pick_image(&a.images, 96).map(str::to_owned),
            page: Page::Playlist(a.id.clone()),
            uri: a.uri.clone(),
            artist: false,
        });
    }
    list.sort_by_key(|hit| (!hit.title.to_lowercase().starts_with(&needle), !hit.artist));
    list.truncate(10);
    list
}

pub fn show(app: &mut App, ui: &Ui, field: &egui::Response, x: f32, w: f32, changed: bool) {
    let ctx = ui.ctx();
    let id = field.id.with("suggest");
    let (mut open, mut selected) = ctx
        .data(|d| d.get_temp::<(bool, Option<usize>)>(id))
        .unwrap_or_default();
    if app.dialog.is_some() {
        ctx.data_mut(|d| d.remove::<(bool, Option<usize>)>(id));
        return;
    }
    if field.gained_focus() || changed || field.clicked() {
        open = true;
        selected = None;
    }
    let enter =
        (field.has_focus() || field.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
    if !open && !enter {
        return;
    }
    let cached = id.with("cached");
    let revision = egui::Id::unique((
        &app.search.query,
        app.search.results_serial,
        app.library.liked.revision,
        app.home.generation,
        app.recents_generation,
        app.library.playlists.get().map(Vec::len),
        app.user_id(),
    ));
    let hits = if let Some((key, hits)) =
        ctx.data(|d| d.get_temp::<(egui::Id, std::sync::Arc<Vec<Hit>>)>(cached))
        && key == revision
    {
        hits
    } else {
        let hits = std::sync::Arc::new(rows(app, &app.search.query));
        ctx.data_mut(|d| d.insert_temp(cached, (revision, hits.clone())));
        hits
    };
    selected = selected.filter(|i| *i < hits.len());
    if !hits.is_empty() && field.has_focus() {
        let n = hits.len();
        if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
            selected = Some(selected.map_or(0, |i| (i + 1) % n));
        }
        if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
            selected = Some(selected.map_or(n - 1, |i| (i + n - 1) % n));
        }
    }
    let mut choice = if enter {
        Some(selected.map_or_else(
            || Action::Search(app.search.query.clone()),
            |i| Action::Open(hits[i].page.clone()),
        ))
    } else {
        None
    };
    if ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Tab)) {
        open = false;
        field.surrender_focus();
    }
    if open && !enter {
        let p = app.palette;
        let y = field.rect.center().y + 28.;
        let area = egui::Area::new(id.with("area"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(x, y))
            .movable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.surface_hover)
                    .corner_radius(8.)
                    .inner_margin(8)
                    .show(ui, |ui| {
                        ui.set_width((w - 16.).max(60.));
                        ui.horizontal(|ui| {
                            if w >= 300. {
                                theme::text(
                                    ui,
                                    "↑  ↓   Переключиться",
                                    theme::medium(12.),
                                    p.secondary,
                                );
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if theme::link(
                                        ui,
                                        "Enter   Искать",
                                        theme::semibold(12.),
                                        p.text,
                                    )
                                    .clicked()
                                    {
                                        choice = Some(Action::Search(app.search.query.clone()));
                                    }
                                },
                            );
                        });
                        if hits.is_empty() {
                            theme::subtle(
                                ui,
                                &p,
                                "В медиатеке нет совпадений. Нажми Enter для поиска в Spotify.",
                            );
                        }
                        egui::ScrollArea::vertical()
                            .max_height((ctx.content_rect().height() - y - 122.).clamp(70., 370.))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.;
                                for (i, h) in hits.iter().enumerate() {
                                    let (r, _) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), 64.),
                                        Sense::hover(),
                                    );
                                    let trailing = if h.artist && w > 360. { 125. } else { 35. };
                                    let row = ui
                                        .interact(
                                            Rect::from_min_max(r.min, r.max - vec2(trailing, 0.)),
                                            id.with(i),
                                            Sense::click(),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if row.hovered() || selected == Some(i) {
                                        ui.painter().rect_filled(r, 5., p.surface_active);
                                    }
                                    if selected == Some(i)
                                        && ui.input(|i| {
                                            i.key_pressed(Key::ArrowDown)
                                                || i.key_pressed(Key::ArrowUp)
                                        })
                                    {
                                        row.scroll_to_me(None);
                                    }
                                    if row.clicked() {
                                        choice = Some(Action::Open(h.page.clone()));
                                    }
                                    let start = r.left_center();
                                    widgets::paint_cover(
                                        ui,
                                        &p,
                                        h.url.as_deref(),
                                        Rect::from_center_size(
                                            start + vec2(32., 0.),
                                            vec2(48., 48.),
                                        ),
                                        if h.artist { 24. } else { 4. },
                                        Icon::Music,
                                        Some(app.backend.art()),
                                    );
                                    for (t, dy, f, c) in [
                                        (&h.title, -11., theme::bold(15.), p.text),
                                        (&h.detail, 11., theme::medium(13.), p.secondary),
                                    ] {
                                        let g = widgets::ellipsized(
                                            ui,
                                            t,
                                            f,
                                            c,
                                            (r.width() - trailing - 76.).max(1.),
                                            1,
                                        );
                                        ui.painter().galley(
                                            start + vec2(68., dy - g.size().y * 0.5),
                                            g,
                                            c,
                                        );
                                    }
                                    let saved = app.is_saved(&h.uri).unwrap_or(false);
                                    let button = Rect::from_center_size(
                                        r.right_center() - vec2(trailing * 0.5, 0.),
                                        vec2(trailing - 4., 32.),
                                    );
                                    let btn = ui
                                        .interact(button, id.with(("save", i)), Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if trailing > 40. {
                                        ui.painter().rect_stroke(
                                            button,
                                            16.,
                                            egui::Stroke::new(1., p.secondary),
                                            egui::StrokeKind::Inside,
                                        );
                                        ui.painter().text(
                                            button.center(),
                                            Align2::CENTER_CENTER,
                                            if saved {
                                                "Уже подписаны"
                                            } else {
                                                "Подписаться"
                                            },
                                            theme::bold(13.),
                                            p.text,
                                        );
                                    } else {
                                        theme::paint_icon(
                                            ui,
                                            if saved {
                                                Icon::CircleCheck
                                            } else {
                                                Icon::CirclePlus
                                            },
                                            button,
                                            17.,
                                            p.text,
                                        );
                                    }
                                    if btn.clicked() {
                                        app.actions.push(Action::ToggleSaved(h.uri.clone()));
                                        field.request_focus();
                                    }
                                }
                            });
                    });
            });
        if ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pt| !field.rect.contains(pt) && !area.response.rect.contains(pt))
        }) {
            open = false;
        }
    }
    if let Some(action) = choice {
        open = false;
        field.surrender_focus();
        app.actions.push(action);
    }
    ctx.data_mut(|d| d.insert_temp(id, (open, selected)));
}
