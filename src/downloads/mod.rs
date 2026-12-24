//! Saves songs as audio files, one queue for the whole app.
//!
//! Spotify's stream is never saved: the sound comes from the matching
//! recording on YouTube ([`matching`]), and Spotify gives the names and the
//! cover. The queue below lives in the app and is only told what happened;
//! [`job`] does the work of one song on the backend's runtime, with the
//! programs [`tools`] looks after.

pub mod job;
pub mod matching;
pub mod tools;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::api::models::{Album, PlayableItem, Track, pick_image};

/// Songs worked on at once. More makes YouTube refuse sooner.
pub const AT_ONCE: usize = 2;

/// The folder made in the user's music folder unless another is chosen.
const FOLDER_NAME: &str = "Spotify Song Downloader";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    #[default]
    #[serde(rename = "mp3-320")]
    Mp3At320,
    #[serde(rename = "mp3-256")]
    Mp3At256,
    #[serde(rename = "mp3-192")]
    Mp3At192,
    #[serde(rename = "mp3-128")]
    Mp3At128,
    #[serde(rename = "m4a")]
    M4a,
}

impl Quality {
    pub const ALL: [Self; 5] = [
        Self::Mp3At320,
        Self::Mp3At256,
        Self::Mp3At192,
        Self::Mp3At128,
        Self::M4a,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp3At320 => "MP3 320",
            Self::Mp3At256 => "MP3 256",
            Self::Mp3At192 => "MP3 192",
            Self::Mp3At128 => "MP3 128",
            Self::M4a => "M4A",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::M4a => "m4a",
            _ => "mp3",
        }
    }

    /// The MP3 bitrate, or `None` for M4A, which keeps YouTube's own AAC.
    pub fn mp3_bitrate(self) -> Option<&'static str> {
        match self {
            Self::Mp3At320 => Some("320k"),
            Self::Mp3At256 => Some("256k"),
            Self::Mp3At192 => Some("192k"),
            Self::Mp3At128 => Some("128k"),
            Self::M4a => None,
        }
    }
}

/// What a file is named and tagged with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub uri: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub album_artists: Vec<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<String>,
    pub duration_ms: u32,
    pub cover: Option<String>,
}

impl Song {
    /// `None` for what has no recording to look for: a local file, or a row
    /// Spotify lists without a name. `album` fills in for an album's own
    /// songs, which come without it.
    pub fn new(track: &Track, album: Option<&Album>) -> Option<Self> {
        if track.is_local || track.name.trim().is_empty() || track.artists.is_empty() {
            return None;
        }
        let album = track.album.as_ref().or(album);
        let names = |artists: &[crate::api::models::ArtistRef]| {
            artists.iter().map(|artist| artist.name.clone()).collect()
        };
        Some(Self {
            uri: track.uri.clone(),
            title: track.name.clone(),
            artists: names(&track.artists),
            album: album.map(|album| album.name.clone()).unwrap_or_default(),
            album_artists: album.map(|album| names(&album.artists)).unwrap_or_default(),
            track_number: track.track_number,
            disc_number: track.disc_number,
            year: album
                .and_then(|album| album.release_date.as_deref())
                .and_then(|date| date.get(..4))
                .map(str::to_owned),
            duration_ms: track.duration_ms,
            cover: album
                .and_then(|album| pick_image(&album.images, 640))
                .map(str::to_owned),
        })
    }

    pub fn from_item(item: &PlayableItem) -> Option<Self> {
        match item {
            PlayableItem::Track(track) => Self::new(track, None),
            PlayableItem::Episode(_) => None,
        }
    }

    pub fn artist_line(&self) -> String {
        self.artists.join(", ")
    }

    fn file_name(&self, quality: Quality) -> String {
        let stem = safe_name(&format!("{} - {}", self.artist_line(), self.title));
        format!("{stem}.{}", quality.extension())
    }
}

/// `name` as one file or folder name that Windows, macOS and Linux all take.
pub fn safe_name(name: &str) -> String {
    /// Long enough for any real title, short enough to leave room for the
    /// folders before it: a name has 255 bytes on Linux.
    const LIMIT: usize = 180;
    let mut safe = String::new();
    for c in name.chars() {
        let c = match c {
            '/' | '\\' | '|' => '-',
            '"' => '\'',
            '<' | '>' | ':' | '?' | '*' => continue,
            c if c.is_control() => continue,
            c => c,
        };
        if safe.len() + c.len_utf8() > LIMIT {
            break;
        }
        safe.push(c);
    }
    // Windows drops these from the end, and a leading dot hides a file.
    let safe = safe
        .trim_end_matches(['.', ' '])
        .trim_start_matches(['.', ' ']);
    let device = safe.split('.').next().unwrap_or_default().trim_end();
    let reserved = ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|name| device.eq_ignore_ascii_case(name))
        || (device.len() == 4
            && device.is_ascii()
            && ["COM", "LPT"]
                .iter()
                .any(|name| device[..3].eq_ignore_ascii_case(name))
            && device.as_bytes()[3].is_ascii_digit());
    match safe {
        "" => "_".into(),
        safe if reserved => format!("_{safe}"),
        safe => safe.into(),
    }
}

