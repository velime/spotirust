//! Lyrics from [lrc.red](https://lrc.red), NetEase and Genius, for the songs
//! Spotify and LRCLIB have no timed words for.
//!
//! None of them needs an account. The first two have timed words, Genius has
//! only the text, so it is asked last.

pub(super) mod karaoke;

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::{
    Line, Lyrics, Query, Source, cache_key, cached, clean_artist, clean_title, from_text,
    loose_match, normalize, parse_lrc, write_cache,
};

/// Timed words fit one recording, so another this much longer or shorter is
/// not the one playing.
const TIMED_DRIFT_MS: u32 = 3_000;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
/// A page or a list larger than this is not one of theirs.
const MAX_ANSWER: usize = 4 * 1024 * 1024;

/// Where the services live; tests point these at a server of their own.
#[derive(Clone)]
pub struct Services {
    lrc_red: String,
    netease: String,
    genius: String,
}

impl Default for Services {
    fn default() -> Self {
        Self {
            lrc_red: "https://lrc.red".into(),
            netease: "https://music.163.com".into(),
            genius: "https://genius.com".into(),
        }
    }
}

/// Timed words for `query`, from the first service that has them. An answer,
/// "none" included, is cached unless a service could not be asked.
pub async fn timed(
    http: &reqwest::Client,
    services: &Services,
    cache_dir: &Path,
    query: &Query,
) -> Option<Lyrics> {
    let path = cache_dir.join(format!("timed-{}.json", cache_key(query)));
    if let Some(known) = cached(&path) {
        return known;
    }
    let mut asked_all = true;
    let mut found = None;
    for source in [Source::LrcRed, Source::Netease] {
        let answer = match source {
            Source::LrcRed => lrc_red(http, &services.lrc_red, query).await,
            _ => netease(http, &services.netease, query).await,
        };
        match answer {
            Ok(Some(lyrics)) => {
                found = Some(lyrics);
                break;
            }
            Ok(None) => {}
            Err(error) => {
                asked_all = false;
                log::debug!("{source:?} lyrics unavailable: {error:#}");
            }
        }
    }
    if found.is_some() || asked_all {
        write_cache(&path, &found);
    }
    found
}

/// The words alone, for a song nobody has timed.
pub async fn words(
    http: &reqwest::Client,
    services: &Services,
    cache_dir: &Path,
    query: &Query,
) -> Option<Lyrics> {
    let path = cache_dir.join(format!("genius-{}.json", cache_key(query)));
    if let Some(known) = cached(&path) {
        return known;
    }
    match genius(http, &services.genius, query).await {
        Ok(found) => {
            write_cache(&path, &found);
            found
        }
        Err(error) => {
            log::debug!("Genius lyrics unavailable: {error:#}");
            None
        }
    }
}

// ---- asking ------------------------------------------------------------------

