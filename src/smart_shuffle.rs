//! Smart Shuffle: a playlist's songs in a new order, with songs Spotify
//! suggests for it in between.
//!
//! Spotify mixes its own inside its player, and tells other players nothing
//! but that the mode is on. So the mix is made on this computer: the songs
//! come from the playlist, the suggestions from the radios Spotify has for
//! the playlist and for a few of its songs.

use std::collections::{HashSet, VecDeque};

use futures_util::future::join_all;
use librespot_core::Session;
use rand::Rng;
use rand::seq::{IndexedRandom, SliceRandom};

use crate::api::models::Track;
use crate::session_reads;

/// This many of the playlist's songs come before each suggestion.
const EVERY: usize = 3;
/// How many of the playlist's songs are asked for their radio.
const SEEDS: usize = 3;

/// A playlist to find suggestions for.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub generation: u64,
    pub context: String,
    /// The songs it holds, when they are known already.
    pub songs: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub songs: Vec<String>,
    /// None of them is in `songs`; the best come first.
    pub suggested: Vec<Track>,
}

#[derive(Clone, Debug)]
pub struct Answer {
    pub generation: u64,
    pub result: Result<Found, String>,
}

/// Whether `context` is something Smart Shuffle adds to: a playlist, or
/// Liked Songs.
pub fn fits(context: &str) -> bool {
    is_liked(context) || crate::util::uri_kind(context) == Some("playlist")
}

pub fn is_liked(context: &str) -> bool {
    context.starts_with("spotify:user:") && context.ends_with(":collection")
}

/// What the suggestions are asked of: the playlist, and some of its songs.
fn seeds(context: &str, songs: &[String], rng: &mut impl Rng) -> Vec<String> {
    let known: Vec<&String> = songs
        .iter()
        .filter(|uri| uri.starts_with("spotify:track:"))
        .collect();
    let some = known.choose_multiple(rng, SEEDS).map(|uri| (*uri).clone());
    let playlist = (!is_liked(context)).then(|| context.to_owned());
    playlist.into_iter().chain(some).collect()
}

/// One song from each radio in turn, without those the playlist holds.
fn merge(radios: Vec<Vec<Track>>, songs: &[String]) -> Vec<Track> {
    let mut seen: HashSet<String> = songs.iter().cloned().collect();
    let mut radios: Vec<VecDeque<Track>> = radios.into_iter().map(Into::into).collect();
    let mut merged = Vec::new();
    while radios.iter().any(|radio| !radio.is_empty()) {
        for radio in &mut radios {
            while let Some(track) = radio.pop_front() {
                if track.is_playable != Some(false) && seen.insert(track.uri.clone()) {
                    merged.push(track);
                    break;
                }
            }
        }
    }
    merged
}

/// Reads the playlist's songs and what Spotify suggests for them.
pub async fn find(session: &Session, ask: Ask) -> anyhow::Result<Found> {
    let songs = match ask.songs {
        Some(songs) => songs,
        None => {
            let id = ask.context.rsplit(':').next().unwrap_or_default();
            session_reads::playlist_songs(session, id).await?
        }
    };
    let stations: Vec<String> = seeds(&ask.context, &songs, &mut rand::rng())
        .iter()
        .filter_map(|seed| crate::util::station_uri(seed))
        .collect();
    let answers = join_all(
        stations
            .iter()
            .map(|station| session_reads::station(session, station)),
    );
    let mut radios = Vec::new();
    // A playlist of the listener's own may have no radio; its songs do.
    for (station, answer) in stations.iter().zip(answers.await) {
        match answer {
            Ok(tracks) => radios.push(tracks),
            Err(error) => log::info!("no suggestions from {station}: {error:#}"),
        }
    }
    let suggested = merge(radios, &songs);
    anyhow::ensure!(!suggested.is_empty(), "Spotify suggests nothing for it");
    Ok(Found { songs, suggested })
}

