//! Plays the uncensored recording of a song Spotify has only censored.
//!
//! [`catalogue`] knows which songs have one and where it is, the
//! [`Service`] here fetches the list and the recordings, and [`swap`] puts
//! a recording in the original's place on its way to the output. Whatever
//! goes wrong, the original plays on.

pub mod catalogue;
pub mod swap;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

use crate::http::Http;
use catalogue::Catalogue;

const SOURCE: &str =
    "https://raw.githubusercontent.com/Kochan29k/spotify-anticensor-addons/main/data/";
const SONGS: &str = "merged.json";
const MATCHES: &str = "spotify-matches.json";
/// How long the list is used before a newer one is asked for.
const REFRESH_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// After a failed attempt at the list, how long songs go without asking.
const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);
const LIST_LIMIT: usize = 16 * 1024 * 1024;
const RECORDING_LIMIT: usize = 80 * 1024 * 1024;
const RECORDING_TIMEOUT: Duration = Duration::from_secs(120);
/// Recordings kept on disk, the ones heard last first.
const CACHE_LIMIT: u64 = 300 * 1024 * 1024;

/// A song the player is about to play or plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wanted {
    pub uri: String,
    pub title: String,
    pub artists: Vec<String>,
    pub duration_ms: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum Found {
    Working,
    /// Nothing for this song, or nothing that fits it.
    Nothing,
    Ready(PathBuf),
}

struct Network {
    http: Http,
    runtime: tokio::runtime::Handle,
}

struct Loaded {
    catalogue: Arc<Catalogue>,
    at: SystemTime,
}

/// Shared by the player, which asks and listens, and the runtime, which
/// fetches.
pub struct Service {
    folder: PathBuf,
    network: Mutex<Option<Network>>,
    songs: Mutex<HashMap<String, Found>>,
    list: tokio::sync::Mutex<Option<Loaded>>,
    failed_at: Mutex<Option<SystemTime>>,
}

impl std::fmt::Debug for Service {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Service")
            .field("folder", &self.folder)
            .finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn age(time: SystemTime) -> Duration {
    SystemTime::now().duration_since(time).unwrap_or_default()
}

pub(crate) fn check_local(path: &Path, duration_ms: u32) -> Result<(), &'static str> {
    let length = swap::length_ms(path).map_err(|_| "Не удалось декодировать файл.")?;
    if duration_ms == 0 || length.abs_diff(duration_ms) > swap::LENGTH_TOLERANCE_MS {
        return Err("Длительность отличается более чем на 3 секунды.");
    }
    Ok(())
}

impl Service {
    /// Local overrides take precedence, without placing the files in the managed cache.
    pub fn with_files(
        folder: PathBuf,
        files: &std::collections::BTreeMap<String, PathBuf>,
    ) -> Arc<Self> {
        let service = Self::new(folder);
        lock(&service.songs).extend(
            files
                .iter()
                .filter(|(uri, path)| uri.starts_with("spotify:track:") && path.is_absolute())
                .map(|(uri, path)| (uri.clone(), Found::Ready(path.clone()))),
        );
        service
    }

