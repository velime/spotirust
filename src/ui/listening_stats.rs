//! The statistics page: what was listened to, for how long, and when.

use std::sync::Arc;

use egui::{Align, Color32, CornerRadius, Layout, Rect, Sense, Ui, Vec2, pos2, vec2};

use super::widgets;
use crate::api::models::PlayableItem;
use crate::app::App;
use crate::i18n::{Locale, gettext, ngettext, pgettext};
use crate::model::{Action, Page};
use crate::stats::report::{Order, Period, Report, Row, Tab, View, counts, heard, report};
use crate::theme::{self, Icon, Palette};
use crate::util::{format_count, format_relative_date, format_total_ms, uri_id};

const ROW: f32 = 56.0;
const COVER: f32 = 40.0;
/// Rows of each ranking on the overview.
const FIRST: usize = 5;
/// Songs a click on a ranking plays.
const PLAYED: usize = 100;
/// Artists whose portraits are asked for at a time.
const PORTRAITS: usize = 50;

fn transfers(app: &mut App, ui: &mut Ui) {
    let palette = app.palette;
    let pending = app.history_import.busy();
    let running = app.history_sync.active;
    let enabled = !pending && (running || (!app.recents.loading && app.network_reachable));
    let label = if running {
        "Остановить"
    } else if app.history_sync.more && app.recents.can_load_more() {
        "Загрузить ещё"
    } else {
        "Обновить из Spotify"
    };
    ui.horizontal_wrapped(|ui| {
        let sync = ui
            .add_enabled_ui(enabled, |ui| theme::pill_button(ui, &palette, label, false))
            .inner
            .on_hover_text("До 20 страниц недавних прослушиваний за раз.");
        if sync.clicked() {
            if running {
                app.stop_history_sync();
            } else {
                app.start_history_sync();
                app.history_dashboard = Some(false);
            }
        }
        let pick = ui
            .add_enabled_ui(!pending && !running, |ui| {
                theme::pill_button(ui, &palette, "Импорт ZIP / JSON", false)
            })
            .inner
            .on_hover_text(concat!(
                "Выбери ZIP из Spotify или файлы Streaming_History_Audio*.json. ",
                "Импортируются только треки, время и музыкальные метаданные."
            ));
        if pick.clicked() {
            let account = app.user_id().map(str::to_owned);
            app.history_import.pick(&app.log, account);
            ui.ctx().request_repaint();
        }
        let archive = ui.link("Получить архив Spotify").on_hover_text(
            "Запроси расширенную историю прослушиваний — Extended Streaming History.",
        );
        if archive.clicked() {
            app.actions.push(Action::OpenUrl(
                "https://www.spotify.com/account/privacy/".into(),
            ));
        }
        if pending || running {
            theme::spinner(ui, 16., palette.text);
        }
    });
    if !app.history_sync.message.is_empty() {
        theme::paragraph(ui, &app.history_sync.message, palette.secondary);
        if let Some(error) = &app.recents.error {
            theme::paragraph(
                ui,
                &widgets::sanitize_error_message(error, app.locale),
                palette.secondary,
            );
        }
    }
    if !app.history_import.message.is_empty() {
        theme::paragraph(ui, &app.history_import.message, palette.secondary);
    }
}

pub(super) fn tools(app: &mut App, ui: &mut Ui, dashboard: bool) {
    let p = app.palette;
    let label = if dashboard {
        "Вся статистика"
    } else {
        "Недавние"
    };
    if theme::pill_button(ui, &p, label, false).clicked() {
        app.history_dashboard = Some(!dashboard);
    }
    let id = egui::Id::unique("stats-import");
    let settings = theme::icon_button(
        ui,
        Icon::Settings,
        18.,
        p.secondary,
        p.text,
        "История Spotify и импорт ZIP / JSON",
    );
    if settings.clicked() {
        ui.data_mut(|d| {
            let show = !d.get_temp::<bool>(id).unwrap_or_default();
            d.insert_temp(id, show);
        });
    }
}

