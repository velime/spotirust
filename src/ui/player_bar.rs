//! The now-playing bar along the bottom of the window.

use egui::emath::GuiRounding as _;
use egui::{Align, Color32, Frame, Layout, Margin, Rect, Sense, UiBuilder, Vec2, pos2, vec2};

use crate::app::{App, NowPlaying};
use crate::i18n::gettext;
use crate::model::{Action, DragTrack, Page, QueueTab};
use crate::player::RepeatMode;
use crate::theme::{self, Icon};
use crate::util;

use super::widgets::{PlaylistChecks, SliderEvent, thin_slider, thin_slider_at};

/// How much of the playing art's tint the bar's fill carries.
const TINT_STRENGTH: f32 = 0.12;
/// How long the bar takes to cross over to a new song's tint.
const TINT_FADE_SECONDS: f32 = 0.45;
const TINT_SESSION_ID: &str = "player-bar-tint-session";
/// The playlist checklist a saved song's check mark opens.
const LIKED_POPUP_ID: &str = "player-bar-liked-playlists";
const EDGE: i8 = 7;
const COVER_SIZE: f32 = 56.0;
const SEEK_MAX: f32 = 606.0;
const TIME_GUTTER: f32 = 56.0;
/// Forget this bar's animation session while the sign-in screen is shown.
pub(crate) fn end_tint_session(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<u64>(egui::Id::unique(TINT_SESSION_ID)));
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    // Keep an OLED-black player continuous with its background, including
    // when the user has colour from album art enabled elsewhere.
    let fill = if palette.dark && palette.panel == Color32::BLACK {
        palette.panel
    } else {
        eased_fill(ui.ctx(), palette.panel, app.now_playing_tint())
    };
    egui::Panel::bottom("player-bar")
        .exact_size(theme::PLAYER_BAR_HEIGHT)
        .resizable(false)
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(fill)
                .inner_margin(Margin::symmetric(EDGE, 0)),
        )
        .show(ui, |ui| {
            let rect = ui.max_rect();
            let now = app.now_playing();
            if !palette.dark {
                ui.painter().hline(
                    rect.x_range(),
                    rect.top() + 0.5,
                    egui::Stroke::new(1.0, palette.outline),
                );
            }
            let cy = rect.center().y;
            let center = Rect::from_center_size(
                rect.center(),
                vec2((rect.width() * 0.4).max(transport_width()), rect.height()),
            );
            let left = Rect::from_min_max(rect.min, pos2(center.left(), rect.bottom()));

            // egui's cross-axis centring is unreliable across nested layouts of
            // mixed heights, so each region is placed in an explicit band that
            // is sized to its content and centred on the bar's midline.
            now_playing_block(app, ui, left, now.as_ref());

            transport(app, ui, now.as_ref(), center);

            let right_band = Rect::from_min_max(
                pos2(center.right(), cy - 15.0),
                pos2(rect.right(), cy + 15.0),
            );
            extras(app, ui, now.as_ref(), right_band);
        });
}

/// Ease the final fill's RGB. Untinted custom panels keep their alpha while
/// the colour returns to the panel colour.
fn eased_fill(ctx: &egui::Context, panel: Color32, tint: Option<Color32>) -> Color32 {
    let target = tint.map_or(panel, |tint| super::blend(panel, tint, TINT_STRENGTH));
    // Color32 stores premultiplied RGB, so interpolate unmultiplied channels.
    let [r, g, b, _] = target.to_srgba_unmultiplied();
    // A new pass after sign-out gets new ids without clearing other animations.
    let pass = ctx.cumulative_pass_nr();
    let session = ctx.data_mut(|data| {
        *data.get_temp_mut_or_insert_with(egui::Id::unique(TINT_SESSION_ID), || pass)
    });
    let channel = |axis: &'static str, value: u8| {
        ctx.animate_value_with_time(
            egui::Id::unique(("player-bar-tint", session, axis)),
            f32::from(value),
            crate::motion::seconds(ctx, TINT_FADE_SECONDS),
        )
        .round() as u8
    };
    let eased = [channel("r", r), channel("g", g), channel("b", b)];
    if eased == [r, g, b] {
        target
    } else {
        Color32::from_rgba_unmultiplied(eased[0], eased[1], eased[2], target.a())
    }
}

