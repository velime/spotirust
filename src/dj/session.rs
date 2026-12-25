//! Spotify's DJ, read over the playback session.
//!
//! The DJ is a playlist without songs that names a session holding them. How
//! the session is read and its lines are spoken follows librespot's pull
//! request 1797 and go-librespot's 352. The contract is private and may
//! change; when it does not answer, sets are put together here instead.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use librespot_core::Session;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, HeaderMap, HeaderValue, LOCATION};
use serde::Deserialize;

use super::{Cue, Line, Page, Pick};

/// The playlist standing for the DJ.
pub const PLAYLIST: &str = "spotify:playlist:37i9dQZF1EYkqdzj48dyYq";
const SESSION_URL: &str = "lexicon_context_url";
/// How many songs of one page are taken.
const MOST_SONGS: usize = 50;
/// The longest a song waits for the words before it.
pub const SPEAK_TIMEOUT: Duration = Duration::from_secs(8);
/// Bounds a spoken line; real ones are a few hundred kilobytes.
const MOST_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Held {
    pages: Vec<RawPage>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RawPage {
    #[serde(alias = "nextPageUrl")]
    next_page_url: Option<String>,
    tracks: Vec<RawTrack>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RawTrack {
    uri: String,
    metadata: HashMap<String, String>,
}

/// The path behind an address the DJ gave. It gives no others, so no other
/// part of the session can be reached through one.
fn path(url: &str) -> Result<&str> {
    url.strip_prefix("hm:/")
        .filter(|path| path.starts_with("/lexicon-session-provider/") && !path.contains(".."))
        .with_context(|| format!("not an address of the DJ: {url}"))
}

fn lines(metadata: &HashMap<String, String>) -> Vec<(Cue, Line)> {
    Cue::ALL
        .into_iter()
        .filter_map(|(cue, name)| {
            let field = |field: &str| {
                metadata
                    .get(&format!("narration.{name}.{field}"))
                    .map(String::as_str)
                    .unwrap_or_default()
            };
            let ssml = field("ssml");
            let level = |name| field(name).parse::<f64>().ok().filter(|v| v.is_finite());
            (!ssml.is_empty()).then(|| {
                let line = Line {
                    ssml: ssml.to_owned(),
                    voice: field("voice").to_owned(),
                    provider: field("tts_provider").to_owned(),
                    language: match field("language") {
                        "" => language_of(ssml).unwrap_or_default().to_owned(),
                        language => language.to_owned(),
                    },
                    loudness: level("loudness").zip(level("true_peak")),
                };
                (cue, line)
            })
        })
        .collect()
}

/// The language a script says it is in.
fn language_of(ssml: &str) -> Option<&str> {
    let rest = ssml.split_once("xml:lang=")?.1;
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    rest[1..].split_once(quote).map(|(language, _)| language)
}

async fn read(session: &Session, url: &str, language: &str) -> Result<Vec<u8>> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    if let Ok(language) = HeaderValue::from_str(language) {
        headers.insert(ACCEPT_LANGUAGE, language);
    }
    let answer = session
        .spclient()
        .request(&reqwest::Method::GET, path(url)?, Some(headers), None)
        .await?;
    Ok(answer.to_vec())
}

/// The page with its songs' names, covers and lines.
async fn filled(session: &Session, page: RawPage) -> Result<Page> {
    let mut asked: Vec<RawTrack> = page.tracks;
    asked.retain(|track| track.uri.starts_with("spotify:track:"));
    asked.truncate(MOST_SONGS);
    let uris: Vec<String> = asked.iter().map(|track| track.uri.clone()).collect();
    let mut known: HashMap<String, _> = crate::session_reads::songs(session, &uris)
        .await?
        .into_iter()
        .map(|track| (track.uri.clone(), track))
        .collect();
    let mut picks: Vec<Pick> = Vec::new();
    for track in asked {
        if let Some(found) = known.remove(&track.uri) {
            picks.push(Pick {
                track: found,
                lines: lines(&track.metadata).into_iter().collect(),
            });
        }
    }
    ensure!(!picks.is_empty(), "the DJ named no songs");
    Ok(Page {
        picks,
        next: page.next_page_url.filter(|url| path(url).is_ok()),
    })
}

/// A set that was not heard yet. The session keeps every set since it began
/// and tells nowhere which were heard, so the one after the last is asked for.
pub async fn open(session: &Session, language: &str) -> Result<Page> {
    let shell = session.spclient().get_context(PLAYLIST).await?;
    let url = shell
        .metadata
        .get(SESSION_URL)
        .context("no DJ for this account")?;
    let held: Held = serde_json::from_slice(&read(session, url, language).await?)?;
    let last = held.pages.into_iter().last().unwrap_or_default();
    if let Some(next) = &last.next_page_url {
        match more(session, next, language).await {
            Ok(page) => return Ok(page),
            Err(error) => log::warn!("no new set from the DJ, taking its last: {error:#}"),
        }
    }
    filled(session, last).await
}

pub async fn more(session: &Session, url: &str, language: &str) -> Result<Page> {
    let page: RawPage = serde_json::from_slice(&read(session, url, language).await?)?;
    filled(session, page).await
}

/// What the voice service is asked. librespot has no message for it.
fn request(line: &Line) -> Result<Vec<u8>> {
    const MP3: i32 = 5;
    let mut bytes = Vec::new();
    let mut writer = protobuf::CodedOutputStream::vec(&mut bytes);
    writer.write_string(2, &line.ssml)?;
    writer.write_enum(3, MP3)?;
    if !line.language.is_empty() {
        writer.write_string(4, &line.language)?;
    }
    writer.write_enum(5, voice(&line.voice))?;
    writer.write_enum(6, provider(&line.provider))?;
    writer.write_int32(7, librespot_playback::SAMPLE_RATE as i32)?;
    writer.flush()?;
    drop(writer);
    Ok(bytes)
}

/// Voices are numbered, and newer ones have no name anywhere else.
fn voice(name: &str) -> i32 {
    name.strip_prefix("VOICE")
        .and_then(|number| number.parse().ok())
        .filter(|&number| number > 0)
        .unwrap_or(1)
}

fn provider(name: &str) -> i32 {
    match name {
        "CLOUD_TTS" => 1,
        "READSPEAKER" => 2,
        "POLLY" => 3,
        "WELL_SAID" => 4,
        "SONANTIC_DEPRECATED" => 5,
        "OPENAI" => 7,
        "SONANTIC_LARGE" => 8,
        "ELEVEN_LABS_DEPRECATED" => 9,
        "ADS_PUBLIC" => 10,
        // SONANTIC_FAST, and whatever comes after these.
        _ => 6,
    }
}

/// Has Spotify speak `line`: an MP3. `http` follows no redirects, since the
/// answer is one, and the account's tokens stay with Spotify's own service.
pub async fn speak(session: &Session, http: &reqwest::Client, line: &Line) -> Result<Vec<u8>> {
    let spclient = session.spclient();
    let endpoint = format!("{}/client-tts/v1/fulfill", spclient.base_url().await?);
    let login = session.login5().auth_token().await?;
    let mut asking = http
        .post(endpoint)
        .bearer_auth(&login.access_token)
        .header(CONTENT_TYPE, "application/x-protobuf")
        .body(request(line)?);
    if let Ok(token) = spclient.client_token().await {
        asking = asking.header("client-token", token);
    }
    let answer = asking.send().await?;
    let status = answer.status();
    let url = answer
        .headers()
        .get(LOCATION)
        .and_then(|url| url.to_str().ok())
        .filter(|url| url.starts_with("https://"))
        .with_context(|| format!("the voice service answered {status}"))?;
    let mut answer = http.get(url).send().await?.error_for_status()?;
    let mut sound = Vec::new();
    while let Some(bytes) = answer.chunk().await? {
        ensure!(sound.len() + bytes.len() <= MOST_BYTES, "a line too long");
        sound.extend_from_slice(&bytes);
    }
    Ok(sound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_djs_own_addresses_are_read() {
        assert_eq!(
            path("hm://lexicon-session-provider/context-resolve/v2/session?x=1").unwrap(),
            "/lexicon-session-provider/context-resolve/v2/session?x=1"
        );
        for other in [
            "hm://keymaster/token/authenticated",
            "hm://lexicon-session-provider/../keymaster",
            "https://lexicon-session-provider/",
            "",
        ] {
            assert!(path(other).is_err(), "{other}");
        }
    }

    #[test]
    fn a_page_carries_its_songs_their_lines_and_what_follows() {
        let json = r#"{"pages":[{"next_page_url":"hm://lexicon-session-provider/2","tracks":[
            {"uri":"spotify:track:a","uid":"1","metadata":{
                "narration.intro.ssml":"<speak xml:lang='de-DE'>Hallo</speak>",
                "narration.intro.voice":"VOICE81",
                "narration.intro.tts_provider":"SONANTIC_LARGE",
                "narration.intro.loudness":"-16.5",
                "narration.intro.true_peak":"-2",
                "narration.jump.ssml":""}},
            {"uri":"spotify:track:b"}]}]}"#;
        let held: Held = serde_json::from_str(json).unwrap();
        let page = &held.pages[0];
        assert_eq!(
            page.next_page_url.as_deref(),
            Some("hm://lexicon-session-provider/2")
        );
        let said = lines(&page.tracks[0].metadata);
        assert_eq!(said.len(), 1);
        assert_eq!(said[0].0, Cue::Intro);
        assert_eq!(said[0].1.language, "de-DE");
        assert_eq!(said[0].1.loudness, Some((-16.5, -2.0)));
        assert!(lines(&page.tracks[1].metadata).is_empty());
        // The same page under protobuf's other spelling.
        let page: RawPage = serde_json::from_str(r#"{"nextPageUrl":"x"}"#).unwrap();
        assert_eq!(page.next_page_url.as_deref(), Some("x"));
    }

    #[test]
    fn a_line_is_asked_for_in_its_own_voice() {
        let line = Line {
            ssml: "Hi".into(),
            voice: "VOICE81".into(),
            provider: "SONANTIC_LARGE".into(),
            language: "de".into(),
            loudness: None,
        };
        assert_eq!(
            request(&line).unwrap(),
            [
                &[0x12, 2][..],
                b"Hi",
                &[0x18, 5, 0x22, 2],
                b"de",
                &[0x28, 81, 0x30, 8, 0x38, 0xc4, 0xd8, 0x02]
            ]
            .concat()
        );
        assert_eq!((voice(""), voice("VOICE0"), voice("VOICE7")), (1, 1, 7));
        assert_eq!((provider("POLLY"), provider("SOMETHING_NEW")), (3, 6));
    }
}