pub(super) fn transfer_panel(app: &mut App, ui: &mut Ui) {
    if ui.data(|d| {
        d.get_temp::<bool>(egui::Id::unique("stats-import"))
            .unwrap_or_default()
    }) || app.history_import.busy()
        || app.history_sync.active
        || app.log.listens().is_empty() && app.recents.items.is_empty()
    {
        transfers(app, ui);
    }
}

pub fn page(app: &mut App, ui: &mut Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let view = app.stats_view;
    let report = snapshot(app, ui, view);
    let dashboard = app.history_dashboard.unwrap_or(
        report.history.is_empty()
            && matches!(app.page(), Page::Stats)
            && (app
                .home
                .recently_played
                .get()
                .is_some_and(|p| !p.is_empty())
                || !app.recents.items.is_empty()
                || !app.plays.plays().is_empty()),
    );
    if dashboard {
        super::stats_dashboard::show(app, ui);
        return;
    }
    look_up(app, view.tab, &report);
    ui.add_space(12.0);
    header(app, ui, view);
    transfer_panel(app, ui);
    ui.add_space(8.0);
    let tabs = [
        (Tab::Overview, gettext(locale, "Overview")),
        (Tab::Songs, gettext(locale, "Songs")),
        (Tab::Artists, gettext(locale, "Artists")),
        (Tab::Albums, gettext(locale, "Albums")),
        (Tab::Genres, gettext(locale, "Genres")),
        (Tab::History, gettext(locale, "History")),
    ];
    let tabs: Vec<(Tab, &str)> = tabs
        .iter()
        .map(|(tab, label)| (*tab, label.as_ref()))
        .collect();
    if let Some(tab) = widgets::wrapped_chips(ui, &palette, &tabs, view.tab) {
        app.actions.push(Action::SetStatsView(View { tab, ..view }));
    }
    ui.add_space(16.0);
    if report.history.is_empty() {
        widgets::empty_state(
            ui,
            &palette,
            Icon::ChartColumn,
            &gettext(locale, "Nothing listened to in this period"),
            &gettext(
                locale,
                "Songs you play here are counted by the time you hear them.",
            ),
        );
        return;
    }
    match view.tab {
        Tab::Overview => overview(app, ui, view, &report),
        Tab::Songs => ranking(app, ui, view, &report.songs, usize::MAX),
        Tab::Artists => ranking(app, ui, view, &report.artists, usize::MAX),
        Tab::Albums => ranking(app, ui, view, &report.albums, usize::MAX),
        Tab::Genres => {
            genres(app, ui, view, &report, usize::MAX);
            genre_note(app, ui, &report);
        }
        Tab::History => history(app, ui, &report),
    }
}

/// The report of `view`, made anew only when something it shows has changed.
fn snapshot(app: &App, ui: &Ui, view: View) -> Arc<Report> {
    let now = jiff::ZonedDateTime::now();
    let version = egui::Id::unique((
        app.log.revision(),
        app.known_artists.revision,
        view.period,
        view.order,
        now.date(),
        now.offset(),
    ));
    let key = egui::Id::unique("listening-stats");
    let held = ui
        .ctx()
        .data(|data| data.get_temp::<(egui::Id, Arc<Report>)>(key));
    if let Some((made, report)) = held
        && made == version
    {
        return report;
    }
    let report = Arc::new(report(
        &app.log,
        &app.known_artists.genres,
        view.period,
        view.order,
        now.date(),
        now.time_zone(),
    ));
    ui.ctx()
        .data_mut(|data| data.insert_temp(key, (version, Arc::clone(&report))));
    report
}

