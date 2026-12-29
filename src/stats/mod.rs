//! What was listened to and for how long, kept for the statistics page.
//!
//! [`crate::history`] keeps the last few hundred plays for the Recent tab.
//! This log keeps every one, with the time actually heard, in a file for each
//! month. Plays on other devices come from Spotify's list of recent plays,
//! which does not say how long they lasted.

pub mod archive;
pub mod artists;
pub mod report;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::api::models::{Album, ArtistRef, Image, PlayHistory, Track, pick_image};
use crate::util::uri_id;

/// Heard for less than this, a song was only passed on the way to another.
const LEAST_MS: u32 = 3_000;
/// Spotify dates a play at one of its ends, give or take this much.
const SLACK_SECS: i64 = 60;

/// What the log remembers of a song, so the page needs no other source.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Song {
    pub name: String,
    pub artists: Vec<Credit>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub album: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    pub duration_ms: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Credit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
}

impl From<&Track> for Song {
    fn from(track: &Track) -> Self {
        let album = track.album.as_ref();
        Self {
            name: track.name.clone(),
            artists: track
                .artists
                .iter()
                .filter(|artist| !artist.name.is_empty())
                .map(|artist| Credit {
                    id: artist.id.clone().filter(|id| !id.is_empty()),
                    name: artist.name.clone(),
                })
                .collect(),
            album: album.map(|album| album.name.clone()).unwrap_or_default(),
            album_id: album
                .map(|album| album.id.clone())
                .filter(|id| !id.is_empty()),
            image: album.and_then(|album| pick_image(&album.images, 300).map(str::to_owned)),
            duration_ms: track.duration_ms,
        }
    }
}

impl Song {
    pub fn artist_names(&self) -> String {
        crate::api::models::join_names(self.artists.iter().map(|artist| artist.name.as_str()))
    }

    /// The song as the rest of the app knows one, for its menu and for play.
    pub fn to_track(&self, uri: &str) -> Track {
        Track {
            id: uri_id(uri).map(str::to_owned),
            uri: uri.to_owned(),
            name: self.name.clone(),
            duration_ms: self.duration_ms,
            artists: self
                .artists
                .iter()
                .map(|artist| ArtistRef {
                    id: artist.id.clone(),
                    name: artist.name.clone(),
                    uri: artist.id.as_ref().map(|id| format!("spotify:artist:{id}")),
                })
                .collect(),
            album: Some(Album {
                id: self.album_id.clone().unwrap_or_default(),
                name: self.album.clone(),
                images: self
                    .image
                    .iter()
                    .map(|url| Image {
                        url: url.clone(),
                        width: None,
                        height: None,
                    })
                    .collect(),
                ..Album::default()
            }),
            ..Track::default()
        }
    }
}

/// One song heard once.
#[derive(Clone, Debug, PartialEq)]
pub struct Listen {
    /// When it began, or when Spotify dates it, in seconds since the epoch.
    pub at: i64,
    pub uri: Arc<str>,
    /// How much of it was heard; unknown for another device's.
    pub heard_ms: Option<u32>,
}

/// One month of listening, as its file holds it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Month {
    songs: BTreeMap<String, Song>,
    listens: Vec<(i64, String, Option<u32>)>,
}

/// What the folder of months held.
#[derive(Debug, Default)]
pub struct Loaded {
    months: Vec<Month>,
    /// No listening was ever kept here.
    first: bool,
}

/// Every play this computer knows of.
#[derive(Clone, Default)]
pub struct Log {
    folder: PathBuf,
    /// The folder has been read. Until then nothing is written over it.
    loaded: bool,
    songs: HashMap<Arc<str>, Song>,
    /// Oldest first.
    listens: Vec<Listen>,
    changed: BTreeSet<String>,
    revision: u64,
}

