//! The words of the playing track, in a side panel that follows the song.

use egui::{Align, Color32, Frame, Layout, Margin, Rect, Sense, UiBuilder, pos2, vec2};

use crate::app::{App, NowPlaying};
use crate::i18n::{Locale, gettext, pgettext};
use crate::lyrics::{Source, shifted};
use crate::model::{Action, Loadable, LyricsPosition, Page};
use crate::theme::{self, Icon};

use super::widgets;

mod plus;
pub use plus::PlusSettings;
pub(crate) use plus::plus_options;

const LINE_GAP: f32 = 10.0;
/// The gap between lines in full screen, wider than the panel's.
const FULLSCREEN_LINE_GAP: f32 = 27.0;
/// Where the line being sung sits, as a fraction of the visible lyrics from
/// the top: high up, so the lines to come fill most of the view.
const SUNG_LINE_AT: f32 = 0.2;

/// How much bigger the line being sung is in full screen.
const SUNG_LINE_GROWTH: f32 = 1.15;

/// How far the top of a `line_height` row sits from the top of the view when
/// it is scrolled to where a sung line sits. A row too tall to rise that far
/// sits at the top instead.
fn above_sung_line(viewport: f32, line_height: f32) -> f32 {
    (viewport * SUNG_LINE_AT - line_height / 2.0).max(0.0)
}

/// Scrolls so the middle of `line` sits `SUNG_LINE_AT` of the way down the
/// visible lyrics.
fn show_sung_line(ui: &egui::Ui, line: Rect, animation: Option<egui::style::ScrollAnimation>) {
    let above = above_sung_line(ui.clip_rect().height(), line.height());
    let target = Rect::from_min_max(pos2(line.left(), line.top() - above), line.max);
    match animation {
        Some(animation) => ui.scroll_to_rect_animation(target, Some(Align::Min), animation),
        None => ui.scroll_to_rect(target, Some(Align::Min)),
    }
}

fn lyrics_position(
    synced: bool,
    active: Option<usize>,
    position_ms: u32,
    duration_ms: u32,
) -> LyricsPosition {
    if synced {
        LyricsPosition::Line(active)
    } else {
        LyricsPosition::Clock {
            position_ms,
            duration_ms,
        }
    }
}

/// Target vertical coordinate to centre for untimed lyrics at `position_ms`
/// within `duration_ms`, clamped to the reachable scroll range. Returns `None`
/// when the lyrics already fit inside the viewport or duration is zero.
fn unsynced_scroll_center(
    content_top: f32,
    content_height: f32,
    viewport_height: f32,
    position_ms: u32,
    duration_ms: u32,
) -> Option<f32> {
    if duration_ms == 0 {
        return None;
    }
    let total_height = content_height + UNSYNCED_END_ROOM;
    if total_height <= viewport_height {
        return None;
    }
    let fraction = (f64::from(position_ms) / f64::from(duration_ms)).clamp(0.0, 1.0) as f32;
    let max_offset = total_height - viewport_height;
    let target_offset = (content_height * fraction - viewport_height * 0.5).clamp(0.0, max_offset);
    Some(content_top + target_offset + viewport_height * 0.5)
}

/// Scrolls so the estimated reading position for untimed lyrics sits in view,
/// without asking egui to animate past the ends of the scroll range.
fn show_unsynced_position(
    ui: &egui::Ui,
    viewport_height: f32,
    position_ms: u32,
    duration_ms: u32,
    animation: Option<egui::style::ScrollAnimation>,
) {
    let content = ui.min_rect();
    let Some(y) = unsynced_scroll_center(
        content.top(),
        content.height(),
        viewport_height,
        position_ms,
        duration_ms,
    ) else {
        return;
    };
    let target = Rect::from_min_max(
        pos2(content.left(), y - 0.5),
        pos2(content.right(), y + 0.5),
    );
    match animation {
        Some(animation) => ui.scroll_to_rect_animation(target, Some(Align::Center), animation),
        None => ui.scroll_to_rect(target, Some(Align::Center)),
    }
}

/// The empty room to leave past the last line so the line being sung can
/// rise to where a sung line sits. `content_below` runs from that line's
/// centre to the last line's bottom plus the gap after it: once it already
/// reaches that far, no room is needed, and none is needed when no line is
/// being sung. A row too tall to rise to that position uses the same clamped
/// target as `show_sung_line`.
fn room_after_sung_line(viewport: f32, line_height: f32, content_below: Option<f32>) -> f32 {
    content_below.map_or(0.0, |below| {
        (viewport - above_sung_line(viewport, line_height) - line_height / 2.0 - below).max(0.0)
    })
}

/// The room from the sung line's centre to the last line's bottom, plus the
/// gap the drawing loop leaves after the last line.
fn content_below_sung_line(
    sung_center: Option<f32>,
    last_bottom: f32,
    trailing_gap: f32,
) -> Option<f32> {
    sung_center.map(|center| (last_bottom - center).max(0.0) + trailing_gap)
}

/// The room to leave past the last lyric line. Timed words leave only what
/// the sung line still needs to rise; words without timing have no line to
/// raise, so they keep just this small floor.
const UNSYNCED_END_ROOM: f32 = 60.0;

fn end_room(viewport: f32, synced: bool, line_height: f32, content_below: Option<f32>) -> f32 {
    if synced {
        room_after_sung_line(viewport, line_height, content_below)
    } else {
        UNSYNCED_END_ROOM
    }
}

/// How long a line takes to light up or fade.
const LIGHT_UP_SECONDS: f32 = 0.22;

fn blend(from: egui::Color32, to: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    egui::Color32::from(egui::Rgba::from(from) * (1.0 - t) + egui::Rgba::from(to) * t)
}

/// What a line `grown` times its quiet size is drawn from: the size its
/// letters are laid out at, as a multiple of the quiet size, and how far
/// that picture is then scaled. Letters are only ever drawn at the quiet
/// and the sung size. The font atlas keeps every letter at every size it
/// was asked for until it is full, so a line growing through a size of its
/// own each frame fills it with letters used once, up to a gigabyte (#954).
fn drawn_from(grown: f32) -> (f32, f32) {
    if grown < (1.0 + SUNG_LINE_GROWTH) / 2.0 {
        (1.0, grown)
    } else {
        (SUNG_LINE_GROWTH, grown / SUNG_LINE_GROWTH)
    }
}

/// `galley` drawn `scale` times as large, from the letters it already has
/// in the font atlas.
fn scaled(galley: std::sync::Arc<egui::Galley>, scale: f32) -> std::sync::Arc<egui::Galley> {
    if scale == 1.0 {
        return galley;
    }
    let mut shape = egui::epaint::TextShape::new(pos2(0.0, 0.0), galley, Color32::TRANSPARENT);
    shape.transform(egui::emath::TSTransform::from_scaling(scale));
    // That scales the rows and their letters, and leaves each glyph where
    // and as large as it was laid out. The emoji plugin paints its pictures
    // from the glyphs, so they go along.
    for placed in &mut std::sync::Arc::make_mut(&mut shape.galley).rows {
        for glyph in &mut std::sync::Arc::make_mut(&mut placed.row).glyphs {
            glyph.pos *= scale;
            glyph.advance_width *= scale;
            glyph.line_height *= scale;
            glyph.font_ascent *= scale;
            glyph.font_height *= scale;
            glyph.font_face_ascent *= scale;
            glyph.font_face_height *= scale;
            glyph.uv_rect.offset *= scale;
            glyph.uv_rect.size *= scale;
        }
    }
    shape.galley
}

/// How much of a word the song has reached, from 0 to 1. A word fills over
/// the time it takes, which is until the next word starts.
fn word_fill(at_ms: u32, until_ms: u32, position_ms: u32) -> f32 {
    if position_ms <= at_ms {
        return 0.0;
    }
    if until_ms <= at_ms {
        return 1.0;
    }
    ((position_ms - at_ms) as f32 / (until_ms - at_ms) as f32).clamp(0.0, 1.0)
}

/// How long the last word of a line fills when nothing says where it ends.
/// Without this, a word before a break would keep filling until the singer
/// comes back.
const LAST_WORD_MS: u32 = 1_500;

/// When the word at `index` has filled: when the next word starts, or, for
/// the last word, when the next line does at `until_ms`, `LAST_WORD_MS` at
/// most. A word fills at once when the desktop asks for less motion.
fn word_until(
    line: &crate::lyrics::Line,
    index: usize,
    until_ms: Option<u32>,
    reduced: bool,
) -> u32 {
    let at = line.words[index].at_ms;
    if reduced {
        return at;
    }
    if let Some(end) = line.words[index].end_ms {
        return end;
    }
    match line.words.get(index + 1) {
        Some(next) => next.at_ms,
        None => until_ms.map_or(at, |until| until.min(at.saturating_add(LAST_WORD_MS))),
    }
}

/// How often a word that is filling is drawn again.
const FILL_FRAME: std::time::Duration = std::time::Duration::from_millis(33);

/// How long until `line` looks different at `position_ms`: a frame while a
/// word fills, the time to the next word before it starts, and `None` once
/// every word has filled, or for a line that does not fill.
fn next_fill(
    line: &crate::lyrics::Line,
    until_ms: Option<u32>,
    position_ms: u32,
    reduced: bool,
) -> Option<std::time::Duration> {
    if crate::bidi::is_rtl(&line.text) {
        return None;
    }
    (0..line.words.len())
        .filter_map(|index| {
            let word = &line.words[index];
            // A stamp with no word after it only ends the word before.
            let sung = line.text.get(word.start..line.word_end(index));
            if sung.is_none_or(|sung| sung.trim().is_empty()) {
                return None;
            }
            if position_ms <= word.at_ms {
                // A word starts to fill just past its stamp.
                let wait = u64::from(word.at_ms - position_ms) + 1;
                Some(std::time::Duration::from_millis(wait))
            } else {
                (position_ms < word_until(line, index, until_ms, reduced)).then_some(FILL_FRAME)
            }
        })
        .min()
}

/// Asks for the frames a line filling word by word needs, and for no others:
/// none while the song is paused or nobody can see the window, none for a
/// line scrolled out of view (`sung_in_view`), and between words, after the
/// last word and between lines only the one that starts the next word.
fn repaint_while_filling(
    ctx: &egui::Context,
    app: &App,
    now: &crate::app::NowPlaying,
    lyrics: &crate::lyrics::Lyrics,
    active: Option<usize>,
    sung_in_view: bool,
    sung_at: u32,
) {
    if !now.playing
        || !lyrics.synced
        || !app.settings.lyrics_plus.karaoke
        || app.settings.lyrics_plain
        || app.visualiser_fps().is_none()
    {
        return;
    }
    let next = lyrics.lines.get(active.map_or(0, |index| index + 1));
    let next_at = next.and_then(|line| line.at_ms);
    let filling = active
        .filter(|_| sung_in_view)
        .and_then(|index| lyrics.lines.get(index))
        .and_then(|line| next_fill(line, next_at, sung_at, crate::motion::reduced(ctx)));
    // The next line's first word fills from its start, so be there for it.
    let next_line = next
        .filter(|line| !line.words.is_empty())
        .and(next_at)
        .map(|at| std::time::Duration::from_millis(u64::from(at.saturating_sub(sung_at)) + 1));
    if let Some(wait) = [filling, next_line].into_iter().flatten().min() {
        ctx.request_repaint_after(wait);
    }
}