fn now_playing_block(app: &mut App, ui: &mut egui::Ui, region: Rect, now: Option<&NowPlaying>) {
    let palette = app.palette;
    let cy = region.center().y;
    let cover_rect = Rect::from_min_size(
        pos2(region.left() + 8.0, cy - COVER_SIZE / 2.0),
        Vec2::splat(COVER_SIZE),
    );
    let text_left = cover_rect.right() + 16.0;

    let Some(now) = now else {
        super::widgets::paint_cover(ui, &palette, None, cover_rect, 4.0, Icon::Music, None);
        let text_rect = Rect::from_min_size(
            pos2(text_left, cy - 17.0),
            vec2((region.right() - text_left - 8.0).max(40.0), 34.0),
        );
        let mut text_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(text_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        text_ui.spacing_mut().item_spacing.y = 2.0;
        theme::text(
            &mut text_ui,
            gettext(app.locale, "Nothing playing"),
            theme::medium(14.0),
            palette.secondary,
        );
        theme::text(
            &mut text_ui,
            gettext(app.locale, "Pick a song, album, or playlist"),
            theme::regular(12.0),
            palette.dim,
        );
        return;
    };

    super::widgets::playing_cover(
        ui,
        &palette,
        app.backend.art(),
        "player-bar",
        app.small_art(now, cover_rect.width()),
        cover_rect,
        4.0,
    );
    let song = app.now_playing_item();
    let drag_sense = if song.is_some() {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let cover_response = ui
        .interact(
            cover_rect,
            egui::Id::unique("now-playing-cover"),
            drag_sense,
        )
        .on_hover_cursor(if song.is_some() {
            egui::CursorIcon::Grab
        } else {
            egui::CursorIcon::Default
        });
    // Hovering the cover offers to dock the art large at the sidebar's
    // bottom, the way Spotify expands it. (#92)
    let art_available = now.art_url.is_some() || now.art_small.is_some();
    let expand_rect = Rect::from_center_size(
        pos2(cover_rect.right() - 10.0, cover_rect.top() + 10.0),
        Vec2::splat(18.0),
    );
    let offer_expand = art_available && !app.settings.art_expanded && app.settings.sidebar_visible;
    let over_expand = offer_expand && ui.rect_contains_pointer(expand_rect);
    if cover_response.clicked() && !over_expand {
        if let Some(id) = &now.album_id {
            app.actions.push(Action::Open(Page::Album(id.clone())));
        } else if let Some(id) = &now.show_id {
            app.actions.push(Action::Open(Page::Show(id.clone())));
        }
    }
    if offer_expand && (cover_response.hovered() || over_expand) {
        let expand = ui.interact(
            expand_rect,
            egui::Id::unique("now-playing-art-expand"),
            Sense::click(),
        );
        ui.painter()
            .circle_filled(expand_rect.center(), 9.0, palette.panel.gamma_multiply(0.9));
        Icon::ChevronUp.image(palette.text, 12.0).paint_at(
            ui,
            Rect::from_center_size(expand_rect.center(), Vec2::splat(12.0)),
        );
        if expand.clicked() {
            app.settings.art_expanded = true;
            app.actions.push(Action::SettingsChanged);
        }
    }
    // Only the Spotify playlists that support hiding a song offer the X.
    let hide_in = app
        .playing_context_uri()
        .filter(|uri| !now.is_episode && region.width() >= 260.0 && app.can_hide_in(uri));
    let buttons_width = if now.is_episode {
        0.0
    } else if hide_in.is_some() {
        72.0
    } else {
        44.0
    } + if app.dj_active() { 36.0 } else { 0.0 };
    let text_width = (region.right() - text_left - buttons_width).max(1.0);
    // The one sign of an uncensored recording: a dot after the title, which
    // a long title makes room for.
    let dot = app.is_uncensored(now).then(|| {
        ui.painter()
            .layout_no_wrap(" •".into(), theme::medium(14.0), palette.text)
    });
    let dot_width = dot.as_ref().map_or(0.0, |dot| dot.size().x);
    // What Soloist reports for the song, on a line of its own under the
    // artist, as Spotify's Lossless is. Without it the two lines stay centred.
    let format = app.soloist_stream(&now.uri).map(|stream| {
        let colour = if stream.lossless() {
            palette.accent
        } else {
            palette.secondary
        };
        let detail = stream_detail(app.locale, stream, app.settings.soloist_normalize);
        (stream.label(), colour, detail)
    });
    let format_font = theme::medium(12.0);
    let displayed_text_width: f32 = {
        let title =
            ui.painter()
                .layout_no_wrap(now.title.clone(), theme::medium(14.0), palette.text);
        let subtitle = ui.painter().layout_no_wrap(
            now.subtitle.clone(),
            theme::regular(12.0),
            palette.secondary,
        );
        let format = format.as_ref().map_or(0.0, |(label, colour, _)| {
            ui.painter()
                .layout_no_wrap(label.clone(), format_font.clone(), *colour)
                .size()
                .x
        });
        (title.size().x + dot_width)
            .max(subtitle.size().x)
            .max(format)
            .min(text_width)
    };
    let text_height = if format.is_some() { 53.0 } else { 37.0 };
    let info_rect = Rect::from_min_size(
        pos2(text_left, (cy - text_height / 2.0).round()),
        vec2(text_width, text_height),
    );

    let mut text_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(info_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    text_ui.set_clip_rect(info_rect.intersect(ui.clip_rect()));
    text_ui.spacing_mut().item_spacing.y = 2.0;
    text_ui.set_max_width(text_width - dot_width);
    // A title with nowhere to go reads as plain text: only a real
    // destination earns the link's underline.
    let title_response = if now.album_id.is_some() || now.show_id.is_some() {
        theme::link(&mut text_ui, &now.title, theme::medium(14.0), palette.text)
    } else {
        theme::text(&mut text_ui, &now.title, theme::medium(14.0), palette.text)
    }
    .interact(drag_sense);
    text_ui.set_max_width(text_width);
    if let Some(dot) = dot {
        let at = title_response.rect.right_top();
        text_ui.painter().galley(at, dot, palette.text);
    }
    if title_response.clicked() {
        if let Some(id) = &now.album_id {
            app.actions.push(Action::Open(Page::Album(id.clone())));
        } else if let Some(id) = &now.show_id {
            app.actions.push(Action::Open(Page::Show(id.clone())));
        }
    }
    let mut responses = vec![cover_response, title_response];
    text_ui.horizontal_top(|ui| {
        if app.is_suggested(&now.uri) {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (rect, response) = ui.allocate_exact_size(vec2(12.0, 15.0), Sense::hover());
            let rect = Rect::from_center_size(rect.center(), Vec2::splat(11.0));
            theme::paint_icon(ui, Icon::SparkleFilled, rect, 11.0, palette.accent);
            response.on_hover_text(gettext(app.locale, "Added by Smart Shuffle"));
        }
        if now.artists.is_empty() {
            // An episode: the line under the title is the show's name, a
            // link only when the show's page exists.
            let response = if now.show_id.is_some() {
                theme::link(ui, &now.subtitle, theme::regular(12.0), palette.subtext())
            } else {
                theme::text(ui, &now.subtitle, theme::regular(12.0), palette.subtext())
            }
            .interact(drag_sense);
            if response.clicked()
                && let Some(id) = &now.show_id
            {
                app.actions.push(Action::Open(Page::Show(id.clone())));
            }
            responses.push(response);
        } else {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (index, artist) in now.artists.iter().enumerate() {
                if index > 0 {
                    theme::text(ui, ", ", theme::regular(12.0), palette.subtext());
                }
                let response = if artist.id.is_some() {
                    theme::link(ui, &artist.name, theme::regular(12.0), palette.subtext())
                } else {
                    theme::text(ui, &artist.name, theme::regular(12.0), palette.subtext())
                }
                .interact(drag_sense);
                if response.clicked()
                    && let Some(id) = &artist.id
                {
                    app.actions.push(Action::Open(Page::Artist(id.clone())));
                }
                responses.push(response);
            }
        }
    });
    if let Some((label, colour, detail)) = format {
        // It takes the pointer as the other lines do, so the visualizer
        // behind it is not hovered and keeps its own tooltip away (#1512).
        let response = theme::text(&mut text_ui, label, format_font, colour)
            .interact(drag_sense)
            .on_hover_text(detail);
        responses.push(response);
    }
    if responses
        .iter()
        .any(|response| response.drag_started_by(egui::PointerButton::Primary))
        && let Some(item) = &song
    {
        egui::DragAndDrop::set_payload(
            ui.ctx(),
            DragTrack {
                title: item.name().to_string(),
                image: app.item_image(item, 64),
                items: vec![item.clone()],
                from: None,
                source_playlist: None,
                from_queue: false,
            },
        );
    }

    // The playing thing answers the same right-click menu as a table row,
    // from the cover or the words.
    if let Some(item) = &song {
        let context = app.editable_context_playlist();
        for response in &responses {
            fastframe_ui::Menu::new().show_context(response, |ui| {
                super::widgets::item_menu(ui, app, item, context.as_ref(), None)
            });
        }
    }

    if !now.is_episode {
        let mut button_x = text_left + displayed_text_width + 30.0;
        if let Some(playlist_uri) = hide_in {
            let hidden = app.hidden_in(&playlist_uri, &now.uri);
            let (icon, label) = if hidden {
                (Icon::Eye, gettext(app.locale, "Show in this playlist"))
            } else {
                (Icon::X, gettext(app.locale, "Hide in this playlist"))
            };
            if theme::icon_button_in_cell(
                ui,
                ui.scope_id().with("player-hide-in-playlist"),
                Rect::from_center_size(pos2(button_x, cy), Vec2::splat(28.0)),
                icon,
                18.0,
                palette.text,
                palette.secondary,
                ui.opacity() == 0.0,
                &label,
            )
            .clicked()
            {
                app.actions.push(Action::SetHiddenInPlaylist {
                    playlist_uri,
                    track_uri: now.uri.clone(),
                    hidden: !hidden,
                });
            }
            button_x += 28.0;
        }
        let saved = app.is_saved(&now.uri).unwrap_or(false);
        let (icon, color, hover, tooltip) = if saved {
            (
                Icon::CircleCheck,
                palette.accent,
                palette.accent_hover,
                gettext(app.locale, "Add to playlist"),
            )
        } else {
            (
                Icon::CirclePlus,
                palette.text,
                palette.secondary,
                gettext(app.locale, "Save to Liked Songs"),
            )
        };
        if app.dj_active() {
            let at = pos2(button_x + 36.0, cy);
            super::dj::button(app, ui, Rect::from_center_size(at, Vec2::splat(32.0)));
        }
        let response = theme::icon_button_in_cell(
            ui,
            ui.scope_id().with("player-save"),
            Rect::from_center_size(pos2(button_x, cy), Vec2::splat(28.0)),
            icon,
            18.0,
            color,
            hover,
            ui.opacity() == 0.0,
            &tooltip,
        );
        recent_plays_badge(app, ui, now, button_x + 24.0, region);
        let popup_id = egui::Id::unique(LIKED_POPUP_ID);
        let query_id = popup_id.with("query");
        let checks_id = popup_id.with("checks");
        // What the menu holds while open, dropped once it closes.
        let forget = |ui: &mut egui::Ui| {
            ui.data_mut(|data| {
                data.remove::<String>(query_id);
                data.remove::<PlaylistChecks>(checks_id);
            });
        };
        // A saved song's check opens a checklist of Liked Songs and the
        // playlists, as Spotify's phone app does: checks change nothing
        // until Done, and a click outside drops them. The first click on a
        // song not yet liked still likes it at once (#792).
        match song.as_ref().filter(|_| saved) {
            None => {
                egui::Popup::close_id(ui.ctx(), popup_id);
                forget(ui);
                if response.clicked() {
                    app.actions.push(Action::ToggleSaved(now.uri.clone()));
                }
            }
            Some(item) => {
                let shown = fastframe_ui::Menu::new()
                    .id(popup_id)
                    .close_on_click_outside(true)
                    .show(&response, |menu| {
                        let ui = menu.ui();
                        let stored = ui.data(|data| data.get_temp::<String>(query_id));
                        let fresh = stored.is_none();
                        let mut query = stored.unwrap_or_default();
                        let mut checks = ui
                            .data(|data| data.get_temp::<PlaylistChecks>(checks_id))
                            .filter(|checks| checks.uri == item.uri())
                            .unwrap_or_else(|| {
                                let checks = PlaylistChecks::new(app, item);
                                if checks.has_unread() {
                                    app.actions
                                        .push(Action::FindInPlaylists(checks.uri.clone()));
                                }
                                checks
                            });
                        checks.learn(app);
                        let before = app.actions.len();
                        let field = super::widgets::playlist_picker(
                            ui,
                            app,
                            std::slice::from_ref(item),
                            &mut query,
                            Some(&mut checks),
                        );
                        if fresh {
                            field.request_focus();
                        }
                        super::widgets::picker_separator(ui, &palette);
                        let done = ui
                            .with_layout(Layout::right_to_left(Align::Center), |ui| {
                                theme::pill_button(ui, &palette, &gettext(app.locale, "Done"), true)
                            })
                            .inner
                            .clicked();
                        if done {
                            if !checks.liked {
                                app.actions.push(Action::ToggleSaved(now.uri.clone()));
                            }
                            let changes = checks.changes(app, item);
                            app.actions.extend(changes);
                        }
                        ui.data_mut(|data| {
                            data.insert_temp(query_id, query);
                            data.insert_temp(checks_id, checks);
                        });
                        // Done or New playlist closes it.
                        if done || app.actions.len() > before {
                            menu.close();
                        }
                    });
                if shown.is_none() {
                    forget(ui);
                }
            }
        }
    }
}

/// Count the same plays that the Recent tab can actually show. The screen
/// can refresh very often while playing, but that list only changes when
/// the app replaces its shared snapshot.
fn recent_plays_badge(app: &mut App, ui: &egui::Ui, now: &NowPlaying, x: f32, region: Rect) {
    use std::sync::{Arc, Weak};

    #[derive(Clone)]
    struct PlayCount {
        rows: Weak<[crate::api::models::PlayHistory]>,
        uri: String,
        count: usize,
    }

    let remaining = region.right() - x;
    if remaining < 68.0 || app.recents_view.is_empty() {
        return;
    }
    let count = ui.data_mut(|data| {
        let id = ui.scope_id().with("player-recent-count");
        if let Some(last) = data.get_temp::<PlayCount>(id)
            && last.uri == now.uri
            && last.rows.ptr_eq(&Arc::downgrade(&app.recents_view))
        {
            return last.count;
        }
        let count = app
            .recents_view
            .iter()
            .filter(|row| row.track.uri == now.uri)
            .count();
        data.insert_temp(
            id,
            PlayCount {
                rows: Arc::downgrade(&app.recents_view),
                uri: now.uri.clone(),
                count,
            },
        );
        count
    });
    if count == 0 {
        return;
    }
    let label = format!("{} · {count}", gettext(app.locale, "Recent"));
    let palette = app.palette;
    let galley = ui
        .painter()
        .layout_no_wrap(label, theme::semibold(11.0), palette.text);
    let width = galley.size().x + 16.0;
    if width > remaining {
        return;
    }
    let rect = Rect::from_center_size(pos2(x + width / 2.0, region.center().y), vec2(width, 19.0));
    let response = ui.interact(rect, ui.scope_id().with("player-recents"), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), galley.text())
    });
    let fill = if response.hovered() {
        palette.surface_hover
    } else {
        palette.surface
    };
    ui.painter().rect_filled(rect, 10.0, fill);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, palette.text);
    theme::focus_ring(ui, &response);
    if response
        .on_hover_text(gettext(app.locale, "Recently played"))
        .clicked()
    {
        if !app.show_queue_panel && !matches!(app.page(), Page::Queue) {
            app.actions.push(Action::ToggleQueuePanel);
        }
        app.actions.push(Action::SetQueueTab(QueueTab::Recents));
    }
}

