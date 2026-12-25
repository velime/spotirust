//! Artists, albums, podcasts and the account's library over the streaming
//! session, shaped as the Web API answers them. None of these reads touches
//! the Web API's quota.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use librespot_core::{Session, SpotifyUri, spotify_id::SpotifyId};
use librespot_metadata::image::Images;
use librespot_protocol::collection2v2::CollectionItem;
use librespot_protocol::extended_metadata::{
    BatchedEntityRequest, BatchedExtensionResponse, EntityRequest, ExtensionQuery,
};
use librespot_protocol::extension_kind::ExtensionKind;
use librespot_protocol::metadata as proto;
use protobuf::{EnumOrUnknown, Message};

use super::{
    Failure, Market, images, iso8601, metadata, metadata_tolerating, non_empty, station_songs,
};
use crate::api::ApiError;
use crate::api::models::{
    Album, Artist, ArtistRef, Copyright, CursorPage, Cursors, Episode, Page, PlayableItem,
    SavedAlbum, SavedShow, SavedTrack, Show, Track, pick_image,
};

/// Releases, songs and episodes to a page, as many as the Web API gives.
pub const PAGE: u32 = 50;
/// Artists to a page of the followed ones: an artist's entry is large, as it
/// lists popular songs for every country.
const ARTISTS_PAGE: usize = 20;
/// Editions of one release looked at for one this country has.
const EDITIONS: usize = 4;
/// How long an artist or a podcast is kept, so that opening its page, with
/// its songs and releases, reads it once.
const FRESH: Duration = Duration::from_secs(5 * 60);
/// How long the account's own sets are kept: only while a list is paged.
const SET_FRESH: Duration = Duration::from_secs(60);
const KEPT: usize = 16;

/// The last few things read. Its lock is held through a read, so two askers
/// of the same thing cause one request.
struct Recent<T>(tokio::sync::Mutex<Vec<(String, Instant, Arc<T>)>>);

impl<T> Recent<T> {
    const fn new() -> Self {
        Self(tokio::sync::Mutex::const_new(Vec::new()))
    }

    async fn get(
        &self,
        key: String,
        fresh: Duration,
        read: impl Future<Output = Result<T, Failure>>,
    ) -> Result<Arc<T>, Failure> {
        let mut kept = self.0.lock().await;
        kept.retain(|(_, at, _)| at.elapsed() < fresh);
        if let Some((_, _, found)) = kept.iter().find(|(known, _, _)| *known == key) {
            return Ok(Arc::clone(found));
        }
        let found = Arc::new(read.await?);
        if kept.len() >= KEPT {
            kept.remove(0);
        }
        kept.push((key, Instant::now(), Arc::clone(&found)));
        Ok(found)
    }
}

static ARTISTS: Recent<proto::Artist> = Recent::new();
static SHOWS: Recent<ShowRead> = Recent::new();
static SETS: Recent<Vec<CollectionItem>> = Recent::new();

fn retry(reason: impl std::fmt::Display) -> Failure {
    Failure::Retry(anyhow::anyhow!("{reason}"))
}

/// Spotify has no such thing, and the Web API would say the same.
fn gone() -> Failure {
    Failure::Definitive(ApiError::Status {
        status: 404,
        message: "Not Found".into(),
    })
}

// ---- reading -----------------------------------------------------------------

/// The entries of `kind` for `uris`, by URI, in one request. One Spotify no
/// longer has is absent; anything else missing is a failure, as a page made
/// without it would be wrong.
async fn entities<M: Message>(
    session: &Session,
    kind: ExtensionKind,
    uris: &[String],
) -> Result<HashMap<String, M>, Failure> {
    let asked: BTreeSet<&String> = uris.iter().collect();
    if asked.is_empty() {
        return Ok(HashMap::new());
    }
    let mut request = BatchedEntityRequest::new();
    request.entity_request = asked
        .iter()
        .map(|uri| EntityRequest {
            entity_uri: (*uri).clone(),
            query: vec![ExtensionQuery {
                extension_kind: EnumOrUnknown::new(kind),
                ..Default::default()
            }],
            ..Default::default()
        })
        .collect();
    let response = session.spclient().get_extended_metadata(request).await?;
    entity_answers(kind, &asked, &response)
}

fn entity_answers<M: Message>(
    kind: ExtensionKind,
    asked: &BTreeSet<&String>,
    response: &BatchedExtensionResponse,
) -> Result<HashMap<String, M>, Failure> {
    let mut unanswered = asked.clone();
    let mut found = HashMap::new();
    for array in &response.extended_metadata {
        let provider = array.header.provider_error_status;
        if !matches!(provider, 0 | 200) {
            return Err(retry(format!("metadata provider answered {provider}")));
        }
        if array.extension_kind.enum_value() != Ok(kind) {
            continue;
        }
        for data in &array.extension_data {
            unanswered.remove(&data.entity_uri);
            match data.header.status_code {
                0 | 200 => {}
                404 | 451 => continue,
                code => return Err(retry(format!("{} answered {code}", data.entity_uri))),
            }
            let message = data
                .extension_data
                .as_ref()
                .and_then(|any| M::parse_from_bytes(&any.value).ok())
                .ok_or_else(|| retry(format!("unreadable metadata for {}", data.entity_uri)))?;
            found.insert(data.entity_uri.clone(), message);
        }
    }
    match unanswered.first() {
        Some(uri) => Err(retry(format!("no metadata answer for {uri}"))),
        None => Ok(found),
    }
}