/// The colours a sung line fills between: `quiet` until the song reaches a
/// word, `bright` once it has.
#[derive(Clone, Copy)]
struct Filling {
    quiet: Color32,
    bright: Color32,
}

/// The line laid out word by word, each word taking `bright` as the song
/// reaches it and `quiet` before, so the line fills as it is sung, the way
/// Spotify's does. `until_ms` is when the next line starts, which ends the
/// last word. `None` for lyrics that time whole lines, or for a line that
/// reads right to left, where the words would have to be reordered in runs
/// of their own.
fn sung_galley(
    painter: &egui::Painter,
    line: &crate::lyrics::Line,
    until_ms: Option<u32>,
    position_ms: u32,
    font: egui::FontId,
    wrap_width: f32,
    colours: Filling,
) -> Option<std::sync::Arc<egui::Galley>> {
    if line.words.is_empty() || crate::bidi::is_rtl(&line.text) {
        return None;
    }
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap_width;
    job.wrap.break_anywhere = false;
    let reduced = crate::motion::reduced(painter.ctx());
    let mut starts = 0;
    for (index, word) in line.words.iter().enumerate() {
        let until = line.word_end(index).min(line.text.len()).max(starts);
        let at = word.at_ms;
        let next = word_until(line, index, until_ms, reduced);
        let piece = line.text.get(starts..until)?;
        job.append(
            piece,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color: blend(
                    colours.quiet,
                    colours.bright,
                    word_fill(at, next, position_ms),
                ),
                ..Default::default()
            },
        );
        starts = until;
    }
    if starts < line.text.len() {
        job.append(
            &line.text[starts..],
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color: colours.bright,
                ..Default::default()
            },
        );
    }
    Some(painter.layout_job(job))
}

pub fn side_panel(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let chosen = if (app.settings.lyrics_width - 435.0).abs() < 0.5 {
        (ui.ctx().content_rect().width() * (435.0 / 1920.0))
            .round()
            .clamp(
                theme::SIDE_PANEL_MIN_WIDTH,
                if matches!(app.page(), Page::Mix(_)) {
                    343.
                } else {
                    435.
                },
            )
    } else {
        app.settings.lyrics_width
    };
    let fit = super::yielding_panel(
        ui,
        "lyrics-panel",
        theme::SIDE_PANEL_MIN_WIDTH..=640.0,
        chosen,
        ui.available_width() - super::topbar::least_width(ui.ctx()),
    );
    let response = egui::Panel::right("lyrics-panel")
        .resizable(true)
        .default_size(chosen)
        .size_range(fit.range.clone())
        .show_separator_line(false)
        .frame(Frame::new().fill(palette.panel).inner_margin(Margin {
            left: 24,
            right: 23,
            top: 16,
            bottom: 8,
        }))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let locale = app.locale;
            let now = app.now_playing();
            let from = app.playing_from();
            let heading = from
                .as_ref()
                .map(|f| f.name.clone())
                .unwrap_or_else(|| gettext(locale, "Now playing").into_owned());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.;
                if theme::icon_button(
                    ui,
                    Icon::PanelRight,
                    17.,
                    palette.text,
                    palette.secondary,
                    &gettext(locale, "Close"),
                )
                .on_hover_text("Скрыть экран «Сейчас играет»")
                .clicked()
                {
                    app.actions.push(Action::ToggleLyricsPanel);
                }
                let w = (ui.available_width() - 66.).max(8.);
                let g = widgets::ellipsized(ui, &heading, theme::bold(16.), palette.text, w, 1);
                let label = ui.add_sized(
                    vec2(w, 32.),
                    egui::Label::new(g).sense(Sense::click()).halign(Align::Min),
                );
                if label.clicked()
                    && let Some(page) = from.and_then(|f| f.page)
                {
                    app.actions.push(Action::Open(page));
                }
                more(app, ui);
                if theme::icon_button(
                    ui,
                    Icon::Expand,
                    16.,
                    palette.text,
                    palette.secondary,
                    &gettext(locale, "Full screen lyrics"),
                )
                .clicked()
                {
                    app.actions.push(Action::SetLyricsFullscreen(true));
                }
            });
            egui::ScrollArea::vertical()
                .id_salt(("now-scroll", now.as_ref().map(|n| &n.uri)))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if let Some(now) = now {
                        ui.add_space(16.0);
                        let side = ui.available_width();
                        if side >= 124.0 {
                            let (row, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), side),
                                Sense::hover(),
                            );
                            let art = Rect::from_center_size(row.center(), egui::Vec2::splat(side));
                            widgets::playing_cover(
                                ui,
                                &palette,
                                app.backend.art(),
                                "now-playing-column",
                                app.small_art(&now, side),
                                art,
                                8.0,
                            );
                            let response = ui
                                .interact(
                                    art,
                                    ui.scope_id().with("expand-current-art"),
                                    Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(gettext(locale, "Full screen lyrics"));
                            if response.clicked() {
                                app.actions.push(Action::SetLyricsFullscreen(true));
                            }
                            if let Some(item) = app.now_playing_item() {
                                let context = app.editable_context_playlist();
                                fastframe_ui::Menu::new().show_context(&response, |menu| {
                                    widgets::item_menu(menu, app, &item, context.as_ref(), None)
                                });
                            }
                            ui.add_space(16.0);
                        }
                        ui.add_space(4.);
                        let (row, _) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
                        let mut right = row.right() + 4.0;
                        if !now.is_episode {
                            let saved = app.is_saved(&now.uri).unwrap_or(false);
                            let (icon, label) = if saved {
                                (
                                    Icon::CircleCheck,
                                    gettext(locale, "Remove from Liked Songs"),
                                )
                            } else {
                                (Icon::CirclePlus, gettext(locale, "Save to Liked Songs"))
                            };
                            if theme::icon_button_in_cell(
                                ui,
                                ui.scope_id().with("like-current"),
                                Rect::from_center_size(
                                    pos2(right - 16.0, row.center().y),
                                    egui::Vec2::splat(32.0),
                                ),
                                icon,
                                23.0,
                                palette.text,
                                palette.secondary,
                                false,
                                &label,
                            )
                            .clicked()
                            {
                                app.actions.push(Action::ToggleSaved(now.uri.clone()));
                            }
                            right -= 36.0;
                        }
                        if theme::icon_button_in_cell(
                            ui,
                            ui.scope_id().with("share-now-playing"),
                            Rect::from_center_size(
                                pos2(right - 16., row.center().y),
                                vec2(32., 32.),
                            ),
                            Icon::ShareTrack,
                            20.,
                            palette.text,
                            palette.secondary,
                            false,
                            "Скопировать ссылку",
                        )
                        .clicked()
                        {
                            app.actions.push(Action::CopyLink(now.uri.clone()));
                        }
                        let mut words = ui.new_child(
                            UiBuilder::new()
                                .max_rect(Rect::from_min_max(
                                    row.min,
                                    pos2(right - 40.0, row.bottom()),
                                ))
                                .layout(Layout::top_down(Align::Min)),
                        );
                        let title_page = now
                            .album_id
                            .map(Page::Album)
                            .or_else(|| now.show_id.map(Page::Show));
                        if let Some(page) = title_page {
                            if theme::link(&mut words, now.title, theme::bold(24.0), palette.text)
                                .clicked()
                            {
                                app.actions.push(Action::Open(page));
                            }
                        } else {
                            theme::text(&mut words, now.title, theme::bold(24.0), palette.text);
                        }
                        if let Some(id) = now.artists.first().and_then(|artist| artist.id.clone()) {
                            if theme::link(
                                &mut words,
                                now.subtitle,
                                theme::regular(16.0),
                                palette.secondary,
                            )
                            .clicked()
                            {
                                app.actions.push(Action::Open(Page::Artist(id)));
                            }
                        } else {
                            theme::text(
                                &mut words,
                                now.subtitle,
                                theme::regular(16.0),
                                palette.secondary,
                            );
                        }
                        ui.add_space(40.);
                    }
                    if matches!(app.page(), Page::Lyrics | Page::Mix(_)) {
                        plus::preview(app, ui);
                    } else {
                        Frame::new()
                            .inner_margin(Margin::symmetric(16, 0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                controls(app, ui);
                                if app.show_lyrics_timing && timed_song(app).is_some() {
                                    let palette = app.palette;
                                    ui.horizontal(|ui| timing_controls(app, ui, &palette));
                                }
                                let height = if matches!(app.lyrics, Loadable::Loaded(Some(_))) {
                                    316.
                                } else {
                                    160.
                                };
                                ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                                    ui.set_max_height(height);
                                    contents(app, ui);
                                });
                            });
                    }
                    details(app, ui);
                });
        });
    let current_width = response.response.rect.width();
    if (chosen - current_width).abs() > 1.0 && super::panel_width_chosen(ui, "lyrics-panel", &fit) {
        app.settings.lyrics_width = current_width;
        app.actions.push(Action::SettingsChanged);
    }
}

/// The playing song, when its words follow it and so can be shifted.
fn timed_song(app: &App) -> Option<crate::app::NowPlaying> {
    matches!(&app.lyrics, Loadable::Loaded(Some(lyrics)) if lyrics.synced)
        .then(|| app.now_playing())
        .flatten()
}

/// Opens the shift's controls. It is lit while the song's words are shifted.
fn timing_button(app: &mut App, ui: &mut egui::Ui, palette: &theme::Palette) {
    let Some(now) = timed_song(app) else {
        return;
    };
    let shifted = app.lyrics_offset(&now) != 0;
    let color = if shifted || app.show_lyrics_timing {
        palette.accent
    } else {
        palette.secondary
    };
    if theme::icon_button(
        ui,
        Icon::Clock,
        16.0,
        color,
        palette.text,
        &gettext(app.locale, "Lyrics timing"),
    )
    .clicked()
    {
        app.actions.push(Action::ToggleLyricsTiming);
    }
}

/// Later, how far the words are shifted, earlier, and back to none.
fn timing_controls(app: &mut App, ui: &mut egui::Ui, palette: &theme::Palette) {
    let Some(now) = timed_song(app) else {
        return;
    };
    let locale = app.locale;
    let offset = app.lyrics_offset(&now);
    let step = crate::lyrics::OFFSET_STEP_MS;
    ui.spacing_mut().item_spacing.x = 4.0;
    let mut button = |ui: &mut egui::Ui, icon, label: &str, action| {
        if theme::icon_button(ui, icon, 16.0, palette.text, palette.secondary, label).clicked() {
            app.actions.push(action);
        }
    };
    button(
        ui,
        Icon::Minus,
        &gettext(locale, "Lyrics later"),
        Action::ShiftLyrics(-step),
    );
    let label = gettext(
        locale,
        // Translators: How far the lyrics are shifted. {seconds} is a number such as +0.3.
        "{seconds} s",
    )
    .replace("{seconds}", &crate::lyrics::offset_label(offset));
    // Wide enough for any shift, so the buttons stay put under the pointer.
    ui.allocate_ui_with_layout(
        vec2(56.0, 28.0),
        Layout::centered_and_justified(egui::Direction::LeftToRight),
        |ui| theme::text(ui, label, theme::medium(13.0), palette.text),
    );
    button(
        ui,
        Icon::Plus,
        &gettext(locale, "Lyrics earlier"),
        Action::ShiftLyrics(step),
    );
    if offset != 0 {
        button(
            ui,
            Icon::X,
            &gettext(locale, "Reset lyrics timing"),
            Action::ResetLyricsShift,
        );
    }
}