/// Where songs go when the user has chosen no folder.
pub fn default_folder() -> Option<PathBuf> {
    let user = directories::UserDirs::new()?;
    let music = user
        .audio_dir()
        .map_or_else(|| user.home_dir().join("Music"), Path::to_path_buf);
    Some(music.join(FOLDER_NAME))
}

/// Why a song was not saved. The page words each in the user's language.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    Offline,
    /// YouTube would not serve it, with its own reason.
    Refused(String),
    NoMatch,
    DiskFull,
    Folder(String),
    /// A helper program is missing, damaged or stopped, with what it said.
    Tool(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Waiting,
    Searching,
    /// How much has arrived, from 0 to 1.
    Downloading(f32),
    Converting,
    Done(PathBuf),
    Failed(Failure),
    Cancelled,
}

impl Status {
    pub fn active(&self) -> bool {
        matches!(
            self,
            Self::Searching | Self::Downloading(_) | Self::Converting
        )
    }

    pub fn finished(&self) -> bool {
        matches!(self, Self::Done(_) | Self::Failed(_) | Self::Cancelled)
    }
}

/// One song's work, as the backend is asked for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub id: u64,
    pub song: Song,
    pub quality: Quality,
    /// The finished file.
    pub target: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub order: Order,
    pub status: Status,
}

/// Whether the helper programs are here.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Tools {
    #[default]
    Unchecked,
    Checking,
    Missing,
    Installing {
        received: u64,
        total: u64,
    },
    Ready,
    Failed(String),
}

/// Every song asked for since the app started, in that order.
#[derive(Default)]
pub struct Queue {
    entries: Vec<Entry>,
    next_id: u64,
    pub tools: Tools,
    /// Albums and playlists whose songs are still being read.
    pub reading: usize,
}

impl Queue {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Adds `songs`, saved in `folder`, and returns how many are new: a file
    /// already on its way there is not asked for twice.
    pub fn add(&mut self, songs: Vec<Song>, folder: &Path, quality: Quality) -> usize {
        let before = self.entries.len();
        let mut unfinished: HashSet<PathBuf> = self
            .entries
            .iter()
            .filter(|entry| !entry.status.finished())
            .map(|entry| entry.order.target.clone())
            .collect();
        for song in songs {
            let target = folder.join(song.file_name(quality));
            if unfinished.insert(target.clone()) {
                self.push(song, quality, target);
            }
        }
        self.entries.len() - before
    }

    fn push(&mut self, song: Song, quality: Quality, target: PathBuf) {
        self.next_id += 1;
        self.entries.push(Entry {
            order: Order {
                id: self.next_id,
                song,
                quality,
                target,
            },
            status: Status::Waiting,
        });
    }

    /// Marks as many waiting songs as may run now as started, and returns
    /// them for the backend.
    pub fn start(&mut self) -> Vec<Order> {
        if self.tools != Tools::Ready {
            return Vec::new();
        }
        let active = self.entries.iter().filter(|e| e.status.active()).count();
        self.entries
            .iter_mut()
            .filter(|entry| entry.status == Status::Waiting)
            .take(AT_ONCE.saturating_sub(active))
            .map(|entry| {
                entry.status = Status::Searching;
                entry.order.clone()
            })
            .collect()
    }