/// Asks for the genres and portraits this part of the page lacks.
fn look_up(app: &mut App, tab: Tab, report: &Report) {
    let known = &app.known_artists;
    let search = matches!(tab, Tab::Overview | Tab::Genres)
        && !known.searching
        && !known.failed
        && app.network_reachable
        && !report.unsorted.is_empty();
    let missing: Vec<String> = if matches!(tab, Tab::Overview | Tab::Artists) && app.local_ready {
        report
            .artists
            .iter()
            .filter_map(|row| uri_id(&row.uri))
            .filter(|id| !known.portraits.contains_key(*id) && !known.asked.contains(*id))
            .take(PORTRAITS)
            .map(str::to_owned)
            .collect()
    } else {
        Vec::new()
    };
    if search {
        app.actions
            .push(Action::FindGenres(report.unsorted.clone()));
    }
    if !missing.is_empty() {
        app.actions.push(Action::FindPortraits(missing));
    }
}

fn header(app: &mut App, ui: &mut Ui, view: View) {
    let palette = app.palette;
    let locale = app.locale;
    let title = |ui: &mut Ui| {
        theme::text(
            ui,
            gettext(locale, "Listening stats"),
            theme::bold(30.0),
            palette.text,
        );
    };
    let choices = |app: &mut App, ui: &mut Ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        tools(app, ui, false);
        let periods = Period::ALL.map(|period| (period, period_name(locale, period)));
        if let Some(period) = choice(ui, &palette, &periods, view.period) {
            app.actions
                .push(Action::SetStatsView(View { period, ..view }));
        }
        let orders = [
            (Order::Time, gettext(locale, "By time").into_owned()),
            (Order::Plays, gettext(locale, "By plays").into_owned()),
        ];
        if view.tab != Tab::History
            && let Some(order) = choice(ui, &palette, &orders, view.order)
        {
            app.actions
                .push(Action::SetStatsView(View { order, ..view }));
        }
    };
    if ui.available_width() < 890.0 {
        title(ui);
        ui.horizontal_wrapped(|ui| choices(app, ui));
        return;
    }
    ui.horizontal(|ui| {
        title(ui);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| choices(app, ui));
    });
}

/// A button that shows the current choice and opens the others.
fn choice<T: PartialEq + Copy>(
    ui: &mut Ui,
    palette: &Palette,
    options: &[(T, String)],
    current: T,
) -> Option<T> {
    let label = options
        .iter()
        .find(|(value, _)| *value == current)
        .map_or("", |(_, label)| label);
    let button = theme::soft_button(ui, palette, Some(Icon::ChevronDown), label, false);
    let mut chosen = None;
    fastframe_ui::Menu::new()
        .min_width(180.0)
        .show(&button, |menu| {
            for (value, label) in options {
                let mark = (*value == current).then_some(Icon::Check);
                if widgets::menu_item(menu, palette, mark, label) {
                    chosen = Some(*value);
                }
            }
        });
    chosen
}

fn period_name(locale: Locale, period: Period) -> String {
    match period {
        Period::Today => gettext(locale, "Today"),
        Period::Week => gettext(locale, "This week"),
        Period::Month => gettext(locale, "This month"),
        Period::PreviousMonth => gettext(locale, "Last month"),
        Period::FourWeeks => gettext(locale, "Last 4 weeks"),
        Period::SixMonths => gettext(locale, "Last 6 months"),
        Period::Year => gettext(locale, "This year"),
        Period::All => gettext(locale, "All time"),
    }
    .into_owned()
}

fn overview(app: &mut App, ui: &mut Ui, view: View, report: &Report) {
    let palette = app.palette;
    let locale = app.locale;
    tiles(ui, &palette, locale, report);
    ui.add_space(20.0);
    heading(app, ui, view, &gettext(locale, "Top songs"), Tab::Songs);
    ranking(app, ui, view, &report.songs, FIRST);
    ui.add_space(20.0);
    heading(app, ui, view, &gettext(locale, "Top artists"), Tab::Artists);
    shelf(app, ui, view, &report.artists, "stats-artists");
    heading(app, ui, view, &gettext(locale, "Top albums"), Tab::Albums);
    shelf(app, ui, view, &report.albums, "stats-albums");
    if !report.genres.is_empty() {
        heading(app, ui, view, &gettext(locale, "Top genres"), Tab::Genres);
        genres(app, ui, view, report, FIRST);
        ui.add_space(20.0);
    }
    theme::section_title(ui, &palette, &gettext(locale, "When you listen"));
    ui.add_space(8.0);
    when(ui, &palette, locale, report);
    if report.estimated {
        ui.add_space(16.0);
        theme::paragraph(
            ui,
            &gettext(
                locale,
                "Spotify does not say how long songs were played on other devices, so they count at their full length.",
            ),
            palette.secondary,
        );
    }
}