/// Who the words come from, under the last of them. Returns its bottom.
fn credit(ui: &mut egui::Ui, locale: Locale, source: Source, color: Color32) -> f32 {
    let text = gettext(
        locale,
        // Translators: {source} is a service such as Spotify, LRCLIB or Genius.
        "Lyrics from {source}",
    )
    .replace("{source}", source.name());
    ui.add_space(8.0);
    theme::text(ui, text, theme::regular(12.0), color)
        .rect
        .bottom()
}

fn contents(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let Some(now) = app.now_playing() else {
        widgets::empty_state(
            ui,
            &palette,
            Icon::Mic,
            &gettext(app.locale, "Nothing playing"),
            &gettext(app.locale, "Play a song to see its lyrics."),
        );
        return;
    };
    let lyrics = if let Some(custom) = plus::local(ui, &now.uri) {
        custom.as_ref().clone()
    } else {
        match &app.lyrics {
            Loadable::NotLoaded | Loadable::Loading => {
                if !app.network_reachable {
                    widgets::empty_state(
                        ui,
                        &palette,
                        Icon::WifiOff,
                        &gettext(app.locale, "You're offline"),
                        &gettext(
                            app.locale,
                            "Spotifast will reconnect automatically when your connection returns.",
                        ),
                    );
                } else {
                    widgets::loading_row(ui, &palette, app.locale);
                }
                return;
            }
            Loadable::Failed(error) => {
                if !app.network_reachable {
                    widgets::empty_state(
                        ui,
                        &palette,
                        Icon::WifiOff,
                        &gettext(app.locale, "You're offline"),
                        &gettext(
                            app.locale,
                            "Spotifast will reconnect automatically when your connection returns.",
                        ),
                    );
                    return;
                }
                let message = gettext(
                    app.locale,
                    // Translators: Keep {error} unchanged. It is the original failure detail.
                    "Couldn't fetch the lyrics: {error}",
                )
                .replace("{error}", error);
                ui.add_space(8.0);
                theme::text(ui, message, theme::regular(13.0), palette.secondary);
                ui.add_space(8.0);
                if theme::pill_button(ui, &palette, &gettext(app.locale, "Try again"), false)
                    .clicked()
                {
                    app.request_lyrics();
                }
                return;
            }
            Loadable::Loaded(None) => {
                widgets::empty_state(
                    ui,
                    &palette,
                    Icon::Mic,
                    &gettext(app.locale, "No lyrics"),
                    &gettext(app.locale, "No lyrics found for this track."),
                );
                return;
            }
            Loadable::Loaded(Some(lyrics)) if lyrics.instrumental => {
                widgets::empty_state(
                    ui,
                    &palette,
                    Icon::Music,
                    &gettext(app.locale, "Instrumental"),
                    &gettext(app.locale, "No timed lyrics for this track."),
                );
                return;
            }
            Loadable::Loaded(Some(lyrics)) => lyrics.clone(),
        }
    };

    let synced = lyrics.synced && !app.settings.lyrics_plain;
    let offset = app.lyrics_offset(&now) - app.settings.lyrics_delay.clamp(-5000, 5000);
    // Where the song is by the words' own clock.
    let sung_at = shifted(now.position_ms, offset);
    let active = if synced {
        lyrics.active_line(sung_at)
    } else {
        None
    };
    let position = lyrics_position(synced, active, now.position_ms, now.duration_ms);
    let follow = app.lyrics_following && app.lyrics_line_shown != Some(position);
    // Keep the same metrics while the highlight moves between wrapped lines.
    let quiet = if !synced {
        palette.secondary
    } else if palette.window == Color32::BLACK {
        Color32::from_rgb(106, 101, 101)
    } else {
        palette.dim
    };
    let mut sung_in_view = false;
    let scroll = crate::autoscroll::show(
        ui,
        "lyrics-scroll",
        egui::ScrollArea::vertical().auto_shrink([false, false]),
        egui::Vec2b::new(false, true),
        |ui| {
            // Before the first line there is nothing to highlight, so the
            // panel sits at the top rather than wherever it was left.
            if follow && synced && active.is_none() {
                let top = ui.cursor().min;
                ui.scroll_to_rect(
                    egui::Rect::from_min_size(top, egui::vec2(1.0, 1.0)),
                    Some(Align::Min),
                );
            }
            ui.add_space(12.0);
            // Where the line being sung and the last line end, for the room
            // the last line needs below it.
            let mut sung_center = None;
            let mut sung_height = 0.0;
            let mut last_bottom = 0.0;
            for (index, line) in lyrics.lines.iter().enumerate() {
                let is_active = active == Some(index);
                let lit = ui.ctx().animate_bool_with_time(
                    egui::Id::unique("lyric-line").with(index),
                    is_active,
                    crate::motion::seconds(ui.ctx(), LIGHT_UP_SECONDS),
                );
                let color = if blackout(app) && synced {
                    let later =
                        to_come(app.tint_for(now.art_small.as_deref().or(now.art_url.as_deref())));
                    blend(
                        if active.is_some_and(|i| index < i) {
                            later.gamma_multiply(0.48)
                        } else {
                            later
                        },
                        palette.text,
                        lit,
                    )
                } else {
                    blend(quiet, palette.accent, lit)
                };
                let font = theme::bold(if ui.available_width() >= 310.0 {
                    f32::from(app.settings.lyrics_size.clamp(16, 34))
                } else {
                    f32::from(app.settings.lyrics_size.clamp(16, 22))
                });
                // A timed line with no words is the band playing on.
                let text = if line.text.is_empty() && synced {
                    "\u{266a}"
                } else {
                    line.text.as_str()
                };
                let sense = if synced {
                    Sense::click()
                } else {
                    Sense::hover()
                };
                let next_at = lyrics.lines.get(index + 1).and_then(|line| line.at_ms);
                let sung = if synced && app.settings.lyrics_plus.karaoke && active == Some(index) {
                    sung_galley(
                        ui.painter(),
                        line,
                        next_at,
                        sung_at,
                        font.clone(),
                        ui.available_width(),
                        Filling {
                            quiet,
                            bright: color,
                        },
                    )
                } else {
                    None
                };
                let response = if let Some(galley) = sung {
                    ui.add(egui::Label::new(galley).sense(sense))
                } else if crate::bidi::is_rtl(text) {
                    let galley = crate::bidi::layout(
                        ui.painter(),
                        text,
                        font,
                        color,
                        ui.available_width(),
                        usize::MAX,
                        None,
                    );
                    ui.add(egui::Label::new(galley).sense(sense))
                } else {
                    ui.add(
                        egui::Label::new(egui::RichText::new(text).font(font).color(color))
                            .sense(sense),
                    )
                };
                crate::autoscroll::row(ui, &response);
                let rect = response.rect;
                if is_active {
                    sung_center = Some(rect.center().y);
                    sung_height = rect.height();
                    sung_in_view = ui.clip_rect().intersects(rect);
                }
                last_bottom = rect.bottom();
                if synced
                    && response.clicked()
                    && let Some(at_ms) = line.at_ms
                {
                    app.actions.push(Action::Seek(shifted(at_ms, -offset)));
                    app.lyrics_following = true;
                }
                if is_active && follow {
                    show_sung_line(ui, rect, None);
                }
                ui.add_space(LINE_GAP);
            }
            if let Some(source) = lyrics.source {
                last_bottom = credit(ui, app.locale, source, palette.dim);
                ui.add_space(LINE_GAP);
            }
            // Words without timing can only be followed by the clock: sit
            // at the part of the text the song is probably at.
            if follow && !synced {
                show_unsynced_position(
                    ui,
                    ui.clip_rect().height(),
                    now.position_ms,
                    now.duration_ms,
                    None,
                );
            }
            // Room for the last line to rise to where a sung line sits, only
            // as far as the line being sung still has to rise.
            ui.add_space(end_room(
                ui.clip_rect().height(),
                synced,
                sung_height,
                content_below_sung_line(sung_center, last_bottom, LINE_GAP),
            ));
        },
    );
    crate::autoscroll::lyrics(ui, scroll.id);
    repaint_while_filling(ui.ctx(), app, &now, &lyrics, active, sung_in_view, sung_at);
    // Scrolling by hand means the reader wants to look elsewhere; the
    // Follow button in the header picks the song back up.
    if ui.rect_contains_pointer(scroll.inner_rect)
        && ui.input(|input| input.smooth_scroll_delta.y != 0.0)
    {
        app.lyrics_following = false;
    }
    app.lyrics_line_shown = Some(position);
}

pub fn fullscreen(app: &mut App, ui: &mut egui::Ui) {
    egui::CentralPanel::default()
        .frame(Frame::new().fill(theme::Palette::dark().window))
        .show(ui, |ui| {
            let rect = ui.max_rect();
            let classic = ui
                .ctx()
                .data(|d| d.get_temp::<bool>(egui::Id::unique("lyrics-art")))
                .unwrap_or_default();
            if classic {
                background(app, ui, rect);
            }
            // The empty space is the backdrop's switch, as the player bar's
            // is its visualizer's. Everything drawn after this takes its own
            // clicks, and a drag is no click.
            #[cfg(feature = "milkdrop")]
            if classic
                && ui
                    .interact(rect, ui.scope_id().with("lyrics-backdrop"), Sense::click())
                    .clicked()
            {
                app.actions.push(Action::ToggleLyricsMilkdrop);
            }
            let top = theme::titlebar_inset(ui.ctx()) + 24.0;
            if classic && app.now_playing().is_some() && rect.width() >= COVER_BESIDE_MIN_WIDTH {
                with_cover(app, ui, rect, top);
                return;
            }
            let mut header = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(32., 24.))));
            fullscreen_header(app, &mut header);
            let width = if classic {
                fullscreen_content_width(rect.width())
            } else {
                (rect.width() - 64.).clamp(120., 1024.)
            };
            let region = Rect::from_center_size(
                rect.center() + vec2(0., 39.),
                vec2(width, (rect.height() - 78.).max(80.)),
            );
            let mut content = ui.new_child(UiBuilder::new().max_rect(region));
            if classic {
                track_heading(app, &mut content);
            }
            fullscreen_contents(app, &mut content);
        });
}

/// The widest the lyrics get beside the cover, so lines stay easy to read.
const LYRICS_BESIDE_WIDTH: f32 = 640.0;

/// The narrowest window that shows the cover beside the lyrics; narrower
/// ones keep a single column with a small cover in the heading.
const COVER_BESIDE_MIN_WIDTH: f32 = 900.0;

