//! Import Spotify's Extended Streaming History. We only decode song fields,
//! never archive paths, device information, IP addresses or usernames.
use super::{Credit, Listen, Log, Song, month_of};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;

const FILE_LIMIT: u64 = 128 << 20;
const TOTAL_LIMIT: u64 = 768 << 20;
const INVALID: &str =
    "Не удалось прочитать историю. Выбери ZIP Spotify или файлы Streaming_History_Audio*.json.";
const LARGE: &str = "Слишком большой архив. Раздели импорт на несколько файлов JSON.";

#[derive(Deserialize)]
struct Entry {
    ts: Option<String>,
    ms_played: Option<i64>,
    spotify_track_uri: Option<String>,
    master_metadata_track_name: Option<String>,
    master_metadata_album_artist_name: Option<String>,
    master_metadata_album_album_name: Option<String>,
}

#[derive(Default)]
struct Data {
    // The exported time is the end of the play. A repeated file must not
    // multiply the figures, but two distinct plays of one track must survive.
    events: BTreeMap<(i64, Arc<str>), u32>,
    songs: HashMap<Arc<str>, Song>,
    skipped: usize,
    remaining: u64,
}

impl Data {
    fn parse(&mut self, stream: impl Read) -> Result<(), &'static str> {
        let max = self.remaining.min(FILE_LIMIT);
        let mut bytes = Vec::new();
        stream
            .take(max + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| INVALID)?;
        if bytes.len() as u64 > max {
            return Err(LARGE);
        }
        self.remaining -= bytes.len() as u64;
        let entries: Vec<Entry> =
            serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
                .map_err(|_| INVALID)?;
        for entry in entries {
            self.skipped += 1;
            let (Some(uri), Some(title), Some(at), Some(ms)) = (
                entry.spotify_track_uri,
                entry.master_metadata_track_name,
                entry.ts.and_then(|ts| ts.parse::<jiff::Timestamp>().ok()),
                entry.ms_played.and_then(|ms| u32::try_from(ms).ok()),
            ) else {
                continue;
            };
            let Some(id) = uri.strip_prefix("spotify:track:") else {
                continue;
            };
            if id.len() != 22
                || !id.bytes().all(|c| c.is_ascii_alphanumeric())
                || title.trim().is_empty()
                || ms == 0
                || at.as_second() < 0
            {
                continue;
            }
            self.skipped -= 1;
            let uri = if let Some((uri, _)) = self.songs.get_key_value(uri.as_str()) {
                uri.clone()
            } else {
                let uri: Arc<str> = uri.into();
                self.songs.insert(
                    uri.clone(),
                    Song {
                        name: title,
                        artists: entry
                            .master_metadata_album_artist_name
                            .filter(|s| !s.is_empty())
                            .into_iter()
                            .map(|name| Credit { id: None, name })
                            .collect(),
                        album: entry.master_metadata_album_album_name.unwrap_or_default(),
                        // Exports give playback time, not track length.
                        ..Default::default()
                    },
                );
                uri
            };
            let heard = self.events.entry((at.as_second(), uri)).or_default();
            *heard = (*heard).max(ms);
        }
        Ok(())
    }

    fn read(paths: Vec<PathBuf>) -> Result<Self, &'static str> {
        let mut data = Self {
            remaining: TOTAL_LIMIT,
            ..Self::default()
        };
        for path in paths {
            let file = std::fs::File::open(&path).map_err(|_| INVALID)?;
            if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
            {
                let mut zip = zip::ZipArchive::new(file).map_err(|_| INVALID)?;
                for index in 0..zip.len() {
                    let entry = zip.by_index(index).map_err(|_| INVALID)?;
                    let name = entry
                        .name()
                        .map_err(|_| INVALID)?
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if name.starts_with("streaming_history_audio") && name.ends_with(".json") {
                        data.parse(entry)?;
                    }
                }
            } else {
                data.parse(file)?;
            }
        }
        if data.events.is_empty() {
            return Err(
                "Нет треков Spotify. Нужна расширенная история прослушиваний (Extended Streaming History).",
            );
        }
        Ok(data)
    }

    fn merge(&self, log: &mut Log) -> usize {
        let mut inserted = Vec::new();
        let mut replaced = HashSet::new();
        for ((end, uri), &ms) in &self.events {
            let begin = *end - i64::from(ms / 1000);
            let mut known = false;
            // Measured events are stored by start, API estimates can be
            // reported at either end. Look only at the two boundaries.
            for at in [begin, *end] {
                let first = log.listens.partition_point(|l| l.at < at - 2);
                for (offset, held) in log.listens[first..]
                    .iter()
                    .take_while(|l| l.at <= at + 2)
                    .enumerate()
                {
                    if held.uri != *uri {
                        continue;
                    }
                    if held.heard_ms.is_none() {
                        if replaced.insert(first + offset) {
                            log.changed.insert(month_of(held.at));
                        }
                    } else if (held.at - begin).abs() <= 2 {
                        known = true;
                    }
                }
            }
            if known {
                continue;
            }
            let saved = if let Some((held, _)) = log.songs.get_key_value(uri.as_ref()) {
                held.clone()
            } else {
                log.remember(uri, self.songs[uri].clone())
            };
            inserted.push(Listen {
                at: begin,
                uri: saved,
                heard_ms: Some(ms),
            });
            log.changed.insert(month_of(begin));
        }
        let count = inserted.len();
        if count > 0 || !replaced.is_empty() {
            let mut i = 0;
            log.listens.retain(|_| {
                i += 1;
                !replaced.contains(&(i - 1))
            });
            log.listens.extend(inserted);
            log.listens.sort_by_key(|l| l.at);
            log.revision = log.revision.wrapping_add(1);
        }
        count
    }
}

