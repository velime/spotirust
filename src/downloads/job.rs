//! Saves one song: search, fetch, convert, tag, move into place.
//!
//! Everything happens in a folder of the job's own. The finished file is
//! moved to its place last, so a cancelled or failed job leaves nothing
//! there. Dropping the job's future stops its programs.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, BufReader};
use tokio::process::Command;

use super::matching::{Candidate, choose};
use super::tools::Paths;
use super::{Failure, Order, Quality, Song, Status};
use crate::settings::ProxyConfig;

/// Results asked for. The right one is nearly always among the first few.
const RESULTS: usize = 10;
/// Recordings tried when YouTube refuses the best one.
const TRIES: usize = 3;
const SEARCH_TIMEOUT: Duration = Duration::from_secs(90);
const FETCH_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const CONVERT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const COVER_LIMIT: usize = 8 * 1024 * 1024;
/// What `yt-dlp` prints before each progress line.
const PROGRESS_MARK: &str = "spotirust-progress";

/// What every job shares.
#[derive(Clone)]
pub struct Context {
    pub tools: Paths,
    pub http: crate::http::Http,
    pub proxy: ProxyConfig,
    /// Where the jobs make their folders.
    pub work: PathBuf,
}

/// A job's folder, removed with it.
struct Workspace(PathBuf);

impl Workspace {
    fn new(root: &Path, id: u64) -> std::io::Result<Self> {
        let path = root.join(format!("{id}-{:08x}", rand::random::<u32>()));
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if std::fs::remove_dir_all(&self.0).is_ok() {
            return;
        }
        // Windows keeps the files of a program that was just stopped for a
        // moment longer.
        let path = std::mem::take(&mut self.0);
        std::thread::spawn(move || {
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(250));
                if std::fs::remove_dir_all(&path).is_ok() || !path.exists() {
                    return;
                }
            }
            log::warn!("a download's temporary folder could not be removed");
        });
    }
}

pub async fn run(
    context: &Context,
    order: &Order,
    report: &(dyn Fn(Status) + Send + Sync),
) -> Result<PathBuf, Failure> {
    if order.target.exists() {
        return Ok(order.target.clone());
    }
    let folder = order.target.parent().unwrap_or(Path::new("."));
    tokio::fs::create_dir_all(folder)
        .await
        .map_err(|error| disk(&error))?;
    let work = Workspace::new(&context.work, order.id).map_err(|error| disk(&error))?;

    report(Status::Searching);
    let results = search(context, &order.song).await?;
    let matches = choose(&order.song, &results);
    if matches.is_empty() {
        return Err(Failure::NoMatch);
    }
    let mut sound = Err(Failure::NoMatch);
    for candidate in matches.into_iter().take(TRIES) {
        report(Status::Downloading(0.0));
        sound = fetch(context, order.quality, candidate, &work.0, report).await;
        // Another recording helps only when this one was the trouble.
        if !matches!(sound, Err(Failure::Refused(_))) {
            break;
        }
    }
    let sound = sound?;

    report(Status::Converting);
    let cover = cover(context, &order.song, &work.0).await;
    let made = work.0.join(format!("song.{}", order.quality.extension()));
    let mut command = Command::new(&context.tools.ffmpeg);
    command.args(convert_arguments(order, &sound, cover.as_deref(), &made));
    finish(command, CONVERT_TIMEOUT, |_| {})
        .await
        .map_err(|stopped| stopped.failure())?;
    let target = order.target.clone();
    tokio::task::spawn_blocking(move || place(&made, &target))
        .await
        .map_err(|error| Failure::Tool(error.to_string()))?
        .map_err(|error| disk(&error))?;
    Ok(order.target.clone())
}