/// Full screen with the cover large: beside the lyrics when there are
/// words to follow, and alone in the middle when there are none, a calm
/// view of what is playing.
fn with_cover(app: &mut App, ui: &mut egui::Ui, rect: Rect, top: f32) {
    let outer = Rect::from_min_max(
        pos2(rect.left() + 48.0, rect.top() + top),
        pos2(rect.right() - 48.0, rect.bottom() - 40.0),
    );
    let mut header = ui.new_child(UiBuilder::new().max_rect(outer));
    fullscreen_header(app, &mut header);
    let below = Rect::from_min_max(
        pos2(outer.left(), header.min_rect().bottom() + 24.0),
        outer.max,
    );
    // The cover moves aside only for words to read. While they load it
    // stays in the middle, so a song that turns out to have none never
    // moves at all.
    let words = matches!(&app.lyrics, Loadable::Loaded(Some(lyrics)) if !lyrics.instrumental);
    // The queue docks right while its flag is on, in both arrangements.
    // Without it the room below is untouched, preserving the stock layout.
    let gap = 64.0;
    let queue_width = if app.show_queue_panel {
        // Shared with the side panel's persisted width; the column's drag
        // strip below writes the same field.
        app.settings.queue_width.clamp(
            super::queue::FULLSCREEN_COLUMN_MIN,
            super::queue::FULLSCREEN_COLUMN_MAX,
        )
    } else {
        0.0
    };
    let queue_gap = if app.show_queue_panel { gap } else { 0.0 };
    let lyrics_end = below.right() - queue_width - queue_gap;
    if app.show_queue_panel {
        let queue_rect = Rect::from_min_max(
            pos2(below.right() - queue_width, below.top()),
            pos2(below.right(), below.bottom()),
        );
        let mut queue_ui = ui.new_child(UiBuilder::new().max_rect(queue_rect));
        super::queue::fullscreen_column(app, &mut queue_ui);
    }
    if words {
        if app.show_queue_panel {
            // The cover docks left; the lyrics take the middle that remains.
            let room = lyrics_end - below.left();
            let side = (room * 0.42).min(below.height() - 90.0).clamp(160.0, 520.0);
            let column = Rect::from_min_size(
                pos2(below.left(), below.center().y - (side + 90.0) / 2.0),
                vec2(side, side + 90.0),
            );
            big_cover(app, ui, column, Align::Min);
            let lyrics_avail = lyrics_end - column.right() - gap;
            let lyrics_width = lyrics_avail.clamp(80.0, LYRICS_BESIDE_WIDTH);
            // Centre the block between the cover and the queue when there is
            // room to spare; it hugs the cover on narrow windows.
            let lyrics_x = column.right() + gap + (lyrics_avail - lyrics_width).max(0.0) / 2.0;
            let lyrics = Rect::from_min_max(
                pos2(lyrics_x, below.top()),
                pos2(lyrics_x + lyrics_width, below.bottom()),
            );
            let mut content = ui.new_child(UiBuilder::new().max_rect(lyrics));
            fullscreen_contents(app, &mut content);
        } else {
            // The cover and the lyrics are one group, centred in the window.
            let side = (below.width() * 0.38)
                .min(below.height() - 90.0)
                .clamp(200.0, 520.0);
            let lyrics_width = (below.width() - side - gap).min(LYRICS_BESIDE_WIDTH);
            let left = below.center().x - (side + gap + lyrics_width) / 2.0;
            let column = Rect::from_min_size(
                pos2(left, below.center().y - (side + 90.0) / 2.0),
                vec2(side, side + 90.0),
            );
            big_cover(app, ui, column, Align::Min);
            let lyrics = Rect::from_min_max(
                pos2(column.right() + gap, below.top()),
                pos2(column.right() + gap + lyrics_width, below.bottom()),
            );
            let mut content = ui.new_child(UiBuilder::new().max_rect(lyrics));
            fullscreen_contents(app, &mut content);
        }
    } else {
        let span = Rect::from_min_max(
            pos2(below.left(), below.top()),
            pos2(lyrics_end, below.bottom()),
        );
        // Without the queue the span is the whole room, matching the stock
        // centred cover exactly.
        let min_side = if app.show_queue_panel { 160.0 } else { 200.0 };
        let side = (span.height() - 140.0)
            .min(span.width() * 0.5)
            .clamp(min_side, 560.0);
        let column = Rect::from_center_size(span.center(), vec2(side, side + 90.0));
        big_cover(app, ui, column, Align::Center);
        // Why there are no words, quietly, under the song, or that they
        // are still being fetched.
        let (heading, detail) = match &app.lyrics {
            Loadable::Loaded(Some(_)) => (
                gettext(app.locale, "Instrumental"),
                gettext(app.locale, "No timed lyrics for this track."),
            ),
            Loadable::Loaded(None) => (
                gettext(app.locale, "No lyrics"),
                gettext(app.locale, "No lyrics found for this track."),
            ),
            Loadable::Failed(error) => (
                gettext(
                    app.locale,
                    // Translators: Keep {error} unchanged. It is the original failure detail.
                    "Couldn't fetch the lyrics: {error}",
                )
                .replace("{error}", error)
                .into(),
                Default::default(),
            ),
            Loadable::NotLoaded | Loadable::Loading => {
                (gettext(app.locale, "Loading…"), Default::default())
            }
        };
        let heading = ui.painter().text(
            pos2(column.center().x, column.bottom() + 8.0),
            egui::Align2::CENTER_TOP,
            heading,
            theme::semibold(13.0),
            Color32::from_gray(200),
        );
        if matches!(app.lyrics, Loadable::Failed(_)) {
            let retry = Rect::from_center_size(
                pos2(column.center().x, heading.bottom() + 24.0),
                vec2(column.width(), 32.0),
            );
            let mut retry_ui = ui.new_child(
                UiBuilder::new()
                    .max_rect(retry)
                    .layout(Layout::top_down(Align::Center)),
            );
            let label = gettext(app.locale, "Try again");
            if theme::pill_button(&mut retry_ui, &theme::Palette::dark(), &label, false).clicked() {
                app.actions.push(Action::RetryLyrics);
            }
            return;
        }
        ui.painter().text(
            pos2(column.center().x, heading.bottom() + 4.0),
            egui::Align2::CENTER_TOP,
            detail,
            theme::regular(13.0),
            Color32::from_gray(170),
        );
    }
}

/// The playing song's cover filling the top of `column`, with its title and
/// artists beneath, aligned to its left edge or centred.
fn big_cover(app: &mut App, ui: &mut egui::Ui, column: Rect, align: Align) {
    let Some(now) = app.now_playing() else {
        return;
    };
    let side = column.width();
    let cover = Rect::from_min_size(column.min, vec2(side, side));
    let radius = 10.0;
    ui.painter().add(
        egui::epaint::Shadow {
            offset: [0, 18],
            blur: 48,
            spread: 0,
            color: Color32::from_black_alpha(140),
        }
        .as_shape(cover, radius),
    );
    widgets::playing_cover(
        ui,
        &theme::Palette::dark(),
        app.backend.art(),
        "fullscreen-lyrics",
        now.art_url.as_deref().or(now.art_small.as_deref()),
        cover,
        radius,
    );
    let art = now.art_url.is_some() || now.art_small.is_some();
    cover_opens_immersive(app, ui, cover, art);
    let words = Rect::from_min_max(pos2(column.left(), cover.bottom() + 18.0), column.max);
    let mut text = ui.new_child(
        UiBuilder::new()
            .max_rect(words)
            .layout(Layout::top_down(align)),
    );
    text.spacing_mut().item_spacing.y = 4.0;
    text.set_clip_rect(words.intersect(ui.clip_rect()));
    clickable_track_text(
        app,
        &mut text,
        &now,
        theme::regular(14.0),
        Color32::from_gray(225),
        align,
    );
}

/// The playing song's title and artists under the cover, clickable as on
/// the player bar: the title opens the album (or the show, for a podcast),
/// an artist opens their page. The labels keep the sizes and colours the
/// view already had; the hover underline is the only sign they are links.
fn clickable_track_text(
    app: &mut App,
    ui: &mut egui::Ui,
    now: &NowPlaying,
    subtitle_font: egui::FontId,
    subtitle_color: Color32,
    align: Align,
) {
    // A title with nowhere to go reads as plain text: only a real
    // destination earns the link's underline, as with the artists below.
    let title = if now.album_id.is_some() || now.show_id.is_some() {
        theme::link(ui, &now.title, theme::semibold(22.0), Color32::WHITE)
    } else {
        theme::text(ui, &now.title, theme::semibold(22.0), Color32::WHITE)
    };
    if title.clicked() {
        if let Some(id) = &now.album_id {
            app.actions.push(Action::Open(Page::Album(id.clone())));
        } else if let Some(id) = &now.show_id {
            app.actions.push(Action::Open(Page::Show(id.clone())));
        }
    }
    if now.artists.is_empty() {
        // An episode: the line under the title is the show's name.
        let response = if now.show_id.is_some() {
            theme::link(ui, &now.subtitle, subtitle_font, subtitle_color)
        } else {
            theme::text(ui, &now.subtitle, subtitle_font, subtitle_color)
        };
        if response.clicked()
            && let Some(id) = &now.show_id
        {
            app.actions.push(Action::Open(Page::Show(id.clone())));
        }
    } else {
        // egui lays a row out from its left edge whatever the row's main
        // alignment says, so centring the names where the column centres
        // its words takes a row measured first, handed a rect of its own
        // width. The height is measured too: an unbounded rect would show
        // up unbounded in the screen-reader tree.
        let measure = |text: &str| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), subtitle_font.clone(), subtitle_color)
                .size()
        };
        let mut size = egui::Vec2::ZERO;
        for (index, artist) in now.artists.iter().enumerate() {
            if index > 0 {
                size.x += measure(", ").x;
            }
            let measured = measure(&artist.name);
            size.x += measured.x;
            size.y = size.y.max(measured.y);
        }
        let width = size.x.min(ui.available_width());
        let left = match align {
            Align::Center => ui.cursor().min.x + (ui.available_width() - width) / 2.0,
            _ => ui.cursor().min.x,
        };
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_size(
                    pos2(left, ui.cursor().min.y),
                    vec2(width, size.y),
                ))
                .layout(Layout::left_to_right(Align::Center)),
        );
        row.spacing_mut().item_spacing.x = 0.0;
        for (index, artist) in now.artists.iter().enumerate() {
            if index > 0 {
                theme::text(&mut row, ", ", subtitle_font.clone(), subtitle_color);
            }
            let response = if artist.id.is_some() {
                theme::link(
                    &mut row,
                    &artist.name,
                    subtitle_font.clone(),
                    subtitle_color,
                )
            } else {
                theme::text(
                    &mut row,
                    &artist.name,
                    subtitle_font.clone(),
                    subtitle_color,
                )
            };
            if response.clicked()
                && let Some(id) = &artist.id
            {
                app.actions.push(Action::Open(Page::Artist(id.clone())));
            }
        }
    }
}

fn fullscreen_content_width(viewport_width: f32) -> f32 {
    let available = (viewport_width - 48.0).max(0.0);
    (viewport_width * 0.72).clamp(400.0, 960.0).min(available)
}

fn preferred_backdrop_art(small: Option<String>, large: Option<String>) -> Option<String> {
    small.or(large)
}

/// How bright the brightest of the picture may stay behind the words, so a
/// white preset reads like the dimmed art does.
const BACKDROP_GLOW: f32 = 0.2;
/// The dimming's limits: even a dark preset's sparks stay this far under the
/// white of the words, and a bright one is never lost altogether.
const BACKDROP_DIM: std::ops::RangeInclusive<f32> = 0.2..=0.32;

/// How much of the picture's brightness to keep, for one this bright.
fn backdrop_dim(glow: f32) -> f32 {
    (BACKDROP_GLOW / glow.max(0.01)).clamp(*BACKDROP_DIM.start(), *BACKDROP_DIM.end())
}

