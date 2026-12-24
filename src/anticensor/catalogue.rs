//! Which songs have an uncensored recording.
//!
//! The rules are the AntiCensor extension's: a pair somebody checked by hand
//! first, then the one recording with the same title, artist and version.
//! Two that fit equally well are none.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use serde::Deserialize;

use super::Wanted;
use crate::downloads::matching::fold;

const HOST: &str = "raw.githubusercontent.com";
/// How the checked pairs mark a song that must be left alone.
const LEAVE_ALONE: &str = "Не совпадает";

const VERSIONS: &[(&str, &[&str])] = &[
    ("remix", &["remix", "rmx"]),
    ("live", &["live"]),
    ("acoustic", &["acoustic", "unplugged"]),
    ("instrumental", &["instrumental"]),
    ("karaoke", &["karaoke"]),
    ("cover", &["cover"]),
    ("radio edit", &["radio edit"]),
    ("remaster", &["remaster", "remastered"]),
    ("sped up", &["sped up", "speed up"]),
    ("slowed", &["slowed"]),
    ("extended", &["extended"]),
    ("demo", &["demo"]),
    ("edit", &["edit"]),
];

#[derive(Deserialize)]
struct Row {
    id: String,
    #[serde(rename = "t")]
    title: String,
    #[serde(rename = "a")]
    artists: Vec<String>,
    #[serde(rename = "v", default)]
    versions: Vec<String>,
    url: String,
}

#[derive(Deserialize)]
struct Match {
    spotify_id: String,
    yandex_id: String,
    #[serde(default)]
    status: String,
}

#[derive(Default)]
pub struct Catalogue {
    rows: Vec<Row>,
    by_id: HashMap<String, usize>,
    by_title: HashMap<String, Vec<usize>>,
    /// By the title as it sounds, for one written in the other alphabet.
    by_sound: HashMap<String, Vec<usize>>,
    /// The checked pairs; `None` for a song to leave alone.
    checked: HashMap<String, Option<String>>,
}