/// `yt-dlp` with what every call needs.
fn yt_dlp(context: &Context) -> Command {
    let mut command = Command::new(&context.tools.yt_dlp);
    // The user's own yt-dlp settings must not change what this saves.
    command.args([
        "--ignore-config",
        "--no-warnings",
        "--socket-timeout",
        "20",
        "--retries",
        "3",
    ]);
    if let Some(folder) = context.tools.yt_dlp.parent()
        && super::tools::INSTALLABLE
    {
        command.arg("--cache-dir").arg(folder.join("cache"));
    }
    if let Some(deno) = &context.tools.deno {
        let mut runtime = std::ffi::OsString::from("deno:");
        runtime.push(deno);
        command.arg("--js-runtimes").arg(runtime);
    }
    match &context.proxy {
        ProxyConfig::Off => {
            command.args(["--proxy", ""]);
        }
        ProxyConfig::Http(manual) | ProxyConfig::Socks(manual) => {
            // Not an argument: every program can read those, and this may
            // carry a password.
            let url = manual.url_with_password();
            for name in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
                command.env(name, url.as_str());
            }
        }
        ProxyConfig::System | ProxyConfig::Invalid(_) => {}
    }
    command
}

async fn search(context: &Context, song: &Song) -> Result<Vec<Candidate>, Failure> {
    if let ProxyConfig::Invalid(error) = &context.proxy {
        return Err(Failure::Tool(error.clone()));
    }
    let mut command = yt_dlp(context);
    command
        .args(["--flat-playlist", "--dump-single-json", "--"])
        .arg(format!(
            "ytsearch{RESULTS}:{} - {}",
            song.artist_line(),
            song.title
        ));
    let output = finish(command, SEARCH_TIMEOUT, |_| {})
        .await
        .map_err(|stopped| stopped.failure())?;
    parse_results(&output).ok_or_else(|| Failure::Tool("yt-dlp gave no search results".into()))
}

fn parse_results(json: &str) -> Option<Vec<Candidate>> {
    #[derive(serde::Deserialize)]
    struct Results {
        #[serde(default)]
        entries: Vec<Option<Entry>>,
    }
    #[derive(serde::Deserialize)]
    struct Entry {
        id: String,
        title: Option<String>,
        channel: Option<String>,
        uploader: Option<String>,
        duration: Option<f64>,
        view_count: Option<u64>,
    }
    let results: Results = serde_json::from_str(json).ok()?;
    Some(
        results
            .entries
            .into_iter()
            .flatten()
            .filter(|entry| is_video_id(&entry.id))
            .map(|entry| Candidate {
                id: entry.id,
                title: entry.title.unwrap_or_default(),
                channel: entry.channel.or(entry.uploader).unwrap_or_default(),
                seconds: entry.duration,
                views: entry.view_count.unwrap_or(0),
            })
            .collect(),
    )
}

/// The search also lists channels and playlists.
fn is_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

async fn fetch(
    context: &Context,
    quality: Quality,
    candidate: &Candidate,
    work: &Path,
    report: &(dyn Fn(Status) + Send + Sync),
) -> Result<PathBuf, Failure> {
    let mut command = yt_dlp(context);
    command
        .args(["--no-playlist", "--no-mtime", "--newline", "--progress"])
        // M4A keeps YouTube's AAC as it is; MP3 starts from its best sound.
        .args([
            "--format",
            match quality {
                Quality::M4a => "bestaudio[ext=m4a]/bestaudio/best",
                _ => "bestaudio/best",
            },
        ])
        .arg("--progress-template")
        .arg(format!(
            "download:{PROGRESS_MARK} %(progress.downloaded_bytes)s \
             %(progress.total_bytes)s %(progress.total_bytes_estimate)s"
        ))
        .arg("--output")
        // Named by the recording, so a try after a refused one never
        // continues what that one left.
        .arg(work.join(format!("{}.%(ext)s", candidate.id)))
        .args([
            "--",
            &format!("https://www.youtube.com/watch?v={}", candidate.id),
        ]);
    let mut shown = 0.0;
    finish(command, FETCH_TIMEOUT, |line| {
        // The page shows whole percents, so smaller steps say nothing new.
        if let Some(part) = parse_progress(line)
            && part - shown >= 0.01
        {
            shown = part;
            report(Status::Downloading(part));
        }
    })
    .await
    .map_err(|stopped| stopped.failure())?;
    std::fs::read_dir(work)
        .map_err(|error| disk(&error))?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.file_stem().is_some_and(|stem| stem == &*candidate.id)
                && path
                    .extension()
                    .is_some_and(|ext| ext != "part" && ext != "ytdl")
        })
        .ok_or_else(|| Failure::Tool("yt-dlp saved nothing".into()))
}

