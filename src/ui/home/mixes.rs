//! Personal playlists and top mixes. The visible cover begins at the same
//! inset as the quick tiles. Only the hover background extends into the margin.

use super::*;
use crate::api::models::Track;
use crate::model::{Dialog, SortColumn, TableItem, TableSort};
use crate::ui::collection;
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
        if ids.contains(&playlist.id) || !playlist.owned_by_spotify() {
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
    let local = if display.get().map_or(0, Vec::len) < 4
        && !matches!(display, Loadable::Loading | Loadable::NotLoaded)
    {
        local_mixes(app, ui)
    } else {
        Arc::new(vec![])
    };
    match display {
        Loadable::Loaded(playlists) => {
            shelf(app, ui, "made-for-you", &playlists, true, &local);
        }
        Loadable::Failed(error) => {
            if local.is_empty() {
                theme::section_title(ui, &palette, &gettext(app.locale, "Made for you"));
            } else {
                shelf(app, ui, "made-for-you", &[], true, &local);
            }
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
        shelf(app, ui, "top-mixes", &top, false, &[]);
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
            shelf(app, ui, "personal-library", &local, false, &[]);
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

fn shelf(
    app: &mut App,
    ui: &mut Ui,
    id: &str,
    playlists: &[Playlist],
    personal: bool,
    mixes: &[LocalMix],
) {
    let count = playlists.len() + usize::from(personal) + mixes.len();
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
                    for (n, mix) in mixes.iter().enumerate() {
                        mix_card(app, ui, mix, n);
                    }
                });
            } else {
                carousel(app, ui, id, playlists, personal, mixes);
            }
        });
    ui.add_space(24.0);
}