/// A section's title, which opens the part of the page that has all of it.
fn heading(app: &mut App, ui: &mut Ui, view: View, title: &str, tab: Tab) {
    let palette = app.palette;
    ui.horizontal(|ui| {
        let mut open = theme::link(ui, title, theme::bold(23.0), palette.text).clicked();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let all = gettext(app.locale, "Show all");
            open |= theme::link(ui, all, theme::semibold(14.0), palette.subtext()).clicked();
        });
        if open {
            app.actions.push(Action::SetStatsView(View { tab, ..view }));
        }
    });
    ui.add_space(4.0);
}

fn tiles(ui: &mut Ui, palette: &Palette, locale: Locale, report: &Report) {
    const GAP: f32 = 12.0;
    let days = report.days.max(1) as u64;
    let count = |count: usize| format_count(count as u64);
    let tiles = [
        (
            gettext(locale, "Time listened"),
            format_total_ms(locale, report.ms),
        ),
        (
            gettext(locale, "On a day with music"),
            format_total_ms(locale, report.ms / days),
        ),
        (gettext(locale, "Plays"), count(report.plays as usize)),
        (
            gettext(locale, "Different songs"),
            count(report.songs.len()),
        ),
        (
            gettext(locale, "Different artists"),
            count(report.artists.len()),
        ),
        (gettext(locale, "Days with music"), count(report.days)),
    ];
    let width = ui.available_width();
    let columns: usize = if width >= 560.0 { 3 } else { 2 };
    let rows = tiles.len().div_ceil(columns);
    let size = vec2((width + GAP) / columns as f32 - GAP, 92.0);
    let whole = vec2(width, rows as f32 * (size.y + GAP) - GAP);
    let (area, _) = ui.allocate_exact_size(whole, Sense::hover());
    for (index, (label, value)) in tiles.iter().enumerate() {
        let corner = vec2(
            (index % columns) as f32 * (size.x + GAP),
            (index / columns) as f32 * (size.y + GAP),
        );
        let tile = Rect::from_min_size(area.min + corner, size);
        ui.painter()
            .rect_filled(tile, CornerRadius::same(theme::RADIUS), palette.surface);
        let inner = tile.shrink(16.0);
        let line = |y: f32, text: &str, font, color| {
            let galley = widgets::ellipsized(ui, text, font, color, inner.width(), 1);
            let at = pos2(inner.left(), y - galley.size().y / 2.0);
            ui.painter().galley(at, galley, color);
        };
        line(
            inner.top() + 8.0,
            label,
            theme::regular(13.0),
            palette.secondary,
        );
        let largest = if size.x < 250.0 { 20.0 } else { 28.0 };
        line(
            inner.bottom() - 15.0,
            value,
            theme::bold(largest),
            palette.text,
        );
        ui.interact(
            tile,
            ui.scope_id().with(("stats-tile", index)),
            Sense::hover(),
        )
        .widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{label}: {value}"))
        });
    }
}

/// What a row or card is: a song, an artist or an album.
fn is_artist(row: &Row) -> bool {
    row.uri.starts_with("spotify:artist:")
}

/// What to paint for a row: an artist's portrait once known, or a cover.
fn picture(app: &App, row: &Row) -> Option<String> {
    let portrait = is_artist(row)
        .then(|| uri_id(&row.uri).and_then(|id| app.known_artists.portraits.get(id)))
        .flatten();
    portrait.or(row.image.as_ref()).cloned()
}

