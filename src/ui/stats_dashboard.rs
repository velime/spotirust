//! Listening Stats, built from history Spotifast already has in memory.
//! Play events carry a track length, never the number of seconds heard.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use egui::{Align2, Color32, Frame, Rect, Sense, Ui, Vec2, pos2, vec2};
use jiff::{Timestamp, ToSpan, civil::Date, tz::TimeZone};

use super::widgets;
use crate::api::models::{Image, PlayHistory};
use crate::app::App;
use crate::model::Action;
use crate::theme::{self, Icon, Palette};

#[derive(Clone, Copy, PartialEq, Eq, Default, Hash, Debug)]
enum Period {
    Today,
    Week,
    Month,
    PreviousMonth,
    FourWeeks,
    SixMonths,
    Year,
    #[default]
    All,
}

impl Period {
    const OPTIONS: [(Self, &'static str); 8] = [
        (Self::Today, "Сегодня"),
        (Self::Week, "Эта неделя"),
        (Self::Month, "Этот месяц"),
        (Self::PreviousMonth, "Прошлый месяц"),
        (Self::FourWeeks, "За 4 недели"),
        (Self::SixMonths, "За 6 месяцев"),
        (Self::Year, "Этот год"),
        (Self::All, "За всё время"),
    ];

    fn dates(self, today: Date) -> std::ops::RangeInclusive<Date> {
        let start = match self {
            Self::Today => today,
            Self::Week => {
                today.saturating_sub(i64::from(today.weekday().to_monday_zero_offset()).days())
            }
            Self::Month => today.first_of_month(),
            Self::PreviousMonth => {
                let last = today.first_of_month().saturating_sub(1.day());
                return last.first_of_month()..=last;
            }
            Self::FourWeeks => today.saturating_sub(27.days()),
            Self::SixMonths => today.saturating_sub(6.months()),
            Self::Year => today.first_of_year(),
            Self::All => Date::MIN,
        };
        start..=today
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Kind {
    #[default]
    Track,
    Artist,
    Album,
}

#[derive(Clone, Copy, Default)]
struct View {
    period: Period,
    local_only: bool,
    kind: Kind,
    by_time: bool,
    expanded: bool,
}

#[derive(Default)]
struct Entry {
    title: String,
    subtitle: String,
    uri: String,
    images: Vec<Image>,
    plays: usize,
    ms: u64,
}

impl Entry {
    fn add(&mut self, length: u32) {
        self.plays += 1;
        self.ms += u64::from(length);
    }

    fn score(&self, by_time: bool) -> u64 {
        if by_time { self.ms } else { self.plays as u64 }
    }
}

#[derive(Default)]
struct Stats {
    plays: usize,
    ms: u64,
    days: usize,
    streak: usize,
    calendar: Vec<usize>,
    hours: [usize; 24],
    weekdays: [usize; 7],
    tracks: Vec<Entry>,
    artists: Vec<Entry>,
    albums: Vec<Entry>,
    recent: Vec<(usize, String)>,
}

fn ranked(rows: HashMap<String, Entry>, by_time: bool) -> Vec<Entry> {
    let mut rows: Vec<_> = rows.into_values().collect();
    rows.sort_by(|a, b| {
        b.score(by_time)
            .cmp(&a.score(by_time))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.uri.cmp(&b.uri))
    });
    rows
}

fn summarize(history: &[PlayHistory], view: View, today: Date, zone: TimeZone) -> Stats {
    let range = view.period.dates(today);
    let mut report = Stats {
        calendar: vec![0; 182],
        ..Default::default()
    };
    let mut tracks = HashMap::new();
    let mut artists = HashMap::new();
    let mut albums = HashMap::new();
    let mut days = HashSet::new();
    let mut recent = Vec::new();
    for play in history {
        let Some(at) = play
            .played_at
            .as_deref()
            .and_then(|s| s.parse::<Timestamp>().ok())
        else {
            continue;
        };
        let local = at.to_zoned_datetime(zone.clone());
        let day = local.date();
        if !range.contains(&day) {
            continue;
        }
        let track = &play.track;
        if track.uri.is_empty() && track.name.is_empty() {
            continue;
        }
        report.plays += 1;
        report.ms += u64::from(track.duration_ms);
        report.hours[local.hour() as usize] += 1;
        report.weekdays[day.weekday().to_monday_zero_offset() as usize] += 1;
        days.insert(day);
        let back = day.until(today).ok().map_or(182, |span| span.get_days());
        if (0..182).contains(&back) {
            report.calendar[181 - back as usize] += 1;
        }
        let key = if track.uri.is_empty() {
            format!("{} · {}", track.name, track.artist_names())
        } else {
            track.uri.clone()
        };
        let item = tracks.entry(key).or_insert_with(|| Entry {
            title: track.name.clone(),
            subtitle: track.artist_names(),
            images: track
                .album
                .as_ref()
                .map(|album| album.images.clone())
                .unwrap_or_default(),
            uri: track.uri.clone(),
            ..Default::default()
        });
        item.add(track.duration_ms);
        if recent.len() < 12 {
            recent.push((
                item.uri.clone(),
                local.strftime("%d.%m · %H:%M").to_string(),
            ));
        }
        if let Some(album) = &track.album
            && !album.name.is_empty()
        {
            let key = if !album.id.is_empty() {
                format!("spotify:album:{}", album.id)
            } else if !album.uri.is_empty() {
                album.uri.clone()
            } else {
                format!("{} · {}", album.name, track.artist_names())
            };
            albums
                .entry(key.clone())
                .or_insert_with(|| Entry {
                    title: album.name.clone(),
                    subtitle: if album.artists.is_empty() {
                        track.artist_names()
                    } else {
                        crate::api::models::join_names(
                            album.artists.iter().map(|a| a.name.as_str()),
                        )
                    },
                    uri: key,
                    images: album.images.clone(),
                    ..Default::default()
                })
                .add(track.duration_ms);
        }
        let mut credited = HashSet::new();
        for artist in &track.artists {
            if artist.name.is_empty() {
                continue;
            }
            let key = artist
                .id
                .as_deref()
                .filter(|id| !id.is_empty())
                .map(|id| format!("spotify:artist:{id}"))
                .or_else(|| artist.uri.clone().filter(|uri| !uri.is_empty()))
                .unwrap_or_else(|| artist.name.clone());
            if !credited.insert(key.clone()) {
                continue;
            }
            artists
                .entry(key.clone())
                .or_insert_with(|| Entry {
                    title: artist.name.clone(),
                    uri: key,
                    ..Default::default()
                })
                .add(track.duration_ms);
        }
    }
    report.days = days.len();
    let mut end = if days.contains(&today) {
        today
    } else {
        today.saturating_sub(1.day())
    };
    while days.contains(&end) && end != Date::MIN {
        report.streak += 1;
        end = end.saturating_sub(1.day());
    }
    report.tracks = ranked(tracks, view.by_time);
    report.artists = ranked(artists, view.by_time);
    report.albums = ranked(albums, view.by_time);
    report.recent = recent
        .into_iter()
        .filter_map(|(uri, time)| {
            report
                .tracks
                .iter()
                .position(|row| row.uri == uri)
                .map(|i| (i, time))
        })
        .collect();
    report
}

// Home and the queue can contain the very same Spotify event. Keep only
// one before Spotifast matches Spotify events against local playback.
fn combined(
    local: &[PlayHistory],
    panel: &[PlayHistory],
    home: &[PlayHistory],
) -> Vec<PlayHistory> {
    let mut seen = HashSet::new();
    let reports: Vec<_> = panel
        .iter()
        .chain(home)
        .filter(|play| seen.insert((&play.track.uri, &play.played_at)))
        .cloned()
        .collect();
    crate::history::merged(local, &reports)
}

// Avoid reparsing dates and rebuilding every ranking on player repaints.
fn snapshot(app: &App, ui: &Ui, view: View) -> Arc<Stats> {
    let today = jiff::ZonedDateTime::now();
    let home = app
        .home
        .recently_played
        .get()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let local = app.plays.plays();
    let panel = &app.recents.items;
    let key = ui.make_persistent_id("listening-stats-cache");
    let revision = egui::Id::unique((
        view.period,
        view.local_only,
        view.by_time,
        today.date(),
        today.offset(),
        app.home.generation,
        app.recents_generation,
        [local, home, panel.as_slice()].map(|entries| {
            (
                entries.len(),
                entries.as_ptr() as usize,
                entries.first().and_then(|row| row.played_at.as_deref()),
            )
        }),
    ));
    if let Some((version, stats)) = ui
        .ctx()
        .data(|data| data.get_temp::<(egui::Id, Arc<Stats>)>(key))
        && version == revision
    {
        return stats;
    }
    let merged;
    let rows = if view.local_only {
        local
    } else {
        merged = combined(local, panel, home);
        &merged
    };
    let stats = Arc::new(summarize(
        rows,
        view,
        today.date(),
        today.time_zone().clone(),
    ));
    ui.ctx()
        .data_mut(|data| data.insert_temp(key, (revision, Arc::clone(&stats))));
    stats
}

fn duration(ms: u64) -> String {
    let seconds = ms / 1_000;
    match seconds {
        0 => "—".into(),
        1..60 => format!("{seconds} с"),
        60..3600 => format!("{} мин", seconds / 60),
        _ => format!("{} ч {:02} мин", seconds / 3600, seconds / 60 % 60),
    }
}

fn panel(p: &Palette) -> Frame {
    Frame::new()
        .fill(p.text.gamma_multiply(0.04))
        .corner_radius(8.0)
        .inner_margin(16)
}

fn header(ui: &mut Ui, p: &Palette, view: &mut View) {
    let width = ui.available_width();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(12.0, 8.0);
        theme::text(
            ui,
            "Listening Stats",
            theme::bold(if width > 640.0 { 28.0 } else { 20.0 }),
            p.text,
        );
        let source = if view.local_only {
            "На устройстве"
        } else {
            "Вся история"
        };
        let source_button = theme::soft_button(ui, p, Some(Icon::AudioLines), source, false);
        fastframe_ui::Menu::new().show(&source_button, |ui| {
            for (local, label) in [
                (false, "Вся загруженная история"),
                (true, "Только на этом устройстве"),
            ] {
                if widgets::menu_item(
                    ui,
                    p,
                    (view.local_only == local).then_some(Icon::Check),
                    label,
                ) {
                    view.local_only = local;
                    view.expanded = false;
                }
            }
        });
        let selected = Period::OPTIONS
            .iter()
            .find(|(value, _)| *value == view.period)
            .unwrap()
            .1;
        let period_button = theme::soft_button(ui, p, Some(Icon::ChevronDown), selected, false);
        fastframe_ui::Menu::new().show(&period_button, |ui| {
            for (period, label) in Period::OPTIONS {
                if widgets::menu_item(ui, p, (view.period == period).then_some(Icon::Check), label)
                {
                    view.period = period;
                    view.expanded = false;
                }
            }
        });
    });
    ui.add_space(6.0);
    theme::subtle(
        ui,
        p,
        "По загруженной истории · время по полной длине треков, включая пропуски",
    );
    ui.add_space(10.0);
}