/// Whether `url` is a file on the host the lists use, over HTTPS.
pub fn allowed(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some(HOST)
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

impl Catalogue {
    /// Reads the list of recordings and the pairs checked by hand. A row
    /// that cannot be read is left out; a file that cannot is an error.
    pub fn parse(songs: &[u8], matches: &[u8]) -> Result<Self> {
        fn rows<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<Vec<T>> {
            let rows: Vec<serde_json::Value> = serde_json::from_slice(bytes)?;
            Ok(rows
                .into_iter()
                .filter_map(|row| serde_json::from_value(row).ok())
                .collect())
        }
        let mut made = Self::default();
        for mut row in rows::<Row>(songs).context("the list of recordings")? {
            row.title = normal(&row.title);
            row.artists = row.artists.iter().map(|artist| normal(artist)).collect();
            if row.title.is_empty() || !allowed(&row.url) {
                continue;
            }
            let at = made.rows.len();
            made.by_id.insert(row.id.clone(), at);
            made.by_title.entry(row.title.clone()).or_default().push(at);
            made.by_sound.entry(sound(&row.title)).or_default().push(at);
            made.rows.push(row);
        }
        for row in rows::<Match>(matches).context("the checked pairs")? {
            let to = (row.status != LEAVE_ALONE).then_some(row.yandex_id);
            made.checked.insert(row.spotify_id, to);
        }
        Ok(made)
    }

    /// Where `song`'s uncensored recording is, if exactly one fits.
    pub fn find(&self, song: &Wanted) -> Option<&str> {
        let id = song.uri.rsplit(':').next().unwrap_or_default();
        match self.checked.get(id) {
            Some(None) => return None,
            Some(Some(to)) => {
                if let Some(&at) = self.by_id.get(to) {
                    return Some(&self.rows[at].url);
                }
            }
            None => {}
        }
        let title = normal(&song.title);
        let artists: Vec<String> = song
            .artists
            .iter()
            .map(|artist| normal(artist))
            .filter(|artist| !artist.is_empty())
            .collect();
        let main = artists.first()?;
        let sounds: Vec<String> = artists.iter().map(|artist| sound(artist)).collect();
        let versions = versions(&song.title);
        let fits = |row: &&Row| {
            row.versions.len() == versions.len()
                && row.versions.iter().all(|v| versions.contains(&v.as_str()))
                && row.artists.iter().any(|artist| {
                    artists.contains(artist) || {
                        let sound = sound(artist);
                        !sound.is_empty() && sounds.contains(&sound)
                    }
                })
        };
        let among = |found: Option<&Vec<usize>>| -> Vec<&Row> {
            let rows = found.into_iter().flatten().map(|&at| &self.rows[at]);
            rows.filter(fits).collect()
        };
        let mut found = Vec::new();
        if !title.is_empty() {
            found = among(self.by_title.get(&title));
        }
        if found.is_empty() {
            let title = sound(&title);
            if !title.is_empty() {
                found = among(self.by_sound.get(&title));
            }
        }
        if found.is_empty() && song.title.contains('*') {
            let rows = self.rows.iter();
            found = rows
                .filter(|row| starred(&song.title, &row.title))
                .filter(fits)
                .collect();
        }
        if found.iter().any(|row| row.artists.first() == Some(main)) {
            found.retain(|row| row.artists.first() == Some(main));
        }
        let urls: HashSet<&str> = found.iter().map(|row| row.url.as_str()).collect();
        if urls.len() == 1 {
            urls.into_iter().next()
        } else {
            None
        }
    }
}

/// `text` as the list writes it: lower case, without accents, brackets, a
/// trailing " - edition" and punctuation.
fn normal(text: &str) -> String {
    let mut bare = String::new();
    let mut closing = None;
    for c in text.chars() {
        match (closing, c) {
            (Some(end), c) if c == end => {
                closing = None;
                bare.push(' ');
            }
            (Some(_), _) => {}
            (None, '(') if text.contains(')') => closing = Some(')'),
            (None, '[') if text.contains(']') => closing = Some(']'),
            (None, c) => bare.push(c),
        }
    }
    let bare = bare.split(" - ").next().unwrap_or_default();
    plain(bare)
}

fn plain(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if matches!(c, '\u{0300}'..='\u{036f}') {
            continue;
        }
        if c.is_alphanumeric() {
            out.push_str(fold(c).unwrap_or(c.encode_utf8(&mut [0; 4])));
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.truncate(out.trim_end().len());
    out
}

fn versions(title: &str) -> Vec<&'static str> {
    let title = format!(" {} ", plain(title));
    VERSIONS
        .iter()
        .filter(|(_, words)| {
            words
                .iter()
                .any(|word| title.contains(&format!(" {word} ")))
        })
        .map(|(version, _)| *version)
        .collect()
}

/// One spelling for a word in Cyrillic and its usual ones in Latin, so
/// "мамбл" and "mambl" are the same. `text` is [`normal`] already.
fn sound(text: &str) -> String {
    let mut latin = String::new();
    for c in text.chars() {
        let to = match c {
            'а' | 'я' => "a",
            'б' => "b",
            'в' | 'w' => "v",
            'г' | 'ґ' => "g",
            'д' => "d",
            'е' | 'э' | 'є' => "e",
            'ж' => "z",
            'з' => "z",
            'и' | 'й' | 'ы' | 'і' | 'ї' | 'y' | 'j' => "i",
            'к' | 'q' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' | 'ю' => "u",
            'ф' => "f",
            'х' => "h",
            'ц' | 'ч' => "c",
            'ш' | 'щ' => "sh",
            'ъ' | 'ь' => "",
            c if c.is_ascii_alphanumeric() => {
                latin.push(c);
                continue;
            }
            _ => "",
        };
        latin.push_str(to);
    }
    // The Latin spellings of single Cyrillic letters.
    for (pair, one) in [
        ("shch", "sh"),
        ("kh", "h"),
        ("ts", "c"),
        ("zh", "z"),
        ("ch", "c"),
        ("iu", "u"),
        ("ia", "a"),
        ("io", "e"),
        ("ph", "f"),
    ] {
        latin = latin.replace(pair, one);
    }
    let mut out = String::with_capacity(latin.len());
    for c in latin.chars() {
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

/// Whether `title`, with letters starred out, can be `whole`.
fn starred(title: &str, whole: &str) -> bool {
    let parts: Vec<String> = title
        .split('*')
        .map(normal)
        .filter(|part| !part.is_empty())
        .collect();
    // One or two letters would fit almost anything.
    if parts.iter().map(|part| part.chars().count()).sum::<usize>() < 3 {
        return false;
    }
    let mut rest = whole;
    for (index, part) in parts.iter().enumerate() {
        let Some(at) = rest.find(part.as_str()) else {
            return false;
        };
        if index == 0 && at != 0 && !title.trim_start().starts_with('*') {
            return false;
        }
        rest = &rest[at + part.len()..];
    }
    rest.is_empty() || title.trim_end().ends_with('*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(name: &str) -> String {
        format!("https://{HOST}/data/tracks/{name}")
    }

    fn catalogue(
        rows: &[(&str, &str, &[&str], &[&str])],
        pairs: &[(&str, &str, &str)],
    ) -> Catalogue {
        let rows: Vec<_> = rows
            .iter()
            .map(|(id, t, a, v)| serde_json::json!({"id": id, "t": t, "a": a, "v": v, "url": url(id)}))
            .collect();
        let pairs: Vec<_> = pairs
            .iter()
            .map(|(from, to, status)| {
                serde_json::json!({"spotify_id": from, "yandex_id": to, "status": status})
            })
            .collect();
        Catalogue::parse(
            &serde_json::to_vec(&rows).unwrap(),
            &serde_json::to_vec(&pairs).unwrap(),
        )
        .unwrap()
    }

    fn song(title: &str, artists: &[&str]) -> Wanted {
        Wanted {
            uri: "spotify:track:id".into(),
            title: title.into(),
            artists: artists.iter().map(|&artist| artist.into()).collect(),
            duration_ms: 0,
        }
    }

    #[test]
    fn a_song_is_found_by_title_and_any_of_its_artists() {
        let list = catalogue(
            &[
                ("1", "мамбл", &["gone fludd"], &[]),
                ("2", "грусть 2", &["og buda", "mayot"], &[]),
                ("3", "твои глаза", &["другои"], &[]),
            ],
            &[],
        );
        let found =
            |title: &str, artists: &[&str]| list.find(&song(title, artists)).map(str::to_owned);
        assert_eq!(found("МАМБЛ", &["GONE.Fludd"]), Some(url("1")));
        assert_eq!(found("Грусть 2 (feat. MAYOT)", &["MAYOT"]), Some(url("2")));
        assert_eq!(found("Твои глаза", &["Другой"]), Some(url("3")));
        assert_eq!(found("Мамбл", &["Кто-то другой"]), None);
        assert_eq!(found("Мамбл", &[]), None);
        assert_eq!(found("Грусть", &["OG Buda"]), None);
    }

    #[test]
    fn a_title_in_the_other_alphabet_is_the_same_song() {
        let list = catalogue(&[("1", "мамбл", &["гон флад"], &[])], &[]);
        let found = list.find(&song("Mambl", &["Gon Flad"]));
        assert_eq!(found, Some(url("1").as_str()));
    }

    #[test]
    fn another_version_is_another_song() {
        let list = catalogue(
            &[
                ("1", "song", &["artist"], &[]),
                ("2", "song", &["artist"], &["remix"]),
            ],
            &[],
        );
        let found = |title: &str| list.find(&song(title, &["Artist"])).map(str::to_owned);
        assert_eq!(found("Song"), Some(url("1")));
        assert_eq!(found("Song - Remix"), Some(url("2")));
        assert_eq!(found("Song (Live)"), None);
        assert_eq!(found("Song - Sped Up"), None);
    }

    #[test]
    fn two_recordings_that_fit_are_none_unless_one_is_the_main_artists() {
        let rows: &[(&str, &str, &[&str], &[&str])] = &[
            ("1", "song", &["artist"], &[]),
            ("2", "song", &["artist", "guest"], &[]),
            ("3", "song", &["guest", "artist"], &[]),
        ];
        let list = catalogue(rows, &[]);
        assert_eq!(list.find(&song("Song", &["Artist"])), None);
        assert_eq!(
            list.find(&song("Song", &["Guest", "Artist"])),
            Some(url("3").as_str())
        );
    }

    #[test]
    fn a_checked_pair_comes_first_and_can_forbid() {
        let rows: &[(&str, &str, &[&str], &[&str])] = &[
            ("1", "song", &["artist"], &[]),
            ("2", "other", &["someone"], &[]),
        ];
        let list = catalogue(rows, &[("id", "2", "verified_review")]);
        assert_eq!(
            list.find(&song("Song", &["Artist"])),
            Some(url("2").as_str())
        );
        let list = catalogue(rows, &[("id", "1", LEAVE_ALONE)]);
        assert_eq!(list.find(&song("Song", &["Artist"])), None);
    }

    #[test]
    fn starred_letters_match_the_whole_word() {
        let list = catalogue(&[("1", "сукин сын", &["artist"], &[])], &[]);
        let found = |title: &str| list.find(&song(title, &["Artist"])).is_some();
        assert!(found("С**ин сын"));
        assert!(found("Сукин с**"));
        assert!(!found("С**ин дом"));
        assert!(!found("*** ***"), "stars alone fit anything");
    }

    #[test]
    fn a_broken_row_or_another_host_is_left_out() {
        let songs = br#"[{"id":"1"},7,
            {"id":"2","t":"song","a":["artist"],"url":"https://example.com/2"},
            {"id":"3","t":"kept","a":["artist"],"url":"https://raw.githubusercontent.com/3"}]"#;
        let list = Catalogue::parse(songs, b"[]").unwrap();
        assert_eq!(list.rows.len(), 1);
        assert!(Catalogue::parse(b"<html>", b"[]").is_err());
    }
}