fn plays(locale: Locale, count: u32) -> String {
    // Translators: How many times a song was played. Keep {count}.
    ngettext(locale, "{count} play", "{count} plays", count)
        .replace("{count}", &format_count(u64::from(count)))
}

/// The page of an artist or album, or of a song's album.
fn target(app: &App, row: &Row) -> Option<Page> {
    let id = uri_id(&row.uri)?.to_owned();
    if row.uri.starts_with("spotify:artist:") {
        Some(Page::Artist(id))
    } else if row.uri.starts_with("spotify:album:") {
        Some(Page::Album(id))
    } else {
        let album = app.log.song(&row.uri)?.album_id.clone();
        album.map(Page::Album)
    }
}

/// Plays a row: a song and those after it, or a whole artist or album.
fn play(app: &mut App, rows: &[Row], index: usize) {
    let uri = &rows[index].uri;
    if uri.is_empty() {
        return;
    }
    if uri.starts_with("spotify:artist:") || uri.starts_with("spotify:album:") {
        app.actions.push(Action::PlayContext {
            uri: uri.clone(),
            offset_uri: None,
            offset_index: None,
        });
        return;
    }
    let songs = rows[index..].iter().take(PLAYED);
    app.actions.push(Action::PlayUris {
        uris: songs.map(|row| row.uri.clone()).collect(),
        index: 0,
    });
}

fn context_menu(app: &mut App, ui: &Ui, response: &egui::Response, row: &Row, salt: &str) {
    if row.uri.is_empty() {
        return;
    }
    let id = ui.make_persistent_id((salt, &row.uri));
    fastframe_ui::Menu::new()
        .id(id)
        .show_context(response, |ui| {
            if let Some(song) = app.log.song(&row.uri) {
                let item = PlayableItem::Track(song.to_track(&row.uri));
                widgets::item_menu(ui, app, &item, None, None);
            } else {
                widgets::context_menu_items(ui, app, &row.uri, &row.title, None);
            }
        });
}

fn shelf(app: &mut App, ui: &mut Ui, view: View, rows: &[Row], id: &str) {
    let locale = app.locale;
    crate::autoscroll::show(
        ui,
        id,
        egui::ScrollArea::horizontal(),
        egui::Vec2b::new(true, false),
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (index, row) in rows.iter().take(12).enumerate() {
                    let score = match view.order {
                        Order::Time => format_total_ms(locale, row.ms),
                        Order::Plays => plays(locale, row.plays),
                    };
                    let context = app.playing_context_uri();
                    let playing = !row.uri.is_empty()
                        && context.as_deref() == Some(row.uri.as_str())
                        && app.believed_playing();
                    let cover = widgets::CardCover {
                        circular: is_artist(row) || id == "stats-artists",
                        playable: !row.uri.is_empty(),
                        playing,
                    };
                    let image = picture(app, row);
                    let card = widgets::card(ui, app, image.as_deref(), &row.title, &score, cover);
                    if card.play {
                        if playing {
                            app.actions.push(Action::TogglePlay);
                        } else {
                            play(app, rows, index);
                        }
                    } else if card.clicked
                        && let Some(page) = target(app, row)
                    {
                        app.actions.push(Action::Open(page));
                    }
                    context_menu(app, ui, &card.response, row, id);
                }
            });
        },
    );
    ui.add_space(12.0);
}

/// Where the numbers at the right end of a row begin, and its text ends.
struct Columns {
    time: f32,
    plays: f32,
    text: f32,
}

impl Columns {
    fn of(rect: Rect) -> Self {
        let time = rect.right() - 12.0;
        let wide = rect.width() >= 560.0;
        let plays = if wide { time - 130.0 } else { time };
        let text = if wide { plays - 120.0 } else { time - 120.0 };
        Self { time, plays, text }
    }
}

