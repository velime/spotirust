//! What the page needs to know of the artists and Spotify's plays lack: what
//! they look like and what kind of music they make.
//!
//! Portraits come over the playback session. Spotify no longer says what an
//! artist's genres are, so the name is looked up in Apple's public
//! [iTunes Search API](https://performance-partners.apple.com/search-api),
//! which gives each artist one genre and needs no account.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

const API: &str = "https://itunes.apple.com";
/// Apple asks for no more than about 20 searches a minute.
pub const PACE: Duration = Duration::from_millis(3_200);
/// Artists looked up in one go; the page asks again for the next.
pub const BATCH: usize = 25;

/// What is known of the artists listened to, kept between runs.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    /// Genres by artist id. An empty list says that none was found.
    pub genres: HashMap<String, Vec<String>>,
    /// Portraits by artist id.
    pub portraits: HashMap<String, String>,
    /// Changes whenever something is learned.
    #[serde(skip)]
    pub revision: u64,
    /// Genres are being looked up.
    #[serde(skip)]
    pub searching: bool,
    /// The search failed, and is not tried again in this run.
    #[serde(skip)]
    pub failed: bool,
    /// Artists whose portrait has been asked for.
    #[serde(skip)]
    pub asked: HashSet<String>,
}

impl Known {
    pub fn read(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// Adds what an earlier run knew.
    pub fn receive(&mut self, earlier: Self) {
        for (id, genres) in earlier.genres {
            self.genres.entry(id).or_insert(genres);
        }
        for (id, portrait) in earlier.portraits {
            self.portraits.entry(id).or_insert(portrait);
        }
        self.revision += 1;
    }

    pub fn save(&self, path: &Path, files: &fastframe_file::Writer) {
        if let Ok(known) = serde_json::to_vec(self) {
            files.write(path, known, fastframe_file::Access::Private);
        }
    }
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    results: Vec<Artist>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Artist {
    artist_name: String,
    primary_genre_name: Option<String>,
}

/// The genre of the artist called `name`, or nothing when no artist of
/// exactly that name has one.
pub async fn look_up(http: &reqwest::Client, name: &str) -> Result<Vec<String>> {
    look_up_at(http, API, name).await
}

async fn look_up_at(http: &reqwest::Client, api: &str, name: &str) -> Result<Vec<String>> {
    let response = http
        .get(format!("{api}/search"))
        .query(&[("term", name), ("entity", "musicArtist"), ("limit", "10")])
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(reqwest::Error::without_url)?;
    ensure!(
        response.status().is_success(),
        "the genre search answered {}",
        response.status()
    );
    // The answer calls itself JavaScript, so it is read as text.
    let text = response.text().await.map_err(reqwest::Error::without_url)?;
    let answer: Answer = serde_json::from_str(&text)?;
    let plain = |name: &str| crate::lyrics::normalize(name);
    let wanted = plain(name);
    Ok(answer
        .results
        .into_iter()
        .filter(|artist| plain(&artist.artist_name) == wanted)
        .find_map(|artist| artist.primary_genre_name.filter(|genre| !genre.is_empty()))
        .into_iter()
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_an_artist_of_that_very_name_gives_its_genre() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let body = r#"{"results":[
            {"artistName":"Queen Bonobo","primaryGenreName":"Alternative"},
            {"artistName":"BONOBO"},
            {"artistName":"Bonobo","primaryGenreName":"Electronic"},
            {"artistName":"Bonobo","primaryGenreName":"Rock"}]}"#;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            for status in ["200 OK", "200 OK", "403 Forbidden"] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = [0u8; 4096];
                let _ = socket.read(&mut bytes).await.unwrap();
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        let http = crate::http::plain_builder().no_proxy().build().unwrap();
        let found = look_up_at(&http, &address, "Bonobo").await.unwrap();
        assert_eq!(found, ["Electronic"]);
        let none = look_up_at(&http, &address, "Bono").await.unwrap();
        assert!(none.is_empty(), "a longer name is another artist");
        assert!(look_up_at(&http, &address, "Bonobo").await.is_err());
    }

    /// Asks the real service, so it runs only when named.
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn the_service_still_answers() {
        let http = crate::http::build_client(&crate::settings::ProxyConfig::default()).unwrap();
        for name in ["Radiohead", "Big Baby Tape", "Скриптонит", "Кино"] {
            let found = look_up(&http, name).await.unwrap();
            println!("{name}: {found:?}");
            assert_eq!(found.len(), 1, "{name}");
        }
    }
}