    /// Does nothing until [`Self::connect`].
    pub fn new(folder: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            folder,
            network: Mutex::new(None),
            songs: Mutex::default(),
            list: tokio::sync::Mutex::new(None),
            failed_at: Mutex::new(None),
        })
    }

    pub fn connect(&self, http: Http, runtime: tokio::runtime::Handle) {
        *lock(&self.network) = Some(Network { http, runtime });
    }

    /// Looks for `song`'s recording, once. Safe to call from any thread.
    pub fn want(self: &Arc<Self>, song: Wanted) {
        if !song.uri.starts_with("spotify:track:") {
            return;
        }
        let network = lock(&self.network);
        let Some(Network { http, runtime }) = &*network else {
            return;
        };
        match lock(&self.songs).entry(song.uri.clone()) {
            std::collections::hash_map::Entry::Occupied(_) => return,
            std::collections::hash_map::Entry::Vacant(entry) => entry.insert(Found::Working),
        };
        let (service, http) = (Arc::clone(self), http.clone());
        runtime.spawn(async move {
            let found = match service.find(&http, &song).await {
                Ok(Some(path)) => Some(Found::Ready(path)),
                Ok(None) => Some(Found::Nothing),
                Err(error) => {
                    log::warn!("no uncensored recording: {error:#}");
                    None
                }
            };
            let mut songs = lock(&service.songs);
            match found {
                Some(found) => songs.insert(song.uri, found),
                // The next play asks again.
                None => songs.remove(&song.uri),
            };
        });
    }

    /// The recording to play for `uri`, once it is on disk.
    pub fn ready(&self, uri: &str) -> Option<PathBuf> {
        match lock(&self.songs).get(uri) {
            Some(Found::Ready(path)) => Some(path.clone()),
            _ => None,
        }
    }

    /// `uri`'s recording could not be played: the original it is.
    fn refuse(&self, uri: &str) {
        lock(&self.songs).insert(uri.to_owned(), Found::Nothing);
    }

    async fn find(&self, http: &Http, song: &Wanted) -> Result<Option<PathBuf>> {
        let Some(catalogue) = self.catalogue(http).await else {
            anyhow::bail!("the list is not available");
        };
        let Some(url) = catalogue.find(song) else {
            return Ok(None);
        };
        let path = self.recording(http, url).await?;
        let wanted = song.duration_ms;
        let checked = path.clone();
        let length = tokio::task::spawn_blocking(move || swap::length_ms(&checked)).await?;
        match length {
            Ok(length) if length.abs_diff(wanted) <= swap::LENGTH_TOLERANCE_MS => Ok(Some(path)),
            Ok(length) => {
                log::info!("an uncensored recording is {length} ms long, not {wanted}: skipped");
                Ok(None)
            }
            Err(error) => {
                // Damaged on the way, perhaps: another play fetches it anew.
                let _ = tokio::fs::remove_file(&path).await;
                Err(error)
            }
        }
    }

    /// The list: the one in memory while it is fresh, then the network's,
    /// then whatever is on disk.
    async fn catalogue(&self, http: &Http) -> Option<Arc<Catalogue>> {
        let mut list = self.list.lock().await;
        if let Some(loaded) = &*list
            && age(loaded.at) < REFRESH_AFTER
        {
            return Some(Arc::clone(&loaded.catalogue));
        }
        let saved = self.saved_list().await;
        let fresh = saved
            .as_ref()
            .is_some_and(|saved| age(saved.at) < REFRESH_AFTER);
        let waiting = lock(&self.failed_at).is_some_and(|at| age(at) < RETRY_AFTER);
        let loaded = if fresh || waiting {
            saved
        } else {
            match self.fetch_list(http).await {
                Ok(loaded) => Some(loaded),
                Err(error) => {
                    log::warn!("the list of uncensored songs was not updated: {error:#}");
                    *lock(&self.failed_at) = Some(SystemTime::now());
                    saved
                }
            }
        };
        if let Some(loaded) = loaded {
            *list = Some(loaded);
        }
        list.as_ref().map(|loaded| Arc::clone(&loaded.catalogue))
    }

    async fn saved_list(&self) -> Option<Loaded> {
        let folder = self.folder.clone();
        tokio::task::spawn_blocking(move || {
            let songs = folder.join(SONGS);
            let at = std::fs::metadata(&songs).ok()?.modified().ok()?;
            let songs = std::fs::read(songs).ok()?;
            let matches = std::fs::read(folder.join(MATCHES)).ok()?;
            let catalogue = Arc::new(Catalogue::parse(&songs, &matches).ok()?);
            Some(Loaded { catalogue, at })
        })
        .await
        .ok()?
    }

    async fn fetch_list(&self, http: &Http) -> Result<Loaded> {
        let limit = Duration::from_secs(30);
        let songs = fetch(http, &format!("{SOURCE}{SONGS}"), LIST_LIMIT, limit).await?;
        let matches = fetch(http, &format!("{SOURCE}{MATCHES}"), LIST_LIMIT, limit).await?;
        let folder = self.folder.clone();
        tokio::task::spawn_blocking(move || {
            // Read before it is kept: a broken list never replaces a good one.
            let catalogue = Arc::new(Catalogue::parse(&songs, &matches)?);
            std::fs::create_dir_all(&folder)?;
            // The songs last, as their date tells how old both are.
            put(&folder.join(MATCHES), &matches)?;
            put(&folder.join(SONGS), &songs)?;
            Ok(Loaded {
                catalogue,
                at: SystemTime::now(),
            })
        })
        .await?
    }

    async fn recording(&self, http: &Http, url: &str) -> Result<PathBuf> {
        let folder = self.folder.join("audio");
        let path = folder.join(format!("{:x}", Sha256::digest(url.as_bytes())));
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            // Heard last, so kept longest.
            if let Ok(file) = std::fs::File::options().append(true).open(&path) {
                let _ = file.set_modified(SystemTime::now());
            }
            return Ok(path);
        }
        let bytes = fetch(http, url, RECORDING_LIMIT, RECORDING_TIMEOUT).await?;
        let made = path.clone();
        tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&folder)?;
            put(&made, &bytes)?;
            trim(&folder, CACHE_LIMIT, &made);
            Ok(path)
        })
        .await?
    }
}