/// How much of the sound has arrived, from a line of `yt-dlp`'s progress.
fn parse_progress(line: &str) -> Option<f32> {
    let mut numbers = line
        .trim()
        .strip_prefix(PROGRESS_MARK)?
        .split_whitespace()
        .map(|number| number.parse::<f64>().ok());
    let received = numbers.next()??;
    // The exact size, or else its estimate. Either may be "NA".
    let total = numbers.flatten().find(|total| *total > 0.0)?;
    Some((received / total).clamp(0.0, 1.0) as f32)
}

/// The song's cover, if it can be had. A file without one is still good.
async fn cover(context: &Context, song: &Song, work: &Path) -> Option<PathBuf> {
    let url = song.cover.as_deref()?;
    let result = async {
        let mut response = context
            .http
            .client()
            .map_err(anyhow::Error::msg)?
            .get(url)
            .send()
            .await?
            .error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            anyhow::ensure!(bytes.len() + chunk.len() <= COVER_LIMIT, "too large");
            bytes.extend_from_slice(&chunk);
        }
        // ffmpeg fails the whole song over a picture it cannot read.
        image::guess_format(&bytes)?;
        let path = work.join("cover");
        tokio::fs::write(&path, bytes).await?;
        anyhow::Ok(path)
    }
    .await;
    result
        .inspect_err(|error| log::warn!("a download goes without its cover: {error:#}"))
        .ok()
}

fn convert_arguments(
    order: &Order,
    sound: &Path,
    cover: Option<&Path>,
    made: &Path,
) -> Vec<std::ffi::OsString> {
    let song = &order.song;
    let mut arguments: Vec<std::ffi::OsString> =
        ["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"]
            .map(Into::into)
            .to_vec();
    arguments.push(sound.into());
    if let Some(cover) = cover {
        arguments.push("-i".into());
        arguments.push(cover.into());
    }
    let mut add = |more: &[&str]| arguments.extend(more.iter().map(Into::into));
    add(&["-map", "0:a:0"]);
    if cover.is_some() {
        add(&[
            "-map",
            "1:v:0",
            "-c:v",
            "mjpeg",
            "-disposition:v:0",
            "attached_pic",
        ]);
    }
    match order.quality.mp3_bitrate() {
        // Windows reads version 2.3 tags, not 2.4.
        Some(rate) => add(&["-c:a", "libmp3lame", "-b:a", rate, "-id3v2_version", "3"]),
        None if sound.extension().is_some_and(|ext| ext == "m4a") => add(&["-c:a", "copy"]),
        None => add(&["-c:a", "aac", "-b:a", "256k"]),
    }
    add(&["-map_metadata", "-1"]);
    let number = |number: Option<u32>| number.map(|n| n.to_string()).unwrap_or_default();
    for (name, value) in [
        ("title", song.title.clone()),
        ("artist", song.artist_line()),
        ("album", song.album.clone()),
        ("album_artist", song.album_artists.join(", ")),
        ("track", number(song.track_number)),
        ("disc", number(song.disc_number)),
        ("date", song.year.clone().unwrap_or_default()),
    ] {
        if !value.is_empty() {
            add(&["-metadata", &format!("{name}={value}")]);
        }
    }
    arguments.push(made.into());
    arguments
}

/// Moves the finished file to `target`, which may be on another drive. The
/// name appears only once the file is whole.
fn place(made: &Path, target: &Path) -> std::io::Result<()> {
    if std::fs::rename(made, target).is_ok() {
        return Ok(());
    }
    let mut part = target.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    std::fs::copy(made, &part)
        .and_then(|_| std::fs::rename(&part, target))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&part);
        })
}