    /// Records news from the backend. A song cancelled meanwhile stays so.
    pub fn update(&mut self, id: u64, status: Status) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.order.id == id)
            && !entry.status.finished()
        {
            entry.status = status;
        }
    }

    /// Cancels a song. Returns whether the backend is working on it.
    pub fn cancel(&mut self, id: u64) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|e| e.order.id == id) else {
            return false;
        };
        let active = entry.status.active();
        if !entry.status.finished() {
            entry.status = Status::Cancelled;
        }
        active
    }

    /// Cancels everything unfinished and returns the songs being worked on.
    pub fn cancel_all(&mut self) -> Vec<u64> {
        let ids: Vec<u64> = self.entries.iter().map(|entry| entry.order.id).collect();
        ids.into_iter().filter(|&id| self.cancel(id)).collect()
    }

    /// Asks for a failed or cancelled song again, at the end of the queue
    /// and under a new id, so late news of the first try cannot touch it.
    pub fn retry(&mut self, id: u64) {
        let Some(at) = self.entries.iter().position(|e| {
            e.order.id == id && matches!(e.status, Status::Failed(_) | Status::Cancelled)
        }) else {
            return;
        };
        let order = self.entries.remove(at).order;
        self.push(order.song, order.quality, order.target);
    }

    pub fn clear_finished(&mut self) {
        self.entries.retain(|entry| !entry.status.finished());
    }

    pub fn unfinished(&self) -> usize {
        self.entries.iter().filter(|e| !e.status.finished()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str) -> Song {
        Song {
            uri: format!("spotify:track:{title}"),
            title: title.into(),
            artists: vec!["Artist".into()],
            ..Song::default()
        }
    }

    fn queue(count: usize) -> Queue {
        let mut queue = Queue {
            tools: Tools::Ready,
            ..Queue::default()
        };
        let songs = (0..count).map(|n| song(&format!("Song {n}"))).collect();
        assert_eq!(
            queue.add(songs, Path::new("music"), Quality::default()),
            count
        );
        queue
    }

    #[test]
    fn file_names_are_ones_windows_takes() {
        for (name, safe) in [
            ("AC/DC - T.N.T.", "AC-DC - T.N.T"),
            ("What? <Now>: \"Yes\" | No*", "What Now 'Yes' - No"),
            ("...Baby One More Time", "Baby One More Time"),
            ("con", "_con"),
            ("NUL.mp3", "_NUL.mp3"),
            ("Lpt1", "_Lpt1"),
            ("Contra", "Contra"),
            ("???", "_"),
            ("Скриптонит - Положение", "Скриптонит - Положение"),
        ] {
            assert_eq!(safe_name(name), safe);
        }
        let long = safe_name(&"я".repeat(500));
        assert!(long.len() <= 180 && long.chars().all(|c| c == 'я'));
    }

    #[test]
    fn a_file_is_named_after_its_artists_and_title() {
        let mut song = song("Song");
        song.artists.push("Guest".into());
        assert_eq!(
            song.file_name(Quality::Mp3At320),
            "Artist, Guest - Song.mp3"
        );
        assert_eq!(song.file_name(Quality::M4a), "Artist, Guest - Song.m4a");
    }

    #[test]
    fn an_albums_own_songs_take_its_details() {
        let track: Track = serde_json::from_str(
            r#"{"name":"Song","uri":"spotify:track:1","duration_ms":1000,"track_number":3,
                "artists":[{"name":"Artist"}]}"#,
        )
        .unwrap();
        let album: Album = serde_json::from_str(
            r#"{"id":"a","name":"Album","release_date":"2017-01-13","artists":[{"name":"Artist"}],
                "images":[{"url":"small","width":64},{"url":"large","width":640}]}"#,
        )
        .unwrap();
        let song = Song::new(&track, Some(&album)).unwrap();
        assert_eq!(song.album, "Album");
        assert_eq!(song.year.as_deref(), Some("2017"));
        assert_eq!(song.cover.as_deref(), Some("large"));
        assert_eq!(song.track_number, Some(3));

        let local = Track {
            is_local: true,
            ..track
        };
        assert_eq!(Song::new(&local, None), None);
    }

    #[test]
    fn two_songs_run_at_once_and_the_next_follows() {
        let mut queue = queue(4);
        let first: Vec<u64> = queue.start().iter().map(|order| order.id).collect();
        assert_eq!(first.len(), AT_ONCE);
        assert!(queue.start().is_empty(), "both places are taken");
        queue.update(first[0], Status::Failed(Failure::NoMatch));
        assert_eq!(queue.start().len(), 1, "a failure does not stop the rest");
        assert_eq!(queue.unfinished(), 3);
    }

    #[test]
    fn nothing_starts_before_the_tools_are_here() {
        let mut queue = queue(1);
        for tools in [Tools::Unchecked, Tools::Missing, Tools::Failed("x".into())] {
            queue.tools = tools;
            assert!(queue.start().is_empty());
        }
        queue.tools = Tools::Ready;
        assert_eq!(queue.start().len(), 1);
    }

    #[test]
    fn late_news_does_not_revive_a_cancelled_song() {
        let mut queue = queue(1);
        let id = queue.start()[0].id;
        assert!(queue.cancel(id), "the backend has to stop it");
        queue.update(id, Status::Downloading(0.5));
        queue.update(id, Status::Done("late.mp3".into()));
        assert_eq!(queue.entries()[0].status, Status::Cancelled);

        queue.retry(id);
        let again = queue.start()[0].id;
        assert_ne!(again, id);
        queue.update(id, Status::Failed(Failure::Offline));
        assert_eq!(queue.entries()[0].status, Status::Searching);
    }

    #[test]
    fn cancelling_everything_names_only_the_running_songs() {
        let mut queue = queue(3);
        let running: Vec<u64> = queue.start().iter().map(|order| order.id).collect();
        assert_eq!(queue.cancel_all(), running);
        assert_eq!(queue.unfinished(), 0);
        queue.clear_finished();
        assert!(queue.entries().is_empty());
    }

    #[test]
    fn a_file_on_its_way_is_not_asked_for_twice() {
        let mut queue = queue(1);
        let add = |queue: &mut Queue, folder: &str| {
            queue.add(vec![song("Song 0")], Path::new(folder), Quality::default())
        };
        assert_eq!(add(&mut queue, "music"), 0);
        assert_eq!(add(&mut queue, "elsewhere"), 1);
        queue.cancel_all();
        assert_eq!(add(&mut queue, "music"), 1, "a cancelled one may come back");
    }

    #[test]
    fn quality_is_saved_by_name() {
        for quality in Quality::ALL {
            let json = serde_json::to_string(&quality).unwrap();
            assert_eq!(serde_json::from_str::<Quality>(&json).unwrap(), quality);
        }
        assert_eq!(
            serde_json::to_string(&Quality::default()).unwrap(),
            r#""mp3-320""#
        );
    }
}