/// MilkDrop filling `rect`, dimmed so the words stay clear whatever it draws.
/// `false` leaves the art: there is no picture yet, or none to be had.
#[cfg(feature = "milkdrop")]
fn milkdrop_backdrop(app: &mut App, ui: &mut egui::Ui, rect: Rect) -> bool {
    use crate::milkdrop::pane::{Picture, UV};
    if !app.milkdrop_behind_lyrics() {
        return false;
    }
    let ctx = ui.ctx().clone();
    let pixels = rect.size() * ctx.pixels_per_point();
    let picture = app.milkdrop_picture(&ctx, [pixels.x, pixels.y]);
    let Picture::Frame(texture) = picture else {
        if picture == Picture::Waiting {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        } else {
            // No MilkDrop to be had: as if the art was never clicked.
            app.actions.push(Action::LeaveImmersive);
        }
        return false;
    };
    app.immersive_arrived();
    let dim = ctx.animate_value_with_time(
        egui::Id::unique("lyrics-backdrop-dim"),
        backdrop_dim(app.milkdrop_glow()),
        crate::motion::seconds(&ctx, 0.5),
    );
    let tint = Color32::from_gray((dim * 255.0).round() as u8);
    ui.painter()
        .with_clip_rect(rect)
        .image(texture, rect, UV, tint);
    if app.now_playing().is_some_and(|now| now.playing) {
        theme::visualiser_frame(&ctx, Some(app.milkdrop_pane_fps()));
    }
    true
}

/// MilkDrop alone, edge to edge and at full brightness, under the root of the
/// window so that the player bar comes and goes over it without resizing it.
/// Returns whether the controls show.
#[cfg(feature = "milkdrop")]
pub fn immersive(app: &mut App, ui: &mut egui::Ui) -> bool {
    use crate::milkdrop::pane::{Picture, UV};
    let ctx = ui.ctx().clone();
    let rect = ctx.viewport_rect();
    ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
    let pixels = rect.size() * ctx.pixels_per_point();
    match app.milkdrop_picture(&ctx, [pixels.x, pixels.y]) {
        Picture::Frame(texture) => {
            ui.painter().image(texture, rect, UV, Color32::WHITE);
        }
        Picture::Waiting => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
        Picture::None => app.actions.push(Action::LeaveImmersive),
    }
    if app.now_playing().is_some_and(|now| now.playing) {
        theme::visualiser_frame(&ctx, Some(app.milkdrop_pane_fps()));
    }
    let moved = ctx.input(|input| input.pointer.delta() != egui::Vec2::ZERO);
    let now = ctx.input(|input| input.time);
    let left = app.immersive_controls(moved, now);
    match left {
        Some(left) => ctx.request_repaint_after(std::time::Duration::from_secs_f64(left)),
        None => ctx.set_cursor_icon(egui::CursorIcon::None),
    }
    left.is_some()
}

/// Everything in immersive mode that is not a control: any click there brings
/// the view back.
#[cfg(feature = "milkdrop")]
pub fn immersive_click(app: &mut App, ui: &mut egui::Ui) {
    egui::CentralPanel::default()
        .frame(Frame::new())
        .show(ui, |ui| {
            let rect = ui.max_rect();
            if ui
                .interact(rect, ui.scope_id().with("immersive"), Sense::click())
                .clicked()
            {
                app.actions.push(Action::LeaveImmersive);
            }
        });
}