/// Put the outer buttons 40 points apart and allow a little more room for
/// the play disc. The hit target includes the space just around the disc.
const TRANSPORT_WIDTHS: [f32; 5] = [32.0, 32.0, 48.0, 32.0, 32.0];
const TRANSPORT_GAP: f32 = 8.0;

fn seek_width(region_width: f32) -> f32 {
    (region_width - 2.0 * TIME_GUTTER).clamp(72.0, SEEK_MAX)
}

// A small dot distinguishes an active toggle when the accent and foreground
// colours are identical, as they are on the black theme.
fn selected_dot(ui: &egui::Ui, response: &egui::Response, color: Color32) {
    ui.painter()
        .circle_filled(response.rect.center() + vec2(0.0, 13.0), 2.0, color);
}

/// The transport's buttons from Shuffle to Repeat, centred in the bar.
fn transport_width() -> f32 {
    TRANSPORT_WIDTHS.iter().sum::<f32>() + TRANSPORT_GAP * 4.0
}

/// The id of the transport's `name` button, drawn in its cell without the
/// child Ui it once had: the id the child took from `ui` stays taken, so
/// the bar's later widgets keep theirs.
fn transport_id(ui: &mut egui::Ui, name: &'static str) -> egui::Id {
    ui.skip_ahead_auto_ids(1);
    ui.scope_id().with(("transport", name))
}