struct Prepared {
    revision: u64,
    data: Data,
    merged: Log,
    added: usize,
    months: Vec<(String, Vec<u8>)>,
}
type Job = JoinHandle<Result<Option<Prepared>, &'static str>>;

fn prepare(data: Data, mut log: Log) -> Result<Option<Prepared>, &'static str> {
    let revision = log.revision();
    let added = data.merge(&mut log);
    let mut months = vec![];
    for name in std::mem::take(&mut log.changed) {
        let bytes =
            serde_json::to_vec(&log.month(&name)).map_err(|_| "Не удалось подготовить историю.")?;
        months.push((name, bytes));
    }
    Ok(Some(Prepared {
        revision,
        data,
        merged: log,
        added,
        months,
    }))
}

#[derive(Default)]
pub struct Import {
    job: Option<Job>,
    account: Option<String>,
    pub message: String,
}

impl Import {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn pick(&mut self, log: &Log, account: Option<String>) {
        if self.busy() {
            return;
        }
        if !log.loaded {
            self.message = "Дождись загрузки локальной статистики.".into();
            return;
        }
        let snapshot = log.clone();
        self.account = account;
        self.message = "Выбери ZIP или несколько файлов JSON…".into();
        self.job = Some(std::thread::spawn(move || {
            let paths = rfd::FileDialog::new()
                .set_title("Spotify · Extended Streaming History")
                .add_filter("История Spotify", &["zip", "json"])
                .pick_files();
            let Some(paths) = paths else { return Ok(None) };
            prepare(Data::read(paths)?, snapshot)
        }));
    }

    pub fn poll(
        &mut self,
        log: &mut Log,
        files: &fastframe_file::Writer,
        account: Option<&str>,
    ) -> bool {
        if self.account.as_deref() != account {
            *self = Self::default();
            return false;
        }
        if !self.job.as_ref().is_some_and(|j| j.is_finished()) {
            return false;
        }
        let result = self.job.take().unwrap().join().unwrap_or(Err(INVALID));
        match result {
            Err(error) => self.message = error.to_owned(),
            Ok(None) => self.message.clear(),
            Ok(Some(ready)) => {
                // A song may have finished while the picker was open.
                if ready.revision != log.revision() {
                    let snapshot = log.clone();
                    self.job = Some(std::thread::spawn(move || prepare(ready.data, snapshot)));
                    return false;
                }
                for (name, bytes) in ready.months {
                    files.write(
                        &log.folder.join(format!("{name}.json")),
                        bytes,
                        fastframe_file::Access::Private,
                    );
                }
                *log = ready.merged;
                self.message = format!(
                    "Записей в архиве — {}. Добавлено или уточнено — {}. Пропущено — {}.",
                    ready.data.events.len(),
                    ready.added,
                    ready.data.skipped
                );
                return true;
            }
        }
        false
    }
}