async fn entity<M: Message>(
    session: &Session,
    kind: ExtensionKind,
    uri: String,
) -> Result<M, Failure> {
    let mut found = entities(session, kind, std::slice::from_ref(&uri)).await?;
    found.remove(&uri).ok_or_else(gone)
}

/// The artist as the session has it, once per page view.
pub(super) async fn artist_entry(
    session: &Session,
    id: &str,
) -> Result<Arc<proto::Artist>, Failure> {
    // Refuses anything but an id before it becomes part of a request.
    SpotifyId::from_base62(id)?;
    let uri = format!("spotify:artist:{id}");
    ARTISTS
        .get(
            id.to_owned(),
            FRESH,
            entity(session, ExtensionKind::ARTIST_V4, uri),
        )
        .await
}

/// A page whose rows may be fewer than its span, as those Spotify withholds
/// are left out. The next one starts after the span all the same.
fn span<T>(items: Vec<T>, total: usize, offset: u32, limit: u32) -> Page<T> {
    let total = u32::try_from(total).unwrap_or(u32::MAX);
    Page {
        items,
        total,
        limit,
        offset,
        next: (offset.saturating_add(limit) < total).then(String::new),
    }
}

fn slice<T>(all: &[T], offset: u32, limit: u32) -> &[T] {
    let start = (offset as usize).min(all.len());
    &all[start..start.saturating_add(limit as usize).min(all.len())]
}

// ---- artists and albums --------------------------------------------------------

pub async fn artist(session: &Session, id: &str) -> Result<Artist, Failure> {
    let entry = artist_entry(session, id).await?;
    artist_from(id, &entry).ok_or_else(|| retry("the artist has no name"))
}

/// The portraits of several artists at once, by id.
pub async fn portraits(
    session: &Session,
    ids: &[String],
) -> Result<Vec<(String, String)>, Failure> {
    let uris: Vec<String> = ids
        .iter()
        .filter(|id| SpotifyId::from_base62(id).is_ok())
        .map(|id| format!("spotify:artist:{id}"))
        .collect();
    let found = entities::<proto::Artist>(session, ExtensionKind::ARTIST_V4, &uris).await?;
    Ok(found
        .iter()
        .filter_map(|(uri, entry)| {
            let id = id_of(uri);
            let artist = artist_from(&id, entry)?;
            let portrait = pick_image(&artist.images, 300)?.to_owned();
            Some((id, portrait))
        })
        .collect())
}

/// One page of an artist's releases, in the Web API's order: its groups one
/// after the other, each as Spotify lists it.
pub async fn artist_albums(
    session: &Session,
    id: &str,
    groups: &str,
    offset: u32,
    limit: u32,
) -> Result<Page<Album>, Failure> {
    let entry = artist_entry(session, id).await?;
    let releases = releases(&entry, groups);
    if releases.is_empty() && releases_of_any_kind(&entry) == 0 {
        // Nobody Spotify has a page for is without a single release.
        return Err(retry("the artist entry lists no releases"));
    }
    let wanted = slice(&releases, offset, limit);
    let uris: Vec<String> = wanted.iter().flat_map(|(_, all)| all.clone()).collect();
    let found = entities(session, ExtensionKind::ALBUM_V4, &uris).await?;
    let albums = editions(wanted, &found, &session.country());
    Ok(span(albums, releases.len(), offset, limit))
}

/// An album with its first page of songs, as the Web API gives both at once.
pub async fn album(session: &Session, id: &str) -> Result<Album, Failure> {
    let entry = album_entry(session, id).await?;
    let mut album = album_from(&format!("spotify:album:{id}"), &entry)
        .ok_or_else(|| retry("the album has no name"))?;
    album.tracks = Some(songs(session, &entry, 0, PAGE).await?);
    Ok(album)
}

pub async fn album_songs(
    session: &Session,
    id: &str,
    offset: u32,
    limit: u32,
) -> Result<Page<Track>, Failure> {
    let entry = album_entry(session, id).await?;
    songs(session, &entry, offset, limit).await
}

pub async fn track(session: &Session, id: &str) -> Result<Track, Failure> {
    let uri = SpotifyUri::Track {
        id: SpotifyId::from_base62(id)?,
    };
    let mut found = metadata(session, std::iter::once(&uri)).await?;
    match found.remove(&uri.to_uri()) {
        Some(PlayableItem::Track(track)) => Ok(track),
        _ => Err(gone()),
    }
}

async fn album_entry(session: &Session, id: &str) -> Result<proto::Album, Failure> {
    SpotifyId::from_base62(id)?;
    let uri = format!("spotify:album:{id}");
    entity(session, ExtensionKind::ALBUM_V4, uri).await
}

