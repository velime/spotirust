//! Running the DJ: starting it, moving to the next set, and having each set
//! and each line ready before its turn.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use super::*;
use crate::dj::own::{self, Taste, Theme};
use crate::dj::{Answer, Answered, Ask, Booth, CONTEXT, Cue, Pick, What};

/// Fewer songs than this are not a set.
const FEWEST: usize = 3;
/// With this many songs left, the next set is asked for.
const RUNNING_LOW: usize = 2;
/// Sets in a row that came to nothing before the DJ gives up.
const MOST_MISSES: usize = 8;

/// One set, and what it is about when it was put together here.
#[derive(Clone, Debug, Default)]
pub struct Set {
    pub theme: Option<Theme>,
    pub picks: Vec<Pick>,
}

#[derive(Default)]
pub struct Dj {
    pub booth: Arc<Booth>,
    /// The songs handed to the player.
    pub set: Set,
    /// Songs are to play as soon as they arrive.
    pub waiting: bool,
    pub failed: Option<String>,
    /// Sets are put together here: Spotify has no DJ for this account.
    pub own: bool,
    /// Grows with each set, for the page's rows.
    pub revision: u64,
    /// Tells the answers for this DJ from those for the last one.
    generation: u64,
    /// Where Spotify's DJ goes on.
    next: Option<String>,
    ahead: Option<Set>,
    /// The next set was asked for and has not come.
    asked: bool,
    themes: VecDeque<Theme>,
    /// The theme whose radio was asked for.
    pending: Option<Theme>,
    played: HashSet<String>,
    misses: usize,
}

impl Dj {
    pub(super) fn new(booth: Arc<Booth>) -> Self {
        Self {
            booth,
            ..Self::default()
        }
    }

    /// Forgets everything, such as when another account signs in.
    pub(super) fn reset(&mut self) {
        self.booth.clear();
        *self = Self {
            booth: Arc::clone(&self.booth),
            generation: self.generation.wrapping_add(1),
            revision: self.revision + 1,
            ..Self::default()
        };
    }

    fn position(&self, uri: &str) -> Option<usize> {
        self.set.picks.iter().position(|pick| pick.track.uri == uri)
    }

    /// Where the DJ turns to something else after `index`.
    fn next_opening(&self, index: usize) -> Option<usize> {
        (index + 1..self.set.picks.len()).find(|&index| self.set.picks[index].opens_a_set())
    }
}

impl App {
    /// Whether the DJ's songs are what this computer plays.
    pub fn dj_active(&self) -> bool {
        let picks = &self.dj.set.picks;
        !picks.is_empty()
            && self.local_list.as_ref().is_some_and(|list| {
                list.len() == picks.len()
                    && list.iter().zip(picks).all(|(uri, p)| *uri == p.track.uri)
            })
    }

