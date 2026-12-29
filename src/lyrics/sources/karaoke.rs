//! Search separately from the line cache. A time on a line is not a word time.
use super::*;
use crate::lyrics::Word;

#[derive(Clone, Copy, Default, PartialEq, Debug, serde::Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KaraokeSource {
    #[default]
    Auto,
    LrcRed,
    Netease,
}

#[derive(Deserialize)]
struct File {
    version: String,
    metadata: Metadata,
    lines: Vec<Row>,
}
#[derive(Deserialize)]
struct Metadata {
    title: String,
    artist: String,
    duration_ms: Option<u32>,
}
#[derive(Deserialize)]
struct Row {
    text: String,
    start_ms: u32,
    end_ms: Option<u32>,
    #[serde(default)]
    words: Vec<Part>,
}
#[derive(Deserialize)]
struct Part {
    text: String,
    start_ms: u32,
    end_ms: Option<u32>,
}

fn lyricsfile(bytes: &[u8], query: &Query) -> Result<Option<Lyrics>> {
    ensure!(bytes.len() <= 1024 * 1024, "oversized Lyricsfile");
    let file: File = serde_yaml_ng::from_slice(bytes).context("invalid Lyricsfile")?;
    if file.version != "1.0"
        || !same_song(query, &file.metadata.title, &file.metadata.artist)
        || file
            .metadata
            .duration_ms
            .is_some_and(|ms| drift(query, ms).is_none())
    {
        return Ok(None);
    }
    ensure!(
        file.lines.len() <= 5000
            && file.lines.iter().map(|l| l.words.len()).sum::<usize>() <= 50000,
        "too many lyric entries"
    );
    let mut lines = vec![];
    for mut row in file.lines {
        if row.start_ms > query.duration_ms || row.end_ms.is_some_and(|end| end < row.start_ms) {
            continue;
        }
        row.words.sort_by_key(|w| w.start_ms);
        let mut words = vec![];
        let mut offset = 0;
        for w in row.words {
            if w.start_ms < row.start_ms
                || w.start_ms > query.duration_ms
                || w.end_ms.is_some_and(|end| {
                    end < w.start_ms || end > query.duration_ms.saturating_add(3000)
                })
                || !row.text[offset..].starts_with(&w.text)
            {
                words.clear();
                break;
            }
            if !w.text.trim().is_empty() {
                words.push(Word {
                    at_ms: w.start_ms,
                    start: offset,
                    end_ms: w.end_ms,
                });
            }
            offset += w.text.len();
        }
        if offset != row.text.len() {
            words.clear();
        }
        if let Some(last) = words.last_mut()
            && last.end_ms.is_none()
        {
            last.end_ms = row.end_ms.filter(|end| *end >= last.at_ms);
        }
        lines.push(Line {
            at_ms: Some(row.start_ms),
            text: row.text,
            words,
        });
    }
    lines.sort_by_key(|l| l.at_ms);
    Ok(timed_lyrics(lines, Source::LrcRed).filter(Lyrics::has_words))
}

fn isrc_id(isrc: &str) -> bool {
    isrc.len() == 12 && isrc.bytes().all(|c| c.is_ascii_alphanumeric())
}

async fn red_words(
    http: &reqwest::Client,
    base: &str,
    query: &Query,
    isrc: Option<&str>,
) -> Result<Option<Lyrics>> {
    let direct = isrc.filter(|s| isrc_id(s)).map(str::to_ascii_uppercase);
    if let Some(id) = &direct
        && let Some(data) = body(http.get(format!("{base}/s/{id}.lyricsfile.yaml"))).await?
        && let Some(lyrics) = lyricsfile(&data, query)?
    {
        return Ok(Some(lyrics));
    }
    let Some(id) = red_id(http, base, query).await? else {
        return Ok(None);
    };
    if direct.as_ref().is_some_and(|d| d.eq_ignore_ascii_case(&id)) {
        return Ok(None);
    }
    let Some(data) = body(http.get(format!("{base}/s/{id}.lyricsfile.yaml"))).await? else {
        return Ok(None);
    };
    lyricsfile(&data, query)
}

// KLyric durations accumulate from the row start. YRC uses absolute start times.
// Keep UTF-8 byte positions separate from elapsed milliseconds, including pauses.
fn marker(s: &str, absolute: bool) -> Option<(u32, u32, &str)> {
    let (meta, rest) = s.strip_prefix('(')?.split_once(')')?;
    let mut fields = meta.split(',');
    let start = fields.next()?.parse().ok()?;
    let duration = fields.next()?.parse().ok()?;
    if absolute {
        fields.next()?.parse::<u32>().ok()?;
    }
    fields.next().is_none().then_some((start, duration, rest))
}

