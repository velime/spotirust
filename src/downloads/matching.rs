//! Chooses which YouTube result is the recording a Spotify song names.
//!
//! A result that is probably another recording is refused rather than ranked
//! low: saving nothing is better than saving the wrong song under the right
//! name.

use super::Song;

/// How far a result's length may be from the song's.
const LENGTH_TOLERANCE_SECONDS: f64 = 5.0;

/// One YouTube search result.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub seconds: Option<f64>,
    pub views: u64,
}

/// Words that name another version of a song, each with its spellings. A
/// result carrying one the song does not is refused, and so is one missing
/// a version the song asks for.
const VERSIONS: &[&[&str]] = &[
    &["live", "лайв", "концерт", "concert"],
    &["remix", "rmx", "ремикс"],
    &["cover", "кавер"],
    &["karaoke", "караоке"],
    &["instrumental", "минус", "минусовка", "инструментал"],
    &["acoustic", "unplugged", "акустика"],
    &["sped up", "speed up", "nightcore"],
    &["slowed"],
    &["8d"],
    &["bass boosted", "bassboosted"],
    &["mashup", "мэшап"],
    &["demo", "демо"],
    &["extended"],
    &["reaction", "реакция"],
    &["tutorial", "lesson", "урок"],
];

/// The results that are this song, best first.
pub fn choose<'a>(song: &Song, results: &'a [Candidate]) -> Vec<&'a Candidate> {
    let mut accepted: Vec<(i64, &Candidate)> = results
        .iter()
        .filter_map(|result| score(song, result).map(|score| (score, result)))
        .collect();
    accepted.sort_by(|(a, left), (b, right)| b.cmp(a).then(right.views.cmp(&left.views)));
    accepted.into_iter().map(|(_, result)| result).collect()
}

/// How well `result` fits, or `None` when it is another recording.
fn score(song: &Song, result: &Candidate) -> Option<i64> {
    let off = (result.seconds? - f64::from(song.duration_ms) / 1000.0).abs();
    if off > LENGTH_TOLERANCE_SECONDS {
        return None;
    }
    let title = words(&result.title);
    let channel = words(&result.channel);

    let wanted = words(core_title(&song.title));
    if wanted.is_empty() {
        // A title of symbols alone has no words to compare.
        if !result.title.contains(song.title.trim()) {
            return None;
        }
    } else if !wanted.iter().all(|word| title.contains(word)) {
        return None;
    }

    let names = |artist: &String| {
        let artist = words(artist);
        !artist.is_empty()
            && (artist.iter().all(|word| title.contains(word))
                || artist.iter().all(|word| channel.contains(word))
                // "ArtistVEVO" and channels that drop the spaces.
                || channel.concat().contains(&artist.concat()))
    };
    let main_artist = song.artists.first().is_some_and(names);
    if !main_artist && !song.artists.iter().any(names) {
        return None;
    }

    let asked = words(&song.title);
    for spellings in VERSIONS {
        let named = |text: &[String]| spellings.iter().any(|spelling| has_phrase(text, spelling));
        if named(&asked) != named(&title) {
            return None;
        }
    }

    let mut score = 100 - (off * 4.0).round() as i64;
    if main_artist {
        score += 20;
    }
    // YouTube makes "Artist - Topic" channels from the labels' own files.
    if channel.last().is_some_and(|word| word == "topic") {
        score += 40;
    } else if has_phrase(&title, "official audio") {
        score += 15;
    } else if has_phrase(&title, "video") || has_phrase(&title, "клип") {
        // A video's sound often has an intro or effects of its own.
        score -= 10;
    }
    let known = asked.len() + song.artists.iter().map(|a| words(a).len()).sum::<usize>();
    score -= (title.len().saturating_sub(known) as i64).min(10);
    Some(score)
}

/// The title without guest credits, brackets and a trailing edition such as
/// " - Remastered 2011", which YouTube titles seldom repeat. The version
/// check reads the whole title, so " - Live" still counts there.
fn core_title(title: &str) -> &str {
    let cut = [" - ", " (", " ["]
        .iter()
        .filter_map(|mark| title.find(mark))
        .min()
        .unwrap_or(title.len());
    let core = title[..cut].trim();
    if core.is_empty() { title } else { core }
}

/// Lower-case words, with accents and the letters people swap folded.
fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        // An apostrophe joins: "don't" and "dont" are one word.
        if matches!(c, '\'' | '’' | '`' | '\u{0300}'..='\u{036f}') {
            continue;
        }
        if c.is_alphanumeric() {
            word.push_str(fold(c).unwrap_or(c.encode_utf8(&mut [0; 4])));
        } else if !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

pub(crate) fn fold(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'ç' | 'ć' | 'č' => "c",
        'ď' | 'đ' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
        'ğ' => "g",
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => "i",
        'ł' => "l",
        'ñ' | 'ń' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => "o",
        'ř' => "r",
        'ś' | 'š' | 'ş' | 'ș' => "s",
        'ť' | 'ţ' | 'ț' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => "u",
        'ý' | 'ÿ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'ё' => "е",
        'й' => "и",
        _ => return None,
    })
}