async fn songs(
    session: &Session,
    entry: &proto::Album,
    offset: u32,
    limit: u32,
) -> Result<Page<Track>, Failure> {
    let uris = album_songs_of(entry);
    if uris.is_empty() {
        return Err(retry("the album lists no songs"));
    }
    let wanted = slice(&uris, offset, limit);
    let found = metadata(session, wanted.iter()).await?;
    Ok(span(song_rows(wanted, &found), uris.len(), offset, limit))
}

fn album_songs_of(entry: &proto::Album) -> Vec<SpotifyUri> {
    entry
        .disc
        .iter()
        .flat_map(|disc| &disc.track)
        .filter_map(|track| SpotifyId::from_raw(track.gid()).ok())
        .map(|id| SpotifyUri::Track { id })
        .collect()
}

/// An album's rows. A song Spotify withholds keeps its place, empty: playing
/// from a row counts the ones before it.
fn song_rows(uris: &[SpotifyUri], found: &HashMap<String, PlayableItem>) -> Vec<Track> {
    uris.iter()
        .map(|uri| match found.get(&uri.to_uri()) {
            Some(PlayableItem::Track(track)) => Track {
                // The page says which album it is.
                album: None,
                ..track.clone()
            },
            _ => Track::default(),
        })
        .collect()
}

/// The artist's releases of the Web API's `groups`, each with the URIs of its
/// editions, which differ by country.
fn releases(entry: &proto::Artist, groups: &str) -> Vec<(&'static str, Vec<String>)> {
    groups
        .split(',')
        .filter_map(|group| {
            Some(match group {
                "album" => ("album", &entry.album_group),
                "single" => ("single", &entry.single_group),
                "compilation" => ("compilation", &entry.compilation_group),
                "appears_on" => ("appears_on", &entry.appears_on_group),
                _ => return None,
            })
        })
        .flat_map(|(group, releases)| {
            releases.iter().map(move |release| {
                let editions = release
                    .album
                    .iter()
                    .filter_map(|album| uri("album", album.gid()))
                    .take(EDITIONS)
                    .collect::<Vec<_>>();
                (group, editions)
            })
        })
        .filter(|(_, editions)| !editions.is_empty())
        .collect()
}

fn releases_of_any_kind(entry: &proto::Artist) -> usize {
    entry.album_group.len()
        + entry.single_group.len()
        + entry.compilation_group.len()
        + entry.appears_on_group.len()
}