impl Log {
    /// A log kept in `folder`. Call [`read`] on it away from the UI thread
    /// and hand [`Self::receive`] the answer.
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            ..Self::default()
        }
    }

    pub fn listens(&self) -> &[Listen] {
        &self.listens
    }

    pub fn song(&self, uri: &str) -> Option<&Song> {
        self.songs.get(uri)
    }

    /// Changes whenever the page would show something else.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Takes what [`read`] found. `history` is what the Recent tab had kept
    /// before there was a log.
    pub fn receive(&mut self, found: Loaded, history: &[PlayHistory]) {
        if self.loaded {
            return;
        }
        let waiting = std::mem::take(&mut self.listens);
        for month in found.months {
            for (uri, song) in month.songs {
                self.songs.entry(uri.into()).or_insert(song);
            }
            for (at, uri, heard_ms) in month.listens {
                if let Some((uri, _)) = self.songs.get_key_value(uri.as_str()) {
                    let uri = Arc::clone(uri);
                    self.listens.push(Listen { at, uri, heard_ms });
                }
            }
        }
        self.listens.sort_by_key(|listen| listen.at);
        self.loaded = true;
        self.revision += 1;
        for listen in waiting {
            if let Some(song) = self.song(&listen.uri).cloned() {
                self.take(&listen.uri, song, listen.at, listen.heard_ms);
            }
        }
        if found.first {
            self.import(history);
        }
    }

    /// Notes that `song` was heard here for `heard_ms`, from `at` on.
    pub fn add(&mut self, uri: &str, song: Song, at: i64, heard_ms: u32) {
        if heard_ms >= LEAST_MS {
            self.take(uri, song, at, Some(heard_ms));
        }
    }

    /// Adds plays Spotify reports that are not here yet.
    pub fn import(&mut self, plays: &[PlayHistory]) {
        for play in plays {
            let date = play.played_at.as_deref();
            let Some(at) = date.and_then(|at| at.parse::<jiff::Timestamp>().ok()) else {
                continue;
            };
            let song = Song::from(&play.track);
            self.take(&play.track.uri, song, at.as_second(), None);
        }
    }

    /// Adds one play, unless it is known. One heard here takes the place of
    /// the reports of it, which do not say how long it lasted.
    fn take(&mut self, uri: &str, song: Song, at: i64, heard_ms: Option<u32>) {
        if uri.is_empty() || song.name.is_empty() {
            return;
        }
        let length = song.duration_ms;
        let near = self.near(at);
        if let Some(heard) = heard_ms {
            let mut index = near.end;
            while index > near.start {
                index -= 1;
                let held = &self.listens[index];
                if held.heard_ms.is_none()
                    && *held.uri == *uri
                    && same_play(at, length.max(heard), held.at)
                {
                    let report = self.listens.remove(index);
                    self.changed.insert(month_of(report.at));
                }
            }
        } else if self.listens[near].iter().any(|held| {
            *held.uri == *uri
                && match held.heard_ms {
                    Some(heard) => same_play(held.at, length.max(heard), at),
                    // The same report again, however it was rounded.
                    None => (held.at - at).abs() <= 2,
                }
        }) {
            return;
        }
        let uri = self.remember(uri, song);
        self.changed.insert(month_of(at));
        self.revision += 1;
        let place = self.listens.partition_point(|held| held.at <= at);
        self.listens.insert(place, Listen { at, uri, heard_ms });
    }

    /// Hands the changed months to `files`, once the folder has been read.
    pub fn save(&mut self, files: &fastframe_file::Writer) {
        if !self.loaded {
            return;
        }
        for name in std::mem::take(&mut self.changed) {
            match serde_json::to_vec(&self.month(&name)) {
                // What someone listened to is theirs alone to read.
                Ok(month) => files.write(
                    &self.folder.join(format!("{name}.json")),
                    month,
                    fastframe_file::Access::Private,
                ),
                Err(error) => log::warn!("could not encode the listening log: {error}"),
            }
        }
    }

    /// Empties the log and its files.
    pub fn clear(&mut self, files: &fastframe_file::Writer) {
        for listen in std::mem::take(&mut self.listens) {
            self.changed.insert(month_of(listen.at));
        }
        self.songs.clear();
        self.revision += 1;
        self.save(files);
    }

    fn month(&self, name: &str) -> Month {
        let mut month = Month::default();
        // The log is sorted by date. A full export can contain hundreds of
        // months, so avoid scanning every past play on each write.
        let first = self
            .listens
            .partition_point(|l| month_of(l.at).as_str() < name);
        let last = self
            .listens
            .partition_point(|l| month_of(l.at).as_str() <= name);
        for listen in &self.listens[first..last] {
            let uri = listen.uri.to_string();
            if let Some(song) = self.songs.get(&listen.uri) {
                month
                    .songs
                    .entry(uri.clone())
                    .or_insert_with(|| song.clone());
            }
            month.listens.push((listen.at, uri, listen.heard_ms));
        }
        month
    }

    /// The listens a play at `at` could be the same as.
    fn near(&self, at: i64) -> std::ops::Range<usize> {
        /// The longest song a report is matched over.
        const REACH: i64 = 3 * 60 * 60;
        self.listens
            .partition_point(|listen| listen.at < at - REACH)
            ..self
                .listens
                .partition_point(|listen| listen.at <= at + REACH)
    }

    fn remember(&mut self, uri: &str, song: Song) -> Arc<str> {
        if let Some((held, known)) = self.songs.get_key_value(uri) {
            let held = Arc::clone(held);
            // A song only just started may still be without its cover.
            if song.image.is_some() || known.image.is_none() {
                self.songs.insert(Arc::clone(&held), song);
            }
            return held;
        }
        let uri: Arc<str> = uri.into();
        self.songs.insert(Arc::clone(&uri), song);
        uri
    }
}