fn disk(error: &std::io::Error) -> Failure {
    match error.kind() {
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => Failure::DiskFull,
        _ => Failure::Folder(error.to_string()),
    }
}

/// Why a program did not finish its work.
#[derive(Debug)]
enum Stopped {
    NotStarted(std::io::Error),
    TimedOut,
    /// It failed, with what it wrote about that.
    Failed(String),
}

impl Stopped {
    fn failure(self) -> Failure {
        match self {
            Self::NotStarted(error) => Failure::Tool(error.to_string()),
            Self::TimedOut => Failure::Offline,
            Self::Failed(text) => explain(&text),
        }
    }
}

/// Sorts a program's own words into what the user can do about it.
fn explain(text: &str) -> Failure {
    let lower = text.to_lowercase();
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| lower.contains(phrase));
    let reason = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
        .trim()
        .trim_start_matches("ERROR: ")
        .chars()
        .take(200)
        .collect::<String>();
    if says(&["no space left", "errno 28", "not enough space"]) {
        Failure::DiskFull
    } else if says(&[
        "getaddrinfo",
        "failed to resolve",
        "timed out",
        "connection refused",
        "connection reset",
        "connection aborted",
        "network is unreachable",
        "unable to connect to proxy",
        "winerror 100",
    ]) {
        Failure::Offline
    } else if says(&[
        "[youtube]",
        "http error 4",
        "sign in to confirm",
        "video unavailable",
    ]) {
        Failure::Refused(reason)
    } else {
        Failure::Tool(reason)
    }
}