/// Whether the transport draws its loading spinner in place of play/pause.
/// It spins from a press of Play or a song pick until Spotify reacts. A play
/// held for a connecting engine keeps the pause control instead: the wait may
/// be long, and Pause is what cancels it (#1324).
pub(crate) fn transport_shows_spinner(app: &App, now: Option<&NowPlaying>) -> bool {
    let playing = now.is_some_and(|now| now.playing);
    let loading = now.is_some_and(|now| now.loading);
    (loading || app.any_play_pending()) && !(playing && app.play_held())
}

fn transport(app: &mut App, ui: &mut egui::Ui, now: Option<&NowPlaying>, region: Rect) {
    let palette = app.palette;
    // Everything here is placed with explicit rects: egui's implicit rows
    // centre each widget in the row height known when it is added, which
    // left earlier icons riding high next to the play disc.
    //
    // The top of the play disc lines up with the album cover. The seek
    // bar sits one disc diameter below the centre of the buttons.
    let cy = region.center().y - 12.0;
    let enabled = now.is_some_and(|now| now.can_control) || app.is_connected();
    let playing = now.is_some_and(|now| now.playing);
    let shuffle = now.map_or_else(|| app.playing_context_shuffle(), |now| now.shuffle);
    let repeat = now.map(|now| now.repeat).unwrap_or_default();
    let skip_color = if enabled { palette.text } else { palette.dim };
    let dim = if palette.dark {
        palette.text.gamma_multiply(0.30)
    } else {
        palette.dim
    };

    let widths = TRANSPORT_WIDTHS;
    let mut x = region.center().x - transport_width() / 2.0;
    let mut slot = |width: f32| {
        let rect = Rect::from_center_size(pos2(x + width / 2.0, cy), vec2(width, 36.0));
        x += width + TRANSPORT_GAP;
        rect
    };
    let centered = |ui: &mut egui::Ui, rect: Rect| {
        ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        )
    };
    let hidden = ui.opacity() == 0.0;

    let context = app.smart_shuffle_context();
    let smart = app.smart_shuffle_shown(context.as_deref());
    let offers_smart = app.smart_shuffle_offered(context.as_deref());
    let shuffle_color = if shuffle { palette.accent } else { dim };
    let id = transport_id(ui, "shuffle");
    let shuffle_button = theme::icon_button_in_cell(
        ui,
        id,
        slot(widths[0]),
        if smart {
            Icon::SmartShuffle
        } else {
            Icon::Shuffle
        },
        18.0,
        shuffle_color,
        if shuffle {
            palette.accent_hover
        } else {
            palette.text
        },
        hidden,
        &super::widgets::shuffle_tip(app.locale, shuffle, smart, offers_smart),
    );
    shuffle_button.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::CheckBox,
            ui.is_enabled(),
            shuffle,
            if smart {
                gettext(app.locale, "Smart Shuffle")
            } else {
                gettext(app.locale, "Shuffle")
            },
        )
    });
    if shuffle {
        selected_dot(ui, &shuffle_button, palette.accent);
    }
    if shuffle_button.clicked() {
        app.actions.push(if offers_smart {
            Action::SmartShuffle
        } else {
            Action::ToggleShuffle
        });
    }

    let id = transport_id(ui, "previous");
    if theme::icon_button_in_cell(
        ui,
        id,
        slot(widths[1]),
        Icon::SkipBackFilled,
        18.0,
        skip_color,
        palette.secondary,
        hidden,
        &gettext(app.locale, "Previous"),
    )
    .clicked()
    {
        app.actions.push(Action::Previous);
    }

    let disc = slot(widths[2]);
    if transport_shows_spinner(app, now) {
        let mut cell = centered(ui, disc);
        theme::circle_spinner(
            &mut cell,
            32.0,
            palette.text,
            palette.window,
            &gettext(app.locale, "Loading…"),
        );
    } else {
        let icon = if playing {
            Icon::PauseFilled
        } else {
            Icon::PlayFilled
        };
        let hover = palette.text_hover();
        let diameter = if ui.rect_contains_pointer(disc) {
            34.0
        } else {
            32.0
        };
        let id = transport_id(ui, "play");
        if theme::circle_button_in_cell(
            ui,
            id,
            disc,
            icon,
            diameter,
            palette.text,
            hover,
            palette.window,
            &if playing {
                gettext(app.locale, "Pause")
            } else {
                gettext(app.locale, "Play")
            },
        )
        .clicked()
        {
            app.actions.push(Action::TogglePlay);
        }
    }

    let id = transport_id(ui, "next");
    if theme::icon_button_in_cell(
        ui,
        id,
        slot(widths[3]),
        Icon::SkipForwardFilled,
        18.0,
        skip_color,
        palette.secondary,
        hidden,
        &gettext(app.locale, "Next"),
    )
    .clicked()
    {
        app.actions.push(Action::Next);
    }

    let (repeat_icon, repeat_color, tooltip) = match repeat {
        RepeatMode::Off => (Icon::Repeat, dim, gettext(app.locale, "Repeat")),
        RepeatMode::Context => (
            Icon::Repeat,
            palette.accent,
            gettext(app.locale, "Repeat one"),
        ),
        RepeatMode::Track => (
            Icon::Repeat1,
            palette.accent,
            gettext(app.locale, "Repeat off"),
        ),
    };
    let id = transport_id(ui, "repeat");
    let repeat_button = theme::icon_button_in_cell(
        ui,
        id,
        slot(widths[4]),
        repeat_icon,
        18.0,
        repeat_color,
        if repeat == RepeatMode::Off {
            palette.text
        } else {
            palette.accent_hover
        },
        hidden,
        &tooltip,
    );
    if repeat != RepeatMode::Off {
        selected_dot(ui, &repeat_button, palette.accent);
    }
    if repeat_button.clicked() {
        app.actions.push(Action::CycleRepeat);
    }

    let row_cy = cy + 32.0;
    let slider_width = seek_width(region.width());
    let (position, duration) = now
        .map(|now| (now.position_ms, now.duration_ms))
        .unwrap_or((0, 0));
    let shown_position = match app.seek_preview {
        Some(fraction) => (fraction * duration as f32) as u32,
        None => position,
    };
    let time_color = if now.is_some() {
        palette.text
    } else {
        palette.dim
    };
    let slider_left = region.center().x - slider_width / 2.0;
    ui.painter().text(
        pos2(slider_left - 8.0, row_cy),
        egui::Align2::RIGHT_CENTER,
        util::format_duration_ms(shown_position),
        theme::regular(12.0),
        time_color,
    );
    let slider_rect =
        Rect::from_center_size(pos2(region.center().x, row_cy), vec2(slider_width, 16.0));
    // The slider fills its rectangle, as it did in a child Ui of its own;
    // the id that child took stays taken, so the bar's later ids keep.
    ui.skip_ahead_auto_ids(1);
    let fraction = if duration > 0 {
        position as f32 / duration as f32
    } else {
        0.0
    };
    match thin_slider_at(
        ui,
        &palette,
        egui::Id::unique("seek-slider"),
        &gettext(app.locale, "Playback position (%)"),
        fraction,
        slider_rect.round_ui(),
        None,
    ) {
        SliderEvent::Dragging(value) => app.seek_preview = Some(value),
        SliderEvent::Committed(value) => {
            app.seek_preview = None;
            if duration > 0 {
                app.actions
                    .push(Action::Seek((value * duration as f32) as u32));
            }
        }
        SliderEvent::None => {}
    }
    ui.painter().text(
        pos2(slider_left + slider_width + 8.0, row_cy),
        egui::Align2::LEFT_CENTER,
        util::format_duration_ms(duration),
        theme::regular(12.0),
        time_color,
    );
}