/// The cover is the way into immersive mode, if there is MilkDrop to go to.
fn cover_opens_immersive(app: &mut App, ui: &egui::Ui, cover: Rect, art: bool) {
    #[cfg(feature = "milkdrop")]
    if art
        && ui
            .interact(cover, ui.scope_id().with("lyrics-cover"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    {
        app.actions.push(Action::EnterImmersive);
    }
    #[cfg(not(feature = "milkdrop"))]
    let _ = (app, ui, cover, art);
}

/// The black theme's full screen lyrics: nothing behind the words, what was
/// sung in white, and what is to come in the cover's colour. MilkDrop behind
/// them keeps the other look, whose quiet lines read over any picture.
fn blackout(app: &App) -> bool {
    app.palette.window == Color32::BLACK && !app.milkdrop_behind_lyrics()
}

/// The cover's colour, light enough to read on black. A cover without one
/// gives a quiet grey: a light one would pass for the lines already sung.
fn to_come(tint: Option<Color32>) -> Color32 {
    /// Of the brightest channel; the hue stays.
    const LIGHT: f32 = 225.0;
    let [r, g, b, _] = tint.unwrap_or(Color32::BLACK).to_srgba_unmultiplied();
    let most = f32::from(r.max(g).max(b));
    let least = f32::from(r.min(g).min(b));
    if most - least < most.max(1.0) * 0.15 {
        return Color32::from_gray(120);
    }
    // A deep blue at full strength is still dark, so some white goes in.
    let channel = |value: u8| (f32::from(value) * LIGHT / most * 0.8 + 45.0) as u8;
    Color32::from_rgb(channel(r), channel(g), channel(b))
}

/// Light around `galley`, drawn before the words themselves.
fn glow(ui: &egui::Ui, at: egui::Pos2, galley: &std::sync::Arc<egui::Galley>, strength: f32) {
    if strength <= 0.0 {
        return;
    }
    for (radius, alpha) in [(2.0, 13.0), (4.5, 8.0), (7.0, 4.0)] {
        let color = Color32::from_white_alpha((alpha * strength) as u8);
        for step in 0..8 {
            let angle = std::f32::consts::TAU * step as f32 / 8.0;
            let offset = egui::Vec2::angled(angle) * radius;
            ui.painter()
                .galley_with_override_text_color(at + offset, galley.clone(), color);
        }
    }
}

fn background(app: &mut App, ui: &mut egui::Ui, rect: Rect) {
    theme::apply_local(ui, &theme::Palette::dark());
    #[cfg(feature = "milkdrop")]
    if milkdrop_backdrop(app, ui, rect) {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    if blackout(app) {
        painter.rect_filled(rect, 0.0, Color32::BLACK);
        return;
    }
    let art = app
        .now_playing()
        .and_then(|now| preferred_backdrop_art(now.art_small, now.art_url));
    let image = app
        .lyrics_backdrop
        .texture(ui.ctx(), app.backend.art(), art.as_deref())
        .map(|texture| (texture.id(), texture.resolution_vec2()));
    // Art that fills its picture is one layer the size of the window, already
    // as dark as it ends up. The art, a veil and a gradient were three, and
    // every frame draws them all again, whatever small thing moved.
    let (tint, veil) = backdrop_layers(image.map(|_| app.lyrics_backdrop.is_opaque()));
    if let (Some((texture, size)), Some(tint)) = (image, tint) {
        let uv = cover_uv(rect.size(), size);
        let tint = tint.map(Color32::from_gray);
        painter.add(shaded_image(texture, rect, uv, tint));
    }
    if let Some(veil) = veil {
        let [top, bottom] = veil.map(Color32::from_black_alpha);
        painter.add(widgets::vertical_gradient(rect, top, bottom));
    }
}

/// How much of its light the backdrop keeps at the top of the view and at
/// the bottom. It darkens downwards, so the words and the player bar read
/// over any cover.
const BACKDROP_LIGHT: [f32; 2] = [135.0 / 255.0, 135.0 / 255.0 * 160.0 / 255.0];

/// The tint of the blurred art before anything darkens it.
const BACKDROP_ART: u8 = 180;

/// What the backdrop paints, each as its shade at the top and at the bottom
/// of the view: the tint of the blurred art, and black over the whole view.
///
/// `art` is whether the art fills its whole picture, `None` while there is
/// no art. Art that does is tinted as dark as the black would make it and
/// needs no black: one layer the size of the window instead of two. A cover
/// with see-through parts shows the window through them, which only the
/// black darkens, so it keeps its own tint and the black over it. Without
/// art the black lies over the bare window.
fn backdrop_layers(art: Option<bool>) -> (Option<[u8; 2]>, Option<[u8; 2]>) {
    let black = BACKDROP_LIGHT.map(|light| (255.0 * (1.0 - light)).round() as u8);
    match art {
        Some(true) => {
            let tint = |light: f32| (f32::from(BACKDROP_ART) * light).round() as u8;
            (Some(BACKDROP_LIGHT.map(tint)), None)
        }
        Some(false) => (Some([BACKDROP_ART; 2]), Some(black)),
        None => (None, Some(black)),
    }
}

/// `texture` over `rect`, cut to `uv` and tinted from `top` down to `bottom`.
fn shaded_image(
    texture: egui::TextureId,
    rect: Rect,
    uv: Rect,
    [top, bottom]: [Color32; 2],
) -> egui::Shape {
    let mut mesh = egui::Mesh::with_texture(texture);
    for (pos, uv, color) in [
        (rect.left_top(), uv.left_top(), top),
        (rect.right_top(), uv.right_top(), top),
        (rect.right_bottom(), uv.right_bottom(), bottom),
        (rect.left_bottom(), uv.left_bottom(), bottom),
    ] {
        mesh.vertices.push(egui::epaint::Vertex { pos, uv, color });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    egui::Shape::mesh(mesh)
}

fn cover_uv(view: egui::Vec2, image: egui::Vec2) -> Rect {
    let ratio = (view.x / view.y.max(1.0)) / (image.x / image.y.max(1.0));
    let size = if ratio > 1.0 {
        vec2(1.0, 1.0 / ratio)
    } else {
        vec2(ratio, 1.0)
    };
    Rect::from_center_size(pos2(0.5, 0.5), size)
}

fn fullscreen_header(app: &mut App, ui: &mut egui::Ui) {
    let palette = theme::Palette::dark();
    ui.horizontal(|ui| {
        theme::text(
            ui,
            app.playing_from()
                .map(|f| f.name.clone())
                .unwrap_or_else(|| gettext(app.locale, "Lyrics").into_owned()),
            theme::bold(16.0),
            palette.text,
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::icon_button(
                ui,
                Icon::Shrink,
                18.0,
                palette.text,
                palette.text,
                &gettext(app.locale, "Leave full screen (Esc)"),
            )
            .clicked()
            {
                app.actions.push(Action::SetLyricsFullscreen(false));
            }
            more(app, ui);
            let key = egui::Id::unique("lyrics-art");
            if theme::icon_button(
                ui,
                Icon::Mic,
                17.,
                palette.text,
                palette.secondary,
                "Обложка и текст",
            )
            .clicked()
            {
                ui.ctx().data_mut(|d| {
                    let v = d.get_temp::<bool>(key).unwrap_or_default();
                    d.insert_temp(key, !v);
                });
            }
            let loaded = matches!(&app.lyrics, Loadable::Loaded(Some(_)));
            if loaded
                && !app.lyrics_following
                && theme::pill_button(
                    ui,
                    &palette,
                    &pgettext(app.locale, "lyrics", "Follow"),
                    false,
                )
                .clicked()
            {
                app.actions.push(Action::FollowLyrics);
            }
            timing_button(app, ui, &palette);
            if app.show_lyrics_timing {
                ui.allocate_ui_with_layout(
                    vec2(168.0, 32.0),
                    Layout::left_to_right(Align::Center),
                    |ui| timing_controls(app, ui, &palette),
                );
            }
        });
    });
}

/// The narrow full-screen heading: the cover at 52 points with its title and
/// artists beside it, clickable like the wide view's, above the words.
fn track_heading(app: &mut App, ui: &mut egui::Ui) {
    if let Some(now) = app.now_playing() {
        ui.horizontal(|ui| {
            let size = 52.0;
            let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
            widgets::playing_cover(
                ui,
                &theme::Palette::dark(),
                app.backend.art(),
                "lyrics-heading",
                app.small_art(&now, size),
                rect,
                4.0,
            );
            let art = now.art_url.is_some() || now.art_small.is_some();
            cover_opens_immersive(app, ui, rect, art);
            ui.vertical(|ui| {
                clickable_track_text(
                    app,
                    ui,
                    &now,
                    theme::regular(13.0),
                    Color32::from_gray(235),
                    Align::Min,
                );
            });
        });
    }
}

fn fullscreen_contents(app: &mut App, ui: &mut egui::Ui) {
    let palette = theme::Palette::dark();
    let Some(now) = app.now_playing() else {
        widgets::empty_state(
            ui,
            &palette,
            Icon::Mic,
            &gettext(app.locale, "Nothing playing"),
            &gettext(app.locale, "Play a song to see its lyrics."),
        );
        return;
    };
    let lyrics = if let Some(custom) = plus::local(ui, &now.uri) {
        custom.as_ref().clone()
    } else {
        match &app.lyrics {
            Loadable::NotLoaded | Loadable::Loading => {
                widgets::loading_row(ui, &palette, app.locale);
                return;
            }
            Loadable::Failed(error) => {
                let message = gettext(
                    app.locale,
                    // Translators: Keep {error} unchanged. It is the original failure detail.
                    "Couldn't fetch the lyrics: {error}",
                )
                .replace("{error}", error);
                ui.add_space(8.0);
                theme::text(ui, message, theme::regular(13.0), palette.text);
                ui.add_space(8.0);
                if theme::pill_button(ui, &palette, &gettext(app.locale, "Try again"), false)
                    .clicked()
                {
                    app.actions.push(Action::RetryLyrics);
                }
                return;
            }
            Loadable::Loaded(None) => {
                widgets::empty_state(
                    ui,
                    &palette,
                    Icon::Mic,
                    &gettext(app.locale, "No lyrics"),
                    &gettext(app.locale, "No lyrics found for this track."),
                );
                return;
            }
            Loadable::Loaded(Some(lyrics)) if lyrics.instrumental => {
                widgets::empty_state(
                    ui,
                    &palette,
                    Icon::Music,
                    &gettext(app.locale, "Instrumental"),
                    &gettext(app.locale, "No timed lyrics for this track."),
                );
                return;
            }
            Loadable::Loaded(Some(lyrics)) => lyrics.clone(),
        }
    };

    let synced = lyrics.synced && !app.settings.lyrics_plain;
    let offset = app.lyrics_offset(&now) - app.settings.lyrics_delay.clamp(-5000, 5000);
    // Where the song is by the words' own clock.
    let sung_at = shifted(now.position_ms, offset);
    let active = if synced {
        lyrics.active_line(sung_at)
    } else {
        None
    };
    let position = lyrics_position(synced, active, now.position_ms, now.duration_ms);
    // A Follow click resets the remembered position after drawing. Other frames
    // record the shown position before any line-click action restores following.
    if !app
        .actions
        .iter()
        .any(|action| matches!(action, Action::FollowLyrics))
    {
        app.actions.push(Action::LyricsLineShown(position));
    }
    let viewport = ui.available_rect_before_wrap();
    let manual_scroll = ui.rect_contains_pointer(viewport)
        && ui.input(|input| {
            input.smooth_scroll_delta.y != 0.0
                || (input.pointer.primary_down() && input.pointer.delta().y != 0.0)
        });
    let following = app.lyrics_following && !manual_scroll;
    let follow = following && app.lyrics_line_shown != Some(position);
    let animation = crate::motion::scroll(ui.ctx(), 0.45);
    let classic = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(egui::Id::unique("lyrics-art")))
        .unwrap_or_default();
    let size = if classic {
        (ui.available_width() * 0.046).clamp(28.0, 42.0)
    } else {
        (ui.available_width() * 0.0625).clamp(24.0, 64.0)
    } * f32::from(app.settings.lyrics_size.clamp(16, 34))
        / 24.;
    // The line being sung takes the theme's accent, though the view is
    // always dark, and grows; each line wraps
    // for its full size all along, so growing can't rewrap its words.
    // A line takes 300 ms to light up or fade.
    // A moving picture asks more of the quiet lines than a still one.
    let quiet = palette
        .text
        .gamma_multiply(if app.milkdrop_behind_lyrics() {
            0.62
        } else {
            0.42
        });
    let blackout = blackout(app);
    let later = if blackout {
        let art = now.art_small.clone().or_else(|| now.art_url.clone());
        to_come(app.tint_for(art.as_deref()))
    } else {
        quiet
    };
    ui.spacing_mut().scroll.fade.strength = 0.0;
    let mut sung_in_view = false;
    egui::ScrollArea::vertical()
        .id_salt(("fullscreen-lyrics-scroll", &now.uri))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Before the first line there is nothing to highlight, so the
            // panel sits at the top rather than wherever it was left.
            if follow && synced && active.is_none() {
                let top = ui.cursor().min;
                ui.scroll_to_rect_animation(
                    egui::Rect::from_min_size(top, egui::vec2(1.0, 1.0)),
                    Some(Align::Min),
                    animation,
                );
            }
            // Room for the first line to sit where a sung line sits.
            let padding = if synced {
                (viewport.height() * SUNG_LINE_AT - size).max(12.0)
            } else {
                12.0
            };
            ui.add_space(padding);
            // Where the line being sung and the last line end, for the room
            // the last line needs below it.
            let mut sung_center = None;
            let mut sung_height = 0.0;
            let mut last_bottom = 0.0;
            for (index, line) in lyrics.lines.iter().enumerate() {
                let is_active = active == Some(index);
                let lit = ui.ctx().animate_bool_with_time(
                    egui::Id::unique("lyric-line").with(("fullscreen", &now.uri, index)),
                    is_active,
                    crate::motion::seconds(ui.ctx(), 0.3),
                );
                let color = if !synced {
                    palette.text
                } else if !blackout {
                    blend(quiet, app.palette.accent, lit)
                } else if active.is_some_and(|active| index < active) {
                    blend(later.gamma_multiply(0.48), palette.text, lit)
                } else {
                    blend(later, palette.text, lit)
                };
                let grown = if synced && !blackout {
                    1.0 + (SUNG_LINE_GROWTH - 1.0) * lit
                } else {
                    1.0
                };
                // On its way between quiet and sung, a line is the nearer
                // size's letters scaled, never a size of its own.
                let (drawn, scale) = drawn_from(grown);
                let wrap = if blackout {
                    ui.available_width()
                } else {
                    ui.available_width() / SUNG_LINE_GROWTH * drawn
                };
                let font = theme::bold(size * drawn);
                // A timed line with no words is the band playing on.
                let text = if line.text.is_empty() && synced {
                    "\u{266a}"
                } else {
                    line.text.as_str()
                };
                // Untimed words have nowhere to jump to, but a click on them
                // is still on a line, so it must not reach the backdrop.
                let sense = Sense::click();
                let next_at = lyrics.lines.get(index + 1).and_then(|line| line.at_ms);
                let galley = if synced && app.settings.lyrics_plus.karaoke && active == Some(index)
                {
                    sung_galley(
                        ui.painter(),
                        line,
                        next_at,
                        sung_at,
                        font.clone(),
                        wrap,
                        Filling {
                            quiet,
                            bright: color,
                        },
                    )
                } else {
                    None
                }
                .unwrap_or_else(|| {
                    crate::bidi::layout(ui.painter(), text, font, color, wrap, usize::MAX, None)
                });
                let galley = scaled(galley, scale);
                let center = ui.cursor().top() + galley.size().y * 0.5;
                let edge = ((center - viewport.top()).min(viewport.bottom() - center)
                    / (size * 2.0))
                    .clamp(0.0, 1.0);
                let response = ui
                    .scope(|ui| {
                        ui.multiply_opacity(edge * edge * (3.0 - 2.0 * edge));
                        if blackout && is_active {
                            glow(ui, ui.cursor().min, &galley, lit);
                        }
                        ui.add(egui::Label::new(galley).sense(sense))
                    })
                    .inner;
                let rect = response.rect;
                if is_active {
                    sung_center = Some(rect.center().y);
                    sung_height = rect.height();
                    sung_in_view = ui.clip_rect().intersects(rect);
                }
                last_bottom = rect.bottom();
                if synced
                    && response.clicked()
                    && let Some(at_ms) = line.at_ms
                {
                    app.actions.push(Action::Seek(shifted(at_ms, -offset)));
                    app.actions.push(Action::FollowLyrics);
                }
                if is_active && follow {
                    show_sung_line(ui, rect, Some(animation));
                }
                ui.add_space(FULLSCREEN_LINE_GAP);
            }
            if let Some(source) = lyrics.source {
                last_bottom = credit(ui, app.locale, source, palette.text.gamma_multiply(0.6));
                ui.add_space(FULLSCREEN_LINE_GAP);
            }
            // Words without timing can only be followed by the clock: sit
            // at the part of the text the song is probably at.
            if follow && !synced {
                show_unsynced_position(
                    ui,
                    viewport.height(),
                    now.position_ms,
                    now.duration_ms,
                    Some(animation),
                );
            }
            // Room for the last line to rise to where a sung line sits, only
            // as far as the line being sung still has to rise.
            ui.add_space(end_room(
                viewport.height(),
                synced,
                sung_height,
                content_below_sung_line(sung_center, last_bottom, FULLSCREEN_LINE_GAP),
            ));
        });
    // Scrolling by hand means the reader wants to look elsewhere; the
    // Follow button in the header picks the song back up.
    if manual_scroll && app.lyrics_following {
        app.actions.push(Action::PauseLyricsFollow);
    }
    if now.playing
        && synced
        && let Some(next) = lyrics
            .lines
            .iter()
            .filter_map(|line| line.at_ms)
            .find(|at| *at > sung_at)
    {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(u64::from(next - sung_at)));
    }
    repaint_while_filling(ui.ctx(), app, &now, &lyrics, active, sung_in_view, sung_at);
}

#[cfg(test)]
mod tests {
    use super::{fullscreen_content_width, preferred_backdrop_art};

    /// Any cover's colour reads on black and keeps its hue.
    #[test]
    fn the_lines_to_come_are_light_whatever_the_cover() {
        use egui::Color32;
        for tint in [(200, 120, 20), (10, 10, 60), (3, 40, 12)] {
            let shown = super::to_come(Some(Color32::from_rgb(tint.0, tint.1, tint.2)));
            assert!(shown.r().max(shown.g()).max(shown.b()) >= 200, "{shown:?}");
            let order = |r: u8, g: u8, b: u8| (r >= g, g >= b, r >= b);
            assert_eq!(
                order(shown.r(), shown.g(), shown.b()),
                order(tint.0, tint.1, tint.2)
            );
        }
        for none in [
            None,
            Some(Color32::BLACK),
            Some(Color32::from_rgb(240, 240, 235)),
        ] {
            assert_eq!(super::to_come(none), Color32::from_gray(120));
        }
    }