/// Runs `command` without a window and returns what it printed. `line`
/// hears each line as it comes. The program and all it started end with
/// this future.
async fn finish(
    mut command: Command,
    limit: Duration,
    mut line: impl FnMut(&str) + Send,
) -> Result<String, Stopped> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let (mut child, _bond) = crate::soloist::owned::spawn(command)
        .await
        .map_err(Stopped::NotStarted)?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let work = async {
        let mut output = String::new();
        let read = async {
            let mut reader = BufReader::new(stdout);
            let mut bytes = Vec::new();
            while reader.read_until(b'\n', &mut bytes).await? > 0 {
                let text = String::from_utf8_lossy(&bytes);
                line(text.trim_end());
                output.push_str(&text);
                bytes.clear();
            }
            std::io::Result::Ok(())
        };
        let mut errors = Vec::new();
        let (read, complained) = tokio::join!(read, stderr.read_to_end(&mut errors));
        read.and(complained.map(drop))
            .map_err(Stopped::NotStarted)?;
        let status = child.wait().await.map_err(Stopped::NotStarted)?;
        if status.success() {
            Ok(output)
        } else {
            let text = String::from_utf8_lossy(&errors).into_owned();
            log::warn!("a download's program ended with {status}: {}", text.trim());
            Err(Stopped::Failed(text))
        }
    };
    tokio::time::timeout(limit, work)
        .await
        .unwrap_or(Err(Stopped::TimedOut))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(quality: Quality) -> Order {
        Order {
            id: 1,
            song: Song {
                title: "Song = \"One\"".into(),
                artists: vec!["Artist".into(), "Guest".into()],
                album: "Album".into(),
                track_number: Some(3),
                year: Some("2017".into()),
                ..Song::default()
            },
            quality,
            target: "out".into(),
        }
    }

    fn arguments(quality: Quality, sound: &str, cover: bool) -> Vec<String> {
        convert_arguments(
            &order(quality),
            Path::new(sound),
            cover.then_some(Path::new("cover")),
            Path::new("made"),
        )
        .into_iter()
        .map(|argument| argument.into_string().unwrap())
        .collect()
    }

    fn follows(arguments: &[String], pair: [&str; 2]) -> bool {
        arguments.windows(2).any(|window| window == pair)
    }

    #[test]
    fn progress_reads_the_size_or_its_estimate() {
        let line = |rest: &str| format!("{PROGRESS_MARK} {rest}\r");
        assert_eq!(parse_progress(&line("50 200 NA")), Some(0.25));
        assert_eq!(parse_progress(&line("50 NA 100.0")), Some(0.5));
        assert_eq!(parse_progress(&line("300 200 NA")), Some(1.0));
        assert_eq!(parse_progress(&line("50 NA NA")), None);
        assert_eq!(parse_progress(&line("NA NA NA")), None);
        assert_eq!(parse_progress("[download] Destination: x"), None);
    }

    #[test]
    fn search_results_keep_only_videos() {
        let json = r#"{"entries":[
            {"id":"dQw4w9WgXcQ","title":"Song","channel":"Artist - Topic","duration":180.0,"view_count":5},
            {"id":"UCuAXFkgsw1L7xaCfnd5JJOw","title":"Artist","duration":null},
            null,
            {"id":"--help-----","title":null,"uploader":"Someone","duration":12}]}"#;
        let results = parse_results(json).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].channel, "Artist - Topic");
        assert_eq!(results[0].seconds, Some(180.0));
        assert_eq!(results[1].channel, "Someone");
        assert_eq!(parse_results("not json"), None);
    }

    #[test]
    fn mp3_is_encoded_and_tagged() {
        let made = arguments(Quality::Mp3At192, "sound.webm", true);
        assert!(follows(&made, ["-b:a", "192k"]));
        assert!(follows(&made, ["-id3v2_version", "3"]));
        assert!(follows(&made, ["-metadata", "title=Song = \"One\""]));
        assert!(follows(&made, ["-metadata", "artist=Artist, Guest"]));
        assert!(follows(&made, ["-metadata", "track=3"]));
        assert!(follows(&made, ["-disposition:v:0", "attached_pic"]));
        assert!(!made.iter().any(|a| a.starts_with("disc=")));
        assert_eq!(made.last().unwrap(), "made");
    }

    #[test]
    fn m4a_keeps_youtubes_aac_and_converts_the_rest() {
        assert!(follows(
            &arguments(Quality::M4a, "sound.m4a", false),
            ["-c:a", "copy"]
        ));
        let converted = arguments(Quality::M4a, "sound.webm", false);
        assert!(follows(&converted, ["-c:a", "aac"]));
        assert!(!converted.iter().any(|a| a == "1:v:0"));
    }

    #[test]
    fn a_programs_words_become_a_reason() {
        for (text, failure) in [
            (
                "ERROR: [youtube] abc: Video unavailable\n",
                Failure::Refused("[youtube] abc: Video unavailable".into()),
            ),
            (
                "ERROR: [youtube] abc: Unable to download: [Errno 11001] getaddrinfo failed",
                Failure::Offline,
            ),
            (
                "OSError: [Errno 28] No space left on device",
                Failure::DiskFull,
            ),
            ("Traceback\nboom\n\n", Failure::Tool("boom".into())),
        ] {
            assert_eq!(explain(text), failure, "{text}");
        }
    }

    #[test]
    fn a_finished_file_replaces_nothing_half_written() {
        let work = Workspace::new(&std::env::temp_dir(), 7).unwrap();
        let (made, target) = (work.0.join("made"), work.0.join("Song.mp3"));
        std::fs::write(&made, b"song").unwrap();
        place(&made, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"song");
        assert!(!made.exists());
        assert!(place(&made, &work.0.join("gone/Song.mp3")).is_err());
        let path = work.0.clone();
        drop(work);
        assert!(!path.exists());
    }

    /// Cancelling drops the future; the program must go with it.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_dropped_job_stops_its_program() {
        let mut command = Command::new("cmd");
        // A child of its own, as yt-dlp's launcher has.
        command.args(["/c", "ping -n 30 127.0.0.1"]);
        let started = std::time::Instant::now();
        let stopped = finish(command, Duration::from_millis(700), |_| {}).await;
        assert!(matches!(stopped, Err(Stopped::TimedOut)));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_programs_lines_and_failure_are_heard() {
        let mut heard = Vec::new();
        let mut command = Command::new("cmd");
        command.args(["/c", "echo one& echo two"]);
        let output = finish(command, Duration::from_secs(20), |line| {
            heard.push(line.to_owned());
        })
        .await
        .unwrap();
        assert_eq!(heard, ["one", "two"]);
        assert!(output.contains("two"));

        let mut command = Command::new("cmd");
        command.args(["/c", "echo boom 1>&2& exit 3"]);
        let stopped = finish(command, Duration::from_secs(20), |_| {}).await;
        assert!(matches!(stopped, Err(Stopped::Failed(text)) if text.contains("boom")));
    }

    /// The whole way with the real programs and YouTube: two songs at once,
    /// one cancelled midway, one that does not exist. Kevin MacLeod's music
    /// is free to download under CC BY.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "fetches the programs (190 MB) and two songs; set SPOTIRUST_DOWNLOAD_TEST_DIR"]
    async fn real_songs_are_saved_cancelled_and_refused() {
        let root = PathBuf::from(std::env::var_os("SPOTIRUST_DOWNLOAD_TEST_DIR").unwrap());
        let proxy = ProxyConfig::System;
        let http = crate::http::Http::from_proxy(&proxy).unwrap();
        let tools = super::super::tools::install(&http, &root.join("tools"), &|_, _| {})
            .await
            .unwrap();
        let context = Context {
            tools,
            http,
            proxy,
            work: root.join("work"),
        };
        let song = |title: &str, seconds: u32, cover: &str| Song {
            title: title.into(),
            artists: vec!["Kevin MacLeod".into()],
            album: title.into(),
            track_number: Some(1),
            duration_ms: seconds * 1000,
            cover: Some(format!("https://i.scdn.co/image/{cover}")),
            ..Song::default()
        };
        let order = |id, song: Song, quality: Quality| Order {
            id,
            target: root.join("music").join(song.file_name(quality)),
            song,
            quality,
        };
        let monkeys = song(
            "Monkeys Spinning Monkeys",
            125,
            "ab67616d0000b273acb1efcb2a512e7572d012ea",
        );
        let snitch = song(
            "Sneaky Snitch",
            137,
            "ab67616d0000b273c62e9e74c64694559061bdc6",
        );
        let said = std::sync::Mutex::new(Vec::new());
        let report = |status| said.lock().unwrap().push(status);
        let quiet = |_| {};
        let (first, second) = (
            order(1, monkeys.clone(), Quality::Mp3At320),
            order(2, snitch, Quality::M4a),
        );
        let (one, two) = tokio::join!(
            run(&context, &first, &report),
            run(&context, &second, &quiet)
        );
        for made in [one.unwrap(), two.unwrap()] {
            assert!(std::fs::metadata(&made).unwrap().len() > 500_000);
        }
        let said = said.into_inner().unwrap();
        assert_eq!(said.first(), Some(&Status::Searching));
        assert_eq!(said.last(), Some(&Status::Converting));

        // Saved already, so it answers at once, without a word.
        let again = |_| panic!("nothing is fetched twice");
        run(&context, &first, &again).await.unwrap();

        // Cancelled once the sound is on its way.
        let cancelled = Order {
            target: root.join("music").join("cancelled.mp3"),
            ..order(3, monkeys, Quality::Mp3At128)
        };
        let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
        let work = context.work.clone();
        let task = tokio::spawn({
            let (context, order) = (context.clone(), cancelled.clone());
            async move {
                let report = move |status| {
                    let _ = tell.send(status);
                };
                run(&context, &order, &report).await
            }
        });
        while !matches!(told.recv().await, Some(Status::Downloading(_)) | None) {}
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        for _ in 0..40 {
            if std::fs::read_dir(&work).unwrap().next().is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);
        assert!(!cancelled.target.exists());

        let unknown = song("Zxqvw Plombir Qwfpgj Nonesuch", 61, "none");
        let unknown = order(4, unknown, Quality::Mp3At320);
        assert_eq!(run(&context, &unknown, &quiet).await, Err(Failure::NoMatch));
    }
}