const EXTRA_GAP: f32 = 2.0;
const EXTRA_PITCH: f32 = 18.0 + theme::ICON_BUTTON_PAD + EXTRA_GAP;
const VOLUME_MIN: f32 = 48.0;
const VOLUME_MAX: f32 = 92.0;
const VOLUME_GAP: f32 = 8.0;
// Output controls are mute, mini player and full screen. The panel controls
// are devices, queue, lyrics, listening activity and the equalizer.
const OUTPUT_WIDTH: f32 = 3.0 * EXTRA_PITCH + VOLUME_GAP + TRANSPORT_GAP;
const PANEL_CONTROLS_WIDTH: f32 = 5.0 * EXTRA_PITCH;

/// Whether the full screen button has room beside the rest, keeping clear of
/// the transport, with `room` points to the right of it.
fn full_screen_button_fits(room: f32) -> bool {
    room >= OUTPUT_WIDTH + VOLUME_MAX
}

fn extras_layout(room: f32) -> (bool, f32) {
    let stacked = room < OUTPUT_WIDTH + PANEL_CONTROLS_WIDTH + VOLUME_MIN;
    let panels = if stacked { 0.0 } else { PANEL_CONTROLS_WIDTH };
    (
        stacked,
        (room - OUTPUT_WIDTH - panels).clamp(VOLUME_MIN, VOLUME_MAX),
    )
}

