//! The programs a download needs: `yt-dlp` finds and fetches a recording,
//! `deno` runs the script YouTube makes it run, `ffmpeg` converts and tags.
//!
//! On Windows they are fetched once, when the user asks, from the projects'
//! own GitHub releases, and checked against the SHA-256 GitHub publishes for
//! each file. Elsewhere they come from the system's package manager.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Whether this app can fetch the programs itself.
pub const INSTALLABLE: bool = cfg!(windows);

/// YouTube changes often, and an old `yt-dlp` stops working with it.
const REFRESH_AFTER: u64 = 7 * 24 * 60 * 60;
/// Larger than any of the archives, and than any program inside one.
const SIZE_LIMIT: u64 = 400 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const CONNECT_TRIES: u64 = 4;

struct Tool {
    name: &'static str,
    repository: &'static str,
    /// Whether this is the release's file for 64-bit Windows.
    asset: fn(&str) -> bool,
    /// The program inside the archive, or `None` when the file is it.
    member: Option<&'static str>,
}

const YT_DLP: Tool = Tool {
    name: "yt-dlp",
    repository: "yt-dlp/yt-dlp",
    asset: |name| name == "yt-dlp.exe",
    member: None,
};
const DENO: Tool = Tool {
    name: "deno",
    repository: "denoland/deno",
    asset: |name| name == "deno-x86_64-pc-windows-msvc.zip",
    member: Some("deno.exe"),
};
/// The Windows build ffmpeg.org links to, in its smaller edition.
const FFMPEG: Tool = Tool {
    name: "ffmpeg",
    repository: "GyanD/codexffmpeg",
    asset: |name| name.ends_with("-essentials_build.zip"),
    member: Some("ffmpeg.exe"),
};
const TOOLS: [&Tool; 3] = [&YT_DLP, &DENO, &FFMPEG];

/// Where the programs are.
#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    pub yt_dlp: PathBuf,
    pub ffmpeg: PathBuf,
    /// Without it `yt-dlp` still finds some recordings.
    pub deno: Option<PathBuf>,
}

/// What was installed, kept beside the programs.
#[derive(Default, Serialize, Deserialize)]
struct Installed(BTreeMap<String, Record>);

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    tag: String,
    sha256: String,
    checked: u64,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Clone, Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

fn program(root: &Path, tool: &Tool) -> PathBuf {
    root.join(format!("{}.exe", tool.name))
}

fn record_file(root: &Path) -> PathBuf {
    root.join("tools.json")
}

fn read_record(root: &Path) -> Installed {
    std::fs::read(record_file(root))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_record(root: &Path, record: &Installed) -> Result<()> {
    let part = root.join("tools.json.part");
    std::fs::write(&part, serde_json::to_vec_pretty(record)?)?;
    std::fs::rename(part, record_file(root))?;
    Ok(())
}

fn sha256_of(path: &Path) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

/// The tools under `root` that are missing or no longer what was installed.
fn missing(root: &Path) -> Vec<&'static Tool> {
    let record = read_record(root);
    TOOLS
        .into_iter()
        .filter(|tool| {
            record.0.get(tool.name).is_none_or(|record| {
                sha256_of(&program(root, tool)).ok().as_ref() != Some(&record.sha256)
            })
        })
        .collect()
}

/// The programs, if all are here and unchanged. Blocking: it reads them.
pub fn find(root: &Path) -> Option<Paths> {
    if !INSTALLABLE {
        return Some(Paths {
            yt_dlp: on_path("yt-dlp")?,
            ffmpeg: on_path("ffmpeg")?,
            deno: on_path("deno"),
        });
    }
    missing(root).is_empty().then(|| Paths {
        yt_dlp: program(root, &YT_DLP),
        ffmpeg: program(root, &FFMPEG),
        deno: Some(program(root, &DENO)),
    })
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|folder| folder.join(name))
        .find(|path| path.is_file())
}

/// Fetches whatever is missing. `progress` hears the bytes received and the
/// bytes in all.
pub async fn install(
    http: &crate::http::Http,
    root: &Path,
    progress: &(dyn Fn(u64, u64) + Send + Sync),
) -> Result<Paths> {
    ensure!(INSTALLABLE, "Install yt-dlp and ffmpeg first");
    tokio::fs::create_dir_all(root).await?;
    let folder = root.to_path_buf();
    let wanted = tokio::task::spawn_blocking(move || missing(&folder)).await?;
    fetch(http, root, wanted, progress).await?;
    let folder = root.to_path_buf();
    tokio::task::spawn_blocking(move || find(&folder))
        .await?
        .context("The programs did not install correctly")
}

