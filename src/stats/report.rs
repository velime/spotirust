//! What a period of listening adds up to.

use std::collections::{HashMap, HashSet};

use jiff::{Timestamp, ToSpan, civil::Date, tz::TimeZone};

use super::{Listen, Log, Song};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Period {
    Today,
    Week,
    Month,
    PreviousMonth,
    #[default]
    FourWeeks,
    SixMonths,
    Year,
    All,
}

impl Period {
    pub const ALL: [Self; 8] = [
        Self::Today,
        Self::Week,
        Self::Month,
        Self::PreviousMonth,
        Self::FourWeeks,
        Self::SixMonths,
        Self::Year,
        Self::All,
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

/// What a ranking goes by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Order {
    #[default]
    Time,
    Plays,
}

/// A part of the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    #[default]
    Overview,
    Songs,
    Artists,
    Albums,
    Genres,
    History,
}

/// What the page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct View {
    pub period: Period,
    pub order: Order,
    pub tab: Tab,
}

/// A place in a ranking.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    /// The song's, artist's or album's URI. Empty for a genre, or for
    /// something Spotify has no page for.
    pub uri: String,
    pub title: String,
    pub subtitle: String,
    pub image: Option<String>,
    pub plays: u32,
    pub ms: u64,
}

impl Row {
    pub fn score(&self, order: Order) -> u64 {
        match order {
            Order::Time => self.ms,
            Order::Plays => u64::from(self.plays),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub ms: u64,
    /// Some of the time is a song's whole length, as a play on another
    /// device comes without the time it was heard.
    pub estimated: bool,
    pub plays: u32,
    pub days: usize,
    /// Milliseconds heard, by the hour a play began and by weekday from
    /// Monday.
    pub hours: [u64; 24],
    pub weekdays: [u64; 7],
    pub songs: Vec<Row>,
    pub artists: Vec<Row>,
    pub albums: Vec<Row>,
    pub genres: Vec<Row>,
    /// Artists whose genre is not known, the most heard first, by id and name.
    pub unsorted: Vec<(String, String)>,
    /// The latest plays, newest first.
    pub history: Vec<Listen>,
}

/// How many artists, from the most heard, are worth a search for their genre.
const SORTED: usize = 200;

/// How long a play lasted: what was heard, or the whole song when unknown.
pub fn heard(listen: &Listen, song: &Song) -> u64 {
    u64::from(listen.heard_ms.unwrap_or(song.duration_ms))
}

/// Whether enough of the song was heard for it to be a play, not a skip.
pub fn counts(listen: &Listen, song: &Song) -> bool {
    // Spotify exports actual play time but not the track's duration.
    let least = if song.duration_ms == 0 {
        30_000
    } else {
        crate::history::counts_after(song.duration_ms).as_millis() as u64
    };
    listen
        .heard_ms
        .is_none_or(|heard| u64::from(heard) >= least)
}

pub fn report(
    log: &Log,
    genres: &HashMap<String, Vec<String>>,
    period: Period,
    order: Order,
    today: Date,
    zone: &TimeZone,
) -> Report {
    let dates = period.dates(today);
    let mut report = Report::default();
    let mut days = HashSet::new();
    let mut songs: HashMap<String, Row> = HashMap::new();
    let mut artists: HashMap<String, Row> = HashMap::new();
    let mut albums: HashMap<String, Row> = HashMap::new();
    let mut by_genre: HashMap<String, Row> = HashMap::new();
    // Extended history gives names without artist IDs. Use the same row
    // as known Spotify tracks only if the name identifies a single artist.
    let mut ids = HashMap::<&str, Option<&str>>::new();
    for artist in log.songs.values().flat_map(|song| &song.artists) {
        if let Some(id) = artist.id.as_deref() {
            ids.entry(&artist.name)
                .and_modify(|held| {
                    if *held != Some(id) {
                        *held = None;
                    }
                })
                .or_insert(Some(id));
        }
    }
    for listen in log.listens().iter().rev() {
        let Some(song) = log.song(&listen.uri) else {
            continue;
        };
        let Ok(at) = Timestamp::from_second(listen.at) else {
            continue;
        };
        let local = at.to_zoned_datetime(zone.clone());
        let day = local.date();
        if !dates.contains(&day) {
            continue;
        }
        let ms = heard(listen, song);
        let plays = u32::from(counts(listen, song));
        report.ms += ms;
        report.estimated |= listen.heard_ms.is_none();
        report.plays += plays;
        report.hours[local.hour() as usize] += ms;
        report.weekdays[day.weekday().to_monday_zero_offset() as usize] += ms;
        days.insert(day);
        // The UI virtualizes these rows, including older imported plays.
        report.history.push(listen.clone());
        let add = |rows: &mut HashMap<String, Row>, key: String, row: &dyn Fn() -> Row| {
            let row = rows.entry(key).or_insert_with(row);
            row.plays += plays;
            row.ms += ms;
        };
        add(&mut songs, listen.uri.to_string(), &|| Row {
            uri: listen.uri.to_string(),
            title: song.name.clone(),
            subtitle: song.artist_names(),
            image: song.image.clone(),
            ..Row::default()
        });
        if !song.album.is_empty() {
            let uri = song.album_id.as_ref();
            let uri = uri.map(|id| format!("spotify:album:{id}"));
            let first = song.artists.first();
            let artist = first.map(|artist| artist.name.clone()).unwrap_or_default();
            // Without an id, two artists' albums of one name are two.
            let key = uri
                .clone()
                .unwrap_or_else(|| format!("{}\n{artist}", song.album));
            add(&mut albums, key, &|| Row {
                uri: uri.clone().unwrap_or_default(),
                title: song.album.clone(),
                subtitle: artist.clone(),
                image: song.image.clone(),
                ..Row::default()
            });
        }
        let mut credited = HashSet::new();
        let mut kinds: Vec<&String> = Vec::new();
        for artist in &song.artists {
            let id = artist
                .id
                .as_deref()
                .or_else(|| ids.get(artist.name.as_str()).copied().flatten());
            let uri = id.map(|id| format!("spotify:artist:{id}"));
            let key = uri.clone().unwrap_or_else(|| artist.name.clone());
            if !credited.insert(key.clone()) {
                continue;
            }
            add(&mut artists, key, &|| Row {
                uri: uri.clone().unwrap_or_default(),
                title: artist.name.clone(),
                image: song.image.clone(),
                ..Row::default()
            });
            let known = id.and_then(|id| genres.get(id));
            for genre in known.into_iter().flatten() {
                if !kinds.contains(&genre) {
                    kinds.push(genre);
                }
            }
        }
        for genre in kinds {
            add(&mut by_genre, genre.clone(), &|| Row {
                title: genre.clone(),
                ..Row::default()
            });
        }
    }
    report.days = days.len();
    report.songs = ranked(songs, order);
    report.artists = ranked(artists, order);
    report.albums = ranked(albums, order);
    report.genres = ranked(by_genre, order);
    report.unsorted = report
        .artists
        .iter()
        .take(SORTED)
        .filter_map(|row| Some((crate::util::uri_id(&row.uri)?, &row.title)))
        .filter(|(id, _)| !genres.contains_key(*id))
        .map(|(id, name)| (id.to_owned(), name.clone()))
        .collect();
    report
}

/// The most heard first. Something only ever skipped has no place.
fn ranked(rows: HashMap<String, Row>, order: Order) -> Vec<Row> {
    let mut rows: Vec<Row> = rows.into_values().filter(|row| row.plays > 0).collect();
    rows.sort_by(|a, b| {
        b.score(order)
            .cmp(&a.score(order))
            .then_with(|| (b.plays, b.ms).cmp(&(a.plays, a.ms)))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.uri.cmp(&b.uri))
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::super::tests::song;
    use super::*;

    /// Friday, 25 December 2026.
    fn today() -> Date {
        jiff::civil::date(2026, 12, 25)
    }

    fn at(day: Date, hour: i8) -> i64 {
        let time = day
            .at(hour, 0, 0, 0)
            .to_zoned_datetime(TimeZone::UTC)
            .unwrap();
        time.timestamp().as_second()
    }

    fn made(log: &Log, period: Period, order: Order) -> Report {
        let genres = HashMap::from([
            ("ann".to_string(), vec!["Pop".to_string(), "Rock".into()]),
            ("bob".to_string(), vec!["Rock".to_string()]),
            ("none".to_string(), vec![]),
        ]);
        report(log, &genres, period, order, today(), &TimeZone::UTC)
    }

    #[test]
    fn all_time_history_keeps_every_play_and_matches_unambiguous_names() {
        let mut log = Log::default();
        let mut exported = song("Exported", "Ann", "One", 0);
        exported.artists[0].id = None;
        for i in 0..250 {
            log.add(
                "spotify:track:l",
                exported.clone(),
                at(today(), 9) + 60 * i,
                45_000,
            );
        }
        log.add(
            "spotify:track:k",
            song("Known", "Ann", "Two", 60),
            at(today(), 18),
            60_000,
        );
        let full = made(&log, Period::All, Order::Time);
        assert_eq!(full.history.len(), 251);
        assert_eq!(full.artists.len(), 1);
        assert_eq!(full.artists[0].plays, 251);
        assert_eq!(full.artists[0].uri, "spotify:artist:ann");
        let mut other = song("Other", "Ann", "Three", 60);
        other.artists[0].id = Some("different".into());
        log.add("spotify:track:o", other, at(today(), 19), 60_000);
        assert_eq!(made(&log, Period::All, Order::Time).artists.len(), 3);
    }

    #[test]
    fn the_time_is_what_was_heard_and_a_skip_is_no_play() {
        let mut log = Log::default();
        let long = || song("Long", "Ann", "One", 600);
        let day = today();
        log.add("spotify:track:l", long(), at(day, 9), 480_000);
        log.add("spotify:track:l", long(), at(day, 10), 10_000);
        let short = song("Short", "Bob", "Two", 100);
        for hour in [11, 12, 13] {
            log.add("spotify:track:s", short.clone(), at(day, hour), 100_000);
        }
        let skipped = song("Skipped", "Cid", "Three", 200);
        log.add("spotify:track:x", skipped, at(day, 14), 5_000);

        let by_time = made(&log, Period::Today, Order::Time);
        assert_eq!(by_time.ms, 480_000 + 10_000 + 300_000 + 5_000);
        assert!(!by_time.estimated);
        assert_eq!((by_time.plays, by_time.days), (4, 1));
        assert_eq!(by_time.hours[10], 10_000);
        let titles = |rows: &[Row]| rows.iter().map(|row| row.title.clone()).collect::<Vec<_>>();
        assert_eq!(titles(&by_time.songs), ["Long", "Short"]);
        assert_eq!(by_time.songs[0].ms, 490_000);
        assert_eq!(by_time.songs[0].plays, 1);
        let by_plays = made(&log, Period::Today, Order::Plays);
        assert_eq!(titles(&by_plays.songs), ["Short", "Long"]);
        assert_eq!(titles(&by_plays.artists), ["Bob", "Ann"]);
        assert_eq!(titles(&by_plays.albums), ["Two", "One"]);
        assert_eq!(by_plays.history.len(), 6, "skips are in the history");
        assert_eq!(by_plays.history[0].at, at(day, 14), "newest first");
    }

    #[test]
    fn genres_add_up_from_the_artists_and_the_unknown_are_named() {
        let mut log = Log::default();
        let mut both = song("Both", "Ann", "One", 100);
        both.artists.push(super::super::Credit {
            id: Some("bob".into()),
            name: "Bob".into(),
        });
        log.add("spotify:track:1", both, at(today(), 9), 100_000);
        let other = song("Other", "Cid", "Two", 100);
        log.add("spotify:track:2", other, at(today(), 9), 60_000);
        let known = song("Known", "None", "Three", 100);
        log.add("spotify:track:3", known, at(today(), 9), 60_000);
        let made = made(&log, Period::Today, Order::Time);
        let genres: Vec<_> = made
            .genres
            .iter()
            .map(|row| (row.title.as_str(), row.plays, row.ms))
            .collect();
        // Two artists of one genre on a song are one play of it.
        assert_eq!(genres, [("Pop", 1, 100_000), ("Rock", 1, 100_000)]);
        assert_eq!(made.unsorted, [("cid".to_string(), "Cid".to_string())]);
    }

    #[test]
    fn a_play_elsewhere_is_counted_at_its_length() {
        let mut log = Log::default();
        let stamp = |day: Date| Some(Timestamp::from_second(at(day, 9)).unwrap().to_string());
        let play = crate::api::models::PlayHistory {
            track: song("Phone", "Ann", "One", 180).to_track("spotify:track:p"),
            played_at: stamp(today()),
            context: None,
        };
        log.import(&[play]);
        let made = made(&log, Period::Today, Order::Time);
        assert_eq!((made.ms, made.plays, made.estimated), (180_000, 1, true));
    }

    #[test]
    fn periods_begin_and_end_where_they_say() {
        let day = |year, month, day| jiff::civil::date(year, month, day);
        for (period, first, last) in [
            (Period::Today, day(2026, 12, 25), today()),
            (Period::Week, day(2026, 12, 21), today()),
            (Period::Month, day(2026, 12, 1), today()),
            (Period::PreviousMonth, day(2026, 11, 1), day(2026, 11, 30)),
            (Period::FourWeeks, day(2026, 11, 28), today()),
            (Period::SixMonths, day(2026, 6, 25), today()),
            (Period::Year, day(2026, 1, 1), today()),
        ] {
            assert_eq!(period.dates(today()), first..=last, "{period:?}");
        }
        let mut log = Log::default();
        let old = song("Old", "Ann", "One", 100);
        log.add("spotify:track:o", old, at(day(2019, 5, 5), 9), 100_000);
        assert_eq!(made(&log, Period::Year, Order::Time).plays, 0);
        assert_eq!(made(&log, Period::All, Order::Time).plays, 1);
    }
}