/// Uses the existing Recent tab's cursor. A batch is explicit, paced, and
/// ends on an empty page, a repeated cursor, a request error or user stop.
#[derive(Default)]
pub struct Sync {
    pub active: bool,
    pub account: Option<String>,
    pub message: String,
    next: Option<std::time::Instant>,
    processed: usize,
    cursors: HashSet<String>,
    pub more: bool,
}
impl Sync {
    pub fn start(&mut self, account: Option<String>) {
        *self = Self {
            active: true,
            account,
            message: "Запрашиваю историю Spotify…".into(),
            ..Default::default()
        };
    }
    pub fn ready(&mut self) -> bool {
        if self
            .next
            .is_some_and(|time| time <= std::time::Instant::now())
        {
            self.next = None;
            true
        } else {
            false
        }
    }
    pub fn stop(&mut self) {
        if self.active {
            self.active = false;
            self.message = format!(
                "Синхронизация остановлена. Получено записей — {}.",
                self.processed
            );
        }
    }
    pub fn received(&mut self, fresh: usize, cursor: Option<&str>) {
        if !self.active {
            return;
        }
        self.processed += fresh;
        if fresh == 0
            || !cursor
                .is_some_and(|value| !value.is_empty() && self.cursors.insert(value.to_owned()))
        {
            self.active = false;
            self.message = format!(
                "Spotify вернул {} записей. Более старые прослушивания можно добавить из архива.",
                self.processed
            );
        } else if self.cursors.len() >= 20 {
            self.active = false;
            self.more = true;
            self.message = format!(
                "Получено записей — {}. Можно продолжить загрузку.",
                self.processed
            );
        } else {
            self.message = format!("Загрузка из Spotify · {} записей", self.processed);
            self.next = Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    const URI: &str = "spotify:track:0123456789ABCDEFGHIJKL";
    const SAMPLE: &str = r#"[
    {"ts":"2022-01-01T00:00:15Z","ms_played":45000,"spotify_track_uri":"spotify:track:0123456789ABCDEFGHIJKL","master_metadata_track_name":"One","master_metadata_album_artist_name":"Singer","master_metadata_album_album_name":"Record","username":"omit this","ip_addr":"omit this"},
    {"ts":"2022-01-01T00:00:15Z","ms_played":45000,"spotify_track_uri":"spotify:track:0123456789ABCDEFGHIJKL","master_metadata_track_name":"One"},
    {"ts":"2022-01-01T00:01:00Z","ms_played":45000,"spotify_track_uri":"spotify:track:0123456789ABCDEFGHIJKL","master_metadata_track_name":"One"},
    {"ts":"2022-01-01T00:01:05Z","ms_played":3000,"spotify_track_uri":null,"episode_name":"Podcast"},
    {"ts":"bad","ms_played":-1,"spotify_track_uri":"spotify:track:0123456789ABCDEFGHIJKL","master_metadata_track_name":"Bad"}
    ]"#;
    fn data() -> Data {
        let mut data = Data {
            remaining: TOTAL_LIMIT,
            ..Default::default()
        };
        data.parse(SAMPLE.as_bytes()).unwrap();
        data
    }
    #[test]
    fn extended_history_keeps_repeats_and_only_musical_fields() {
        let mut log = Log::default();
        let data = data();
        assert_eq!(data.skipped, 2);
        assert_eq!(data.merge(&mut log), 2);
        assert_eq!(data.merge(&mut log), 0);
        assert_eq!(log.listens().len(), 2);
        assert_eq!(log.song(URI).unwrap().artist_names(), "Singer");
        assert_eq!(log.listens()[0].heard_ms, Some(45_000));
        assert_eq!(log.month("2021-12").listens.len(), 1);
        assert_eq!(log.month("2022-01").listens.len(), 1);
        assert!(
            !serde_json::to_string(&log.month("2021-12"))
                .unwrap()
                .contains("omit this")
        );
    }
    #[test]
    fn exported_time_replaces_estimates_preserving_cover_and_measured_play() {
        let mut log = Log::default();
        let data = data();
        let end = data.events.keys().next().unwrap().0;
        let mut song = data.songs[URI].clone();
        song.image = Some("cover".to_owned());
        log.take(URI, song, end, None);
        assert_eq!(data.merge(&mut log), 2);
        assert_eq!(log.listens().len(), 2);
        assert!(log.listens().iter().all(|l| l.heard_ms == Some(45000)));
        assert_eq!(log.song(URI).unwrap().image.as_deref(), Some("cover"));
        let mut log = Log::default();
        log.add(URI, data.songs[URI].clone(), end - 45, 44_000);
        assert_eq!(data.merge(&mut log), 1);
        assert_eq!(log.listens()[0].heard_ms, Some(44_000));
    }
    #[test]
    fn zip_and_json_selection_never_extracts_and_ignores_non_history_files() {
        let temp =
            std::env::temp_dir().join(format!("spotifast-history-import-{}", std::process::id()));
        std::fs::create_dir_all(&temp).unwrap();
        let zip_path = temp.join("Export.ZIP");
        let json_path = temp.join("Audio.json");
        let mut out = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        for (name, content) in [
            (
                "Spotify Extended Streaming History/Streaming_History_Audio_2022_0.json",
                SAMPLE,
            ),
            ("account.json", "{"),
            ("Streaming_History_Video_0.json", "invalid"),
        ] {
            out.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            out.write_all(content.as_bytes()).unwrap();
        }
        drop(out.finish().unwrap());
        std::fs::write(&json_path, SAMPLE).unwrap();
        let data = Data::read(vec![zip_path.clone(), json_path.clone()]).unwrap();
        assert_eq!(data.skipped, 4);
        assert_eq!(data.events.len(), 2);
        assert_eq!(std::fs::read_dir(&temp).unwrap().count(), 2);
        std::fs::remove_file(zip_path).unwrap();
        std::fs::remove_file(json_path).unwrap();
        std::fs::remove_dir(temp).unwrap();
    }
    #[test]
    fn sync_ends_on_repeat_empty_stop_and_batch_limit() {
        let mut sync = Sync::default();
        sync.start(None);
        sync.received(50, Some("one"));
        assert!(sync.active);
        assert!(!sync.ready());
        sync.received(50, Some("one"));
        assert!(!sync.active);
        sync.start(None);
        sync.received(0, Some("two"));
        assert!(!sync.active);
        sync.start(None);
        sync.stop();
        sync.received(50, Some("two"));
        assert!(!sync.active);
        sync.start(None);
        for i in 0..20 {
            sync.received(50, Some(&i.to_string()));
        }
        assert!(!sync.active);
        assert!(sync.more);
    }
}