/// The body of an answer, or `None` when there is nothing at the address.
async fn body(request: reqwest::RequestBuilder) -> Result<Option<Vec<u8>>> {
    let mut response = request
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(reqwest::Error::without_url)?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    ensure!(
        response.status().is_success(),
        "the service answered {}",
        response.status()
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        ensure!(
            bytes.len() + chunk.len() <= MAX_ANSWER,
            "the answer is too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(Some(bytes))
}

async fn json<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<Option<T>> {
    body(request)
        .await?
        .map(|bytes| serde_json::from_slice(&bytes).context("an unexpected answer"))
        .transpose()
}

/// The artist and title as a search, without what a database leaves out.
fn search_words(query: &Query) -> Option<String> {
    let title = clean_title(&query.title);
    let artist = clean_artist(&query.artist);
    (!title.is_empty() && !artist.is_empty()).then(|| format!("{title} {artist}"))
}

/// The same song by the same artist. Titles must agree whole: "Numb" is not
/// "Numb / Encore".
fn same_song(query: &Query, title: &str, artist: &str) -> bool {
    normalize(&clean_title(title)) == normalize(&clean_title(&query.title))
        && loose_match(artist, &clean_artist(&query.artist))
}

/// How far a recording's length is from the playing one's, when close enough
/// for its timing to fit.
fn drift(query: &Query, duration_ms: u32) -> Option<u32> {
    let drift = duration_ms.abs_diff(query.duration_ms);
    (query.duration_ms > 0 && duration_ms > 0 && drift <= TIMED_DRIFT_MS).then_some(drift)
}

fn timed_lyrics(lines: Vec<Line>, source: Source) -> Option<Lyrics> {
    lines
        .iter()
        .any(|line| !line.text.is_empty())
        .then_some(Lyrics {
            lines,
            synced: true,
            source: Some(source),
            ..Lyrics::default()
        })
}

// ---- lrc.red -------------------------------------------------------------------

#[derive(Deserialize)]
struct RedSearch {
    #[serde(default)]
    hits: Vec<RedHit>,
}

#[derive(Deserialize)]
#[serde(default)]
#[derive(Default)]
struct RedHit {
    isrc: String,
    title: String,
    artist: String,
    duration: f64,
}

async fn red_id(http: &reqwest::Client, base: &str, query: &Query) -> Result<Option<String>> {
    let Some(words) = search_words(query) else {
        return Ok(None);
    };
    let search = http
        .get(format!("{base}/search.json"))
        .query(&[("q", words.as_str())]);
    let Some(found) = json::<RedSearch>(search).await? else {
        return Ok(None);
    };
    let best = found
        .hits
        .into_iter()
        .filter(|hit| hit.isrc.len() == 12 && hit.isrc.bytes().all(|b| b.is_ascii_alphanumeric()))
        .filter(|hit| same_song(query, &hit.title, &hit.artist))
        .filter_map(|hit| Some((drift(query, (hit.duration * 1000.0) as u32)?, hit.isrc)))
        .min();
    Ok(best.map(|(_, id)| id))
}

async fn lrc_red(http: &reqwest::Client, base: &str, query: &Query) -> Result<Option<Lyrics>> {
    let Some(isrc) = red_id(http, base, query).await? else {
        return Ok(None);
    };
    let Some(text) = body(http.get(format!("{base}/s/{isrc}.lrc"))).await? else {
        return Ok(None);
    };
    let lines = parse_lrc(&String::from_utf8_lossy(&text));
    Ok(timed_lyrics(lines, Source::LrcRed))
}

// ---- NetEase ---------------------------------------------------------------------

#[derive(Deserialize)]
struct NeSearch {
    result: Option<NeResult>,
}

#[derive(Deserialize)]
struct NeResult {
    #[serde(default)]
    songs: Vec<NeSong>,
}

#[derive(Deserialize)]
struct NeSong {
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    duration: u32,
    #[serde(default)]
    artists: Vec<NeArtist>,
}

#[derive(Deserialize)]
struct NeArtist {
    name: Option<String>,
}

#[derive(Deserialize)]
struct NeLyric {
    klyric: Option<NeText>,
    yrc: Option<NeText>,
    lrc: Option<NeText>,
}

#[derive(Deserialize)]
struct NeText {
    lyric: Option<String>,
}

async fn netease(http: &reqwest::Client, base: &str, query: &Query) -> Result<Option<Lyrics>> {
    let Some(words) = search_words(query) else {
        return Ok(None);
    };
    let search = http.get(format!("{base}/api/search/get")).query(&[
        ("s", words.as_str()),
        ("type", "1"),
        ("limit", "10"),
    ]);
    let songs = json::<NeSearch>(search)
        .await?
        .and_then(|found| found.result)
        .map(|result| result.songs)
        .unwrap_or_default();
    let best = songs
        .into_iter()
        .filter(|song| {
            song.artists
                .iter()
                .filter_map(|artist| artist.name.as_deref())
                .any(|artist| same_song(query, &song.name, artist))
        })
        .filter_map(|song| Some((drift(query, song.duration)?, song.id)))
        .min_by_key(|(drift, _)| *drift);
    let Some((_, id)) = best else {
        return Ok(None);
    };
    let lyric = http.get(format!("{base}/api/song/lyric")).query(&[
        ("id", id.to_string().as_str()),
        ("lv", "1"),
        ("kv", "-1"),
        ("yv", "-1"),
        ("tv", "-1"),
    ]);
    let Some(answer) = json::<NeLyric>(lyric).await? else {
        return Ok(None);
    };
    let timed = answer
        .yrc
        .and_then(|t| t.lyric)
        .and_then(|s| karaoke::netease_words(&s, true, query.duration_ms))
        .or_else(|| {
            answer
                .klyric
                .and_then(|t| t.lyric)
                .and_then(|s| karaoke::netease_words(&s, false, query.duration_ms))
        });
    Ok(timed.or_else(|| {
        answer
            .lrc
            .and_then(|t| t.lyric)
            .and_then(|s| netease_lines(&s))
    }))
}

/// NetEase's own words: its credits are timed lines like any other, and an
/// instrumental has a line saying so.
fn netease_lines(text: &str) -> Option<Lyrics> {
    if text.contains("纯音乐") {
        return None;
    }
    let mut lines = parse_lrc(text);
    for line in &mut lines {
        if line.words.is_empty() {
            line.text = line.text.replace('\u{a0}', " ").trim().to_owned();
        }
    }
    lines.retain(|line| !is_credit(&line.text));
    timed_lyrics(lines, Source::Netease)
}

/// "作词 : Someone", "Produced by: Someone": who made the song, not its words.
fn is_credit(text: &str) -> bool {
    const LABELS: &[&str] = &[
        "作词", "作詞", "作曲", "词", "曲", "编曲", "編曲", "制作", "製作", "监制", "混音", "录音",
        "母带", "和声", "吉他", "贝斯", "鼓", "钢琴", "原唱", "翻唱", "出品", "发行", "lyric",
        "music by", "composed", "composer", "written", "writer", "produced", "producer", "arrang",
        "mixed", "mixing", "master", "vocal", "publish",
    ];
    let Some((label, _)) = text.split_once([':', '：']) else {
        return false;
    };
    let label = label.trim().to_lowercase();
    label.chars().count() <= 24 && LABELS.iter().any(|known| label.starts_with(known))
}

// ---- Genius ------------------------------------------------------------------------

#[derive(Deserialize)]
struct GeSearch {
    response: GeResponse,
}

#[derive(Deserialize)]
struct GeResponse {
    #[serde(default)]
    sections: Vec<GeSection>,
}

#[derive(Deserialize)]
struct GeSection {
    #[serde(default)]
    hits: Vec<GeHit>,
}

#[derive(Deserialize)]
struct GeHit {
    result: GeSong,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct GeSong {
    title: String,
    artist_names: String,
    path: String,
    instrumental: bool,
}

async fn genius(http: &reqwest::Client, base: &str, query: &Query) -> Result<Option<Lyrics>> {
    let Some(words) = search_words(query) else {
        return Ok(None);
    };
    let search = http
        .get(format!("{base}/api/search/song"))
        .query(&[("per_page", "10"), ("q", words.as_str())]);
    let song = json::<GeSearch>(search)
        .await?
        .into_iter()
        .flat_map(|found| found.response.sections)
        .flat_map(|section| section.hits)
        .map(|hit| hit.result)
        .find(|song| same_song(query, &song.title, &song.artist_names));
    let Some(song) = song else {
        return Ok(None);
    };
    if song.instrumental {
        return Ok(Some(Lyrics {
            instrumental: true,
            source: Some(Source::Genius),
            ..Lyrics::default()
        }));
    }
    // Only a page of the site itself, whatever the answer says.
    ensure!(
        song.path.starts_with('/') && !song.path.starts_with("//"),
        "an unexpected page"
    );
    let Some(page) = body(http.get(format!("{base}{}", song.path))).await? else {
        return Ok(None);
    };
    let text = genius_text(&String::from_utf8_lossy(&page));
    Ok(from_text(&text)
        .filter(|lyrics| !lyrics.synced)
        .map(|lyrics| Lyrics {
            source: Some(Source::Genius),
            ..lyrics
        }))
}

/// The words on a Genius page: the text of its lyrics containers, without the
/// controls inside them and without headings such as `[Chorus]`.
fn genius_text(page: &str) -> String {
    const MARK: &str = "data-lyrics-container=\"true\"";
    let mut text = String::new();
    let mut rest = page;
    while let Some(at) = rest.find(MARK) {
        rest = &rest[at + MARK.len()..];
        let Some(open) = rest.find('>') else { break };
        rest = &rest[open + 1..];
        rest = container_text(rest, &mut text);
        text.push('\n');
    }
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim) {
        let heading = line.starts_with('[') && line.ends_with(']');
        let line = if heading { "" } else { line };
        // One empty line between two verses, none before the first.
        if !line.is_empty() || lines.last().is_some_and(|last| !last.is_empty()) {
            lines.push(line);
        }
    }
    lines.join("\n").trim_end().to_owned()
}

/// Adds the text up to the end of the element `html` starts inside, and
/// returns what follows it.
fn container_text<'a>(html: &'a str, text: &mut String) -> &'a str {
    // How deep the reader is, and the depth at which something hidden began.
    let mut depth = 0usize;
    let mut hidden: Option<usize> = None;
    let mut rest = html;
    loop {
        let Some(open) = rest.find('<') else {
            return "";
        };
        if hidden.is_none() {
            push_decoded(text, &rest[..open]);
        }
        let Some(close) = rest[open..].find('>') else {
            return "";
        };
        let tag = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or_default();
        if tag.starts_with('!') || tag.ends_with('/') || matches!(name, "br" | "img" | "hr") {
            if name == "br" && hidden.is_none() {
                text.push('\n');
            }
        } else if tag.starts_with('/') {
            if depth == 0 {
                return rest;
            }
            depth -= 1;
            if hidden == Some(depth) {
                hidden = None;
            }
        } else {
            if hidden.is_none() && tag.contains("data-exclude-from-selection=\"true\"") {
                hidden = Some(depth);
            }
            depth += 1;
        }
    }
}