/// The edition of each release that `country` has. A release it does not have
/// is left out, unless that would leave nothing at all.
fn editions(
    releases: &[(&'static str, Vec<String>)],
    found: &HashMap<String, proto::Album>,
    country: &str,
) -> Vec<Album> {
    let pick = |anywhere: bool| -> Vec<Album> {
        releases
            .iter()
            .filter_map(|(group, editions)| {
                let (uri, entry) = editions
                    .iter()
                    .filter_map(|uri| Some((uri, found.get(uri)?)))
                    .find(|(_, entry)| anywhere || sold_in(&entry.restriction, country))?;
                Some(Album {
                    album_group: Some((*group).to_owned()),
                    ..album_from(uri, entry)?
                })
            })
            .collect()
    };
    let here = pick(false);
    if here.is_empty() { pick(true) } else { here }
}

/// Whether Premium in `country` has what carries these restrictions, by the
/// rules librespot plays by.
fn sold_in(restrictions: &[proto::Restriction], country: &str) -> bool {
    if country.len() != 2 {
        return true;
    }
    let names = |countries: &str| {
        let pairs = countries.as_bytes().chunks(2);
        pairs.into_iter().any(|pair| pair == country.as_bytes())
    };
    restrictions
        .iter()
        .filter(|restriction| {
            restriction
                .catalogue_str
                .iter()
                .any(|kind| kind == "premium")
        })
        .all(|restriction| {
            if restriction.has_countries_allowed() {
                names(restriction.countries_allowed())
            } else {
                !(restriction.has_countries_forbidden() && names(restriction.countries_forbidden()))
            }
        })
}

fn uri(kind: &str, gid: &[u8]) -> Option<String> {
    let id = SpotifyId::from_raw(gid).ok()?.to_base62();
    Some(format!("spotify:{kind}:{id}"))
}

fn id_of(uri: &str) -> String {
    uri.rsplit(':').next().unwrap_or_default().to_owned()
}

fn popularity(value: i32) -> Option<u8> {
    Some(value.clamp(0, 100) as u8)
}

fn artist_from(id: &str, entry: &proto::Artist) -> Option<Artist> {
    let sized: Images = entry.portrait_group.get_or_default().into();
    let portraits = if sized.is_empty() {
        entry.portrait.as_slice().into()
    } else {
        sized
    };
    Some(Artist {
        id: id.to_owned(),
        uri: format!("spotify:artist:{id}"),
        name: non_empty(entry.name())?,
        images: images(&portraits),
        popularity: popularity(entry.popularity()),
        genres: genres(entry),
        ..Default::default()
    })
}

/// The artist's genres, where Spotify still sends them: librespot's
/// definition of the entry no longer names their field.
pub(super) fn genres(entry: &proto::Artist) -> Vec<String> {
    const GENRE: u32 = 9;
    let fields = entry.special_fields.unknown_fields().iter();
    fields
        .filter_map(|(number, value)| match value {
            protobuf::UnknownValueRef::LengthDelimited(text) if number == GENRE => {
                non_empty(std::str::from_utf8(text).ok()?)
            }
            _ => None,
        })
        .collect()
}

fn album_from(uri: &str, entry: &proto::Album) -> Option<Album> {
    use proto::album::Type;
    let sized: Images = entry.cover_group.get_or_default().into();
    let covers = if sized.is_empty() {
        entry.cover.as_slice().into()
    } else {
        sized
    };
    let kind = match entry.type_() {
        Type::SINGLE | Type::EP => "single",
        Type::COMPILATION => "compilation",
        _ => "album",
    };
    Some(Album {
        id: id_of(uri),
        uri: uri.to_owned(),
        name: non_empty(entry.name())?,
        album_type: Some(kind.into()),
        total_tracks: u32::try_from(album_songs_of(entry).len()).ok(),
        images: images(&covers),
        artists: entry.artist.iter().filter_map(artist_ref).collect(),
        release_date: entry.date.as_ref().and_then(release_date),
        label: non_empty(entry.label()),
        popularity: popularity(entry.popularity()),
        copyrights: entry
            .copyright
            .iter()
            .map(|copyright| Copyright {
                text: copyright.text().to_owned(),
                kind: format!("{:?}", copyright.type_()),
            })
            .collect(),
        ..Default::default()
    })
}

fn artist_ref(artist: &proto::Artist) -> Option<ArtistRef> {
    let uri = uri("artist", artist.gid())?;
    Some(ArtistRef {
        id: Some(id_of(&uri)),
        name: artist.name().to_owned(),
        uri: Some(uri),
    })
}

/// A date as precise as Spotify knows it, as the Web API writes one.
fn release_date(date: &proto::Date) -> Option<String> {
    let year = date.year();
    let (month, day) = (date.month(), date.day());
    match (year > 0, month > 0, day > 0) {
        (false, ..) => None,
        (_, false, _) => Some(format!("{year:04}")),
        (_, _, false) => Some(format!("{year:04}-{month:02}")),
        _ => Some(format!("{year:04}-{month:02}-{day:02}")),
    }
}

// ---- podcasts --------------------------------------------------------------------

struct ShowRead {
    show: Show,
    /// Newest first.
    episodes: Vec<SpotifyUri>,
}

async fn show_read(session: &Session, id: &str) -> Result<Arc<ShowRead>, Failure> {
    SpotifyId::from_base62(id)?;
    let uri = format!("spotify:show:{id}");
    let read = async {
        let entry: proto::Show = entity(session, ExtensionKind::SHOW_V4, uri.clone()).await?;
        let mut episodes: Vec<SpotifyUri> = entry
            .episode
            .iter()
            .filter_map(|episode| SpotifyId::from_raw(episode.gid()).ok())
            .map(|id| SpotifyUri::Episode { id })
            .collect();
        // The entry does not say which end is the newest, the ends do.
        if let [first, .., last] = episodes.as_slice() {
            let ends = metadata(session, [first, last].into_iter()).await?;
            let date = |uri: &SpotifyUri| match ends.get(&uri.to_uri()) {
                Some(PlayableItem::Episode(episode)) => episode.release_date.clone(),
                _ => None,
            };
            if matches!((date(first), date(last)), (Some(first), Some(last)) if first < last) {
                episodes.reverse();
            }
        }
        let show = show_from(&uri, &entry).ok_or_else(|| retry("the podcast has no name"))?;
        Ok(ShowRead { show, episodes })
    };
    SHOWS.get(id.to_owned(), FRESH, read).await
}

fn show_from(uri: &str, entry: &proto::Show) -> Option<Show> {
    let covers: Images = entry.cover_image.get_or_default().into();
    Some(Show {
        id: id_of(uri),
        uri: uri.to_owned(),
        name: non_empty(entry.name())?,
        publisher: entry.publisher().to_owned(),
        description: entry.description().to_owned(),
        images: images(&covers),
        total_episodes: u32::try_from(entry.episode.len()).ok(),
        ..Default::default()
    })
}

/// A podcast with its newest episodes. The session does not know how far each
/// was listened to, so the Web API is asked first.
pub async fn show(session: &Session, id: &str) -> Result<Show, Failure> {
    let read = show_read(session, id).await?;
    Ok(Show {
        episodes: Some(episodes(session, &read, 0, PAGE).await?),
        ..read.show.clone()
    })
}

pub async fn show_episodes(
    session: &Session,
    id: &str,
    offset: u32,
    limit: u32,
) -> Result<Page<Episode>, Failure> {
    let read = show_read(session, id).await?;
    episodes(session, &read, offset, limit).await
}

async fn episodes(
    session: &Session,
    read: &ShowRead,
    offset: u32,
    limit: u32,
) -> Result<Page<Episode>, Failure> {
    let wanted = slice(&read.episodes, offset, limit);
    let mut found = metadata(session, wanted.iter()).await?;
    let items = wanted
        .iter()
        .filter_map(|uri| match found.remove(&uri.to_uri()) {
            Some(PlayableItem::Episode(episode)) => Some(episode),
            _ => None,
        })
        .collect();
    Ok(span(items, read.episodes.len(), offset, limit))
}

// ---- the account's library ---------------------------------------------------------

/// The set of the account's collection that holds things like `uri`.
fn set_of(uri: &str) -> Option<&'static str> {
    match crate::util::uri_kind(uri)? {
        "track" | "album" => Some("collection"),
        "artist" => Some("artist"),
        "show" => Some("show"),
        "episode" => Some("listenlater"),
        _ => None,
    }
}

/// Whether each of `uris` is saved or followed, in their order.
pub async fn contains(session: &Session, uris: &[String]) -> Result<Vec<bool>, Failure> {
    let mut sets: HashMap<&'static str, Vec<usize>> = HashMap::new();
    for (index, uri) in uris.iter().enumerate() {
        let set = set_of(uri).ok_or_else(|| retry(format!("no set holds {uri}")))?;
        sets.entry(set).or_default().push(index);
    }
    let mut saved = vec![false; uris.len()];
    for (set, indices) in sets {
        let asked = indices.iter().map(|&index| uris[index].as_str());
        let body = contains_request(&session.username(), set, asked)?;
        let bytes = session
            .spclient()
            .request(
                &reqwest::Method::POST,
                "/collection/v2/contains",
                Some(super::collection_headers()),
                Some(&body),
            )
            .await?;
        let answers = crate::prerelease::contains_answers(&bytes).map_err(Failure::Retry)?;
        if answers.len() != indices.len() {
            return Err(retry("Spotify did not answer for every item"));
        }
        for (index, answer) in indices.into_iter().zip(answers) {
            saved[index] = answer;
        }
    }
    Ok(saved)
}

/// librespot has no message for this request: a user, a set and its items.
fn contains_request<'a>(
    username: &str,
    set: &str,
    uris: impl Iterator<Item = &'a str>,
) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    let mut writer = protobuf::CodedOutputStream::vec(&mut bytes);
    let write = || -> protobuf::Result<()> {
        writer.write_string(1, username)?;
        writer.write_string(2, set)?;
        for uri in uris {
            let item = CollectionItem {
                uri: uri.to_owned(),
                ..Default::default()
            };
            writer.write_bytes(3, &item.write_to_bytes()?)?;
        }
        writer.flush()
    };
    write().map_err(retry)?;
    drop(writer);
    Ok(bytes)
}