fn extra_button(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    icon: Icon,
    active: bool,
    label: &str,
) -> egui::Response {
    let (color, hover) = if active {
        (palette.accent, palette.accent_hover)
    } else {
        (palette.secondary, palette.text)
    };
    let response = theme::icon_button(ui, icon, 18.0, color, hover, label);
    if active {
        selected_dot(ui, &response, palette.accent);
    }
    response
}

fn extras(app: &mut App, parent: &mut egui::Ui, now: Option<&NowPlaying>, band: Rect) {
    // At narrow widths keep all controls available in two rows, aligned
    // with the two rows in the centre of the player.
    let (stacked, volume_width) = extras_layout(band.width());
    let mut row = |offset: f32| {
        let mut ui = parent.new_child(
            UiBuilder::new()
                .max_rect(band.translate(vec2(0.0, offset)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        ui.spacing_mut().item_spacing.x = EXTRA_GAP;
        ui
    };
    let mut right = row(if stacked { 16.0 } else { 0.0 });
    output_controls(app, &mut right, now, volume_width);
    if stacked {
        right = row(-16.0);
    }
    panel_controls(app, &mut right, now, band.left());
}

fn output_controls(app: &mut App, ui: &mut egui::Ui, now: Option<&NowPlaying>, volume_width: f32) {
    let palette = app.palette;
    let volume = now
        .map(|now| now.volume_percent)
        .unwrap_or_else(|| crate::app::volume_to_percent(app.local.volume));
    let shown = match app.volume_preview {
        Some(fraction) => (fraction * 100.0).round() as u8,
        None => volume,
    };
    // Some remote devices, such as a phone playing over Bluetooth, refuse
    // volume changes from other apps: show their volume but don't offer to
    // change it.
    let adjustable = !app.soloist_waiting() && now.is_none_or(|now| now.can_set_volume);
    let room = ui.max_rect().width();
    if full_screen_button_fits(room) {
        let inside = app.lyrics_fullscreen.is_some();
        let (icon, tip) = if inside {
            (Icon::Shrink, gettext(app.locale, "Leave full screen (Esc)"))
        } else {
            (Icon::Expand, gettext(app.locale, "Full screen lyrics"))
        };
        if extra_button(ui, &palette, icon, false, &tip).clicked() {
            app.actions.push(Action::SetLyricsFullscreen(!inside));
        }
    }
    if room >= OUTPUT_WIDTH - EXTRA_PITCH + VOLUME_MIN {
        if extra_button(
            ui,
            &palette,
            Icon::PictureInPicture,
            false,
            super::keys::platform_shortcut(
                &gettext(app.locale, "Mini player (Ctrl+M)"),
                &gettext(app.locale, "Mini player (Cmd+Shift+M)"),
            ),
        )
        .clicked()
        {
            app.actions.push(Action::ToggleWinampWindow);
        }
        ui.add_space(VOLUME_GAP);
    }
    let controls = ui.add_enabled_ui(adjustable, |ui| {
        match thin_slider(
            ui,
            &palette,
            egui::Id::unique("volume-slider"),
            &gettext(app.locale, "Volume (%)"),
            shown as f32 / 100.0,
            volume_width,
            Some(0.05),
        ) {
            SliderEvent::Dragging(value) => {
                app.volume_preview = Some(value);
                app.actions
                    .push(Action::PreviewVolume((value * 100.0).round() as u8));
            }
            SliderEvent::Committed(value) => {
                app.volume_preview = None;
                app.actions
                    .push(Action::SetVolume((value * 100.0).round() as u8));
            }
            SliderEvent::None => {}
        }
        let volume_icon = match shown {
            0 => Icon::VolumeX,
            1..=33 => Icon::Volume,
            34..=66 => Icon::Volume1,
            _ => Icon::Volume2,
        };
        if extra_button(
            ui,
            &palette,
            volume_icon,
            false,
            &if shown == 0 {
                gettext(app.locale, "Unmute")
            } else {
                gettext(app.locale, "Mute")
            },
        )
        .clicked()
        {
            app.actions.push(Action::ToggleMute);
        }
    });
    if !adjustable {
        ui.interact(
            controls.response.rect,
            egui::Id::unique("volume-fixed"),
            egui::Sense::hover(),
        )
        .on_hover_text(gettext(
            app.locale,
            "This device's volume can't be changed from Spotifast",
        ));
    }
}

fn panel_controls(
    app: &mut App,
    ui: &mut egui::Ui,
    now: Option<&NowPlaying>,
    transport_right: f32,
) {
    let palette = app.palette;
    let remote = now.is_some_and(|now| !now.local) && !app.targets_own_soloist();
    // Playing elsewhere, the button shows that device's own icon.
    let icon = now
        .filter(|_| remote)
        .and_then(|now| now.device_kind.as_deref())
        .map_or(Icon::Speaker, super::devices::device_icon);
    let devices = extra_button(
        ui,
        &palette,
        icon,
        remote,
        &gettext(app.locale, "Connect to a device"),
    );
    ui.ctx().data_mut(|data| {
        data.insert_temp(
            egui::Id::unique(super::devices::BUTTON_RECT_ID),
            devices.rect,
        )
    });
    if devices.clicked() {
        app.actions.push(Action::ToggleDevicesPopup);
    }
    let queue_open = app.show_queue_panel || matches!(app.page(), Page::Queue);
    let queue_button = extra_button(
        ui,
        &palette,
        Icon::ListVideo,
        queue_open,
        &gettext(app.locale, "Queue"),
    );
    if queue_button.clicked() {
        app.actions.push(Action::ToggleQueuePanel);
    }
    // A dragged song dropped on the queue button queues it, same as the
    // "Add to queue" menu item.
    if let Some(track) = queue_button.dnd_release_payload::<DragTrack>() {
        app.actions.push(Action::QueueMany {
            songs: track
                .items
                .iter()
                .map(|item| (item.uri().to_string(), item.name().to_string()))
                .collect(),
        });
    }
    if extra_button(
        ui,
        &palette,
        Icon::Mic,
        matches!(app.page(), Page::Lyrics) || app.lyrics_fullscreen.is_some(),
        &gettext(app.locale, "Lyrics"),
    )
    .clicked()
    {
        super::lyrics::toggle(app);
    }
    // The volume slider takes exactly the room these leave, so rounding to
    // whole pixels must not cost a button at some widths.
    let space_for_button =
        |ui: &egui::Ui| ui.min_rect().left() - transport_right >= EXTRA_PITCH + TRANSPORT_GAP - 1.0;
    if space_for_button(ui) {
        let equalizer = extra_button(
            ui,
            &palette,
            Icon::Sliders,
            app.show_equalizer || (app.settings.eq_on && app.audio_processing_available()),
            &gettext(app.locale, "Equalizer"),
        );
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                egui::Id::unique(super::equalizer::BUTTON_RECT_ID),
                equalizer.rect,
            )
        });
        if equalizer.clicked() {
            app.actions.push(Action::ToggleEqualizerPopup);
        }
    }
    // The top bar has this one too, so it is the first to give way.
    if space_for_button(ui)
        && extra_button(
            ui,
            &palette,
            Icon::Users,
            app.show_friends_panel,
            &gettext(app.locale, "Listening activity"),
        )
        .clicked()
    {
        app.actions.push(Action::ToggleFriendsPanel);
    }
}