/// `html` without its character references.
fn push_decoded(text: &mut String, html: &str) {
    let mut rest = html;
    while let Some(at) = rest.find('&') {
        text.push_str(&rest[..at]);
        rest = &rest[at..];
        let decoded = rest.find(';').filter(|end| *end <= 10).and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end + 1))
        });
        match decoded {
            Some((c, len)) => {
                text.push(c);
                rest = &rest[len..];
            }
            None => {
                text.push('&');
                rest = &rest[1..];
            }
        }
    }
    text.push_str(rest);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(title: &str, artist: &str, duration_ms: u32) -> Query {
        Query {
            artist: artist.into(),
            title: title.into(),
            album: String::new(),
            duration_ms,
        }
    }

    /// Answers every request by its path, and tells which were asked.
    async fn server(
        answers: Vec<(&'static str, &'static str, String)>,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&asked);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut bytes = [0u8; 4096];
                let len = socket.read(&mut bytes).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&bytes[..len]).into_owned();
                let target = head.split_whitespace().nth(1).unwrap_or("").to_owned();
                let path = target.split('?').next().unwrap().to_owned();
                log.lock().unwrap().push(path.clone());
                let (status, body) = answers
                    .iter()
                    .find(|(known, _, _)| *known == path)
                    .map_or(("404 Not Found", ""), |(_, status, body)| {
                        (*status, body.as_str())
                    });
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        });
        (address, asked)
    }

    fn services(address: &str) -> Services {
        Services {
            lrc_red: address.into(),
            netease: address.into(),
            genius: address.into(),
        }
    }

    fn http() -> reqwest::Client {
        crate::http::plain_builder().no_proxy().build().unwrap()
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("spotifast-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        path
    }

    #[tokio::test]
    async fn karaoke_uses_lyricsfile_isrc_and_exact_end_times() {
        let payload = r#"version: "1.0"
metadata: { title: Song, artist: Artist, duration_ms: 200000 }
lines:
  - text: "Раз два"
    start_ms: 1000
    words:
      - { text: "Раз ", start_ms: 1000, end_ms: 1220 }
      - { text: "два", start_ms: 1900, end_ms: 2200 }"#;
        let (url, asked) = server(vec![(
            "/s/AAAAA0000001.lyricsfile.yaml",
            "200 OK",
            payload.into(),
        )])
        .await;
        let result = karaoke::lookup(
            &http(),
            &services(&url),
            &query("Song", "Artist", 200000),
            Some("aaaaa0000001"),
            karaoke::KaraokeSource::LrcRed,
            false,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result.source, Some(Source::LrcRed));
        assert!(result.has_words());
        assert_eq!(result.lines[0].words[0].end_ms, Some(1220));
        assert_eq!(result.lines[0].words[1].start, "Раз ".len());
        assert_eq!(asked.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn karaoke_prefers_word_timing_over_plain_lrc_when_red_is_down() {
        let songs = r#"{"result":{"songs":[{"id":7,"name":"Song","artists":[{"name":"Artist"}],"duration":200000}]}}"#;
        let payload =
            r#"{"lrc":{"lyric":"[00:02.00]A B"},"klyric":{"lyric":"[2000,900](0,200)A (0,700)B"}}"#;
        let (url, _) = server(vec![
            ("/search.json", "503 Service Unavailable", "".into()),
            ("/api/search/get", "200 OK", songs.into()),
            ("/api/song/lyric", "200 OK", payload.into()),
        ])
        .await;
        let result = karaoke::lookup(
            &http(),
            &services(&url),
            &query("Song", "Artist", 200000),
            None,
            karaoke::KaraokeSource::Auto,
            false,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result.source, Some(Source::Netease));
        assert_eq!(result.lines[0].words[1].at_ms, 2200);
    }

    #[tokio::test]
    async fn the_recording_of_the_same_length_gives_the_words() {
        let hits = r#"{"hits":[
            {"isrc":"AAAAA0000001","title":"Song (Live)","artist":"Artist","duration":230.0},
            {"isrc":"AAAAA0000002","title":"Song / Other","artist":"Artist","duration":200.0},
            {"isrc":"../../secret","title":"Song","artist":"Artist","duration":200.0},
            {"isrc":"AAAAA0000003","title":"Song","artist":"Someone","duration":200.0},
            {"isrc":"AAAAA0000004","title":"Song","artist":"ARTIST","duration":201.5},
            {"isrc":"AAAAA0000005","title":"Song","artist":"Artist","duration":200.2}]}"#;
        let (address, asked) = server(vec![
            ("/search.json", "200 OK", hits.into()),
            (
                "/s/AAAAA0000005.lrc",
                "200 OK",
                "[ti:Song]\n[00:01.50]A line".into(),
            ),
        ])
        .await;
        let found = lrc_red(&http(), &address, &query("Song", "Artist", 200_000))
            .await
            .unwrap()
            .unwrap();
        assert!(found.synced);
        assert_eq!(found.source, Some(Source::LrcRed));
        assert_eq!(found.lines[0].at_ms, Some(1_500));
        assert_eq!(
            *asked.lock().unwrap(),
            ["/search.json", "/s/AAAAA0000005.lrc"]
        );
    }

    #[tokio::test]
    async fn netease_is_asked_after_lrc_red_and_the_answer_is_kept() {
        let songs = r#"{"result":{"songs":[
            {"id":1,"name":"Song","duration":260000,"artists":[{"name":"Artist"}]},
            {"id":2,"name":"Song","duration":200900,"artists":[{"name":"Guest"},{"name":"Artist"}]}]}}"#;
        let lyric = r#"{"lrc":{"lyric":"[00:00.00] 作词 : Someone\n[00:02.00]A\u00a0line"}}"#;
        let (address, asked) = server(vec![
            ("/search.json", "200 OK", r#"{"hits":[]}"#.into()),
            ("/api/search/get", "200 OK", songs.into()),
            ("/api/song/lyric", "200 OK", lyric.into()),
        ])
        .await;
        let root = folder("lyrics-timed");
        let query = query("Song", "Artist", 200_000);
        for _ in 0..2 {
            let found = timed(&http(), &services(&address), &root, &query)
                .await
                .unwrap();
            assert_eq!(found.source, Some(Source::Netease));
            assert_eq!(found.lines.len(), 1, "the credit is not a line");
            assert_eq!(found.lines[0].text, "A line");
        }
        assert_eq!(asked.lock().unwrap().len(), 3, "asked once");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Nothing found is remembered; a service that could not be asked is not
    /// taken for one with nothing.
    #[tokio::test]
    async fn an_outage_is_not_remembered_as_nothing() {
        let query = query("Song", "Artist", 200_000);
        for (status, remembered) in [("200 OK", true), ("503 Service Unavailable", false)] {
            let (address, _) = server(vec![
                ("/search.json", "200 OK", r#"{"hits":[]}"#.into()),
                ("/api/search/get", status, r#"{"result":{}}"#.into()),
            ])
            .await;
            let root = folder(&format!("lyrics-outage-{remembered}"));
            assert!(
                timed(&http(), &services(&address), &root, &query)
                    .await
                    .is_none()
            );
            let kept = root.join(format!("timed-{}.json", cache_key(&query)));
            assert_eq!(kept.exists(), remembered, "{status}");
            let _ = std::fs::remove_dir_all(root);
        }
    }

    const PAGE: &str = concat!(
        "<body><div>[Intro]</div>",
        "<div data-lyrics-container=\"true\" class=\"x\">",
        "<div data-exclude-from-selection=\"true\"><button>9 Contributors</button><div>Read</div></div>",
        "[Verse 1]<br/>First <a href=\"/1\"><span>line</span></a><br>Rock &amp; roll&#x27;s<br><br><br/>",
        "[Chorus]<br/>Second <i>line</i></div>",
        "<div>An advertisement</div>",
        "<div data-lyrics-container=\"true\">Third line</div></body>"
    );

    #[test]
    fn a_page_gives_its_words_and_nothing_else() {
        assert_eq!(
            genius_text(PAGE),
            "First line\nRock & roll's\n\nSecond line\nThird line"
        );
        assert_eq!(genius_text("<p>No words</p>"), "");
        // A page cut short is read as far as it goes.
        assert_eq!(
            genius_text("<div data-lyrics-container=\"true\">One<br>Tw"),
            "One"
        );
    }

    #[tokio::test]
    async fn genius_gives_the_words_of_the_right_song() {
        let hits = r#"{"response":{"sections":[{"hits":[
            {"result":{"title":"Song","artist_names":"Someone Else","path":"/wrong"}},
            {"result":{"title":"Song","artist_names":"Artist & Guest","path":"/right"}}]}]}}"#;
        let (address, _) = server(vec![
            ("/api/search/song", "200 OK", hits.into()),
            ("/right", "200 OK", PAGE.into()),
        ])
        .await;
        let found = genius(&http(), &address, &query("Song (feat. Guest)", "Artist", 1))
            .await
            .unwrap()
            .unwrap();
        assert!(!found.synced);
        assert_eq!(found.source, Some(Source::Genius));
        assert_eq!(found.lines[0].text, "First line");
        assert_eq!(found.lines.len(), 5);
    }

    #[test]
    fn credits_are_told_from_words() {
        for credit in ["作词 : Someone", "编曲：某人", "Produced by: Someone"] {
            assert!(is_credit(credit), "{credit}");
        }
        for line in ["She said: go", "Music", "12:30 in the morning", ""] {
            assert!(!is_credit(line), "{line}");
        }
        assert!(netease_lines("[00:00.00]纯音乐，请欣赏").is_none());
    }

    /// Asks the real services, so it runs only when named.
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn the_services_still_answer() {
        // The app's own client: Genius refuses one that does not give a name.
        let http = crate::http::build_client(&crate::settings::ProxyConfig::default()).unwrap();
        let services = Services::default();
        let query = query("Numb", "Linkin Park", 187_520);
        let red = lrc_red(&http, &services.lrc_red, &query).await;
        let netease = netease(&http, &services.netease, &query).await;
        let genius = genius(&http, &services.genius, &query).await;
        for (name, found) in [("lrc.red", red), ("NetEase", netease), ("Genius", genius)] {
            let found = found.map(|found| found.map(|lyrics| (lyrics.synced, lyrics.lines.len())));
            println!("{name}: {found:?}");
            assert!(
                matches!(found, Ok(Some((_, lines))) if lines > 10),
                "{name}"
            );
        }
    }
}