/// Replaces an old `yt-dlp` with the newest. Failing leaves the old one,
/// which may well still work.
pub async fn refresh(http: &crate::http::Http, root: &Path) {
    let due = read_record(root)
        .0
        .get(YT_DLP.name)
        .is_some_and(|record| now().saturating_sub(record.checked) > REFRESH_AFTER);
    if INSTALLABLE
        && due
        && let Err(error) = fetch(http, root, vec![&YT_DLP], &|_, _| {}).await
    {
        log::warn!("yt-dlp was not updated: {error:#}");
    }
}

async fn fetch(
    http: &crate::http::Http,
    root: &Path,
    tools: Vec<&'static Tool>,
    progress: &(dyn Fn(u64, u64) + Send + Sync),
) -> Result<()> {
    let mut found = Vec::new();
    for tool in tools {
        let request = http.client().map_err(anyhow::Error::msg)?.get(format!(
            "https://api.github.com/repos/{}/releases/latest",
            tool.repository
        ));
        let release: Release = send(request).await?.error_for_status()?.json().await?;
        let (asset, digest) = pick(tool, &release)?;
        found.push((tool, release.tag_name, asset, digest));
    }
    let total = found.iter().map(|(_, _, asset, _)| asset.size).sum();
    let mut received = 0;
    progress(0, total);
    for (tool, tag, asset, digest) in found {
        let mut record = read_record(root);
        if let Some(known) = record.0.get_mut(tool.name)
            && known.tag == tag
            && sha256_of(&program(root, tool)).ok().as_ref() == Some(&known.sha256)
        {
            known.checked = now();
            write_record(root, &record)?;
            received += asset.size;
            progress(received, total);
            continue;
        }
        let part = root.join(format!("{}.part", tool.name));
        let result = async {
            download(http, &asset, &digest, &part, &|bytes| {
                progress(received + bytes, total);
            })
            .await?;
            let (root, part) = (root.to_path_buf(), part.clone());
            tokio::task::spawn_blocking(move || put(&root, tool, tag, &part)).await?
        }
        .await;
        let _ = tokio::fs::remove_file(&part).await;
        result.with_context(|| format!("{} was not installed", tool.name))?;
        received += asset.size;
    }
    Ok(())
}

/// Sends `request`, again when the connection was not made: some networks
/// drop the first ones to GitHub.
async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response> {
    let mut tries = 1;
    loop {
        let again = request.try_clone().context("the request can be repeated")?;
        match again.send().await {
            Err(error) if error.is_connect() && tries < CONNECT_TRIES => {
                tokio::time::sleep(Duration::from_secs(tries)).await;
                tries += 1;
            }
            answer => return Ok(answer?),
        }
    }
}

/// The release's file for `tool` and the SHA-256 it must have.
fn pick(tool: &Tool, release: &Release) -> Result<(Asset, String)> {
    let asset = release
        .assets
        .iter()
        .find(|asset| (tool.asset)(&asset.name))
        .with_context(|| format!("{} has no Windows file in {}", tool.name, release.tag_name))?;
    ensure!(asset.size <= SIZE_LIMIT, "{} is too large", asset.name);
    let digest = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|digest| digest.len() == 64)
        .with_context(|| format!("{} has no published SHA-256", asset.name))?;
    Ok((asset.clone(), digest.to_ascii_lowercase()))
}

fn from_github(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|host| host == "github.com" || host.ends_with(".githubusercontent.com"))
}

async fn download(
    http: &crate::http::Http,
    asset: &Asset,
    digest: &str,
    part: &Path,
    progress: &(dyn Fn(u64) + Send + Sync),
) -> Result<()> {
    use tokio::io::AsyncWriteExt as _;
    ensure!(
        from_github(&asset.browser_download_url.parse()?),
        "{} is not on GitHub",
        asset.name
    );
    let request = http
        .client()
        .map_err(anyhow::Error::msg)?
        .get(&asset.browser_download_url)
        .timeout(FETCH_TIMEOUT);
    let mut response = send(request).await?.error_for_status()?;
    ensure!(
        from_github(response.url()),
        "{} was sent on to a server that is not GitHub's",
        asset.name
    );
    let mut file = tokio::fs::File::create(part).await?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut told = std::time::Instant::now();
    while let Some(chunk) = response.chunk().await? {
        size += chunk.len() as u64;
        ensure!(
            size <= asset.size,
            "{} is longer than announced",
            asset.name
        );
        hash.update(&chunk);
        file.write_all(&chunk).await?;
        if told.elapsed() >= Duration::from_millis(150) {
            progress(size);
            told = std::time::Instant::now();
        }
    }
    file.flush().await?;
    ensure!(
        format!("{:x}", hash.finalize()) == digest,
        "{} does not match its published SHA-256",
        asset.name
    );
    Ok(())
}