/// Everything in one of the account's sets, the latest added first.
async fn set(session: &Session, set: &'static str) -> Result<Arc<Vec<CollectionItem>>, Failure> {
    let read = async {
        let mut items = Vec::new();
        let mut token = String::new();
        // Room for 100,000: a set that never ends would loop.
        for _ in 0..200 {
            let page = session
                .spclient()
                .get_collection_page(set, &token, 500)
                .await?;
            items.extend(page.items.into_iter().filter(|item| !item.is_removed));
            if page.next_page_token.is_empty() || page.next_page_token == token {
                items.sort_by_key(|item| std::cmp::Reverse(item.added_at));
                return Ok(items);
            }
            token = page.next_page_token;
        }
        Err(retry(format!("Spotify kept paging {set}")))
    };
    let key = format!("{}/{set}", session.username());
    SETS.get(key, SET_FRESH, read).await
}

fn of_kind<'a>(items: &'a [CollectionItem], kind: &str) -> Vec<&'a CollectionItem> {
    let kind = Some(kind);
    let of_kind = |item: &&CollectionItem| crate::util::uri_kind(&item.uri) == kind;
    items.iter().filter(of_kind).collect()
}

fn added_at(item: &CollectionItem) -> Option<String> {
    iso8601(item.added_at.saturating_mul(1000))
}

pub async fn saved_tracks(
    session: &Session,
    offset: u32,
    limit: u32,
) -> Result<Page<SavedTrack>, Failure> {
    let all = set(session, "collection").await?;
    let songs = of_kind(&all, "track");
    let wanted = slice(&songs, offset, limit);
    let uris: Vec<SpotifyUri> = wanted
        .iter()
        .filter_map(|item| SpotifyUri::from_uri(&item.uri).ok())
        .collect();
    let mut found = metadata(session, uris.iter()).await?;
    let items = wanted
        .iter()
        .filter_map(|item| match found.remove(&item.uri) {
            Some(PlayableItem::Track(track)) => Some(SavedTrack {
                added_at: added_at(item),
                track,
            }),
            _ => None,
        })
        .collect();
    Ok(span(items, songs.len(), offset, limit))
}

pub async fn saved_albums(
    session: &Session,
    offset: u32,
    limit: u32,
) -> Result<Page<SavedAlbum>, Failure> {
    let all = set(session, "collection").await?;
    let albums = of_kind(&all, "album");
    let wanted = slice(&albums, offset, limit);
    let uris: Vec<String> = wanted.iter().map(|item| item.uri.clone()).collect();
    let found = entities(session, ExtensionKind::ALBUM_V4, &uris).await?;
    let items = wanted
        .iter()
        .filter_map(|item| {
            Some(SavedAlbum {
                added_at: added_at(item),
                album: album_from(&item.uri, found.get(&item.uri)?)?,
            })
        })
        .collect();
    Ok(span(items, albums.len(), offset, limit))
}