/// Writes a whole file or none.
fn put(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let part = path.with_extension("part");
    std::fs::write(&part, bytes)
        .and_then(|()| std::fs::rename(&part, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&part);
        })
}

/// Deletes the recordings heard longest ago until `limit` holds the rest.
fn trim(folder: &Path, limit: u64, keep: &Path) {
    let mut files: Vec<(SystemTime, u64, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let about = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
            Some((about.modified().ok()?, about.len(), entry.path()))
        })
        .collect();
    files.sort();
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    for (_, size, path) in files {
        if total <= limit {
            return;
        }
        if path != keep && std::fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

/// Fetches a file of at most `limit` bytes, from the lists' own host only.
async fn fetch(http: &Http, url: &str, limit: usize, timeout: Duration) -> Result<Vec<u8>> {
    ensure!(catalogue::allowed(url), "not a file of the list");
    let request = http
        .client()
        .map_err(anyhow::Error::msg)?
        .get(url)
        .timeout(timeout);
    let mut response = crate::http::send_patiently(request)
        .await
        .context("no answer")?
        .error_for_status()?;
    ensure!(
        catalogue::allowed(response.url().as_str()),
        "sent on to another server"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= limit, "too large");
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) struct Folder(pub PathBuf);

    impl Folder {
        pub(crate) fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "spotifast-anticensor-{:016x}",
                rand::random::<u64>()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn has(service: &Service, uri: &str, path: &Path) {
        lock(&service.songs).insert(uri.into(), Found::Ready(path.into()));
    }

    #[test]
    fn nothing_is_asked_for_before_the_network_is_there_or_for_an_episode() {
        let service = Service::new("unused".into());
        let song = |uri: &str| Wanted {
            uri: uri.into(),
            ..Wanted::default()
        };
        service.want(song("spotify:track:a"));
        assert!(lock(&service.songs).is_empty());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        service.connect(Http::unavailable("test".into()), runtime.handle().clone());
        service.want(song("spotify:episode:a"));
        service.want(song("spotify:local:a"));
        assert!(lock(&service.songs).is_empty());
    }

    /// A list already on disk serves without a network, and a song it does
    /// not have is settled at once.
    #[tokio::test]
    async fn a_saved_list_answers_offline() {
        let folder = Folder::new();
        std::fs::write(folder.0.join(SONGS), b"[]").unwrap();
        std::fs::write(folder.0.join(MATCHES), b"[]").unwrap();
        let service = Service::new(folder.0.clone());
        let http = Http::unavailable("offline".into());
        let song = Wanted {
            uri: "spotify:track:a".into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            duration_ms: 1000,
        };
        assert_eq!(service.find(&http, &song).await.unwrap(), None);

        let empty = Folder::new();
        let service = Service::new(empty.0.clone());
        assert!(
            service.find(&http, &song).await.is_err(),
            "asked again later"
        );
    }

    #[tokio::test]
    async fn only_the_lists_own_host_is_asked() {
        let http = Http::from_proxy(&crate::settings::ProxyConfig::Off).unwrap();
        for url in [
            "http://raw.githubusercontent.com/a/b",
            "https://example.com/a",
            "file:///etc/passwd",
        ] {
            let error = fetch(&http, url, 10, Duration::from_secs(1)).await;
            assert!(error.unwrap_err().to_string().contains("not a file"));
        }
    }

    #[test]
    fn the_cache_forgets_what_was_heard_longest_ago() {
        let folder = Folder::new();
        for (name, age) in [("old", 300), ("older", 400), ("new", 10)] {
            let path = folder.0.join(name);
            std::fs::write(&path, [0; 100]).unwrap();
            let file = std::fs::File::options().append(true).open(path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
        }
        let left = || {
            let mut names: Vec<String> = std::fs::read_dir(&folder.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        trim(&folder.0, 200, &folder.0.join("new"));
        assert_eq!(left(), ["new", "old"]);
        trim(&folder.0, 0, &folder.0.join("new"));
        assert_eq!(left(), ["new"], "the one just fetched stays");
    }
}