    /// Shows the set as the one playing, for a deterministic demonstration.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn play_as_dj(&mut self) {
        self.local_list = Some(
            (self.dj.set.picks.iter())
                .map(|pick| pick.track.uri.clone())
                .collect(),
        );
    }

    /// The place of the playing song in the set.
    fn dj_position(&self) -> Option<usize> {
        self.dj.position(&self.current_track_uri()?)
    }

    /// What the DJ said last, to read along.
    pub fn dj_words(&self) -> Option<String> {
        let at = self.dj_position().unwrap_or(0);
        let picks = self.dj.set.picks.get(..=at)?;
        let (_, line) = picks.iter().rev().find_map(|pick| pick.opening(false))?;
        Some(line.words()).filter(|words| !words.is_empty())
    }

    pub(super) fn start_dj(&mut self) {
        if self.dj_active() {
            if !self.believed_playing() {
                self.actions.push(Action::TogglePlay);
            }
            return;
        }
        if self.dj.waiting {
            return;
        }
        self.dj.reset();
        self.dj.waiting = true;
        self.dj.asked = true;
        // Sets put together here draw on them, should it come to that.
        self.ensure_liked_songs();
        if matches!(
            self.local_playback,
            LocalPlayback::Unavailable | LocalPlayback::Failed(_)
        ) {
            self.dj.own = true;
            self.make_dj_set();
        } else {
            self.ask_dj(What::Open {
                language: self.locale.tag().to_owned(),
            });
        }
    }

    /// The DJ button: something else, now.
    pub(super) fn next_dj_set(&mut self) {
        if !self.dj_active() {
            self.start_dj();
            return;
        }
        let at = self.dj_position().unwrap_or(0);
        if let Some(opening) = self.dj.next_opening(at) {
            self.play_dj_from(opening, true);
        } else if let Some(set) = self.dj.ahead.take() {
            self.play_dj_set(set, true);
        } else {
            self.dj.waiting = true;
            self.ask_for_dj_set();
        }
    }

    /// Goes on with the next set when this one was heard out.
    pub(super) fn continue_dj(&mut self) {
        if let Some(set) = self.dj.ahead.take() {
            self.play_dj_set(set, false);
        } else {
            self.dj.waiting = true;
            self.ask_for_dj_set();
        }
    }

    /// Whether Next would leave the DJ with nothing to play.
    pub(super) fn dj_at_end(&self) -> bool {
        self.dj_active()
            && self.queued_by_hand().is_empty()
            && self.dj_position() == Some(self.dj.set.picks.len() - 1)
    }

    fn ask_dj(&mut self, what: What) {
        self.backend.send(Command::Dj(Ask {
            generation: self.dj.generation,
            what,
        }));
    }

    fn ask_for_dj_set(&mut self) {
        if std::mem::replace(&mut self.dj.asked, true) {
            return;
        }
        if self.dj.own {
            self.make_dj_set();
            return;
        }
        let language = self.locale.tag().to_owned();
        let what = match self.dj.next.take() {
            Some(url) => What::More { url, language },
            None => What::Open { language },
        };
        self.ask_dj(what);
    }

    pub(super) fn receive_dj(&mut self, answer: Answer) {
        if answer.generation != self.dj.generation {
            return;
        }
        match answer.what {
            Answered::Page(Ok(page)) => {
                self.dj.next = page.next;
                self.receive_dj_set(Set {
                    theme: None,
                    picks: page.picks,
                });
            }
            Answered::Page(Err(error)) => {
                log::info!("sets are put together here: {error}");
                self.dj.own = true;
                self.make_dj_set();
            }
            Answered::Station(result) => {
                let Some(theme) = self.dj.pending.take() else {
                    return;
                };
                let songs = result.unwrap_or_else(|error| {
                    log::info!("no radio for the DJ: {error}");
                    Vec::new()
                });
                if !self.try_dj_theme(theme, songs) {
                    self.make_dj_set();
                }
            }
        }
    }

    /// Puts the next set together, or asks for the radio it is made of.
    fn make_dj_set(&mut self) {
        while self.dj.misses < MOST_MISSES {
            if self.dj.themes.is_empty() {
                let themes = own::plan(&self.taste(), &mut rand::rng());
                if themes.is_empty() {
                    break;
                }
                self.dj.themes = themes.into();
            }
            let Some(theme) = self.dj.themes.pop_front() else {
                break;
            };
            if let Some(seed) = theme.seed() {
                let seed = seed.to_owned();
                self.dj.pending = Some(theme);
                self.ask_dj(What::Station { seed });
                return;
            }
            if self.try_dj_theme(theme, Vec::new()) {
                return;
            }
        }
        self.dj.asked = false;
        if std::mem::take(&mut self.dj.waiting) {
            self.dj.failed = Some(
                gettext(
                    self.locale,
                    "The DJ has nothing to go by yet. Play or like some songs first.",
                )
                .into_owned(),
            );
        }
    }

    fn try_dj_theme(&mut self, theme: Theme, station: Vec<Track>) -> bool {
        let songs = own::songs(
            &theme,
            &self.taste(),
            station,
            &self.dj.played,
            &mut rand::rng(),
        );
        if songs.len() < FEWEST {
            self.dj.misses += 1;
            return false;
        }
        self.receive_dj_set(Set {
            theme: Some(theme),
            picks: songs.into_iter().map(Pick::plain).collect(),
        });
        true
    }

    fn taste(&self) -> Taste<'_> {
        let mut artists: Vec<(String, String)> = self
            .home
            .top_artists
            .get()
            .into_iter()
            .flatten()
            .map(|artist| (format!("spotify:artist:{}", artist.id), artist.name.clone()))
            .collect();
        if artists.is_empty() {
            // The log knows who was played, if not in what order.
            for listen in self.log.listens().iter().rev() {
                let song = self.log.song(&listen.uri);
                for artist in song.into_iter().flat_map(|song| &song.artists) {
                    if let Some(id) = &artist.id {
                        let found = (format!("spotify:artist:{id}"), artist.name.clone());
                        if !artists.contains(&found) {
                            artists.push(found);
                        }
                    }
                }
                if artists.len() >= 10 {
                    break;
                }
            }
        }
        Taste {
            log: &self.log,
            liked: (self.library.liked.items.iter())
                .map(|saved| &saved.track)
                .collect(),
            top: self.home.top_songs.get().into_iter().flatten().collect(),
            artists,
            now: jiff::Timestamp::now(),
            zone: jiff::tz::TimeZone::system(),
        }
    }

    fn receive_dj_set(&mut self, set: Set) {
        self.dj.asked = false;
        self.dj.misses = 0;
        for pick in &set.picks {
            self.dj.played.insert(pick.track.uri.clone());
            if let Some(id) = &pick.track.id {
                self.track_cache
                    .entry(id.clone())
                    .or_insert_with(|| pick.track.clone());
            }
        }
        self.request_contains(set.picks.iter().map(|p| p.track.uri.clone()).collect());
        if std::mem::take(&mut self.dj.waiting) {
            let jumped = self.dj_active();
            self.play_dj_set(set, jumped);
        } else {
            self.dj.ahead = Some(set);
        }
    }

    fn play_dj_set(&mut self, set: Set, jumped: bool) {
        self.dj.failed = None;
        self.dj.set = set;
        self.dj.revision += 1;
        self.play_dj_from(0, jumped);
    }

    fn play_dj_from(&mut self, index: usize, jumped: bool) {
        let Some(pick) = self.dj.set.picks.get(index) else {
            return;
        };
        let uri = pick.track.uri.clone();
        if jumped {
            self.dj.booth.jump_to(&uri);
        }
        // The DJ chose the order, and goes on where a list would repeat.
        if self.shuffle_wanted {
            // Its playlist need not come back for the DJ to replace it.
            self.smart.forget();
            self.set_shuffle(false);
        }
        if self.local_repeat() != RepeatMode::Off {
            self.set_repeat(RepeatMode::Off);
        }
        self.actions.push(Action::PlayFromRow {
            context: self.dj_context(),
            uri,
            index: index as u32,
        });
        self.prepare_dj(index);
    }

    /// What a row of the set plays.
    pub fn dj_context(&self) -> RowContext {
        RowContext::View {
            uris: (self.dj.set.picks.iter())
                .map(|pick| pick.track.uri.clone())
                .collect(),
            context_uri: CONTEXT.to_owned(),
            editable_playlist: None,
        }
    }

    /// The song playing changed: has what comes after it ready.
    pub(super) fn follow_dj(&mut self, uri: &str) {
        if !self.dj_active() {
            return;
        }
        let Some(at) = self.dj.position(uri) else {
            return;
        };
        self.prepare_dj(at);
        if at + RUNNING_LOW >= self.dj.set.picks.len() - 1 && self.dj.ahead.is_none() {
            self.ask_for_dj_set();
        }
    }

    /// Has the lines spoken that may be needed from `at` on.
    fn prepare_dj(&mut self, at: usize) {
        let picks = &self.dj.set.picks;
        let mut wanted: Vec<(String, Cue, crate::dj::Line)> = Vec::new();
        let mut want = |pick: &Pick, cue: Cue, line: &crate::dj::Line| {
            if !self.dj.booth.has(&pick.track.uri, cue) {
                wanted.push((pick.track.uri.clone(), cue, line.clone()));
            }
        };
        if let Some(line) = picks.get(at).and_then(|pick| pick.lines.get(&Cue::Outro)) {
            want(&picks[at], Cue::Outro, line);
        }
        if let Some(pick) = picks.get(at + 1)
            && let Some((cue, line)) = pick.opening(false)
        {
            want(pick, cue, line);
        }
        if let Some(opening) = self.dj.next_opening(at)
            && let Some((cue, line)) = picks[opening].opening(true)
        {
            want(&picks[opening], cue, line);
        }
        wanted.dedup();
        for (uri, cue, line) in wanted {
            self.ask_dj(What::Speak { uri, cue, line });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::headless_app;
    use super::*;
    use crate::dj::{Line, Page as Songs};
    use crate::player::{LocalState, LocalTrack};

    fn uri(name: &str) -> String {
        format!("spotify:track:{name}")
    }

    fn track(name: &str) -> Track {
        Track {
            id: Some(name.into()),
            uri: uri(name),
            name: name.into(),
            duration_ms: 200_000,
            artists: vec![crate::api::models::ArtistRef {
                name: name.into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// Songs from Spotify's DJ; an upper-case name is introduced.
    fn songs(names: &str, next: Option<&str>) -> Answered {
        let picks = names.chars().map(|name| {
            let mut pick = Pick::plain(track(&name.to_string()));
            if name.is_uppercase() {
                for cue in [Cue::Intro, Cue::Jump] {
                    let ssml = format!("<speak>{cue:?} {name}</speak>");
                    let line = Line {
                        ssml,
                        ..Line::default()
                    };
                    pick.lines.insert(cue, line);
                }
            }
            pick
        });
        Answered::Page(Ok(Songs {
            picks: picks.collect(),
            next: next.map(str::to_owned),
        }))
    }

    struct Bench {
        app: App,
        ctx: egui::Context,
    }

    impl Bench {
        fn new() -> Self {
            let mut app = headless_app();
            app.backend.set_offline(true);
            app.local.connected = true;
            app.local_playback = LocalPlayback::Ready {
                device_id: "here".into(),
            };
            Self {
                app,
                ctx: egui::Context::default(),
            }
        }

        fn act(&mut self, action: Action) {
            self.app.actions.push(action);
            self.settle();
        }

        fn settle(&mut self) {
            while !self.app.actions.is_empty() {
                for action in std::mem::take(&mut self.app.actions) {
                    self.app.apply(action, &self.ctx);
                }
            }
        }

        fn answer(&mut self, what: Answered) {
            let generation = self.app.dj.generation;
            self.app.receive_dj(Answer { generation, what });
            self.settle();
        }

        /// The player reports `name` playing from its start.
        fn hears(&mut self, name: &str) {
            let state = LocalState {
                connected: true,
                playback: Playback::Playing,
                track: Some(LocalTrack {
                    uri: uri(name),
                    duration_ms: 200_000,
                    ..Default::default()
                }),
                track_sequence: self.app.local.track_sequence + 1,
                ..self.app.local.clone()
            };
            self.app.handle_local(state);
            self.settle();
        }

        /// The song playing ends with nothing after it.
        fn ends(&mut self) {
            self.app.local.position_ms = 199_000;
            let state = LocalState {
                playback: Playback::Stopped,
                ..self.app.local.clone()
            };
            self.app.handle_local(state);
            self.settle();
        }

        /// The last list handed to the player, and where it starts.
        fn loaded(&mut self) -> Option<(String, u32)> {
            let commands = self.app.backend.take_player_commands();
            commands
                .into_iter()
                .rev()
                .find_map(|command| match command {
                    PlayerCommand::Load(load) => Some((
                        load.uris
                            .iter()
                            .map(|uri| uri.replace("spotify:track:", ""))
                            .collect(),
                        load.offset_index.unwrap_or(0),
                    )),
                    _ => None,
                })
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            self.app.backend.shutdown();
        }
    }

    #[test]
    fn spotifys_dj_plays_set_after_set() {
        let mut bench = Bench::new();
        bench.app.shuffle_wanted = true;
        bench.act(Action::StartDj);
        assert!(bench.app.dj.waiting);
        assert!(matches!(
            bench.app.backend.take_dj_asks()[..],
            [What::Open { .. }]
        ));
        bench.answer(songs("Abcd", Some("two")));
        assert_eq!(bench.loaded(), Some(("Abcd".into(), 0)));
        assert!(!bench.app.dj.waiting && !bench.app.shuffle_wanted);
        assert!(bench.app.dj_active());
        assert_eq!(bench.app.playing_from().unwrap().page, Some(Page::Dj));
        bench.hears("A");
        assert_eq!(bench.app.dj_words().as_deref(), Some("Intro A"));
        assert!(bench.app.backend.take_dj_asks().is_empty());

        // The next set is asked for once, before this one runs out.
        bench.hears("b");
        bench.hears("c");
        assert!(matches!(
            &bench.app.backend.take_dj_asks()[..],
            [What::More { url, .. }] if url == "two"
        ));
        bench.answer(songs("Efg", None));
        assert_eq!(bench.loaded(), None, "it waits for its turn");
        bench.hears("d");
        assert!(bench.app.backend.take_dj_asks().is_empty());
        bench.ends();
        assert_eq!(bench.loaded(), Some(("Efg".into(), 0)));
    }

    /// Turning Smart Shuffle off puts its playlist back in the player, which
    /// the DJ is about to replace.
    #[test]
    fn the_dj_takes_over_from_smart_shuffle_with_one_load() {
        use crate::smart_shuffle::{Answer, Found};
        let mut bench = Bench::new();
        bench.app.local_ready = true;
        bench.act(Action::SetShuffle(true));
        bench.act(Action::PlayContext {
            uri: "spotify:playlist:p".into(),
            offset_uri: Some(uri("x")),
            offset_index: None,
        });
        bench.hears("x");
        bench.act(Action::SmartShuffle);
        let asks = bench.app.backend.take_smart_asks();
        bench.app.receive_smart_shuffle(Answer {
            generation: asks.last().unwrap().generation,
            result: Ok(Found {
                songs: vec![uri("x"), uri("y")],
                suggested: vec![Track {
                    uri: uri("z"),
                    ..Default::default()
                }],
            }),
        });
        assert_eq!(bench.loaded(), Some(("xyz".into(), 0)));

        bench.act(Action::StartDj);
        bench.answer(songs("Abcd", None));
        let commands = bench.app.backend.take_player_commands();
        let loads: Vec<&LoadSpec> = (commands.iter())
            .filter_map(|command| match command {
                PlayerCommand::Load(load) => Some(load),
                _ => None,
            })
            .collect();
        assert_eq!(loads.len(), 1, "{loads:?}");
        assert_eq!(loads[0].uris[0], uri("A"));
        assert!(!bench.app.smart.wanted && !bench.app.shuffle_wanted);
    }

    #[test]
    fn the_button_turns_to_the_next_thing_the_dj_introduces() {
        let mut bench = Bench::new();
        bench.act(Action::StartDj);
        bench.answer(songs("AbCd", Some("two")));
        bench.hears("A");
        bench.loaded();
        bench.act(Action::NextDjSet);
        assert_eq!(bench.loaded(), Some(("AbCd".into(), 2)));
        bench.hears("C");
        // Nothing more in this one: the next is asked for and plays at once.
        bench.app.backend.take_dj_asks();
        bench.act(Action::NextDjSet);
        assert_eq!(bench.loaded(), None);
        assert!(bench.app.dj.waiting);
        bench.answer(songs("Efg", None));
        assert_eq!(bench.loaded(), Some(("Efg".into(), 0)));
    }

    #[test]
    fn next_on_the_last_song_goes_on_with_the_dj() {
        let mut bench = Bench::new();
        bench.act(Action::StartDj);
        bench.answer(songs("Abc", Some("two")));
        bench.hears("A");
        bench.answer(songs("Def", None));
        bench.hears("c");
        bench.loaded();
        bench.act(Action::Next);
        assert_eq!(bench.loaded(), Some(("Def".into(), 0)));
    }

    #[test]
    fn without_spotifys_dj_sets_come_from_what_was_liked() {
        let mut bench = Bench::new();
        bench.app.library.liked.items = ["a", "b", "c", "d", "e", "f"]
            .map(|name| crate::api::models::SavedTrack {
                added_at: None,
                track: track(name),
            })
            .into();
        bench.act(Action::StartDj);
        bench.answer(Answered::Page(Err("no DJ for this account".into())));
        let (played, _) = bench.loaded().expect("a set");
        assert_eq!(played.len(), own::SET);
        assert!(bench.app.dj.own && bench.app.dj_active());
        assert_eq!(bench.app.dj.set.theme, Some(Theme::Forgotten));
        // An answer to the DJ before this one changes nothing.
        bench.app.receive_dj(Answer {
            generation: bench.app.dj.generation.wrapping_sub(1),
            what: songs("Xyz", None),
        });
        assert!(bench.app.dj.own && bench.app.dj.ahead.is_none());
    }

    #[test]
    fn a_radio_that_does_not_answer_is_passed_over() {
        let mut bench = Bench::new();
        bench.app.home.top_artists = Loadable::Loaded(vec![crate::api::models::Artist {
            id: "x".into(),
            name: "X".into(),
            ..Default::default()
        }]);
        bench.act(Action::StartDj);
        bench.answer(Answered::Page(Err("none".into())));
        for _ in 0..MOST_MISSES {
            assert!(bench.app.dj.waiting);
            bench.answer(Answered::Station(Err("none".into())));
        }
        assert!(!bench.app.dj.waiting && bench.app.dj.failed.is_some());
        // Asking again starts over.
        bench.act(Action::StartDj);
        assert!(bench.app.dj.waiting && bench.app.dj.failed.is_none());
        bench.answer(Answered::Page(Err("none".into())));
        bench.answer(Answered::Station(Ok(["a", "b", "c", "d"]
            .map(track)
            .into())));
        assert_eq!(bench.loaded().map(|(songs, _)| songs.len()), Some(4));
    }

    #[test]
    fn playing_something_else_ends_the_dj() {
        let mut bench = Bench::new();
        bench.act(Action::StartDj);
        bench.answer(songs("Abc", Some("two")));
        bench.hears("A");
        bench.act(Action::PlayUris {
            uris: vec![uri("x"), uri("y")],
            index: 0,
        });
        assert!(!bench.app.dj_active());
        bench.app.backend.take_dj_asks();
        bench.hears("y");
        bench.ends();
        assert!(bench.app.backend.take_dj_asks().is_empty());
    }
}