pub async fn saved_shows(
    session: &Session,
    offset: u32,
    limit: u32,
) -> Result<Page<SavedShow>, Failure> {
    let all = set(session, "show").await?;
    let shows = of_kind(&all, "show");
    let wanted = slice(&shows, offset, limit);
    let uris: Vec<String> = wanted.iter().map(|item| item.uri.clone()).collect();
    let found = entities(session, ExtensionKind::SHOW_V4, &uris).await?;
    let items = wanted
        .iter()
        .filter_map(|item| {
            Some(SavedShow {
                added_at: added_at(item),
                show: show_from(&item.uri, found.get(&item.uri)?)?,
            })
        })
        .collect();
    Ok(span(items, shows.len(), offset, limit))
}

/// The followed artists after the one with the id `after`.
pub async fn followed_artists(
    session: &Session,
    after: Option<&str>,
) -> Result<CursorPage<Artist>, Failure> {
    let all = set(session, "artist").await?;
    let ids: Vec<String> = of_kind(&all, "artist")
        .into_iter()
        .map(|item| id_of(&item.uri))
        .collect();
    let (wanted, next) = after_cursor(&ids, after, ARTISTS_PAGE)
        .ok_or_else(|| retry("the last artist shown is no longer followed"))?;
    let uris: Vec<String> = wanted
        .iter()
        .map(|id| format!("spotify:artist:{id}"))
        .collect();
    let found = entities(session, ExtensionKind::ARTIST_V4, &uris).await?;
    Ok(CursorPage {
        items: wanted
            .iter()
            .zip(&uris)
            .filter_map(|(id, uri)| artist_from(id, found.get(uri)?))
            .collect(),
        total: u32::try_from(ids.len()).ok(),
        next: next.as_ref().map(|_| String::new()),
        cursors: Some(Cursors {
            after: next,
            before: None,
        }),
    })
}

/// The ids following `after`, and the cursor for the ones after those.
fn after_cursor<'a>(
    ids: &'a [String],
    after: Option<&str>,
    count: usize,
) -> Option<(&'a [String], Option<String>)> {
    let start = match after {
        Some(after) => ids.iter().position(|id| id == after)? + 1,
        None => 0,
    };
    let end = (start + count).min(ids.len());
    let next = (end < ids.len()).then(|| ids[end - 1].clone());
    Some((&ids[start..end], next))
}

// ---- search ------------------------------------------------------------------------

/// The songs Spotify plays for a search, best first. The session's search
/// answers with songs only.
pub async fn search_songs(session: &Session, query: &str) -> Result<Vec<Track>, Failure> {
    let context = session.spclient().get_context(&search_uri(query)).await?;
    let mut uris = station_songs(&context);
    uris.truncate(PAGE as usize);
    let tolerated = uris.iter().map(SpotifyUri::to_uri).collect();
    let market = Market::of(session);
    let mut found = metadata_tolerating(session, market.as_ref(), uris.iter(), &tolerated).await?;
    Ok(uris
        .iter()
        .filter_map(|uri| match found.remove(&uri.to_uri()) {
            Some(PlayableItem::Track(track)) => Some(track),
            _ => None,
        })
        .collect())
}