fn ranking(app: &mut App, ui: &mut Ui, view: View, rows: &[Row], limit: usize) {
    let count = rows.len().min(limit);
    ui.spacing_mut().item_spacing.y = 0.0;
    widgets::virtual_rows(ui, count, ROW, |ui, index| {
        let row = &rows[index];
        let numbers = match view.order {
            Order::Time => (
                format_total_ms(app.locale, row.ms),
                plays(app.locale, row.plays),
            ),
            Order::Plays => (
                plays(app.locale, row.plays),
                format_total_ms(app.locale, row.ms),
            ),
        };
        if item(app, ui, row, Some(index + 1), numbers) {
            play(app, rows, index);
        }
    });
    ui.spacing_mut().item_spacing.y = 6.0;
}

/// One row, with its place in the ranking when it has one. True when it is
/// to be played.
fn item(
    app: &mut App,
    ui: &mut Ui,
    row: &Row,
    number: Option<usize>,
    (first, second): (String, String),
) -> bool {
    let palette = app.palette;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    response.widget_info(|| {
        let name = [&row.title, &row.subtitle, &first, &second]
            .into_iter()
            .filter(|part| !part.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
    });
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let hovered = response.hovered() || response.has_focus();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), palette.surface);
    }
    let playable = !row.uri.is_empty();
    let mut left = rect.left() + 12.0;
    if let Some(number) = number {
        let gutter = Rect::from_min_size(pos2(left, rect.top()), vec2(28.0, ROW));
        if hovered && playable {
            theme::paint_icon(ui, Icon::PlayFilled, gutter, 14.0, palette.text);
        } else {
            ui.painter().text(
                gutter.center(),
                egui::Align2::CENTER_CENTER,
                number,
                theme::regular(15.0),
                palette.secondary,
            );
        }
        left = gutter.right() + 12.0;
    }
    let cover = Rect::from_center_size(
        pos2(left + COVER / 2.0, rect.center().y),
        Vec2::splat(COVER),
    );
    let circular = is_artist(row);
    let image = picture(app, row);
    widgets::paint_cover(
        ui,
        &palette,
        image.as_deref(),
        cover,
        if circular { COVER / 2.0 } else { 4.0 },
        if circular { Icon::User } else { Icon::Music },
        Some(app.backend.art()),
    );
    let columns = Columns::of(rect);
    let left = cover.right() + 12.0;
    let now = app.now_playing();
    let title = if playable && now.is_some_and(|now| now.uri == row.uri) {
        palette.accent
    } else {
        palette.text
    };
    let width = (columns.text - left).max(24.0);
    let line = |y: f32, text: &str, font, color: Color32| {
        let galley = widgets::ellipsized(ui, text, font, color, width, 1);
        let at = pos2(left, y - galley.size().y / 2.0);
        ui.painter().galley(at, galley, color);
    };
    let middle = rect.center().y;
    if row.subtitle.is_empty() {
        line(middle, &row.title, theme::medium(15.0), title);
    } else {
        line(middle - 10.0, &row.title, theme::medium(15.0), title);
        line(
            middle + 10.0,
            &row.subtitle,
            theme::regular(13.0),
            palette.subtext(),
        );
    }
    let number = |right: f32, text: &str, color| {
        ui.painter().text(
            pos2(right, middle),
            egui::Align2::RIGHT_CENTER,
            text,
            theme::regular(14.0),
            color,
        );
    };
    number(columns.time, &first, palette.text);
    if columns.plays < columns.time {
        number(columns.plays, &second, palette.secondary);
    }
    theme::focus_ring(ui, &response);
    context_menu(app, ui, &response, row, "stats-row");
    if !response.clicked() {
        return playable && response.double_clicked();
    }
    // The number and the cover play; the rest opens the page.
    let pressed = response.interact_pointer_pos();
    if playable && pressed.is_some_and(|at| at.x < left) {
        return true;
    }
    if let Some(page) = target(app, row) {
        app.actions.push(Action::Open(page));
    }
    false
}