fn line(ui: &Ui, rect: Rect, text: &str, font: egui::FontId, ink: Color32) {
    let text = widgets::ellipsized(ui, text, font, ink, rect.width().max(1.0), 1);
    let pos =
        crate::bidi::galley_pos(rect, &text) + vec2(0.0, (rect.height() - text.size().y) / 2.0);
    ui.painter().with_clip_rect(rect).galley(pos, text, ink);
}

fn overview(ui: &mut Ui, p: &Palette, report: &Stats) {
    let width = ui.available_width();
    let metrics = [
        ("ДЛИТЕЛЬНОСТЬ", duration(report.ms), "С учётом повторов"),
        ("ПРОСЛУШИВАНИЯ", report.plays.to_string(), "Всего запусков"),
        (
            "ИСПОЛНИТЕЛИ",
            report.artists.len().to_string(),
            "Уникальных",
        ),
        ("ТРЕКИ", report.tracks.len().to_string(), "Разных треков"),
        ("СЕРИЯ", report.streak.to_string(), "Дней подряд"),
    ];
    let columns = if width >= 820.0 {
        6
    } else if width >= 465.0 {
        3
    } else {
        2
    };
    let unit = (width + 12.0) / columns as f32;
    let height = if width > 640.0 { 118.0 } else { 104.0 };
    let rows = 6 / columns;
    let (area, _) = ui.allocate_exact_size(
        vec2(width, rows as f32 * (height + 12.0) - 12.0),
        Sense::hover(),
    );
    for (index, (label, value, detail)) in metrics.iter().enumerate() {
        let start = if index == 0 { 0 } else { index + 1 };
        let pos = area.min
            + vec2(
                (start % columns) as f32 * unit,
                (start / columns) as f32 * (height + 12.0),
            );
        let tile = Rect::from_min_size(
            pos,
            vec2(unit * if index == 0 { 2.0 } else { 1.0 } - 12.0, height),
        );
        ui.painter()
            .rect_filled(tile, 8.0, p.text.gamma_multiply(0.04));
        let bounds = tile.shrink(if tile.width() < 156.0 { 10.0 } else { 16.0 });
        let row =
            |y, h| Rect::from_center_size(pos2(bounds.center().x, y), vec2(bounds.width(), h));
        line(
            ui,
            row(bounds.top() + 7.0, 16.0),
            label,
            theme::bold(11.0),
            p.secondary,
        );
        let size = if index == 0 {
            (bounds.width() / 5.7).clamp(23.0, 44.0)
        } else {
            28.0
        };
        line(
            ui,
            row(bounds.center().y, height - 56.0),
            value,
            theme::bold(size),
            p.text,
        );
        line(
            ui,
            row(bounds.bottom() - 8.0, 18.0),
            detail,
            theme::regular(12.0),
            p.secondary,
        );
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let p = app.palette;
    let id = ui.make_persistent_id("stats-options");
    let mut view = ui
        .ctx()
        .data(|d| d.get_temp::<View>(id))
        .unwrap_or_default();
    ui.add_space(12.);
    header(ui, &p, &mut view);
    let summary = snapshot(app, ui, view);
    theme::subtle(
        ui,
        &p,
        "Время по истории оценено по полной длительности треков.",
    );
    overview(ui, &p, &summary);
    ui.add_space(18.);
    if summary.plays == 0 {
        theme::text(ui, "За этот период нет записей", theme::bold(18.), p.text);
        if theme::pill_button(ui, &p, "Обновить историю", false).clicked() {
            app.load_recents(true);
        }
    } else {
        let wide = ui.available_width() >= 780.;
        let rank_width = if wide {
            ui.available_width() * 0.68
        } else {
            ui.available_width()
        };
        let mut ranking = |ui: &mut Ui| {
            ui.set_width(rank_width);
            panel(&p).show(ui, |ui| {
                ui.set_width(rank_width - 32.);
                ui.horizontal_wrapped(|ui| {
                    for (kind, label) in [
                        (Kind::Track, "Треки"),
                        (Kind::Artist, "Исполнители"),
                        (Kind::Album, "Альбомы"),
                    ] {
                        if theme::pill_button(ui, &p, label, view.kind == kind).clicked() {
                            view.kind = kind;
                            view.expanded = false;
                        }
                    }
                    ui.add_space(8.);
                    ui.checkbox(&mut view.by_time, "По длительности");
                });
                let report = snapshot(app, ui, view);
                let rows = match view.kind {
                    Kind::Track => &report.tracks,
                    Kind::Artist => &report.artists,
                    Kind::Album => &report.albums,
                };
                let limit = if view.expanded { rows.len() } else { 10 };
                egui::ScrollArea::vertical()
                    .id_salt("stats-ranking")
                    .max_height(280.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (i, item) in rows.iter().take(limit).enumerate() {
                            let (r, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 54.),
                                Sense::click(),
                            );
                            if !ui.is_rect_visible(r) {
                                continue;
                            }
                            if resp.hovered() {
                                ui.painter().rect_filled(r, 5., p.text.gamma_multiply(0.09));
                            }
                            let point = |x, y| r.left_center() + vec2(x, y);
                            ui.painter().text(
                                point(15., 0.),
                                Align2::CENTER_CENTER,
                                (i + 1).to_string(),
                                theme::regular(14.),
                                p.secondary,
                            );
                            let image = crate::api::models::pick_image(&item.images, 80);
                            widgets::paint_cover(
                                ui,
                                &p,
                                image,
                                Rect::from_center_size(point(56., 0.), Vec2::splat(42.)),
                                4.,
                                Icon::Music,
                                Some(app.backend.art()),
                            );
                            let text_area = |y: f32| {
                                Rect::from_min_max(
                                    point(89., y - 10.),
                                    point((r.width() - 135.).max(90.), y + 10.),
                                )
                            };
                            line(
                                ui,
                                text_area(if item.subtitle.is_empty() { 0. } else { -10. }),
                                &item.title,
                                theme::bold(15.),
                                p.text,
                            );
                            line(
                                ui,
                                text_area(10.),
                                &item.subtitle,
                                theme::regular(13.),
                                p.secondary,
                            );
                            let value = if r.width() > 450. {
                                format!("{} ×     {}", item.plays, duration(item.ms))
                            } else if view.by_time {
                                duration(item.ms)
                            } else {
                                format!("{} ×", item.plays)
                            };
                            ui.painter().text(
                                point(r.width() - 8., 0.),
                                Align2::RIGHT_CENTER,
                                value,
                                theme::semibold(14.),
                                p.text,
                            );
                            if resp.clicked() && item.uri.starts_with("spotify:") {
                                app.actions.push(Action::OpenUri(item.uri.clone()));
                            }
                        }
                    });
                if rows.len() > 10
                    && theme::pill_button(
                        ui,
                        &p,
                        if view.expanded {
                            "Свернуть"
                        } else {
                            "Показать все"
                        },
                        false,
                    )
                    .clicked()
                {
                    view.expanded = !view.expanded;
                }
            });
            ui.add_space(10.);
            panel(&p).show(ui, |ui| {
                ui.set_width(rank_width - 32.);
                theme::text(ui, "Недавно слушали", theme::bold(16.), p.text);
                egui::ScrollArea::horizontal()
                    .id_salt("recent-stats")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (i, time) in &summary.recent {
                                let item = &summary.tracks[*i];
                                let (r, resp) =
                                    ui.allocate_exact_size(vec2(202., 68.), Sense::click());
                                let cover = Rect::from_center_size(
                                    r.left_center() + vec2(24., 0.),
                                    Vec2::splat(48.),
                                );
                                widgets::paint_cover(
                                    ui,
                                    &p,
                                    crate::api::models::pick_image(&item.images, 96),
                                    cover,
                                    4.,
                                    Icon::Music,
                                    Some(app.backend.art()),
                                );
                                for (n, title) in
                                    [&item.title, &item.subtitle, time].iter().enumerate()
                                {
                                    let y = r.top() + 7. + n as f32 * 18.;
                                    line(
                                        ui,
                                        Rect::from_min_max(
                                            pos2(r.left() + 56., y),
                                            pos2(r.right(), y + 18.),
                                        ),
                                        title,
                                        theme::medium(13.),
                                        if n == 0 { p.text } else { p.secondary },
                                    );
                                }
                                if resp.clicked() && item.uri.starts_with("spotify:") {
                                    app.actions.push(Action::OpenUri(item.uri.clone()));
                                }
                            }
                        })
                    });
            });
        };
        if wide {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| ranking(ui));
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    charts(ui, &p, &summary);
                });
            });
        } else {
            ranking(ui);
            charts(ui, &p, &summary);
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, view));
}
fn charts(ui: &mut Ui, p: &Palette, report: &Stats) {
    let width = ui.available_width();
    for (title, bins) in [
        ("По часам", &report.hours[..]),
        ("По дням недели", &report.weekdays[..]),
    ] {
        panel(p).show(ui, |ui| {
            ui.set_width(width - 32.);
            theme::text(ui, title, theme::bold(16.), p.text);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 114.), Sense::hover());
            let w = r.width() / bins.len() as f32;
            let peak = bins.iter().copied().max().unwrap_or(1).max(1) as f32;
            for (i, &count) in bins.iter().enumerate() {
                let center = pos2(r.left() + w * (i as f32 + 0.5), r.bottom() - 23.);
                let height = (82. * count as f32 / peak).max(2.);
                let bar =
                    Rect::from_center_size(center - vec2(0., height / 2.), vec2(w * 0.78, height));
                ui.painter().rect_filled(
                    bar,
                    2.,
                    p.text.gamma_multiply(if count == 0 { 0.12 } else { 0.36 }),
                );
                ui.interact(bar, ui.make_persistent_id((title, i)), Sense::hover())
                    .on_hover_text(format!("{count}"));
                if bins.len() == 7 || i % 6 == 0 || i == 23 {
                    let t = if bins.len() == 7 {
                        ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"][i].to_string()
                    } else {
                        format!("{i:02}")
                    };
                    ui.painter().text(
                        center + vec2(0., 13.),
                        Align2::CENTER_CENTER,
                        t,
                        theme::regular(12.),
                        p.secondary,
                    );
                }
            }
        });
        ui.add_space(10.);
    }
    panel(p).show(ui, |ui| {
        ui.set_width(width - 32.);
        theme::text(ui, "Последние 26 недель", theme::bold(16.), p.text);
        let w = ui.available_width() / 26.;
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 7. * w), Sense::hover());
        let peak = report.calendar.iter().copied().max().unwrap_or(1).max(1) as f32;
        for (i, &n) in report.calendar.iter().enumerate() {
            let rect = Rect::from_min_size(
                r.min + vec2((i / 7) as f32 * w, (i % 7) as f32 * w),
                Vec2::splat(w * 0.75),
            );
            ui.painter().rect_filled(
                rect,
                2.,
                p.text.gamma_multiply(0.08 + n as f32 / peak * 0.75),
            );
        }
        theme::subtle(ui, p, &format!("Активных дней за период · {}", report.days));
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calendar_boundaries() {
        let day = Date::constant(2024, 3, 1);
        let dates = Period::PreviousMonth.dates(day);
        assert!(dates.contains(&Date::constant(2024, 2, 29)));
        assert!(!dates.contains(&day));
        assert_eq!(
            *Period::Week.dates(day).start(),
            Date::constant(2024, 2, 26)
        );
    }
    #[test]
    fn ranks_both_metrics() {
        let rows = || {
            HashMap::from([
                (
                    "a".into(),
                    Entry {
                        plays: 2,
                        ms: 200,
                        ..Default::default()
                    },
                ),
                (
                    "b".into(),
                    Entry {
                        plays: 1,
                        ms: 400,
                        ..Default::default()
                    },
                ),
            ])
        };
        assert_eq!(ranked(rows(), true)[0].ms, 400);
        assert_eq!(ranked(rows(), false)[0].plays, 2);
    }
}
