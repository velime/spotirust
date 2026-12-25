//! Sets put together on this computer, for listeners Spotify's DJ does not
//! play for. They go by what was played and liked; the songs that are new
//! come from Spotify's radio. Nothing about the listener is sent anywhere.

use std::collections::{HashMap, HashSet};

use jiff::{Timestamp, tz::TimeZone};
use rand::Rng;
use rand::seq::SliceRandom;

use crate::api::models::Track;
use crate::stats::{Log, report::counts};

/// Songs in one set, as in Spotify's.
pub const SET: usize = 5;
/// The log counts in seconds.
const DAY: i64 = 24 * 60 * 60;
/// What was played this recently is what is listened to now.
const LATELY: i64 = 30 * DAY;
/// A liked song not played for this long is one to bring back.
const FORGOTTEN: i64 = 60 * DAY;
/// Choosing among more songs than fit keeps sets from repeating.
const CHOICE: usize = 40;

/// What a set is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Theme {
    /// Played the most of late.
    Lately,
    /// Liked, and not played for months.
    Forgotten,
    /// Played at this time of day.
    ThisHour,
    /// Spotify's radio for an artist played a lot.
    Artist { uri: String, name: String },
    /// Songs never played before, near one played a lot.
    New { uri: String, name: String },
}

impl Theme {
    /// The radio its songs come from; `None` when they are all known here.
    pub fn seed(&self) -> Option<&str> {
        match self {
            Self::Artist { uri, .. } | Self::New { uri, .. } => Some(uri),
            Self::Lately | Self::Forgotten | Self::ThisHour => None,
        }
    }
}

/// What is known of the listener.
pub struct Taste<'a> {
    pub log: &'a Log,
    pub liked: Vec<&'a Track>,
    /// Spotify's own list of the listener's songs, best first.
    pub top: Vec<&'a Track>,
    /// The URI and name of the listener's artists, best first.
    pub artists: Vec<(String, String)>,
    pub now: Timestamp,
    pub zone: TimeZone,
}

impl Taste<'_> {
    /// The songs of the log that `which` holds for, most played first.
    fn played(&self, which: impl Fn(i64) -> bool) -> Vec<Track> {
        let mut plays: HashMap<&str, (usize, i64)> = HashMap::new();
        for listen in self.log.listens().iter().filter(|listen| which(listen.at)) {
            if self
                .log
                .song(&listen.uri)
                .is_some_and(|song| counts(listen, song))
            {
                let entry = plays.entry(&listen.uri).or_default();
                *entry = (entry.0 + 1, entry.1.max(listen.at));
            }
        }
        let mut ranked: Vec<_> = plays.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        ranked
            .into_iter()
            .filter(|(uri, _)| uri.starts_with("spotify:track:"))
            .filter_map(|(uri, _)| Some(self.log.song(uri)?.to_track(uri)))
            .collect()
    }

    fn lately(&self) -> Vec<Track> {
        let since = self.now.as_second() - LATELY;
        let mut songs = self.played(|at| at >= since);
        // Before the log has filled, Spotify's list knows better.
        if songs.len() < SET {
            songs.extend(self.top.iter().map(|&track| track.clone()));
        }
        songs
    }

    fn this_hour(&self) -> Vec<Track> {
        let hour = |at: Timestamp| at.to_zoned_datetime(self.zone.clone()).hour();
        let now = hour(self.now);
        self.played(|at| {
            Timestamp::from_second(at).is_ok_and(|at| {
                let apart = (hour(at) - now).rem_euclid(24);
                matches!(apart, 0 | 1 | 23)
            })
        })
    }

    fn forgotten(&self) -> Vec<Track> {
        let since = self.now.as_second() - FORGOTTEN;
        let recent: HashSet<&str> = self
            .log
            .listens()
            .iter()
            .filter(|listen| listen.at >= since)
            .map(|listen| &*listen.uri)
            .collect();
        self.liked
            .iter()
            .filter(|track| !recent.contains(track.uri.as_str()))
            .map(|&track| track.clone())
            .collect()
    }

    fn knows(&self, uri: &str) -> bool {
        self.log.song(uri).is_some() || self.liked.iter().any(|track| track.uri == uri)
    }
}

/// The sets there can be, in the order to play them. The first one is
/// familiar, so the DJ starts at once and with something that fits.
pub fn plan(taste: &Taste<'_>, rng: &mut impl Rng) -> Vec<Theme> {
    let lately = taste.lately();
    let mut themes = Vec::new();
    if taste.forgotten().len() >= SET {
        themes.push(Theme::Forgotten);
    }
    if taste.this_hour().len() >= SET {
        themes.push(Theme::ThisHour);
    }
    let mut artists: Vec<_> = taste.artists.iter().take(10).collect();
    artists.shuffle(rng);
    themes.extend(
        artists
            .into_iter()
            .take(2)
            .map(|(uri, name)| Theme::Artist {
                uri: uri.clone(),
                name: name.clone(),
            }),
    );
    let mut near: Vec<_> = lately.iter().take(CHOICE).collect();
    near.shuffle(rng);
    themes.extend(near.into_iter().take(2).map(|track| Theme::New {
        uri: track.uri.clone(),
        name: track.name.clone(),
    }));
    themes.shuffle(rng);
    if lately.len() >= SET {
        themes.insert(0, Theme::Lately);
    }
    themes
}