/// Genres as bars, each as long as its share of the longest.
fn genres(app: &mut App, ui: &mut Ui, view: View, report: &Report, limit: usize) {
    const HEIGHT: f32 = 44.0;
    let palette = app.palette;
    let locale = app.locale;
    let rows = &report.genres;
    let most = rows.first().map_or(1, |row| row.score(view.order)).max(1);
    let all = match view.order {
        Order::Time => report.ms,
        Order::Plays => u64::from(report.plays),
    }
    .max(1);
    ui.spacing_mut().item_spacing.y = 0.0;
    widgets::virtual_rows(ui, rows.len().min(limit), HEIGHT, |ui, index| {
        let row = &rows[index];
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
        let score = row.score(view.order);
        let share = format!("{}%", (score * 100 + all / 2) / all);
        let exact = format!(
            "{} · {}",
            format_total_ms(locale, row.ms),
            plays(locale, row.plays)
        );
        response.widget_info(|| {
            let words = format!("{}, {share}, {exact}", row.title);
            egui::WidgetInfo::labeled(egui::Role::Label, true, words)
        });
        let painter = ui.painter();
        let text = |at, align, words: &str, font, color| {
            painter.text(at, align, words, font, color);
        };
        let top = rect.top() + 14.0;
        text(
            pos2(rect.left(), top),
            egui::Align2::LEFT_CENTER,
            &row.title,
            theme::medium(14.0),
            palette.text,
        );
        text(
            pos2(rect.right(), top),
            egui::Align2::RIGHT_CENTER,
            &share,
            theme::regular(13.0),
            palette.secondary,
        );
        let long = (width * score as f32 / most as f32).max(6.0);
        let color = if response.hovered() {
            palette.accent_hover
        } else {
            palette.accent
        };
        let bar = Rect::from_min_size(rect.min + vec2(0.0, 28.0), vec2(long, 6.0));
        painter.rect_filled(bar, CornerRadius::same(3), color);
        response.on_hover_text_at_pointer(exact);
    });
    ui.spacing_mut().item_spacing.y = 6.0;
}

/// Where the genres come from, and whether more are on their way.
fn genre_note(app: &App, ui: &mut Ui, report: &Report) {
    let palette = app.palette;
    let locale = app.locale;
    ui.add_space(12.0);
    if app.known_artists.searching {
        ui.horizontal(|ui| {
            theme::spinner(ui, 16.0, palette.secondary);
            theme::subtle(ui, &palette, &gettext(locale, "Looking up genres…"));
        });
        ui.add_space(4.0);
    } else if !report.unsorted.is_empty() {
        theme::subtle(
            ui,
            &palette,
            &gettext(locale, "Some genres couldn't be looked up"),
        );
        ui.add_space(4.0);
    }
    theme::paragraph(
        ui,
        &gettext(
            locale,
            "Genres come from Apple's music catalogue, by the artist's name.",
        ),
        palette.secondary,
    );
}

/// When the listening was done: by the hour, and by the day of the week.
fn when(ui: &mut Ui, palette: &Palette, locale: Locale, report: &Report) {
    const GAP: f32 = 24.0;
    const HEIGHT: f32 = 168.0;
    let hours: Vec<Bar> = report
        .hours
        .iter()
        .enumerate()
        .map(|(hour, ms)| Bar {
            label: (hour % 6 == 0).then(|| format!("{hour}:00")),
            name: format!("{hour}:00–{}:00", (hour + 1) % 24),
            ms: *ms,
        })
        .collect();
    let names = [
        pgettext(locale, "weekday", "Mon"),
        pgettext(locale, "weekday", "Tue"),
        pgettext(locale, "weekday", "Wed"),
        pgettext(locale, "weekday", "Thu"),
        pgettext(locale, "weekday", "Fri"),
        pgettext(locale, "weekday", "Sat"),
        pgettext(locale, "weekday", "Sun"),
    ];
    let days: Vec<Bar> = report
        .weekdays
        .iter()
        .zip(names)
        .map(|(ms, name)| Bar {
            label: Some(name.to_string()),
            name: name.to_string(),
            ms: *ms,
        })
        .collect();
    let width = ui.available_width();
    if width < 620.0 {
        histogram(ui, palette, locale, &hours, vec2(width, HEIGHT));
        ui.add_space(12.0);
        histogram(ui, palette, locale, &days, vec2(width, HEIGHT));
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        let wide = ((width - GAP) * 0.64).floor();
        histogram(ui, palette, locale, &hours, vec2(wide, HEIGHT));
        let rest = width - GAP - wide;
        histogram(ui, palette, locale, &days, vec2(rest, HEIGHT));
    });
}