fn ne_line(raw: &str, absolute: bool, limit: u32) -> Option<Line> {
    let (meta, mut rest) = raw.trim().strip_prefix('[')?.split_once(']')?;
    let (at, len) = meta.split_once(',')?;
    let at = at.parse::<u32>().ok()?;
    let until = at.checked_add(len.parse().ok()?)?;
    if at > limit || until > limit.saturating_add(3000) {
        return None;
    }
    let mut cursor = at;
    let mut line = Line {
        at_ms: Some(at),
        ..Default::default()
    };
    while !rest.is_empty() {
        let (time, len, after) = marker(rest, absolute)?;
        let start = if absolute { time } else { cursor };
        let end = start.checked_add(len)?;
        if start < at
            || end > until.saturating_add(1000)
            || line.words.last().is_some_and(|w| w.at_ms > start)
        {
            return None;
        }
        let next = after
            .match_indices('(')
            .find(|(i, _)| marker(&after[*i..], absolute).is_some())
            .map_or(after.len(), |(i, _)| i);
        let part = &after[..next];
        if !part.trim().is_empty() {
            line.words.push(Word {
                at_ms: start,
                start: line.text.len(),
                end_ms: Some(end),
            });
        }
        line.text.push_str(part);
        cursor = end;
        rest = &after[next..];
    }
    (!line.words.is_empty() && !is_credit(&line.text)).then_some(line)
}

pub(super) fn netease_words(text: &str, absolute: bool, duration: u32) -> Option<Lyrics> {
    if text.len() > 1024 * 1024 {
        return None;
    }
    let mut lines: Vec<_> = text
        .lines()
        .filter_map(|line| ne_line(line, absolute, duration))
        .collect();
    lines.sort_by_key(|l| l.at_ms);
    timed_lyrics(lines, Source::Netease).filter(Lyrics::has_words)
}

pub(super) async fn lookup(
    http: &reqwest::Client,
    services: &Services,
    query: &Query,
    isrc: Option<&str>,
    source: KaraokeSource,
    uncensored: bool,
) -> Result<Option<Lyrics>> {
    let valid =
        |answer: Option<Lyrics>| answer.filter(|l| l.has_words() && !(uncensored && l.censored()));
    let red = async {
        red_words(http, &services.lrc_red, query, isrc)
            .await
            .map(valid)
    };
    let ne = async { netease(http, &services.netease, query).await.map(valid) };
    match source {
        KaraokeSource::LrcRed => red.await,
        KaraokeSource::Netease => ne.await,
        KaraokeSource::Auto => {
            tokio::pin!(red, ne);
            let (first, second) = tokio::select! {
                first=&mut red=>{if matches!(first,Ok(Some(_))){return first;} (first,ne.await)},
                first=&mut ne=>{if matches!(first,Ok(Some(_))){return first;} (first,red.await)}
            };
            // Only a definitive miss from both services is cacheable.
            if matches!(second, Ok(Some(_))) {
                return second;
            }
            first?;
            second
        }
    }
}

pub async fn find_words(
    http: &reqwest::Client,
    cache: &Path,
    query: &Query,
    isrc: Option<&str>,
    source: KaraokeSource,
    uncensored: bool,
    refresh: bool,
) -> Result<Option<Lyrics>> {
    let id = isrc.filter(|id| isrc_id(id)).unwrap_or("");
    let path = cache.join(format!(
        "words-{source:?}-{uncensored}-{id}-{}.json",
        cache_key(query)
    ));
    if !refresh && let Some(found) = cached(&path) {
        return Ok(found);
    }
    let found = tokio::time::timeout(
        Duration::from_secs(15),
        lookup(http, &Services::default(), query, isrc, source, uncensored),
    )
    .await??;
    write_cache(&path, &found);
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn klyric_includes_spaces_in_the_clock_and_keeps_utf8_boundaries() {
        let lyrics = netease_words("[1000,1300](0,400)Раз(0,200) (0,700)два", false, 4000).unwrap();
        let l = &lyrics.lines[0];
        assert_eq!(l.text, "Раз два");
        assert_eq!(l.words[0].end_ms, Some(1400));
        assert_eq!(l.words[1].at_ms, 1600);
        assert_eq!(&l.text[l.words[1].start..], "два");
        assert_eq!(l.words[1].end_ms, Some(2300));
    }
    #[test]
    fn yrc_keeps_absolute_timing_and_rejects_bad_rows() {
        let l = netease_words("[1800,1200](1900,200,0)A (2600,200,0)B", true, 5000).unwrap();
        assert_eq!(l.lines[0].words[1].at_ms, 2600);
        assert_eq!(l.lines[0].words[0].end_ms, Some(2100));
        for broken in [
            "[1,1](0,11)A",
            "[20,200](0,1)a(0,4294967295)b",
            "[200,30](0,1)a(0,20)b",
        ] {
            assert!(netease_words(broken, false, 100).is_none());
        }
    }
    #[test]
    fn mismatched_lyricsfile_words_do_not_animate() {
        let query = Query {
            title: "Song".into(),
            artist: "Singer".into(),
            album: String::new(),
            duration_ms: 10000,
        };
        let raw=br#"{"version":"1.0","metadata":{"title":"Song","artist":"Singer"},"lines":[{"text":"A B","start_ms":150,"words":[{"text":"Other","start_ms":150},{"text":"B","start_ms":300}]}]}"#;
        assert!(lyricsfile(raw, &query).unwrap().is_none());
    }
}