/// A set for `theme`, without what was `played` already and with no artist
/// more than twice, unless the set is about them. `station` holds the radio's
/// songs for a theme that has a seed.
pub fn songs(
    theme: &Theme,
    taste: &Taste<'_>,
    station: Vec<Track>,
    played: &HashSet<String>,
    rng: &mut impl Rng,
) -> Vec<Track> {
    let mut choice = match theme {
        Theme::Lately => taste.lately(),
        Theme::Forgotten => taste.forgotten(),
        Theme::ThisHour => taste.this_hour(),
        Theme::Artist { .. } => station,
        Theme::New { .. } => station
            .into_iter()
            .filter(|track| !taste.knows(&track.uri))
            .collect(),
    };
    let mut seen = HashSet::new();
    choice.retain(|track| !played.contains(&track.uri) && seen.insert(track.uri.clone()));
    if !matches!(theme, Theme::Forgotten) {
        choice.truncate(CHOICE);
    }
    choice.shuffle(rng);
    let mut by: HashMap<String, usize> = HashMap::new();
    choice.retain(|track| {
        let artist = track.artists.first().map(|artist| artist.name.clone());
        let count = by.entry(artist.unwrap_or_default()).or_default();
        *count += 1;
        *count <= 2
    });
    choice.truncate(SET);
    choice
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::ArtistRef;
    use crate::stats::{Credit, Song};
    use rand::SeedableRng;

    fn track(name: &str, artist: &str) -> Track {
        Track {
            uri: format!("spotify:track:{name}"),
            name: name.into(),
            artists: vec![ArtistRef {
                name: artist.into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn now() -> Timestamp {
        "2026-12-25T20:00:00Z".parse().unwrap()
    }

    /// Plays of `name`, each this many hours ago.
    fn play(log: &mut Log, name: &str, hours: &[i64]) {
        for ago in hours {
            let song = Song {
                name: name.into(),
                artists: vec![Credit {
                    id: None,
                    name: name.into(),
                }],
                duration_ms: 200_000,
                ..Song::default()
            };
            let at = now().as_second() - ago * 60 * 60;
            log.add(&format!("spotify:track:{name}"), song, at, 200_000);
        }
    }

    fn taste<'a>(log: &'a Log, liked: &'a [Track]) -> Taste<'a> {
        Taste {
            log,
            liked: liked.iter().collect(),
            top: Vec::new(),
            artists: vec![("spotify:artist:a".into(), "A".into())],
            now: now(),
            zone: TimeZone::UTC,
        }
    }

    fn names(songs: &[Track]) -> Vec<&str> {
        let mut names: Vec<_> = songs.iter().map(|song| song.name.as_str()).collect();
        names.sort_unstable();
        names
    }

    fn rng() -> rand::rngs::StdRng {
        rand::rngs::StdRng::seed_from_u64(7)
    }

    #[test]
    fn each_set_holds_what_it_is_about() {
        let mut log = Log::new(std::path::PathBuf::new());
        // Five songs this week, mostly at noon, and five long ago at night.
        for name in ["a", "b", "c", "d", "e"] {
            play(&mut log, name, &[8, 32]);
        }
        for name in ["f", "g", "h", "i", "j"] {
            play(&mut log, name, &[24 * 90]);
        }
        let liked = ["a", "f", "g", "h", "i", "k"].map(|name| track(name, name));
        let taste = taste(&log, &liked);
        let none = HashSet::new();
        let set = |theme| songs(&theme, &taste, Vec::new(), &none, &mut rng());
        assert_eq!(names(&set(Theme::Lately)), ["a", "b", "c", "d", "e"]);
        assert_eq!(names(&set(Theme::ThisHour)), ["f", "g", "h", "i", "j"]);
        assert_eq!(names(&set(Theme::Forgotten)), ["f", "g", "h", "i", "k"]);
        let themes = plan(&taste, &mut rng());
        assert_eq!(themes[0], Theme::Lately);
        assert!(themes.contains(&Theme::Forgotten) && themes.contains(&Theme::ThisHour));
        assert!(themes.iter().any(|t| matches!(t, Theme::Artist { .. })));
        assert!(themes.iter().any(|t| matches!(t, Theme::New { .. })));
    }

    #[test]
    fn nothing_repeats_and_new_means_never_heard() {
        let mut log = Log::new(std::path::PathBuf::new());
        play(&mut log, "a", &[8]);
        let liked = [track("b", "b")];
        let taste = taste(&log, &liked);
        let station: Vec<Track> = ["a", "b", "c", "c", "d", "e"]
            .map(|name| track(name, name))
            .into();
        let theme = Theme::New {
            uri: "spotify:track:a".into(),
            name: "a".into(),
        };
        let played = HashSet::from(["spotify:track:e".to_owned()]);
        let set = songs(&theme, &taste, station, &played, &mut rng());
        assert_eq!(names(&set), ["c", "d"]);
    }

    #[test]
    fn one_artist_does_not_fill_a_set() {
        let log = Log::new(std::path::PathBuf::new());
        let station: Vec<Track> = (0..9).map(|n| track(&n.to_string(), "Same")).collect();
        let theme = Theme::Artist {
            uri: "spotify:artist:a".into(),
            name: "A".into(),
        };
        let set = songs(
            &theme,
            &taste(&log, &[]),
            station,
            &HashSet::new(),
            &mut rng(),
        );
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn a_stranger_gets_no_sets() {
        let log = Log::new(std::path::PathBuf::new());
        let mut nobody = taste(&log, &[]);
        nobody.artists.clear();
        assert!(plan(&nobody, &mut rng()).is_empty());
    }
}