struct Bar {
    /// What stands under the bar, if anything.
    label: Option<String>,
    /// What the bar stands for, said when it is pointed at.
    name: String,
    ms: u64,
}

fn histogram(ui: &mut Ui, palette: &Palette, locale: Locale, bars: &[Bar], size: Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(theme::RADIUS), palette.surface);
    let plot = Rect::from_min_max(rect.min + vec2(16.0, 16.0), rect.max - vec2(16.0, 34.0));
    let most = bars.iter().map(|bar| bar.ms).max().unwrap_or(0).max(1);
    let slot = plot.width() / bars.len() as f32;
    let thick = (slot - 2.0).clamp(2.0, 24.0);
    for (index, bar) in bars.iter().enumerate() {
        let left = plot.left() + index as f32 * slot;
        // The whole column answers, not only the part that is filled.
        let column = Rect::from_min_max(pos2(left, rect.top()), pos2(left + slot, rect.bottom()));
        let id = ui.scope_id().with(("stats-bar", bars.len(), index));
        let response = ui.interact(column, id, Sense::hover());
        let words = format!("{} · {}", bar.name, format_total_ms(locale, bar.ms));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, words.clone()));
        let high = if bar.ms == 0 {
            2.0
        } else {
            (plot.height() * bar.ms as f32 / most as f32).max(4.0)
        };
        let filled = Rect::from_min_max(
            pos2(column.center().x - thick / 2.0, plot.bottom() - high),
            pos2(column.center().x + thick / 2.0, plot.bottom()),
        );
        let color = if bar.ms == 0 {
            palette.outline
        } else if response.hovered() {
            palette.secondary
        } else {
            palette.accent
        };
        let round = (thick / 2.0).min(4.0) as u8;
        let corners = CornerRadius {
            nw: round,
            ne: round,
            sw: 0,
            se: 0,
        };
        ui.painter().rect_filled(filled, corners, color);
        if let Some(label) = &bar.label {
            // An hour's label starts at its bar; a day's is centred on it.
            let (x, align) = if bars.len() > 7 {
                (filled.left(), egui::Align2::LEFT_CENTER)
            } else {
                (filled.center().x, egui::Align2::CENTER_CENTER)
            };
            ui.painter().text(
                pos2(x, rect.bottom() - 18.0),
                align,
                label,
                theme::regular(12.0),
                palette.secondary,
            );
        }
        response.on_hover_text_at_pointer(words);
    }
}

fn history(app: &mut App, ui: &mut Ui, report: &Report) {
    let locale = app.locale;
    let now = jiff::Timestamp::now();
    ui.spacing_mut().item_spacing.y = 0.0;
    widgets::virtual_rows(ui, report.history.len(), ROW, |ui, index| {
        let listen = &report.history[index];
        let Some(song) = app.log.song(&listen.uri) else {
            return;
        };
        let row = Row {
            uri: listen.uri.to_string(),
            title: song.name.clone(),
            subtitle: song.artist_names(),
            image: song.image.clone(),
            ..Row::default()
        };
        let time = if counts(listen, song) {
            format_total_ms(locale, heard(listen, song))
        } else {
            gettext(locale, "Skipped").into_owned()
        };
        let when = jiff::Timestamp::from_second(listen.at).unwrap_or_default();
        let when = format_relative_date(locale, &when.to_string(), now);
        if item(app, ui, &row, None, (when, time)) {
            play(app, std::slice::from_ref(&row), 0);
        }
    });
    ui.spacing_mut().item_spacing.y = 6.0;
}