fn stream_detail(
    locale: crate::i18n::Locale,
    stream: &crate::soloist::quality::Stream,
    normalize: bool,
) -> String {
    let mut lines = vec![format!(
        "{}: {}",
        gettext(locale, "Format"),
        if stream.lossless() {
            format!("{} ({})", stream.codec_name(), gettext(locale, "lossless"))
        } else {
            stream.codec_name()
        }
    )];
    if let Some(bits) = stream.bit_depth() {
        lines.push(format!("{}: {bits}-bit", gettext(locale, "Bit depth")));
    }
    lines.push(format!(
        "{}: {} kHz",
        gettext(locale, "Sample rate"),
        stream.khz()
    ));
    if stream.average_bitrate > 0 {
        lines.push(format!(
            "{}: {} kbps",
            gettext(locale, "Bitrate"),
            stream.kbps()
        ));
    }
    if stream.bitrate > 0 {
        lines.push(format!(
            "{}: {} kbps",
            gettext(locale, "Quality tier"),
            stream.bitrate / 1000
        ));
    }
    if !stream.sample_format.is_empty() {
        lines.push(format!(
            "{}: {}",
            gettext(locale, "Decoded as"),
            stream.sample_format
        ));
    }
    if !stream.output.is_empty() {
        lines.push(format!("{}: {}", gettext(locale, "Output"), stream.output));
    }
    let normalization = match stream.gain_db {
        _ if !normalize => gettext(locale, "Off").into_owned(),
        Some(gain) => format!("{} ({gain:+.1} dB)", stream.normalization),
        None if stream.normalization.is_empty() => gettext(locale, "On").into_owned(),
        None => stream.normalization.clone(),
    };
    lines.push(format!(
        "{}: {normalization}",
        gettext(locale, "Normalization")
    ));
    lines.join("\n")
}