fn search_uri(query: &str) -> String {
    let words: Vec<String> = query
        .split_whitespace()
        .map(|word| {
            percent_encoding::utf8_percent_encode(word, percent_encoding::NON_ALPHANUMERIC)
                .to_string()
        })
        .collect();
    format!("spotify:search:{}", words.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use librespot_protocol::entity_extension_data::EntityExtensionData;
    use librespot_protocol::extended_metadata::EntityExtensionDataArray;
    use protobuf::MessageField;

    fn gid(number: u8) -> Vec<u8> {
        vec![number; 16]
    }

    fn id(number: u8) -> String {
        SpotifyId::from_raw(&gid(number)).unwrap().to_base62()
    }

    fn album_uri(number: u8) -> String {
        format!("spotify:album:{}", id(number))
    }

    fn allowed(countries: &str) -> proto::Restriction {
        let mut restriction = proto::Restriction::new();
        restriction.catalogue_str = vec!["premium".into()];
        restriction.set_countries_allowed(countries.into());
        restriction
    }

    fn album_entry(number: u8, name: &str) -> proto::Album {
        let mut album = proto::Album::new();
        album.set_gid(gid(number));
        album.set_name(name.into());
        album
    }

    /// The Web API's order, one group after the other, and only the asked.
    #[test]
    fn releases_keep_their_groups_and_editions() {
        let group = |numbers: &[u8]| proto::AlbumGroup {
            album: numbers.iter().map(|&n| album_entry(n, "")).collect(),
            ..Default::default()
        };
        let entry = proto::Artist {
            album_group: vec![group(&[1, 2]), group(&[3])],
            single_group: vec![group(&[4]), group(&[])],
            appears_on_group: vec![group(&[5])],
            ..Default::default()
        };
        assert_eq!(
            releases(&entry, "album,single,compilation"),
            [
                ("album", vec![album_uri(1), album_uri(2)]),
                ("album", vec![album_uri(3)]),
                ("single", vec![album_uri(4)]),
            ]
        );
        assert_eq!(
            releases(&entry, "appears_on"),
            [("appears_on", vec![album_uri(5)])]
        );
        assert!(releases(&entry, "compilation").is_empty());
        assert_eq!(releases_of_any_kind(&entry), 5);
    }

    #[test]
    fn the_edition_this_country_has_is_shown() {
        let mut abroad = album_entry(1, "Album (US)");
        abroad.restriction = vec![allowed("USCA")];
        let mut here = album_entry(2, "Album");
        here.restriction = vec![allowed("DERU")];
        let mut nowhere = album_entry(3, "Gone");
        nowhere.restriction = vec![allowed("")];
        let found = HashMap::from([
            (album_uri(1), abroad),
            (album_uri(2), here),
            (album_uri(3), nowhere),
        ]);
        let wanted = [
            ("album", vec![album_uri(1), album_uri(2)]),
            ("single", vec![album_uri(3)]),
            ("single", vec![album_uri(4)]),
        ];
        let shown = editions(&wanted, &found, "RU");
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].name, "Album");
        assert_eq!(shown[0].album_group.as_deref(), Some("album"));
        // With nothing sold here the page is not simply empty.
        assert_eq!(editions(&wanted[1..], &found, "RU")[0].name, "Gone");
    }

    #[test]
    fn restrictions_read_as_librespot_reads_them() {
        assert!(sold_in(&[], "RU"));
        assert!(sold_in(&[allowed("USRU")], "RU"));
        assert!(!sold_in(&[allowed("USSR")], "RU"));
        assert!(!sold_in(&[allowed("ARUS")], "RU"), "pairs, not letters");
        assert!(sold_in(&[allowed("US")], ""), "country not known yet");
        let mut forbidden = proto::Restriction::new();
        forbidden.catalogue_str = vec!["premium".into()];
        forbidden.set_countries_forbidden("RUBY".into());
        assert!(!sold_in(&[forbidden.clone()], "RU"));
        assert!(sold_in(&[forbidden.clone()], "DE"));
        forbidden.catalogue_str = vec!["free".into()];
        assert!(sold_in(&[forbidden], "RU"), "another plan's");
    }

    #[test]
    fn an_album_reads_as_the_web_api_gives_it() {
        let mut entry = album_entry(7, "Name");
        entry.set_type(proto::album::Type::EP);
        entry.set_label("Label".into());
        entry.set_popularity(140);
        entry.date = MessageField::some(proto::Date {
            year: Some(2024),
            month: Some(3),
            ..Default::default()
        });
        let mut artist = proto::Artist::new();
        artist.set_gid(gid(9));
        artist.set_name("Artist".into());
        entry.artist = vec![artist];
        let song = |number| proto::Track {
            gid: Some(gid(number)),
            ..Default::default()
        };
        let disc = |songs: &[u8]| proto::Disc {
            track: songs.iter().map(|&number| song(number)).collect(),
            ..Default::default()
        };
        entry.disc = vec![disc(&[1, 2]), disc(&[3])];
        let mut copyright = proto::Copyright::new();
        copyright.set_type(proto::copyright::Type::C);
        copyright.set_text("2024 Label".into());
        entry.copyright = vec![copyright];

        let album = album_from(&album_uri(7), &entry).unwrap();
        assert_eq!(album.id, id(7));
        assert_eq!(album.album_type.as_deref(), Some("single"));
        assert_eq!(album.release_date.as_deref(), Some("2024-03"));
        assert_eq!(album.total_tracks, Some(3));
        assert_eq!(album.popularity, Some(100));
        assert_eq!(album.artists[0].id.as_deref(), Some(id(9).as_str()));
        assert_eq!(album.copyrights[0].kind, "C");
        assert_eq!(album.year(), Some("2024"));
        assert!(album_from(&album_uri(7), &proto::Album::new()).is_none());
    }

    #[test]
    fn genres_are_read_from_the_field_the_definition_dropped() {
        let mut entry = proto::Artist::new();
        entry.set_name("Artist".into());
        assert!(genres(&entry).is_empty());
        let fields = entry.special_fields.mut_unknown_fields();
        fields.add_length_delimited(9, b"hip hop".to_vec());
        fields.add_length_delimited(9, b"phonk".to_vec());
        fields.add_length_delimited(77, b"other".to_vec());
        let read = proto::Artist::parse_from_bytes(&entry.write_to_bytes().unwrap()).unwrap();
        assert_eq!(genres(&read), ["hip hop", "phonk"]);
        assert_eq!(artist_from("a", &read).unwrap().genres.len(), 2);
    }

    /// A row Spotify withholds keeps its place, or playing the ones after it
    /// would start the wrong song.
    #[test]
    fn a_withheld_song_leaves_an_empty_row() {
        let uris: Vec<SpotifyUri> = [1, 2]
            .map(|number| SpotifyUri::Track {
                id: SpotifyId::from_raw(&gid(number)).unwrap(),
            })
            .into();
        let known = Track {
            uri: uris[1].to_uri(),
            name: "Second".into(),
            album: Some(Album::default()),
            ..Default::default()
        };
        let found = HashMap::from([(uris[1].to_uri(), PlayableItem::Track(known))]);
        let rows = song_rows(&uris, &found);
        assert_eq!(rows[0], Track::default());
        assert_eq!(rows[1].name, "Second");
        assert!(rows[1].album.is_none());
    }

    #[test]
    fn a_page_counts_its_span_not_its_rows() {
        let first = span(vec![1; 40], 120, 0, 50);
        assert_eq!(first.next_offset(), Some(50), "ten were withheld");
        let last = span(vec![1; 20], 120, 100, 50);
        assert_eq!(last.next_offset(), None);
        assert_eq!(slice(&[1, 2, 3], 2, 50), [3]);
        assert!(slice(&[1, 2, 3], 9, 50).is_empty());
    }

    fn answer(
        kind: ExtensionKind,
        rows: &[(String, i32, Option<proto::Album>)],
    ) -> BatchedExtensionResponse {
        let mut array = EntityExtensionDataArray::new();
        array.extension_kind = EnumOrUnknown::new(kind);
        array.extension_data = rows
            .iter()
            .map(|(uri, status, album)| {
                let mut data = EntityExtensionData::new();
                data.entity_uri = uri.clone();
                data.header.mut_or_insert_default().status_code = *status;
                if let Some(album) = album {
                    data.extension_data.mut_or_insert_default().value =
                        album.write_to_bytes().unwrap();
                }
                data
            })
            .collect();
        let mut response = BatchedExtensionResponse::new();
        response.extended_metadata.push(array);
        response
    }

    #[test]
    fn a_missing_answer_is_a_failure_and_a_gone_album_is_not() {
        let kind = ExtensionKind::ALBUM_V4;
        let (one, two) = (album_uri(1), album_uri(2));
        let asked = BTreeSet::from([&one, &two]);
        let good = (one.clone(), 200, Some(album_entry(1, "One")));
        let read = |rows: &[_]| entity_answers::<proto::Album>(kind, &asked, &answer(kind, rows));
        let found = read(&[good.clone(), (two.clone(), 404, None)]).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[&one].name(), "One");
        assert!(
            read(std::slice::from_ref(&good)).is_err(),
            "one was not answered for"
        );
        assert!(read(&[good.clone(), (two.clone(), 503, None)]).is_err());
        assert!(read(&[good, (two.clone(), 200, None)]).is_err(), "no entry");
    }

    #[test]
    fn dates_are_as_precise_as_known() {
        let date = |year, month, day| {
            release_date(&proto::Date {
                year,
                month,
                day,
                ..Default::default()
            })
        };
        assert_eq!(date(Some(1999), None, None).as_deref(), Some("1999"));
        assert_eq!(
            date(Some(2024), Some(3), Some(9)).as_deref(),
            Some("2024-03-09")
        );
        assert_eq!(date(None, None, None), None);
    }

    #[test]
    fn saved_things_are_looked_up_in_their_own_set() {
        assert_eq!(set_of("spotify:track:a"), Some("collection"));
        assert_eq!(set_of("spotify:album:a"), Some("collection"));
        assert_eq!(set_of("spotify:artist:a"), Some("artist"));
        assert_eq!(set_of("spotify:show:a"), Some("show"));
        assert_eq!(set_of("spotify:playlist:a"), None);
        let body = contains_request("me", "artist", ["spotify:artist:a"].into_iter()).unwrap();
        // The same wire shape as the page request: user, set, and items.
        let read =
            librespot_protocol::collection2v2::WriteRequest::parse_from_bytes(&body).unwrap();
        assert_eq!(
            (read.username.as_str(), read.set.as_str()),
            ("me", "artist")
        );
        assert_eq!(read.items.len(), 1);
        assert_eq!(read.items[0].uri, "spotify:artist:a");
    }

    #[test]
    fn followed_artists_go_on_after_the_last_shown() {
        let ids: Vec<String> = ["a", "b", "c"].map(String::from).into();
        let (page, next) = after_cursor(&ids, None, 2).unwrap();
        assert_eq!((page, next.as_deref()), (&ids[..2], Some("b")));
        let (page, next) = after_cursor(&ids, Some("b"), 2).unwrap();
        assert_eq!((page, next), (&ids[2..], None));
        assert!(after_cursor(&ids, Some("unfollowed"), 2).is_none());
        assert_eq!(after_cursor(&[], None, 2), Some((&[][..], None)));
    }

    #[test]
    fn a_search_is_one_context_whatever_is_typed() {
        assert_eq!(search_uri(" never  gonna "), "spotify:search:never+gonna");
        assert_eq!(search_uri("a/b?c"), "spotify:search:a%2Fb%3Fc");
        assert_eq!(search_uri("Да"), "spotify:search:%D0%94%D0%B0");
    }

    #[tokio::test]
    async fn the_same_thing_is_read_once_and_a_failure_is_not_kept() {
        let kept: Recent<u32> = Recent::new();
        let get = |answer: Result<u32, Failure>| kept.get("a".into(), FRESH, async { answer });
        assert!(get(Err(retry("no"))).await.is_err());
        assert_eq!(*get(Ok(1)).await.unwrap(), 1);
        assert_eq!(*get(Ok(2)).await.unwrap(), 1, "still the first");
        let stale = kept.get("a".into(), Duration::ZERO, async { Ok(3) }).await;
        assert_eq!(*stale.unwrap(), 3);
    }
}