    /// The room past the last line is only what the centre of the line being
    /// sung still needs to reach its place: none when the lines below already
    /// fill the view, and more as they run out.
    #[test]
    fn room_after_the_sung_line_is_only_what_it_still_needs() {
        let h = 1000.0;
        assert_eq!(super::room_after_sung_line(h, 100.0, None), 0.0);
        assert_eq!(super::room_after_sung_line(h, 100.0, Some(5000.0)), 0.0);
        // From a centre 400 to a last bottom 900, plus the 27 gap, the
        // room left under a 100-tall row is 273.
        let below = super::content_below_sung_line(Some(400.0), 900.0, 27.0);
        assert_eq!(below, Some(527.0));
        assert_eq!(super::room_after_sung_line(h, 100.0, below), 273.0);
    }

    /// A row too tall for the follow position to let it rise is clamped to
    /// the top, so its room is measured from there rather than 20% down.
    #[test]
    fn a_tall_sung_row_does_not_need_room_above_its_clamped_follow() {
        let h = 1000.0;
        // A 600-tall final row: above clamps to zero, so only the 300 below
        // its centre and the 27 gap need room.
        let below = super::content_below_sung_line(Some(300.0), 600.0, 27.0);
        assert_eq!(super::above_sung_line(h, 600.0), 0.0);
        assert_eq!(below, Some(327.0));
        assert_eq!(super::room_after_sung_line(h, 600.0, below), 373.0);
        // A short row still rises to SUNG_LINE_AT.
        assert_eq!(super::above_sung_line(h, 100.0), 150.0);
    }

    /// Words without timing have no sung line to raise, so both views keep a
    /// small floor at the end instead of 80% of the view.
    #[test]
    fn untimed_lyrics_leave_only_the_small_end_floor() {
        let h = 1000.0;
        assert_eq!(super::end_room(h, false, 0.0, None), 60.0);
        assert_eq!(super::end_room(h, false, 0.0, Some(900.0)), 60.0);
        assert_ne!(
            super::end_room(h, false, 0.0, None),
            h * (1.0 - super::SUNG_LINE_AT)
        );
        // The timed path still returns what the sung line needs.
        assert_eq!(super::end_room(h, true, 100.0, Some(527.0)), 273.0);
    }

    /// A line growing into the sung line is laid out at one of two sizes all
    /// the way, and scaled to the rest, so the font atlas is asked for two
    /// sizes however long the songs go on.
    #[test]
    fn a_growing_line_is_drawn_from_the_quiet_or_the_sung_letters() {
        let sung = super::SUNG_LINE_GROWTH;
        for step in 0..=300 {
            let grown = 1.0 + (sung - 1.0) * step as f32 / 300.0;
            let (drawn, scale) = super::drawn_from(grown);
            assert!(drawn == 1.0 || drawn == sung, "step {step}");
            assert!((drawn * scale - grown).abs() < 1e-6, "step {step}");
        }
        // At rest a line is its letters as they were drawn.
        assert_eq!(super::drawn_from(1.0), (1.0, 1.0));
        assert_eq!(super::drawn_from(sung), (sung, 1.0));
    }

    /// A lyric line laid out at `size` points.
    fn line(ui: &egui::Ui, size: f32) -> std::sync::Arc<egui::Galley> {
        line_of(ui, "Words of a song", size)
    }

    /// `text` as a lyric line laid out at `size` points.
    fn line_of(ui: &egui::Ui, text: &str, size: f32) -> std::sync::Arc<egui::Galley> {
        crate::bidi::layout(
            ui.painter(),
            text,
            crate::theme::bold(size),
            egui::Color32::WHITE,
            f32::INFINITY,
            usize::MAX,
            None,
        )
    }