/// Puts the checked file, or the program inside it, in place and records it.
fn put(root: &Path, tool: &Tool, tag: String, part: &Path) -> Result<()> {
    let fresh = root.join(format!("{}.new", tool.name));
    match tool.member {
        None => std::fs::copy(part, &fresh).map(drop)?,
        Some(member) => unpack(part, member, &fresh)?,
    }
    let sha256 = sha256_of(&fresh)?;
    let program = program(root, tool);
    // Windows will not replace a program that is running or being scanned.
    let mut attempts = 0;
    while let Err(error) = std::fs::rename(&fresh, &program) {
        attempts += 1;
        if attempts == 10 {
            let _ = std::fs::remove_file(&fresh);
            return Err(error.into());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    let mut record = read_record(root);
    record.0.insert(
        tool.name.into(),
        Record {
            tag,
            sha256,
            checked: now(),
        },
    );
    write_record(root, &record)
}

/// Writes the one file called `member`, in whatever folder of the archive,
/// to `target`. Nothing else is unpacked, so the archive's paths do not
/// matter.
fn unpack(archive: &Path, member: &str, target: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().context("Unreadable name in the archive")?;
        if !entry.is_file() || name.rsplit('/').next() != Some(member) {
            continue;
        }
        let size = entry.size();
        ensure!(size <= SIZE_LIMIT, "{member} is too large");
        let mut file = std::fs::File::create(target)?;
        let written = std::io::copy(&mut std::io::Read::take(&mut entry, size + 1), &mut file)?;
        ensure!(written == size, "{member} is damaged in the archive");
        return Ok(());
    }
    anyhow::bail!("{member} is not in the archive")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .join(format!("spotifast-tools-{:016x}", rand::random::<u64>()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn zipped(path: &Path, files: &[(&str, &[u8])]) {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, bytes) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn a_changed_or_lost_program_counts_as_missing() {
        let folder = Folder::new();
        assert_eq!(missing(&folder.0).len(), TOOLS.len());
        for tool in TOOLS {
            let part = folder.0.join("download");
            match tool.member {
                None => std::fs::write(&part, b"program").unwrap(),
                Some(member) => zipped(
                    &part,
                    &[
                        ("build/readme.txt", b"no"),
                        (&format!("build/bin/{member}"), b"program"),
                    ],
                ),
            }
            put(&folder.0, tool, "1".into(), &part).unwrap();
        }
        assert!(missing(&folder.0).is_empty());

        std::fs::write(program(&folder.0, &FFMPEG), b"changed").unwrap();
        std::fs::remove_file(program(&folder.0, &DENO)).unwrap();
        let names: Vec<_> = missing(&folder.0).iter().map(|tool| tool.name).collect();
        assert_eq!(names, ["deno", "ffmpeg"]);
    }

    #[test]
    fn only_the_named_program_leaves_an_archive() {
        let folder = Folder::new();
        let archive = folder.0.join("a.zip");
        let target = folder.0.join("out.exe");
        zipped(
            &archive,
            &[("../../evil.exe", b"evil"), ("x/deno.exe", b"deno")],
        );
        unpack(&archive, "deno.exe", &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"deno");
        assert!(unpack(&archive, "ffmpeg.exe", &target).is_err());
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 2);
    }

    #[test]
    fn a_release_file_needs_a_published_digest() {
        let release = |digest: &str| -> Release {
            serde_json::from_str(&format!(
                r#"{{"tag_name":"1","assets":[
                    {{"name":"yt-dlp","size":1,"digest":null,"browser_download_url":"x"}},
                    {{"name":"yt-dlp.exe","size":1,"digest":{digest},"browser_download_url":"x"}}]}}"#
            ))
            .unwrap()
        };
        let hex = "AB".repeat(32);
        let (asset, digest) = pick(&YT_DLP, &release(&format!("\"sha256:{hex}\""))).unwrap();
        assert_eq!(asset.name, "yt-dlp.exe");
        assert_eq!(digest, hex.to_lowercase());
        for bad in ["null", "\"md5:abc\"", "\"sha256:abc\""] {
            assert!(pick(&YT_DLP, &release(bad)).is_err(), "{bad}");
        }
        assert!(pick(&DENO, &release("null")).is_err());
    }

    #[test]
    fn only_githubs_servers_are_used() {
        for (url, ours) in [
            ("https://github.com/a/b", true),
            ("https://release-assets.githubusercontent.com/x", true),
            ("http://github.com/a/b", false),
            ("https://github.com.example.org/a", false),
            ("https://evilgithubusercontent.com/a", false),
        ] {
            assert_eq!(from_github(&url.parse().unwrap()), ours, "{url}");
        }
    }
}