/// Whether a play that began here at `at` and lasted `ms` is the one Spotify
/// dates `report`.
fn same_play(at: i64, ms: u32, report: i64) -> bool {
    let length = i64::from(ms / 1000);
    (-SLACK_SECS..=length + SLACK_SECS).contains(&(report - at))
}

/// The file a moment's listening goes to. Universal time, so that travelling
/// does not split a month.
fn month_of(at: i64) -> String {
    jiff::Timestamp::from_second(at)
        .unwrap_or_default()
        .strftime("%Y-%m")
        .to_string()
}

/// Reads every month in `folder`. A file that cannot be read is set aside, so
/// that the month's next song does not write over it.
pub fn read(folder: &Path) -> Loaded {
    let first = !folder.exists();
    let mut months = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|kind| kind != "json") {
            continue;
        }
        let read = std::fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|text| {
                serde_json::from_str::<Month>(&text).map_err(|error| error.to_string())
            });
        match read {
            Ok(month) => months.push(month),
            Err(error) => {
                log::warn!("a month of the listening log is unreadable: {error}");
                let _ = std::fs::rename(&path, path.with_extension("json.unreadable"));
            }
        }
    }
    Loaded { months, first }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn song(name: &str, artist: &str, album: &str, seconds: u32) -> Song {
        Song {
            name: name.into(),
            artists: vec![Credit {
                id: Some(artist.to_lowercase()),
                name: artist.into(),
            }],
            album: album.into(),
            album_id: Some(album.to_lowercase()),
            image: None,
            duration_ms: seconds * 1000,
        }
    }

    fn reported(name: &str, at: i64, seconds: u32) -> PlayHistory {
        let uri = format!("spotify:track:{name}");
        PlayHistory {
            track: song(name, "Artist", "Album", seconds).to_track(&uri),
            played_at: Some(jiff::Timestamp::from_second(at).unwrap().to_string()),
            context: None,
        }
    }

    fn opened() -> Log {
        let mut log = Log::default();
        log.receive(Loaded::default(), &[]);
        log
    }

    const NOON: i64 = 1_766_664_000;

    #[test]
    fn a_play_spotify_reports_too_is_one_play_in_either_order() {
        let play = |log: &mut Log| {
            let song = song("a", "Artist", "Album", 200);
            log.add("spotify:track:a", song, NOON, 150_000);
        };
        let report = [reported("a", NOON + 200, 200)];
        let mut first = opened();
        play(&mut first);
        first.import(&report);
        let mut second = opened();
        second.import(&report);
        assert_eq!(second.listens()[0].heard_ms, None);
        play(&mut second);
        for log in [&first, &second] {
            assert_eq!(log.listens().len(), 1);
            assert_eq!(log.listens()[0].heard_ms, Some(150_000), "the exact one");
        }
    }

    #[test]
    fn reports_are_taken_once_and_kept_in_order() {
        let mut log = opened();
        let reports = [
            reported("b", NOON + 900, 200),
            reported("a", NOON, 200),
            reported("a", NOON + 400, 200),
        ];
        log.import(&reports);
        let revision = log.revision();
        log.import(&reports);
        assert_eq!(log.revision(), revision, "nothing new");
        let times: Vec<i64> = log.listens().iter().map(|listen| listen.at).collect();
        assert_eq!(times, [NOON, NOON + 400, NOON + 900]);
        // A play without a date or a name cannot be counted.
        let mut undated = reported("c", NOON, 200);
        undated.played_at = None;
        log.import(&[undated]);
        assert_eq!(log.listens().len(), 3);
    }

    #[test]
    fn a_song_only_passed_over_is_not_a_listen() {
        let mut log = opened();
        let song = || song("a", "Artist", "Album", 200);
        log.add("spotify:track:a", song(), NOON, LEAST_MS - 1);
        assert!(log.listens().is_empty());
        log.add("spotify:track:a", song(), NOON, LEAST_MS);
        assert_eq!(log.listens().len(), 1);
    }

    #[test]
    fn months_come_back_whole_and_a_broken_one_is_set_aside() {
        let root = std::env::temp_dir().join(format!("spotifast-stats-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("listening");
        assert!(read(&folder).first, "nothing was ever kept");

        let files = fastframe_file::Writer::new();
        let mut log = Log::new(folder.clone());
        // Heard before the folder was read: neither lost nor written yet.
        log.add(
            "spotify:track:a",
            song("a", "Artist", "Album", 200),
            NOON,
            90_000,
        );
        log.save(&files);
        assert!(!folder.exists());
        log.receive(read(&folder), &[reported("old", NOON - 9_000, 100)]);
        let year = 365 * 24 * 60 * 60;
        let earlier = song("b", "Other", "Second", 100);
        log.add("spotify:track:b", earlier, NOON - year, 50_000);
        log.save(&files);
        files.flush(fastframe_file::FLUSH_TIMEOUT);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2, "two months");

        let mut again = Log::new(folder.clone());
        let found = read(&folder);
        assert!(!found.first);
        again.receive(found, &[reported("no", NOON, 100)]);
        assert_eq!(again.listens(), log.listens());
        assert_eq!(again.listens().len(), 3, "the old history came along once");
        assert_eq!(
            again.song("spotify:track:b"),
            Some(&song("b", "Other", "Second", 100))
        );

        let broken = folder.join("2020-01.json");
        std::fs::write(&broken, "{").unwrap();
        assert_eq!(read(&folder).months.len(), 2);
        assert!(!broken.exists() && folder.join("2020-01.json.unreadable").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A song on repeat elsewhere is one listen here and a report each time.
    #[test]
    fn every_report_of_a_long_listen_belongs_to_it() {
        let mut log = opened();
        let reports = [200, 400, 600].map(|end| reported("a", NOON + end, 200));
        log.import(&reports[..2]);
        assert_eq!(log.listens().len(), 2);
        let song = song("a", "Artist", "Album", 200);
        log.add("spotify:track:a", song, NOON, 600_000);
        log.import(&reports);
        assert_eq!(log.listens().len(), 1);
        assert_eq!(log.listens()[0].heard_ms, Some(600_000));
    }

    #[test]
    fn a_song_keeps_its_cover_and_clearing_leaves_nothing() {
        let root = std::env::temp_dir().join(format!("spotifast-clear-{}", std::process::id()));
        let files = fastframe_file::Writer::new();
        let mut log = Log::new(root.clone());
        log.receive(Loaded::default(), &[]);
        let bare = song("a", "Artist", "Album", 200);
        let whole = Song {
            image: Some("cover".into()),
            ..bare.clone()
        };
        log.add("spotify:track:a", whole.clone(), NOON, 90_000);
        log.add("spotify:track:a", bare, NOON + 300, 5_000);
        assert_eq!(log.song("spotify:track:a"), Some(&whole));
        log.save(&files);
        log.clear(&files);
        assert!(log.listens().is_empty());
        files.flush(fastframe_file::FLUSH_TIMEOUT);
        assert_eq!(read(&root).months, [Month::default()]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
