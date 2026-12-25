//! The DJ: short sets of songs with somebody talking between them.
//!
//! Spotify's own DJ comes first ([`session`]): its songs and what it says
//! are read over the playback session, and its voice ([`voice`]) is heard
//! between the songs. Where the account or the country has no DJ, sets are
//! put together on this computer from what was played and liked ([`own`]).

pub mod own;
pub mod session;
pub mod voice;

use std::collections::BTreeMap;

use crate::api::models::Track;

pub use voice::Booth;

/// What playback calls the DJ's songs. Not a Spotify address: they play as a
/// plain list.
pub const CONTEXT: &str = "spotifast:dj";

/// When a line is spoken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Cue {
    /// Before its song, when the songs before it were heard out.
    Intro,
    /// Before its song, when the listener asked for something else.
    Jump,
    /// After its song.
    Outro,
}

impl Cue {
    const ALL: [(Self, &'static str); 3] = [
        (Self::Intro, "intro"),
        (Self::Jump, "jump"),
        (Self::Outro, "outro"),
    ];
}

/// One thing the DJ says, before it is spoken.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub ssml: String,
    pub voice: String,
    pub provider: String,
    pub language: String,
    /// LUFS and dBTP, as Spotify measured the finished line.
    pub loudness: Option<(f64, f64)>,
}

impl Line {
    /// The words alone, for reading along.
    pub fn words(&self) -> String {
        let mut words = String::with_capacity(self.ssml.len());
        let mut inside = false;
        for letter in self.ssml.chars() {
            match letter {
                '<' => {
                    inside = true;
                    words.push(' ');
                }
                '>' => inside = false,
                _ if !inside => words.push(letter),
                _ => {}
            }
        }
        for (code, letter) in [
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&quot;", "\""),
            ("&apos;", "'"),
            ("&#39;", "'"),
            ("&amp;", "&"),
        ] {
            words = words.replace(code, letter);
        }
        let mut words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        // Markup around a word leaves a space before what follows it.
        for mark in [".", ",", "!", "?", ":", ";"] {
            words = words.replace(&format!(" {mark}"), mark);
        }
        words
    }
}

/// A song in a set and what is said around it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pick {
    pub track: Track,
    pub lines: BTreeMap<Cue, Line>,
}

impl Pick {
    pub fn plain(track: Track) -> Self {
        Self {
            track,
            lines: BTreeMap::new(),
        }
    }

    /// Whether the DJ turns to something else with this song.
    pub fn opens_a_set(&self) -> bool {
        self.lines.contains_key(&Cue::Intro) || self.lines.contains_key(&Cue::Jump)
    }

    /// The line before the song, for how it was reached.
    pub fn opening(&self, jumped: bool) -> Option<(Cue, &Line)> {
        let order = if jumped {
            [Cue::Jump, Cue::Intro]
        } else {
            [Cue::Intro, Cue::Jump]
        };
        order
            .into_iter()
            .find_map(|cue| Some((cue, self.lines.get(&cue)?)))
    }
}

/// Songs from Spotify's DJ, and the address of those after them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub picks: Vec<Pick>,
    pub next: Option<String>,
}

/// Something the DJ needs from the playback session.
#[derive(Clone, Debug)]
pub struct Ask {
    pub generation: u64,
    pub what: What,
}

#[derive(Clone, Debug)]
pub enum What {
    /// A new set from Spotify's DJ, in `language` where it speaks it.
    Open { language: String },
    /// The songs at the address the last page gave.
    More { url: String, language: String },
    /// Spotify's radio for `seed`, for a set put together here.
    Station { seed: String },
    /// Has `line` spoken, ready for the song at `uri`.
    Speak { uri: String, cue: Cue, line: Line },
}

#[derive(Clone, Debug)]
pub struct Answer {
    pub generation: u64,
    pub what: Answered,
}

#[derive(Clone, Debug)]
pub enum Answered {
    Page(Result<Page, String>),
    Station(Result<Vec<Track>, String>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_reads_without_its_markup() {
        let line = Line {
            ssml: "<speak xml:lang=\"en-US\">Up next, <emphasis>Björk</emphasis>.<break \
                   time=\"200ms\"/> Rock &amp; roll &lt;3</speak>"
                .into(),
            ..Line::default()
        };
        assert_eq!(line.words(), "Up next, Björk. Rock & roll <3");
        assert_eq!(Line::default().words(), "");
    }

    #[test]
    fn a_jump_has_words_of_its_own() {
        let mut pick = Pick::default();
        assert!(pick.opening(true).is_none() && !pick.opens_a_set());
        pick.lines.insert(Cue::Outro, Line::default());
        assert!(pick.opening(false).is_none() && !pick.opens_a_set());
        pick.lines.insert(Cue::Intro, Line::default());
        assert_eq!(pick.opening(true).unwrap().0, Cue::Intro);
        pick.lines.insert(Cue::Jump, Line::default());
        assert_eq!(pick.opening(true).unwrap().0, Cue::Jump);
        assert_eq!(pick.opening(false).unwrap().0, Cue::Intro);
        assert!(pick.opens_a_set());
    }
}