fn has_phrase(text: &[String], phrase: &str) -> bool {
    let phrase: Vec<&str> = phrase.split(' ').collect();
    text.windows(phrase.len())
        .any(|window| window.iter().zip(&phrase).all(|(a, b)| a == b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artists: &[&str], seconds: u32) -> Song {
        Song {
            title: title.into(),
            artists: artists.iter().map(|name| name.to_string()).collect(),
            duration_ms: seconds * 1000,
            ..Song::default()
        }
    }

    fn result(title: &str, channel: &str, seconds: f64) -> Candidate {
        Candidate {
            id: format!("{title}/{channel}"),
            title: title.into(),
            channel: channel.into(),
            seconds: Some(seconds),
            views: 1,
        }
    }

    fn picks(song: &Song, results: &[Candidate]) -> Vec<String> {
        choose(song, results)
            .into_iter()
            .map(|result| result.title.clone())
            .collect()
    }

    #[test]
    fn the_labels_own_upload_wins_over_the_video() {
        let results = [
            result("Bonobo - Rosewood (Official Video)", "Bonobo", 181.0),
            result("Rosewood", "Bonobo - Topic", 180.0),
        ];
        let best = picks(&song("Rosewood", &["Bonobo"], 180), &results);
        assert_eq!(best[0], "Rosewood");
        assert_eq!(best.len(), 2, "the video stays as a second choice");
    }

    #[test]
    fn a_length_too_far_off_or_unknown_is_refused() {
        let wanted = song("Rosewood", &["Bonobo"], 180);
        for seconds in [174.0, 186.0, 3600.0] {
            let results = [result("Rosewood", "Bonobo - Topic", seconds)];
            assert!(picks(&wanted, &results).is_empty(), "{seconds}");
        }
        let mut unknown = result("Rosewood", "Bonobo - Topic", 180.0);
        unknown.seconds = None;
        assert!(picks(&wanted, &[unknown]).is_empty());
    }

    #[test]
    fn another_version_is_refused_in_both_directions() {
        let original = song("Rosewood", &["Bonobo"], 180);
        for title in [
            "Bonobo - Rosewood (Live at Alexandra Palace)",
            "Bonobo - Rosewood (Remix)",
            "Bonobo - Rosewood karaoke",
            "Bonobo - Rosewood (sped up)",
            "Bonobo - Rosewood slowed + reverb",
            "Bonobo - Rosewood кавер",
        ] {
            assert!(
                picks(&original, &[result(title, "someone", 180.0)]).is_empty(),
                "{title}"
            );
        }
        let live = song("Rosewood - Live", &["Bonobo"], 180);
        let results = [
            result("Bonobo - Rosewood", "Bonobo", 180.0),
            result("Bonobo - Rosewood (Live)", "Bonobo", 180.0),
        ];
        assert_eq!(picks(&live, &results), ["Bonobo - Rosewood (Live)"]);
    }

    /// A version word that is part of the name is no version.
    #[test]
    fn a_song_named_after_a_version_word_is_found() {
        let results = [result("Oasis - Live Forever", "Oasis", 276.0)];
        assert_eq!(
            picks(&song("Live Forever", &["Oasis"], 276), &results).len(),
            1
        );
    }

    #[test]
    fn editions_and_guests_need_not_be_repeated() {
        let results = [result("Queen - Killer Queen", "Queen Official", 180.0)];
        for title in [
            "Killer Queen - Remastered 2011",
            "Killer Queen (feat. Nobody)",
        ] {
            assert_eq!(
                picks(&song(title, &["Queen"], 180), &results).len(),
                1,
                "{title}"
            );
        }
    }

    #[test]
    fn the_artist_must_be_named_somewhere() {
        let wanted = song("Hello", &["Adele"], 295);
        assert!(picks(&wanted, &[result("Hello", "Lionel Richie - Topic", 295.0)]).is_empty());
        assert_eq!(
            picks(&wanted, &[result("Hello", "AdeleVEVO", 295.0)]).len(),
            1
        );
    }

    #[test]
    fn cyrillic_and_accents_compare_folded() {
        let results = [
            result("Мёд", "Йорш - Topic", 200.0),
            result("Beyonce - Deja Vu", "x", 240.0),
        ];
        assert_eq!(picks(&song("Мед", &["Йорш"], 200), &results), ["Мёд"]);
        assert_eq!(
            picks(&song("Déjà Vu", &["Beyoncé"], 240), &results),
            ["Beyonce - Deja Vu"]
        );
    }

    #[test]
    fn a_title_without_words_is_compared_as_written() {
        let results = [
            result("Artist - ???", "Artist", 100.0),
            result("Artist - Song", "Artist", 100.0),
        ];
        assert_eq!(
            picks(&song("???", &["Artist"], 100), &results),
            ["Artist - ???"]
        );
    }
}