#[cfg(test)]
mod player_bar_tint_tests {
    use super::*;
    use crate::theme::Palette;

    /// Run one frame at `time` and report the bar's actual fill.
    fn frame(ctx: &egui::Context, time: f64, panel: Color32, tint: Option<Color32>) -> Color32 {
        let mut fill = Color32::PLACEHOLDER;
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |ui| fill = eased_fill(ui.ctx(), panel, tint),
        );
        output.textures_delta.clear();
        fill
    }

    #[test]
    fn a_song_without_art_preserves_translucent_panel() {
        for panel in [
            Palette::dark().panel,
            Palette::light().panel,
            Color32::from_rgba_unmultiplied(80, 120, 180, 128),
        ] {
            let ctx = egui::Context::default();
            assert_eq!(frame(&ctx, 0.0, panel, None), panel);
            let art = Color32::from_rgb(200, 40, 90);
            frame(&ctx, 0.1, panel, Some(art));
            frame(&ctx, 0.6, panel, Some(art));
            assert_eq!(frame(&ctx, 0.7, panel, None).a(), panel.a());
            assert_eq!(frame(&ctx, 1.2, panel, None), panel);
        }
    }

    #[test]
    fn the_first_frame_shows_the_tint_without_fading_in() {
        let ctx = egui::Context::default();
        let panel = Palette::dark().panel;
        let art = Color32::from_rgb(200, 40, 90);
        assert_eq!(
            frame(&ctx, 0.0, panel, Some(art)),
            super::super::blend(panel, art, TINT_STRENGTH)
        );
    }

    #[test]
    fn first_art_after_an_untinted_frame_fades_in() {
        let ctx = egui::Context::default();
        let panel = Palette::dark().panel;
        let art = Color32::from_rgb(220, 140, 160);
        let target = super::super::blend(panel, art, TINT_STRENGTH);
        let fade = f64::from(TINT_FADE_SECONDS);

        assert_eq!(frame(&ctx, 0.0, panel, None), panel);
        assert_eq!(frame(&ctx, 0.1, panel, Some(art)), panel);
        let middle = frame(&ctx, 0.1 + fade / 2.0, panel, Some(art));
        assert_ne!(middle, panel);
        assert_ne!(middle, target);
        assert_eq!(frame(&ctx, 0.1 + fade, panel, Some(art)), target);
    }

    #[test]
    fn changing_songs_mid_fade_continues_from_the_visible_colour() {
        let ctx = egui::Context::default();
        let panel = Palette::dark().panel;
        let first = Color32::from_rgb(20, 40, 60);
        let second = Color32::from_rgb(220, 140, 160);
        let third = Color32::from_rgb(40, 230, 30);
        let first_fill = super::super::blend(panel, first, TINT_STRENGTH);
        let second_fill = super::super::blend(panel, second, TINT_STRENGTH);
        let third_fill = super::super::blend(panel, third, TINT_STRENGTH);
        let fade = f64::from(TINT_FADE_SECONDS);

        assert_eq!(frame(&ctx, 0.0, panel, Some(first)), first_fill);
        assert_eq!(frame(&ctx, 0.05, panel, Some(second)), first_fill);
        let middle = frame(&ctx, 0.2, panel, Some(second));
        assert_ne!(middle, first_fill);
        assert_ne!(middle, second_fill);
        assert_eq!(frame(&ctx, 0.2, panel, Some(third)), middle);
        assert_ne!(frame(&ctx, 0.2 + fade / 2.0, panel, Some(third)), middle);
        assert_eq!(frame(&ctx, 0.2 + fade, panel, Some(third)), third_fill);
    }

    #[test]
    fn a_new_session_does_not_reuse_the_previous_tint() {
        let ctx = egui::Context::default();
        let panel = Palette::dark().panel;
        let first = Color32::from_rgb(20, 40, 60);
        let second = Color32::from_rgb(220, 140, 160);
        let next_session = Color32::from_rgb(40, 230, 30);

        frame(&ctx, 0.0, panel, Some(first));
        frame(&ctx, 0.1, panel, Some(second));
        assert_ne!(
            frame(&ctx, 0.2, panel, Some(second)),
            super::super::blend(panel, second, TINT_STRENGTH)
        );

        end_tint_session(&ctx);
        assert_eq!(
            frame(&ctx, 0.21, panel, Some(next_session)),
            super::super::blend(panel, next_session, TINT_STRENGTH)
        );

        end_tint_session(&ctx);
        assert_eq!(frame(&ctx, 0.22, panel, None), panel);
    }

    /// A window too narrow for it loses the button, not the volume.
    #[test]
    fn the_full_screen_button_goes_when_the_bar_is_tight() {
        assert!(full_screen_button_fits(320.0));
        assert!(!full_screen_button_fits(200.0));
    }

    #[test]
    fn narrow_windows_stack_controls_and_wide_windows_limit_the_seek_bar() {
        let regions = |width: f32| {
            let inner = width - 2.0 * f32::from(EDGE);
            (inner * 0.4, inner * 0.3)
        };
        let (center, side) = regions(crate::window::MAIN_MIN_SIZE[0]);
        assert!(center >= transport_width());
        assert!(seek_width(center) + 2.0 * TIME_GUTTER <= center);
        assert!(full_screen_button_fits(side));
        assert_eq!(extras_layout(side), (true, VOLUME_MAX));

        for width in [1280.0, 1920.0, 2560.0] {
            let (_, side) = regions(width);
            assert_eq!(extras_layout(side), (false, VOLUME_MAX));
        }
        let (center, _) = regions(1920.0);
        assert_eq!(seek_width(center), 606.0);
        assert_eq!(transport_width(), 208.0);
    }
}