/// The order to play: `now` first, then the rest of `songs` shuffled, with a
/// suggestion after every third of them. `heard` songs do not come again. At
/// most `length` songs.
pub fn mix(
    found: &Found,
    now: &str,
    heard: &[String],
    length: usize,
    rng: &mut impl Rng,
) -> Vec<String> {
    let mut rest: Vec<&String> = found
        .songs
        .iter()
        .filter(|uri| *uri != now && !heard.contains(uri))
        .collect();
    rest.shuffle(rng);
    let mut suggested = found
        .suggested
        .iter()
        .map(|track| &track.uri)
        .filter(|uri| *uri != now && !heard.contains(uri));
    let last = rest.len();
    let mut mixed = vec![now.to_owned()];
    for (index, song) in rest.into_iter().enumerate() {
        mixed.push(song.clone());
        // A short playlist has one after its last song.
        if ((index + 1) % EVERY == 0 || index + 1 == last)
            && let Some(uri) = suggested.next()
        {
            mixed.push(uri.clone());
        }
    }
    mixed.truncate(length.max(1));
    mixed
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{SeedableRng, rngs::StdRng};

    fn track(name: &str) -> Track {
        Track {
            uri: format!("spotify:track:{name}"),
            ..Default::default()
        }
    }

    fn uris(names: &str) -> Vec<String> {
        names
            .chars()
            .map(|name| track(&name.to_string()).uri)
            .collect()
    }

    fn found(songs: &str, suggested: &str) -> Found {
        Found {
            songs: uris(songs),
            suggested: suggested
                .chars()
                .map(|name| track(&name.to_string()))
                .collect(),
        }
    }

    #[test]
    fn it_is_for_playlists_and_liked_songs() {
        assert!(fits("spotify:playlist:p"));
        assert!(fits("spotify:user:me:collection"));
        for other in ["spotify:album:a", "spotify:artist:a", "spotifast:dj", ""] {
            assert!(!fits(other), "{other}");
        }
    }

    #[test]
    fn a_playlist_and_a_few_of_its_songs_are_asked_for_radios() {
        let mut songs = uris("abcdefgh");
        songs.push("spotify:local:x:y:z:1".into());
        let rng = &mut StdRng::seed_from_u64(1);
        let asked = seeds("spotify:playlist:p", &songs, rng);
        assert_eq!(asked[0], "spotify:playlist:p");
        assert_eq!(asked.len(), 1 + SEEDS);
        assert!(asked[1..].iter().all(|uri| uris("abcdefgh").contains(uri)));
        // Liked Songs has no radio of its own.
        let asked = seeds("spotify:user:me:collection", &uris("a"), rng);
        assert_eq!(asked, uris("a"));
    }

    #[test]
    fn radios_take_turns_and_leave_out_what_is_known() {
        let mut gone = track("g");
        gone.is_playable = Some(false);
        let radios = vec![
            vec![track("a"), track("x"), track("y")],
            vec![gone, track("x"), track("z")],
            vec![],
        ];
        let merged: Vec<String> = merge(radios, &uris("ab"))
            .into_iter()
            .map(|track| track.uri)
            .collect();
        assert_eq!(merged, uris("xzy"));
    }

    /// Every song of the playlist plays once, the playing one first, and one
    /// suggestion follows every three of the rest.
    #[test]
    fn a_suggestion_follows_every_third_song() {
        let found = found("abcdefgh", "123456");
        let mixed = mix(
            &found,
            "spotify:track:c",
            &uris("a"),
            500,
            &mut StdRng::seed_from_u64(7),
        );
        assert_eq!(mixed[0], "spotify:track:c");
        let of_playlist = |uri: &String| found.songs.contains(uri);
        let kinds: Vec<bool> = mixed.iter().map(of_playlist).collect();
        assert_eq!(
            kinds,
            [true, true, true, true, false, true, true, true, false]
        );
        let mut played: Vec<String> = mixed
            .iter()
            .filter(|uri| of_playlist(uri))
            .cloned()
            .collect();
        played.sort();
        assert_eq!(played, uris("bcdefgh"), "the one heard stays away");
        assert_eq!([&mixed[4], &mixed[8]], [&uris("1")[0], &uris("2")[0]]);
    }

    #[test]
    fn a_short_playlist_still_gets_a_suggestion_and_a_long_one_is_cut() {
        let rng = &mut StdRng::seed_from_u64(3);
        let mixed = mix(&found("ab", "12"), "spotify:track:a", &[], 500, rng);
        assert_eq!(mixed, uris("ab1"));
        let mixed = mix(&found("abcdefgh", "12"), "spotify:track:a", &[], 4, rng);
        assert_eq!(mixed.len(), 4);
        // A song from elsewhere goes on into the mix.
        let mixed = mix(&found("a", "1"), "spotify:track:q", &[], 500, rng);
        assert_eq!(mixed, uris("qa1"));
    }
}