fn carousel(
    app: &mut App,
    ui: &mut Ui,
    id: &str,
    playlists: &[Playlist],
    personal: bool,
    mixes: &[LocalMix],
) {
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
            for (n, mix) in mixes.iter().enumerate() {
                mix_card(app, ui, mix, n);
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

/// A local selection stays separate from a real playlist. Playback and the
/// list opened by a card share the same ordered set of tracks.
#[derive(Clone)]
struct LocalMix {
    title: String,
    caption: String,
    tracks: Vec<Track>,
}

impl LocalMix {
    fn seed(&self) -> &Track {
        &self.tracks[0]
    }

    fn play(&self, app: &mut App) {
        app.actions.push(Action::PlayUris {
            uris: self.tracks.iter().map(|t| t.uri.clone()).collect(),
            index: 0,
        });
    }
}

fn local_mixes(app: &App, ui: &Ui) -> Arc<Vec<LocalMix>> {
    let home = &app.home;
    let key = Id::unique("local-home-mixes");
    let version = Id::unique((
        app.user_id(),
        app.library.liked.revision,
        app.log.revision(),
        app.recents_generation,
        home.generation,
        home.recently_played.get().map(Vec::len),
        home.top_tracks.get().map(|list| list.as_ptr() as usize),
        home.recommendations.get().map(Vec::len),
        app.locale == crate::i18n::Locale::Russian,
    ));
    if let Some((v, saved)) = ui
        .ctx()
        .data(|d| d.get_temp::<(Id, Arc<Vec<LocalMix>>)>(key))
        && v == version
    {
        return saved;
    }
    let history = app
        .plays
        .plays()
        .iter()
        .chain(app.recents.items.iter())
        .chain(home.recently_played.get().into_iter().flatten())
        .map(|r| &r.track);
    let pool = history
        .take(80)
        .chain(home.top_tracks.get().into_iter().flatten())
        .chain(home.recommendations.get().into_iter().flatten().take(40))
        .chain(app.library.liked.items.iter().take(100).map(|t| &t.track));
    let mixes = Arc::new(build_mixes(
        pool,
        app.locale == crate::i18n::Locale::Russian,
    ));
    ui.ctx()
        .data_mut(|d| d.insert_temp(key, (version, mixes.clone())));
    mixes
}

/// Start with a different primary artist for each mix. Prefer other songs
/// with the same artist, then shared genres. Spread remaining tracks across
/// cards so a short library does not produce identical rows of songs.
fn build_mixes<'a>(pool: impl Iterator<Item = &'a Track>, ru: bool) -> Vec<LocalMix> {
    let mut seen = std::collections::HashSet::new();
    let tracks: Vec<_> = pool
        .filter(|t| {
            !t.is_local
                && t.is_playable != Some(false)
                && t.uri.starts_with("spotify:track:")
                && !t.artists.is_empty()
                && seen.insert(t.uri.clone())
        })
        .collect();
    if tracks.len() < 3 {
        return vec![];
    }
    let mut artists = std::collections::HashSet::new();
    let mut covers = std::collections::HashSet::new();
    let mut mixes = Vec::new();
    for (start, &seed) in tracks.iter().enumerate() {
        let artist = &seed.artists[0].name;
        if artist.is_empty() || artists.contains(artist) {
            continue;
        }
        let Some(image) = seed.image(320) else {
            continue;
        };
        if !covers.insert(image) {
            continue;
        }
        artists.insert(artist);
        let mut ordered: Vec<_> = tracks.iter().copied().enumerate().collect();
        ordered.sort_by_key(|(i, t)| {
            let priority = if start == *i {
                0
            } else if t.artists.iter().any(|a| a.name == *artist) {
                1
            } else if seed
                .album
                .as_ref()
                .zip(t.album.as_ref())
                .is_some_and(|(a, b)| a.genres.iter().any(|g| b.genres.contains(g)))
            {
                2
            } else {
                3
            };
            (
                priority,
                (*i + tracks.len() - (start * 7) % tracks.len()) % tracks.len(),
            )
        });
        let tracks: Vec<_> = ordered
            .into_iter()
            .take(20)
            .map(|(_, t)| t.clone())
            .collect();
        let mut names = std::collections::HashSet::new();
        let caption = tracks
            .iter()
            .flat_map(|t| &t.artists)
            .map(|a| a.name.as_str())
            .filter(|s| !s.is_empty() && names.insert(*s))
            .take(4)
            .collect::<Vec<_>>()
            .join(", ");
        let title = if ru {
            format!("Микс · {artist}")
        } else {
            format!("{artist} Mix")
        };
        mixes.push(LocalMix {
            title,
            caption,
            tracks,
        });
        if mixes.len() == 5 {
            break;
        }
    }
    mixes
}

fn mix_card(app: &mut App, ui: &mut Ui, mix: &LocalMix, n: usize) {
    let p = app.palette;
    let (rect, response) = ui.allocate_exact_size(vec2(CARD, HEIGHT), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &mix.title));
    crate::autoscroll::row(ui, &response);
    theme::focus_ring(ui, &response);
    if !ui.is_rect_visible(rect) {
        return;
    }
    let hovered = ui.rect_contains_pointer(rect);
    let cover = Rect::from_min_size(rect.min + Vec2::splat(PAD), Vec2::splat(ART));
    if hovered {
        ui.painter().rect_filled(rect, 6., p.surface_hover);
        widgets::paint_shadow(ui, &p, cover, 6.);
    }
    widgets::paint_cover(
        ui,
        &p,
        mix.seed().image(app.art_px(ART)),
        cover,
        6.,
        Icon::Music,
        Some(app.backend.art()),
    );
    stripe(ui, cover, &mix.title, n);
    let caption = widgets::ellipsized(ui, &mix.caption, theme::medium(14.), p.text, ART, 2);
    ui.painter()
        .galley(cover.left_bottom() + vec2(0., 12.), caption, p.text);
    let play = hovered
        && theme::circle_button_in_cell(
            ui,
            response.id.with("play"),
            Rect::from_center_size(cover.max - Vec2::splat(32.), Vec2::splat(48.)),
            Icon::PlayFilled,
            48.,
            p.text,
            p.text_hover(),
            p.window,
            &gettext(app.locale, "Play"),
        )
        .clicked();
    if play {
        mix.play(app);
    } else if response.clicked() {
        open_mix(app, ui, mix, n);
    }
    response.on_hover_text(if app.locale == crate::i18n::Locale::Russian {
        "Подборка Spotirust по твоей истории и медиатеке"
    } else {
        "Spotirust selection from your history and library"
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::{ArtistRef, Image};

    fn sample(id: &str, artist: &str) -> Track {
        Track {
            uri: format!("spotify:track:{id}"),
            artists: vec![ArtistRef {
                name: artist.into(),
                ..Default::default()
            }],
            album: Some(Album {
                images: vec![Image {
                    url: id.into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn local_mix_seeds_are_unique_and_prioritize_the_same_artist() {
        let pool = [
            sample("1", "A"),
            sample("2", "B"),
            sample("3", "A"),
            sample("1", "A"),
        ];
        let mixes = build_mixes(pool.iter(), true);
        assert_eq!(mixes.len(), 2);
        assert_eq!(mixes[0].tracks.len(), 3);
        assert_eq!(mixes[0].seed().uri, pool[0].uri);
        assert_eq!(mixes[0].tracks[1].uri, pool[2].uri);
        assert_eq!(mixes[1].seed().uri, pool[1].uri);
    }

    #[test]
    fn unplayable_or_local_items_do_not_fill_a_short_mix() {
        let mut pool = [
            sample("1", "A"),
            sample("2", "B"),
            sample("3", "C"),
            sample("4", "D"),
        ];
        pool[2].is_playable = Some(false);
        pool[3].is_local = true;
        assert!(build_mixes(pool.iter(), false).is_empty());
    }
}

pub(in crate::ui) fn stripe(ui: &Ui, cover: Rect, title: &str, n: usize) {
    use egui::Color32;
    let scale = cover.width() / ART;
    let stripe = Rect::from_min_size(
        cover.left_bottom() + vec2(4., -30. * scale),
        vec2(cover.width() - 8., 22. * scale),
    );
    let [r, g, b] = [
        [0, 238, 235],
        [242, 251, 43],
        [255, 83, 60],
        [248, 150, 209],
        [204, 255, 90],
    ][n % 5];
    ui.painter()
        .rect_filled(stripe, 0., Color32::from_rgb(r, g, b));
    let title = widgets::ellipsized(
        ui,
        title,
        theme::bold(15. * scale),
        Color32::BLACK,
        stripe.width() - 6.,
        1,
    );
    ui.painter().galley(
        pos2(stripe.left() + 3., stripe.center().y - title.size().y * 0.5),
        title,
        Color32::BLACK,
    );
}

fn mix_id(app: &App, seed: &str) -> Id {
    Id::unique(("mix-page", app.user_id(), seed))
}

fn open_mix(app: &mut App, ui: &Ui, mix: &LocalMix, n: usize) {
    let seed = mix.seed().uri.clone();
    ui.data_mut(|d| d.insert_temp(mix_id(app, &seed), (n, Arc::new(mix.clone()))));
    if ui.ctx().content_rect().width() >= 1280.
        && !app.show_lyrics_panel
        && !app.show_queue_panel
        && !app.show_friends_panel
    {
        app.actions.push(Action::ToggleLyricsPanel);
    }
    app.actions.push(Action::Open(Page::Mix(seed)));
}

pub(crate) fn page(app: &mut App, ui: &mut Ui, seed: &str) {
    // Retain the order seen on Home even as playing a song changes the history.
    let key = mix_id(app, seed);
    let held = ui.data(|d| d.get_temp::<(usize, Arc<LocalMix>)>(key));
    let Some((number, mix)) = held.or_else(|| {
        let mixes = local_mixes(app, ui);
        let (index, mix) = mixes
            .iter()
            .enumerate()
            .find(|(_, m)| m.seed().uri == seed || seed == "first")?;
        let result = (index, Arc::new(mix.clone()));
        ui.data_mut(|d| d.insert_temp(key, result.clone()));
        Some(result)
    }) else {
        theme::section_title(ui, &app.palette, "Микс недоступен");
        if theme::pill_button(ui, &app.palette, "К подборкам", true).clicked() {
            app.actions.push(Action::Open(Page::Home));
        }
        return;
    };
    let p = app.palette;
    let page = Page::Mix(seed.to_owned());
    let revision = Id::unique(mix.tracks.iter().map(|t| &t.uri).collect::<Vec<_>>()).value();
    let items = collection::cached_table_items(
        app,
        page.clone(),
        0,
        revision,
        app.user_names_revision,
        || {
            mix.tracks
                .iter()
                .cloned()
                .map(|t| (PlayableItem::Track(t), None, None))
                .collect::<Vec<TableItem>>()
        },
    );
    let count = collection::songs_and_duration(
        app.locale,
        items.len() as u32,
        collection::total_duration(&items),
    );
    let by = app
        .user
        .as_ref()
        .map(|u| format!("Только для тебя, {}", u.name()))
        .unwrap_or_else(|| "Только для тебя".to_string());
    let art = mix.seed().image(app.art_px(232.));
    let avatar = app
        .user
        .as_ref()
        .and_then(|u| pick_image(&u.images, 48))
        .map(|url| collection::Avatar::Url(url.to_owned()));
    collection::hero_content(
        app,
        ui,
        collection::Hero {
            images: collection::HeroImages {
                image: art,
                enlarged: art,
                ..Default::default()
            },
            album_uri: None,
            liked: false,
            kind: gettext(app.locale, "Playlist"),
            title: &mix.title,
            description: Some(format!("{} и не только", mix.caption)),
            byline: vec![(by, None), (count, None)],
            byline_tooltip: None,
            avatar,
            round: false,
        },
        Some(number),
    );
    let filter_key = key.with("filter");
    let mut filter = ui
        .data(|d| d.get_temp::<String>(filter_key))
        .unwrap_or_default();
    let sort = app.table_sorts.get(&page).copied();
    let view = collection::prepare_table_view(
        ui,
        app,
        &page,
        &items,
        collection::ViewOptions {
            needle: &filter.trim().to_lowercase(),
            sort,
            plays_shown_rows: true,
        },
        revision,
    );
    let uris = view.view_uris.clone().unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 18.;
        if ui
            .add_enabled_ui(!uris.is_empty(), |ui| {
                theme::circle_button(
                    ui,
                    Icon::PlayFilled,
                    56.,
                    p.accent,
                    p.accent_hover,
                    p.on_accent,
                    "Воспроизвести микс",
                )
            })
            .inner
            .clicked()
        {
            app.actions.push(Action::PlayUris {
                uris: uris.to_vec(),
                index: 0,
            });
        }
        let wide = ui.available_width() > 560.;
        if wide {
            let (r, b) = ui.allocate_exact_size(vec2(38., 48.), Sense::click());
            ui.painter().rect_stroke(
                r,
                6.,
                egui::Stroke::new(1.5, p.secondary),
                egui::StrokeKind::Inside,
            );
            widgets::paint_cover(
                ui,
                &p,
                art,
                r.shrink(3.),
                4.,
                Icon::Music,
                Some(app.backend.art()),
            );
            if b.on_hover_text("Увеличить обложку").clicked()
                && let Some(url) = art
            {
                app.actions.push(Action::ShowDialog(Dialog::CoverArt {
                    url: url.to_string(),
                    shown: Some(url.to_string()),
                    title: mix.title.clone(),
                }));
            }
        }
        let shuffle = app.playing_context_shuffle();
        if theme::icon_button(
            ui,
            Icon::Shuffle,
            28.,
            if shuffle { p.accent } else { p.text },
            p.text_hover(),
            "Перемешать",
        )
        .clicked()
        {
            app.actions.push(Action::SetShuffle(!shuffle));
        }
        if wide
            && theme::icon_button(ui, Icon::Sliders, 26., p.text, p.text_hover(), "Эквалайзер")
                .clicked()
        {
            app.actions.push(Action::ToggleEqualizerPopup);
        }
        if theme::icon_button(
            ui,
            Icon::CirclePlus,
            28.,
            p.text,
            p.text_hover(),
            "Сохранить как плейлист",
        )
        .clicked()
        {
            app.actions.push(Action::ShowDialog(Dialog::CreatePlaylist {
                name: mix.title.clone(),
                public: false,
                add_uris: mix.tracks.iter().map(|t| t.uri.clone()).collect(),
            }));
        }
        let more = theme::icon_button(ui, Icon::Ellipsis, 26., p.text, p.text_hover(), "Ещё");
        fastframe_ui::Menu::new().show(&more, |ui| {
            if widgets::menu_item(ui, &p, Some(Icon::ListEnd), "Добавить в очередь")
            {
                app.actions.push(Action::QueueMany {
                    songs: view
                        .visible
                        .iter()
                        .map(|&i| (mix.tracks[i].uri.clone(), mix.tracks[i].name.clone()))
                        .collect(),
                });
            }
            if widgets::menu_item(ui, &p, Some(Icon::Radio), "К радио по треку") {
                app.actions.push(Action::OpenSongRadio {
                    uri: mix.seed().uri.clone(),
                    track: Box::new(mix.seed().clone()),
                });
            }
        });
        if ui.available_width() < 240. {
            ui.end_row();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let options = [
                ("Свой порядок", SortColumn::Index),
                ("Название", SortColumn::Title),
                ("Исполнитель", SortColumn::Artist),
                ("Альбом", SortColumn::Album),
                ("Длительность", SortColumn::Duration),
            ];
            let selected = sort.map_or(SortColumn::Index, |s| s.column);
            let name = options
                .iter()
                .find(|(_, c)| *c == selected)
                .map(|(s, _)| *s)
                .unwrap_or("Свой порядок");
            let menu = theme::soft_button(ui, &p, Some(Icon::LayoutList), name, false);
            fastframe_ui::Menu::new().show(&menu, |ui| {
                for (title, column) in options {
                    if widgets::menu_item(
                        ui,
                        &p,
                        (selected == column).then_some(Icon::Check),
                        title,
                    ) {
                        if column == SortColumn::Index {
                            app.table_sorts.remove(&page);
                        } else {
                            let ascending = sort
                                .filter(|s| s.column == column)
                                .is_none_or(|s| !s.ascending);
                            app.table_sorts
                                .insert(page.clone(), TableSort { column, ascending });
                        }
                    }
                }
            });
            let id = key.with("search");
            let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
            if theme::icon_button(
                ui,
                if open { Icon::X } else { Icon::Search },
                18.,
                p.secondary,
                p.text,
                "Поиск в миксе",
            )
            .clicked()
            {
                open = !open;
                ui.data_mut(|d| d.insert_temp(id, open));
                if !open {
                    filter.clear();
                } else {
                    ui.memory_mut(|m| m.request_focus(filter_key));
                }
            }
            if open {
                let width = ui.available_width().clamp(90., 220.);
                widgets::search_field(
                    ui,
                    &p,
                    app.locale,
                    filter_key,
                    &mut filter,
                    "Поиск в миксе",
                    width,
                );
            }
        });
    });
    ui.data_mut(|d| d.insert_temp(filter_key, filter.clone()));
    ui.add_space(24.);
    collection::table(
        app,
        ui,
        collection::Table {
            items: &items,
            row_offset: 0,
            pagination: None,
            context: RowContext::Uris(uris),
            editable_playlist_name: None,
            show_album: true,
            show_cover: !app.settings.tracklist_compact,
            show_added: false,
            show_added_by: false,
            show_plays: false,
            page,
            loading: false,
            error: None,
            can_load_more: false,
            filter: &filter,
            items_revision: revision,
            plays_shown_rows: true,
        },
    );
}