    /// What the font atlas holds after a pass that draws `pass`.
    fn atlas_after(ctx: &egui::Context, pass: impl Fn(&egui::Ui)) -> egui::ColorImage {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| pass(ui));
        output.textures_delta.clear();
        ctx.fonts(|fonts| fonts.image())
    }

    /// A scaled line takes the room of its size and is made of the letters
    /// already in the font atlas, where a line laid out at a size of its own
    /// adds its letters to it.
    #[test]
    fn a_scaled_line_adds_no_letters_to_the_font_atlas() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        // Fonts set on a context take effect from its next pass.
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let before = atlas_after(&ctx, |ui| {
            let _galley = line(ui, 30.0);
        });
        let after = atlas_after(&ctx, |ui| {
            let size = line(ui, 30.0).size();
            for step in 1..=20 {
                let scale = 1.0 + 0.15 * step as f32 / 20.0;
                let grown = super::scaled(line(ui, 30.0), scale).size();
                assert!((grown.x - size.x * scale).abs() < 0.01, "step {step}");
                assert!((grown.y - size.y * scale).abs() < 0.01, "step {step}");
            }
        });
        assert!(before == after, "a scaled line added letters");
        let resized = atlas_after(&ctx, |ui| {
            let _galley = line(ui, 31.5);
        });
        assert!(after != resized, "a size of its own adds its letters");
    }

    /// Whether every letter `galley` draws has its middle inside the span
    /// its glyph says it takes.
    fn letters_in_place(galley: &egui::Galley) -> bool {
        galley.rows.iter().all(|placed| {
            let row = &placed.row;
            row.glyphs.iter().all(|glyph| {
                if glyph.uv_rect.is_nothing() {
                    return true;
                }
                let first = glyph.first_vertex as usize;
                let quad = &row.visuals.mesh.vertices[first..first + 4];
                let middle = quad.iter().map(|vertex| vertex.pos.x).sum::<f32>() / 4.0;
                (glyph.pos.x..=glyph.max_x()).contains(&middle)
            })
        })
    }

    /// A scaled line's glyphs say where its letters now are. An emoji's
    /// picture is painted from its glyph, so on a growing line it would
    /// otherwise stay where the emoji was laid out, off its place by more
    /// the further along the line it is.
    #[test]
    fn a_scaled_line_keeps_each_glyph_under_its_letter() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        // Fonts set on a context take effect from its next pass.
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let text = "Words of a song that goes on \u{1F600} and on";
            let laid_out = line_of(ui, text, 30.0);
            assert!(letters_in_place(&laid_out), "as laid out");
            for scale in [0.935, 1.05, 1.075] {
                let scaled = super::scaled(laid_out.clone(), scale);
                assert!(letters_in_place(&scaled), "scaled by {scale}");
            }
        });
        output.textures_delta.clear();
    }

    /// The backdrop is one layer as dark as the three it was: the art at 180
    /// of 255, under black at 120, under a gradient to black that reached 95
    /// at the bottom. Without art the same black lies over the bare window.
    #[test]
    fn the_backdrop_is_one_layer_as_dark_as_the_three_it_was() {
        let veiled = 1.0 - 120.0 / 255.0;
        let shaded = veiled * (1.0 - 95.0 / 255.0);
        let (tint, veil) = super::backdrop_layers(Some(true));
        let art = |light: f32| (180.0 * light).round() as u8;
        assert_eq!(tint, Some([art(veiled), art(shaded)]));
        assert_eq!(tint, Some([95, 60]));
        assert_eq!(veil, None, "art that fills its picture needs no black");
        assert_eq!(super::backdrop_layers(None), (None, Some([120, 170])));
    }

    /// A cover with see-through parts shows the window through them, and
    /// only black over the whole view darkens that. So it is the art at 180
    /// under the two blacks as one, which leaves the art as dark as before.
    #[test]
    fn a_see_through_cover_keeps_the_black_over_it() {
        let (tint, veil) = super::backdrop_layers(Some(false));
        assert_eq!(tint, Some([180, 180]));
        assert_eq!(veil, Some([120, 170]));
        let under = |veil: u8| (180.0 * (1.0 - f32::from(veil) / 255.0)).round() as u8;
        let (whole, _) = super::backdrop_layers(Some(true));
        assert_eq!(whole, Some([under(120), under(170)]));
    }

    /// A line asks for frames only while one of its words is filling: before
    /// a word it waits for it, and once they are all sung it is still.
    #[test]
    fn a_line_asks_for_frames_only_while_a_word_fills() {
        let ms = std::time::Duration::from_millis;
        let lines = crate::lyrics::parse_lrc(
            "[00:10]<00:11>one <00:12>two <00:13> <00:15>three
             [00:40]Whole line",
        );
        let at = |position| super::next_fill(&lines[0], Some(40_000), position, false);
        // The line has started and its first word has not.
        assert_eq!(at(10_000), Some(ms(1_001)));
        assert_eq!(at(11_500), Some(super::FILL_FRAME));
        assert_eq!(at(12_500), Some(super::FILL_FRAME));
        // Stamped silence between two words.
        assert_eq!(at(13_500), Some(ms(1_501)));
        assert_eq!(at(15_500), Some(super::FILL_FRAME));
        // The last word does not fill through the break that follows.
        assert_eq!(at(16_500), None);
        assert_eq!(at(30_000), None);
        assert_eq!(super::next_fill(&lines[1], None, 41_000, false), None);
    }

    /// With less motion asked for, a word lights up whole as it is reached,
    /// so the line needs one frame a word.
    #[test]
    fn less_motion_lights_each_word_at_once() {
        let ms = std::time::Duration::from_millis;
        let lines = crate::lyrics::parse_lrc("[00:10]<00:10>one <00:12>two");
        let at = |position| super::next_fill(&lines[0], Some(20_000), position, true);
        assert_eq!(at(10_500), Some(ms(1_501)));
        assert_eq!(at(12_500), None);
        let until = super::word_until(&lines[0], 0, Some(20_000), true);
        assert_eq!(super::word_fill(10_000, until, 10_001), 1.0);
    }

    #[test]
    fn word_highlight_tracks_seek_and_stops_in_a_pause() {
        let line = crate::lyrics::Line {
            at_ms: Some(1000),
            text: "A B".into(),
            words: vec![
                crate::lyrics::Word {
                    start: 0,
                    at_ms: 1000,
                    end_ms: Some(1200),
                },
                crate::lyrics::Word {
                    start: 2,
                    at_ms: 2000,
                    end_ms: Some(2500),
                },
            ],
        };
        let progress = |at| {
            (0..2)
                .map(|i| {
                    super::word_fill(
                        line.words[i].at_ms,
                        super::word_until(&line, i, None, false),
                        at,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(progress(2250), [1., 0.5]);
        assert_eq!(progress(1100), [0.5, 0.]);
        assert_eq!(progress(1700), [1., 0.]);
        assert_eq!(progress(2600), [1., 1.]);
    }

    #[test]
    fn a_word_fills_between_its_own_stamp_and_the_next() {
        assert_eq!(super::word_fill(1_000, 2_000, 500), 0.0);
        assert_eq!(super::word_fill(1_000, 2_000, 1_000), 0.0);
        assert_eq!(super::word_fill(1_000, 2_000, 1_500), 0.5);
        assert_eq!(super::word_fill(1_000, 2_000, 3_000), 1.0);
        // A last word with nothing after it lights up once it is reached.
        assert_eq!(super::word_fill(1_000, 1_000, 1_000), 0.0);
        assert_eq!(super::word_fill(1_000, 1_000, 1_001), 1.0);
    }

    #[test]
    fn fullscreen_backdrop_prefers_small_art_with_large_art_as_fallback() {
        let small = "small".to_string();
        let large = "large".to_string();
        assert_eq!(
            preferred_backdrop_art(Some(small.clone()), Some(large.clone())),
            Some(small)
        );
        assert_eq!(
            preferred_backdrop_art(None, Some(large.clone())),
            Some(large)
        );
        assert_eq!(preferred_backdrop_art(None, None), None);
    }

    #[test]
    fn fullscreen_content_width_never_inverts_a_narrow_viewport() {
        for viewport_width in [0.0, 24.0, 47.0, 48.0, 64.0, 760.0, 2_000.0] {
            let width = fullscreen_content_width(viewport_width);
            assert!(width >= 0.0);
            assert!(width <= (viewport_width - 48.0).max(0.0));
        }
        assert_eq!(fullscreen_content_width(47.0), 0.0);
        assert_eq!(fullscreen_content_width(2_000.0), 960.0);
    }

    /// A white picture ends up as dark as the dimmed art, and full white
    /// words on it above WCAG's 7:1.
    #[test]
    fn white_is_dimmed_until_the_words_read_on_it() {
        let dim = super::backdrop_dim(1.0);
        let linear = |value: f32| ((value + 0.055) / 1.055).powf(2.4);
        let contrast = 1.05 / (linear(dim) + 0.05);
        assert!(contrast >= 7.0, "{contrast}");
    }

    #[test]
    fn a_dark_picture_is_dimmed_less_but_never_left_alone() {
        assert!(super::backdrop_dim(0.1) > super::backdrop_dim(1.0));
        assert!(super::backdrop_dim(0.0) <= 0.32);
    }

    #[test]
    fn unsynced_scroll_center_clamps_to_the_reachable_scroll_range() {
        let top = 12.0;
        let height = 2000.0;
        let viewport = 600.0;
        let max_offset = height + super::UNSYNCED_END_ROOM - viewport;

        // Start of track clamps to offset 0 (centre of first viewport).
        assert_eq!(
            super::unsynced_scroll_center(top, height, viewport, 0, 200_000),
            Some(top + viewport * 0.5)
        );
        // Middle of track centres the estimated reading point.
        assert_eq!(
            super::unsynced_scroll_center(top, height, viewport, 100_000, 200_000),
            Some(top + height * 0.5)
        );
        // End of track clamps to max_offset instead of overshooting past it.
        assert_eq!(
            super::unsynced_scroll_center(top, height, viewport, 200_000, 200_000),
            Some(top + max_offset + viewport * 0.5)
        );
        // Short lyrics that already fit in the viewport need no scroll.
        assert_eq!(
            super::unsynced_scroll_center(top, 300.0, viewport, 100_000, 200_000),
            None
        );
        // Unknown duration needs no scroll.
        assert_eq!(
            super::unsynced_scroll_center(top, height, viewport, 0, 0),
            None
        );
    }
}

pub(super) fn toggle(app: &mut App) {
    app.actions.push(if app.lyrics_fullscreen.is_some() {
        Action::SetLyricsFullscreen(false)
    } else if *app.page() == Page::Lyrics {
        if app.can_go_back() {
            Action::Back
        } else {
            Action::Open(Page::Home)
        }
    } else {
        Action::Open(Page::Lyrics)
    });
}
pub(super) fn reopen(app: &mut App, ui: &egui::Ui, area: Rect) {
    let edge = pos2(area.right(), area.top() + area.height() * 0.32);
    let near = ui.input(|i| {
        i.pointer
            .hover_pos()
            .is_some_and(|p| p.x > edge.x - 60. && (p.y - edge.y).abs() < 70.)
    });
    let t = ui.ctx().animate_bool_with_time(
        egui::Id::unique("reopen-hover"),
        near,
        crate::motion::seconds(ui.ctx(), 0.18),
    );
    let width = 22. + 14. * t;
    egui::Area::new(egui::Id::unique("show-now-playing"))
        .fixed_pos(edge - vec2(width, 24.))
        .order(egui::Order::Middle)
        .movable(false)
        .show(ui.ctx(), |ui| {
            let (r, b) = ui.allocate_exact_size(vec2(width, 48.), Sense::click());
            ui.painter().rect_filled(
                r,
                6.,
                if near {
                    app.palette.surface_hover
                } else {
                    app.palette.surface
                },
            );
            theme::paint_icon(ui, Icon::ChevronLeft, r, 20., app.palette.text);
            if b.on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Показать экран «Сейчас играет»")
                .clicked()
            {
                app.actions.push(Action::ToggleLyricsPanel);
            }
        });
}
fn more(app: &mut App, ui: &mut egui::Ui) {
    if let Some(item) = app.now_playing_item() {
        let p = app.palette;
        let btn = theme::icon_button(ui, Icon::Ellipsis, 18., p.text, p.secondary, "Меню трека");
        let context = app.editable_context_playlist();
        fastframe_ui::Menu::new().show(&btn, |ui| {
            widgets::item_menu(ui, app, &item, context.as_ref(), None)
        });
    }
}
fn controls(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette;
    ui.horizontal(|ui| {
        theme::text(
            ui,
            gettext(app.locale, "Song lyrics"),
            theme::bold(16.),
            p.text,
        );
        if !app.lyrics_following
            && theme::pill_button(ui, &p, &pgettext(app.locale, "lyrics", "Follow"), false)
                .clicked()
        {
            app.actions.push(Action::FollowLyrics);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            timing_button(app, ui, &p);
            let settings = theme::icon_button(
                ui,
                Icon::Settings,
                15.,
                p.secondary,
                p.text,
                "Настройки текста",
            );
            egui::Popup::menu(&settings).show(|ui| {
                ui.set_width(326.);
                egui::ScrollArea::vertical()
                    .max_height(380.)
                    .show(ui, |ui| plus_options(app, ui));
            });
            if matches!(app.page(), Page::Lyrics)
                && theme::icon_button(ui, Icon::Expand, 17., p.text, p.text, "На весь экран")
                    .clicked()
            {
                app.actions.push(Action::SetLyricsFullscreen(true));
            }
        });
    });
}
pub fn page(app: &mut App, ui: &mut egui::Ui) {
    plus::page(app, ui);
}

pub fn credits(app: &mut App, ui: &mut egui::Ui, item: &crate::api::models::PlayableItem) {
    let p = app.palette;
    theme::text(ui, "Сведения", theme::bold(22.), p.text);
    ui.add_space(12.);
    theme::text(ui, item.name(), theme::bold(19.), p.text);
    theme::text(ui, item.subtitle(), theme::regular(14.), p.secondary);
    if let crate::api::models::PlayableItem::Track(track) = item {
        if let Some(a) = &track.album {
            if theme::link(ui, &a.name, theme::bold(15.), p.text).clicked() {
                app.actions
                    .extend([Action::CloseDialog, Action::Open(Page::Album(a.id.clone()))]);
            }
            if let Some(date) = &a.release_date {
                ui.label(format!("Релиз · {date}"));
            }
        }
        for a in &track.artists {
            if theme::link(
                ui,
                format!("Исполнитель · {}", a.name),
                theme::medium(14.),
                p.text,
            )
            .clicked()
                && let Some(id) = &a.id
            {
                app.actions
                    .extend([Action::CloseDialog, Action::Open(Page::Artist(id.clone()))]);
            }
        }
    }
    theme::subtle(ui, &p, &crate::util::format_duration_ms(item.duration_ms()));
    ui.add_space(16.);
    ui.horizontal(|ui| {
        if theme::pill_button(ui, &p, "Скопировать ссылку", false).clicked() {
            app.actions.push(Action::CopyLink(item.uri().to_owned()));
        }
        if theme::pill_button(ui, &p, "Готово", true).clicked() {
            app.actions.push(Action::CloseDialog);
        }
    });
}
fn details(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette;
    let Some(now) = app.now_playing() else { return };
    let frame = Frame::new()
        .fill(p.surface_hover)
        .corner_radius(8.)
        .inner_margin(16);
    let credits = |app: &mut App, ui: &mut egui::Ui| {
        if let Some(item) = app.now_playing_item() {
            ui.add_space(16.);
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::text(ui, "Сведения", theme::bold(16.), p.text);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::link(ui, "Показать все", theme::bold(13.), p.text).clicked()
                        {
                            app.actions
                                .push(Action::ShowDialog(crate::model::Dialog::Credits(Box::new(
                                    item,
                                ))));
                        }
                    });
                });
                for a in &now.artists {
                    ui.add_space(12.);
                    theme::text(ui, &a.name, theme::medium(15.), p.text);
                    theme::subtle(ui, &p, "Исполнитель");
                }
            });
        }
    };
    let mix = matches!(app.page(), Page::Mix(_));
    if mix {
        credits(app, ui);
    }
    if let Some(id) = now.artists.first().and_then(|a| a.id.as_deref()) {
        let artist = app
            .artist_pages
            .get(id)
            .and_then(|page| page.artist.get())
            .or_else(|| app.known_artist(id))
            .cloned();
        ui.add_space(16.);
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::text(ui, "Об исполнителе", theme::bold(16.), p.text);
            ui.add_space(12.);
            if let Some(a) = &artist
                && let Some(url) = crate::api::models::pick_image(&a.images, 640)
            {
                let (r, b) = ui.allocate_exact_size(
                    vec2(ui.available_width(), ui.available_width() * 0.62),
                    Sense::click(),
                );
                let square = Rect::from_center_size(r.center(), egui::Vec2::splat(r.width()));
                let old = ui.clip_rect();
                ui.set_clip_rect(old.intersect(r));
                widgets::paint_cover(
                    ui,
                    &p,
                    Some(url),
                    square,
                    6.,
                    Icon::User,
                    Some(app.backend.art()),
                );
                ui.set_clip_rect(old);
                if b.clicked() {
                    app.actions.push(Action::Open(Page::Artist(id.into())));
                }
                ui.add_space(12.);
            }
            if theme::link(ui, &now.artists[0].name, theme::bold(16.), p.text).clicked() {
                app.actions.push(Action::Open(Page::Artist(id.into())));
            }
            let uri = format!("spotify:artist:{id}");
            if let Some(n) = app.play_counts.get(&uri) {
                ui.label(format!(
                    "{} слушателей за месяц",
                    crate::util::format_count(*n)
                ));
            }
            if let Some(a) = &artist
                && !a.genres.is_empty()
            {
                theme::subtle(ui, &p, &a.genres.join(" · "));
            }
            ui.add_space(10.);
            if theme::pill_button(
                ui,
                &p,
                if app.is_saved(&uri) == Some(true) {
                    "Уже подписаны"
                } else {
                    "Подписаться"
                },
                false,
            )
            .clicked()
            {
                app.actions.push(Action::ToggleSaved(uri));
            }
        });
    }
    if !mix {
        credits(app, ui);
    }
    ui.add_space(16.);
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        if theme::link(ui, "Далее в очереди", theme::bold(16.), p.text).clicked() {
            app.actions.push(Action::ToggleQueuePanel);
        }
        ui.add_space(10.);
        if let Some(next) = app.queue.get().and_then(|q| q.queue.first()).cloned() {
            ui.horizontal(|ui| {
                widgets::cover(ui, &p, next.image(96), 48., 4., Icon::Music);
                ui.vertical(|ui| {
                    theme::text(ui, next.name(), theme::medium(15.), p.text);
                    theme::subtle(ui, &p, &next.subtitle());
                });
            });
        } else if theme::pill_button(ui, &p, "Показать очередь", false).clicked() {
            app.actions.push(Action::ToggleQueuePanel);
        }
    });
}
