//! Running Smart Shuffle: asking for a playlist's suggestions and putting
//! the mix in the player without stopping the song that plays.

use super::*;
use crate::smart_shuffle::{Answer, Ask, Found, fits, is_liked, mix};

#[derive(Default)]
pub struct SmartShuffle {
    /// Chosen by the listener, for every playlist until shuffle is turned off.
    pub wanted: bool,
    /// Tells the answer for this playlist from the one for the last.
    generation: u64,
    asked: Option<String>,
    /// The playlist Spotify suggests nothing for.
    refused: Option<String>,
    found: Option<(String, Found)>,
    /// The songs handed to the player, and which of them are suggestions.
    list: Vec<String>,
    suggested: HashSet<String>,
    /// The song that plays on while the list around it is replaced. Its
    /// second start is not another listen.
    reloading: Option<String>,
}

impl SmartShuffle {
    pub(super) fn new(wanted: bool) -> Self {
        Self {
            wanted,
            ..Self::default()
        }
    }

    /// Something else starts: neither the mix nor its answer is for it.
    pub(super) fn forget(&mut self) {
        *self = Self {
            wanted: self.wanted,
            generation: self.generation.wrapping_add(1),
            ..Self::default()
        };
    }

    /// The mix was heard out. What Spotify follows it with is no playlist to
    /// mix again.
    pub(super) fn ended(&mut self) {
        let over = self.found.take().map(|(context, _)| context);
        self.forget();
        self.refused = over;
    }

    /// Whether the player starting `uri` again is only the list changing
    /// around it.
    pub(super) fn goes_on_with(&mut self, uri: Option<&str>) -> bool {
        self.reloading
            .take()
            .is_some_and(|reloading| Some(reloading.as_str()) == uri)
    }
}

impl App {
    /// Only this computer's players can be handed a mix.
    fn smart_shuffle_fits_player(&self) -> bool {
        matches!(self.target(), Target::Local) || self.targets_own_soloist()
    }

    /// Only the playback session can ask for suggestions. Soloist plays
    /// without one until the listener approves it.
    fn smart_shuffle_possible(&self) -> bool {
        self.local_ready && self.smart_shuffle_fits_player()
    }

    /// What Smart Shuffle would add to. Soloist goes on with its list after a
    /// restart without saying where it is from; when the song and all that is
    /// known to follow are liked, that is Liked Songs.
    pub fn smart_shuffle_context(&self) -> Option<String> {
        if let Some(context) = self.playing_context_uri() {
            return Some(context);
        }
        if self.assumed_context.is_some() || !self.own_soloist_holds_a_list() {
            return None;
        }
        let liked = |uri: &str| {
            let mut rows = self.library.liked.items.iter();
            rows.any(|saved| saved.track.uri == uri)
        };
        let song = self.now_playing_live()?.uri;
        let next_liked = self.queue.get().is_none_or(|queue| {
            let mut next = queue.queue.iter().map(|item| item.uri());
            next.all(|uri| liked(uri) || self.manual_queue.iter().any(|added| added == uri))
        });
        (liked(&song) && next_liked)
            .then(|| self.user_id().map(crate::link::liked_songs_uri))
            .flatten()
    }

    /// Whether the shuffle button leads to Smart Shuffle for `context`.
    pub fn smart_shuffle_offered(&self, context: Option<&str>) -> bool {
        self.shuffle_wanted
            && !self.smart.wanted
            && self.smart_shuffle_fits_player()
            && context.is_some_and(fits)
    }

    /// Whether `context` plays with suggestions, or is about to.
    pub fn smart_shuffle_shown(&self, context: Option<&str>) -> bool {
        if !self.smart_shuffle_possible() {
            // Another device says so itself.
            return self
                .remote_fresh()
                .is_some_and(|remote| remote.state.shuffle_state && remote.state.smart_shuffle);
        }
        self.smart.wanted
            && self.shuffle_wanted
            && context.is_some_and(|context| {
                fits(context) && self.smart.refused.as_deref() != Some(context)
            })
    }

    /// Whether the playing list holds `uri` as a suggestion.
    pub fn is_suggested(&self, uri: &str) -> bool {
        self.smart.suggested.contains(uri) && self.smart_shuffle_plays()
    }

    /// Whether this computer's own player holds the mix.
    pub(super) fn smart_shuffle_loaded(&self) -> bool {
        !self.smart.list.is_empty() && self.local_list.as_ref() == Some(&self.smart.list)
    }

    fn smart_shuffle_plays(&self) -> bool {
        match self.target() {
            Target::Local => self.smart_shuffle_loaded(),
            _ => {
                !self.smart.list.is_empty()
                    && self.targets_own_soloist()
                    && self.smart.found.as_ref().map(|(context, _)| context)
                        == self.playing_context_uri().as_ref()
            }
        }
    }

    /// Shows the playing playlist with suggestions, for a deterministic
    /// demonstration.
    #[cfg(feature = "demo")]
    pub(crate) fn play_as_smart_shuffle(&mut self, list: Vec<String>, suggested: Vec<String>) {
        self.shuffle_wanted = true;
        self.local.shuffle = true;
        self.smart.wanted = true;
        self.smart.suggested = suggested.into_iter().collect();
        self.smart.list = list.clone();
        self.local_list = Some(list);
    }

    pub(super) fn start_smart_shuffle(&mut self) {
        self.smart.wanted = true;
        self.smart.refused = None;
        self.session_dirty = true;
        if !self.shuffle_wanted {
            self.set_shuffle(true);
        }
        if matches!(
            self.local_playback,
            LocalPlayback::Unavailable | LocalPlayback::Failed(_)
        ) && !self.local_ready
        {
            self.dialog = Some(Dialog::SmartShuffleAccess);
        }
        self.follow_smart_shuffle();
    }

    /// Has the playing playlist's suggestions found, then plays the mix.
    pub(super) fn follow_smart_shuffle(&mut self) {
        if !self.smart.wanted
            || !self.shuffle_wanted
            || !self.smart_shuffle_possible()
            || self.smart_shuffle_plays()
        {
            return;
        }
        let Some(context) = self.smart_shuffle_context().filter(|context| fits(context)) else {
            return;
        };
        let is_this = |held: &Option<String>| held.as_ref() == Some(&context);
        if is_this(&self.smart.refused) || is_this(&self.smart.asked) {
            return;
        }
        if (self.smart.found.as_ref()).is_some_and(|(found, _)| *found == context) {
            self.play_smart_shuffle();
            return;
        }
        let songs = if is_liked(&context) {
            let liked: Vec<String> = (self.library.liked.items.iter())
                .map(|saved| saved.track.uri.clone())
                .collect();
            if liked.is_empty() {
                self.ensure_liked_songs();
                return;
            }
            Some(liked)
        } else {
            None
        };
        log::info!("Smart Shuffle: asking for suggestions");
        self.smart.generation = self.smart.generation.wrapping_add(1);
        self.smart.asked = Some(context.clone());
        self.backend.send(Command::SmartShuffle(Ask {
            generation: self.smart.generation,
            context,
            songs,
        }));
    }

    pub(super) fn receive_smart_shuffle(&mut self, answer: Answer) {
        if answer.generation != self.smart.generation {
            return;
        }
        let Some(context) = self.smart.asked.take() else {
            return;
        };
        match answer.result {
            Ok(found) => {
                log::info!(
                    "Smart Shuffle: {} suggestions for {} songs",
                    found.suggested.len(),
                    found.songs.len()
                );
                for track in &found.suggested {
                    if let Some(id) = &track.id {
                        self.track_cache
                            .entry(id.clone())
                            .or_insert_with(|| track.clone());
                    }
                }
                self.smart.found = Some((context, found));
                self.follow_smart_shuffle();
            }
            Err(error) => {
                log::info!("Smart Shuffle: {error}");
                self.smart.refused = Some(context);
                self.toast(gettext(
                    self.locale,
                    "Spotify has no suggestions for this playlist right now. Plain shuffle goes on.",
                ));
            }
        }
    }

    /// Puts the mix around the song that plays.
    fn play_smart_shuffle(&mut self) {
        let Some((context, found)) = self.smart.found.clone() else {
            return;
        };
        // A song still on its way brings the mix along once it plays.
        let Some(now) = self
            .now_playing_live()
            .filter(|now| self.current_track_uri().as_ref() == Some(&now.uri))
        else {
            return;
        };
        let local = matches!(self.target(), Target::Local);
        // Previous still leads back to what was heard.
        let mut list = if local && self.local_history.track == now.uri {
            self.local_history.previous.clone()
        } else {
            Vec::new()
        };
        let index = list.len();
        let room = MAX_PLAYED_URIS.saturating_sub(index);
        let mixed = mix(&found, &now.uri, &list, room, &mut rand::rng());
        list.extend(mixed);
        if local {
            self.local_list = Some(list.clone());
            self.smart.reloading = Some(now.uri.clone());
            self.backend.player(PlayerCommand::Load(LoadSpec {
                uris: list.clone(),
                offset_index: Some(index as u32),
                position_ms: now.position_ms,
                play: self.believed_playing(),
                repeat: Some(self.local_repeat()),
                ..LoadSpec::default()
            }));
        } else {
            if !self.believed_playing() {
                return;
            }
            // Soloist cannot play local files, and shuffles the mix itself.
            list.retain(|uri| *uri == now.uri || !uri.starts_with(LOCAL_URI_PREFIX));
            let mut request = PlayRequest::tracks(list.clone()).starting_at_index(0);
            request.position_ms = now.position_ms;
            self.start_play(request, false);
        }
        self.smart.suggested = (found.suggested.iter())
            .map(|track| track.uri.clone())
            .collect();
        self.smart.list = list;
        self.smart.found = Some((context.clone(), found));
        self.keep_context(context, true);
    }

    /// The list that starts is still `uri` to the listener.
    fn keep_context(&mut self, uri: String, shuffle: bool) {
        self.assumed_context = Some(AssumedContext {
            uri,
            shuffle: Some(shuffle),
            at: Instant::now(),
        });
        self.queue_recheck_at = Some(Instant::now() + QUEUE_RECHECK);
        self.session_dirty = true;
    }

    /// Shuffle was turned off: the playlist itself goes on, in its own
    /// order, from the song that plays.
    pub(super) fn leave_smart_shuffle(&mut self) {
        if !std::mem::take(&mut self.smart.wanted) {
            return;
        }
        let plays = self.smart_shuffle_plays();
        let found = self.smart.found.take();
        self.smart.forget();
        let (Some((context, found)), Some(now)) = (found, self.now_playing_live()) else {
            return;
        };
        if !plays {
            return;
        }
        let playing = self.believed_playing();
        self.shuffle_wanted = false;
        let mut request = if found.songs.contains(&now.uri) {
            PlayRequest::context(context.clone()).starting_at_uri(now.uri.clone())
        } else {
            // A suggestion is nowhere in the playlist; it leads into it.
            let mut uris = vec![now.uri.clone()];
            uris.extend(found.songs);
            uris.truncate(MAX_PLAYED_URIS);
            PlayRequest::tracks(uris).starting_at_index(0)
        };
        request.position_ms = now.position_ms;
        if matches!(self.target(), Target::Local) {
            let load = LoadSpec {
                play: playing,
                repeat: Some(self.local_repeat()),
                ..local_load(&request, false)
            };
            self.local_list = autoplay_list(&load);
            self.smart.reloading = Some(now.uri);
            self.backend.player(PlayerCommand::Load(load));
        } else if playing {
            self.start_play(request, false);
        }
        self.keep_context(context, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{headless_app, liked_rows, listening_on_soloist, sent_play};
    use crate::player::LocalTrack;

    const PLAYLIST: &str = "spotify:playlist:p";

    fn uri(name: char) -> String {
        format!("spotify:track:{name}")
    }

    struct Bench {
        app: App,
        ctx: egui::Context,
    }

    impl Bench {
        /// Song `a` of a playlist plays shuffled on this computer.
        fn new() -> Self {
            let mut app = headless_app();
            app.backend.set_offline(true);
            app.local.connected = true;
            app.local_ready = true;
            let mut bench = Self {
                app,
                ctx: egui::Context::default(),
            };
            bench.act(Action::SetShuffle(true));
            bench.act(Action::PlayContext {
                uri: PLAYLIST.into(),
                offset_uri: Some(uri('a')),
                offset_index: None,
            });
            bench.hears('a');
            bench.app.backend.take_player_commands();
            bench
        }

        fn act(&mut self, action: Action) {
            self.app.apply(action, &self.ctx);
        }

        fn hears(&mut self, name: char) {
            let state = LocalState {
                connected: true,
                playback: Playback::Playing,
                position_ms: 0,
                track: Some(LocalTrack {
                    uri: uri(name),
                    duration_ms: 200_000,
                    ..Default::default()
                }),
                track_sequence: self.app.local.track_sequence + 1,
                ..self.app.local.clone()
            };
            self.app.handle_local(state);
        }

        fn answer(&mut self, result: Result<Found, String>) {
            let generation = self.app.smart.generation;
            self.app
                .receive_smart_shuffle(Answer { generation, result });
        }

        fn finds(&mut self, songs: &str, suggested: &str) {
            self.answer(Ok(Found {
                songs: songs.chars().map(uri).collect(),
                suggested: (suggested.chars())
                    .map(|name| Track {
                        id: Some(name.to_string()),
                        uri: uri(name),
                        ..Default::default()
                    })
                    .collect(),
            }));
        }

        fn load(&mut self) -> Option<LoadSpec> {
            let commands = self.app.backend.take_player_commands();
            commands
                .into_iter()
                .rev()
                .find_map(|command| match command {
                    PlayerCommand::Load(load) => Some(load),
                    _ => None,
                })
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            self.app.backend.shutdown();
        }
    }

    /// The mix goes in around the playing song, which plays on from where it
    /// is and is not heard twice.
    #[test]
    fn the_mix_takes_over_without_stopping_the_song() {
        let mut bench = Bench::new();
        assert!(bench.app.smart_shuffle_offered(Some(PLAYLIST)));
        assert!(!bench.app.smart_shuffle_offered(Some("spotify:album:a")));
        bench.act(Action::SmartShuffle);
        assert!(bench.app.smart_shuffle_shown(Some(PLAYLIST)), "at once");
        let asks = bench.app.backend.take_smart_asks();
        assert_eq!(asks.len(), 1);
        assert_eq!(
            (asks[0].context.as_str(), &asks[0].songs),
            (PLAYLIST, &None)
        );

        bench.app.local.position_ms = 42_000;
        bench.app.local_history = crate::player::LocalHistory {
            track: uri('a'),
            previous: vec![uri('z')],
        };
        bench.finds("abcd", "12");
        let load = bench.load().expect("the mix is loaded");
        assert_eq!(load.uris[..2], [uri('z'), uri('a')]);
        assert_eq!((load.offset_index, load.position_ms), (Some(1), 42_000));
        assert!(load.play && load.shuffle.is_none(), "{load:?}");
        assert_eq!(load.uris.len(), 6, "{:?}", load.uris);
        assert_eq!(load.uris[5], uri('1'));

        // The player starts the same song again, and says shuffle is off.
        let listened = bench.app.log.listens().len();
        bench.app.local.shuffle = false;
        bench.hears('a');
        assert!(bench.app.local.shuffle && bench.app.shuffle_wanted);
        assert_eq!(bench.app.log.listens().len(), listened, "one listen");
        assert_eq!(bench.app.playing_context_uri().as_deref(), Some(PLAYLIST));
        assert!(bench.app.is_suggested(&uri('1')) && !bench.app.is_suggested(&uri('b')));
        assert!(bench.app.backend.take_smart_asks().is_empty(), "asked once");
        assert!(bench.load().is_none(), "loaded once");
    }

    #[test]
    fn turning_it_off_goes_on_with_the_playlist_itself() {
        for (playing, context) in [('b', Some(PLAYLIST)), ('1', None)] {
            let mut bench = Bench::new();
            bench.act(Action::SmartShuffle);
            bench.finds("abcd", "12");
            bench.hears('a');
            bench.hears(playing);
            bench.app.backend.take_player_commands();
            bench.act(Action::ToggleShuffle);
            assert!(!bench.app.smart.wanted && !bench.app.shuffle_wanted);
            let load = bench.load().expect("the playlist");
            assert_eq!(load.context_uri.as_deref(), context);
            match context {
                Some(_) => assert_eq!(load.offset_uri, Some(uri('b'))),
                None => assert_eq!(
                    load.uris,
                    ['1', 'a', 'b', 'c', 'd'].map(uri),
                    "a suggestion leads into the playlist"
                ),
            }
            assert_ne!(load.shuffle, Some(true));
            assert_eq!(bench.app.playing_context_uri().as_deref(), Some(PLAYLIST));
        }
    }

    /// The mode stays for the next playlist, whose own suggestions are asked
    /// for; an answer for the last one is too late.
    #[test]
    fn the_next_playlist_gets_its_own_mix() {
        let mut bench = Bench::new();
        bench.act(Action::SmartShuffle);
        let old = bench.app.smart.generation;
        bench.act(Action::PlayContext {
            uri: "spotify:playlist:q".into(),
            offset_uri: Some(uri('k')),
            offset_index: None,
        });
        bench.hears('k');
        let asks = bench.app.backend.take_smart_asks();
        assert_eq!(asks.last().unwrap().context, "spotify:playlist:q");
        bench.app.backend.take_player_commands();
        bench.app.receive_smart_shuffle(Answer {
            generation: old,
            result: Ok(Found::default()),
        });
        assert!(bench.load().is_none());
        bench.finds("kl", "3");
        assert_eq!(bench.load().unwrap().uris, ['k', 'l', '3'].map(uri));

        // An album has none, and plays plainly shuffled.
        bench.act(Action::PlayContext {
            uri: "spotify:album:a".into(),
            offset_uri: Some(uri('m')),
            offset_index: None,
        });
        bench.hears('m');
        assert!(bench.app.backend.take_smart_asks().is_empty());
        assert!(!bench.app.smart_shuffle_shown(Some("spotify:album:a")));
        assert!(!bench.app.is_suggested(&uri('3')));
    }

    #[test]
    fn without_suggestions_plain_shuffle_goes_on() {
        let mut bench = Bench::new();
        bench.act(Action::SmartShuffle);
        bench.answer(Err("nothing".into()));
        assert!(bench.load().is_none());
        assert!(bench.app.shuffle_wanted);
        assert!(!bench.app.smart_shuffle_shown(Some(PLAYLIST)));
        bench.app.backend.take_smart_asks();
        bench.hears('b');
        assert!(bench.app.backend.take_smart_asks().is_empty(), "not again");
    }

    /// Another device is only told to shuffle, and says itself whether it
    /// adds suggestions.
    #[test]
    fn another_device_shows_its_own_mode() {
        let mut bench = Bench::new();
        bench.app.local = LocalState::default();
        bench.app.selected_device = Some("phone".into());
        bench.app.remote = Some(RemoteSnapshot {
            state: PlaybackState {
                is_playing: true,
                shuffle_state: true,
                smart_shuffle: true,
                ..Default::default()
            },
            received_at: Instant::now(),
        });
        assert!(!bench.app.smart_shuffle_offered(Some(PLAYLIST)));
        assert!(bench.app.smart_shuffle_shown(Some(PLAYLIST)));
    }

    /// Liked Songs of `abcd` in Soloist, which gets them as a plain list and
    /// so names no context for them.
    fn liked_on_soloist(name: &str) -> (egui::Context, App) {
        let (ctx, mut app) = listening_on_soloist(name);
        let liked = ['a', 'b', 'c', 'd'].map(uri);
        app.library.liked.items = liked_rows(&liked.each_ref().map(String::as_str));
        app.library.liked.loaded_once = true;
        app.library.liked.total = Some(4);
        app.library.liked.next_offset = None;
        (ctx, app)
    }

    fn soloist_reports(app: &mut App, name: char, playing: bool) {
        // The hold on what was just started is over.
        if let Some(assumed) = &mut app.assumed_context {
            assumed.at = Instant::now() - Duration::from_secs(60);
        }
        app.remote_poll_seq += 1;
        app.handle_api(ApiResponse::PlaybackState {
            seq: app.remote_poll_seq,
            result: Ok(Some(PlaybackState {
                device: Some(Device {
                    id: Some("own".into()),
                    ..Default::default()
                }),
                is_playing: playing,
                shuffle_state: app.shuffle_wanted,
                progress_ms: Some(30_000),
                item: Some(PlayableItem::Track(Track {
                    uri: uri(name),
                    duration_ms: 200_000,
                    ..Default::default()
                })),
                ..Default::default()
            })),
        });
    }

    #[test]
    fn soloist_playing_a_list_still_plays_the_playlist_it_came_from() {
        let liked = crate::link::liked_songs_uri("listener");
        let (ctx, mut app) = liked_on_soloist("smart-soloist-context");
        let row = Action::PlayFromRow {
            context: RowContext::Context {
                uri: liked.clone(),
                editable_playlist: None,
            },
            uri: uri('b'),
            index: 1,
        };
        app.apply(row, &ctx);
        for (name, playing) in [('b', true), ('c', true), ('c', false), ('c', true)] {
            soloist_reports(&mut app, name, playing);
            assert_eq!(
                app.playing_context_uri().as_ref(),
                Some(&liked),
                "{name} {playing}"
            );
        }
        app.backend.shutdown();
    }

    #[test]
    fn a_restart_remembers_what_soloist_plays_from() {
        let liked = crate::link::liked_songs_uri("listener");
        let (_ctx, mut app) = liked_on_soloist("smart-soloist-restart");
        app.resume_context = Some(liked.clone());
        app.resume_track = Some(uri('b'));
        for name in ['b', 'c'] {
            soloist_reports(&mut app, name, true);
            assert_eq!(app.playing_context_uri().as_ref(), Some(&liked), "{name}");
        }
        app.backend.shutdown();
    }

    /// A play held while Soloist started, or sent again, is a list by then.
    #[test]
    fn a_held_list_still_plays_the_playlist_it_came_from() {
        let liked = crate::link::liked_songs_uri("listener");
        let (ctx, mut app) = liked_on_soloist("smart-soloist-held");
        let row = Action::PlayFromRow {
            context: RowContext::View {
                uris: ['b', 'a'].map(uri).to_vec().into(),
                context_uri: liked.clone(),
                editable_playlist: None,
            },
            uri: uri('a'),
            index: 1,
        };
        app.apply(row, &ctx);
        let sent = app.backend.take_remote_play_requests();
        app.queued_play = Some(sent_play(&sent[0]).clone());
        app.replay_queued_play();
        assert_eq!(app.playing_context_uri().as_ref(), Some(&liked));
        // A song played on its own still is on its own.
        app.apply(
            Action::PlayUris {
                uris: vec![uri('q')],
                index: 0,
            },
            &ctx,
        );
        assert_eq!(app.playing_context_uri(), None);
        app.backend.shutdown();
    }

    /// Soloist plays without the session the suggestions come over. The
    /// button says so rather than doing nothing, and the mix starts once the
    /// listener has approved it.
    #[test]
    fn on_soloist_the_missing_approval_is_asked_for_and_then_the_mix_starts() {
        let liked = crate::link::liked_songs_uri("listener");
        let (ctx, mut app) = liked_on_soloist("smart-soloist-approval");
        assert!(!app.local_ready);
        app.apply(Action::SetShuffle(true), &ctx);
        let play = Action::PlayContext {
            uri: liked.clone(),
            offset_uri: Some(uri('b')),
            offset_index: None,
        };
        app.apply(play, &ctx);
        soloist_reports(&mut app, 'b', true);
        assert!(app.smart_shuffle_offered(Some(&liked)));

        app.apply(Action::SmartShuffle, &ctx);
        assert!(matches!(app.dialog, Some(Dialog::SmartShuffleAccess)));
        assert!(!app.smart_shuffle_shown(Some(&liked)), "not yet");
        assert!(app.backend.take_smart_asks().is_empty());
        // Left unanswered, the next press turns shuffle off as ever.
        assert!(!app.smart_shuffle_offered(Some(&liked)));

        app.handle_playback(LocalPlayback::Ready {
            device_id: "built-in".into(),
        });
        assert!(app.targets_own_soloist(), "Soloist stays the player");
        assert!(app.smart_shuffle_shown(Some(&liked)));
        let asks = app.backend.take_smart_asks();
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].songs.as_ref().map(Vec::len), Some(4));

        app.backend.take_remote_play_requests();
        app.receive_smart_shuffle(Answer {
            generation: asks[0].generation,
            result: Ok(Found {
                songs: ['a', 'b', 'c', 'd'].map(uri).to_vec(),
                suggested: vec![Track {
                    uri: uri('1'),
                    ..Default::default()
                }],
            }),
        });
        let sent = app.backend.take_remote_play_requests();
        assert_eq!(sent.len(), 1, "{sent:?}");
        let play = sent_play(&sent[0]);
        assert_eq!((&play.uris[0], play.uris.len()), (&uri('b'), 5));
        assert!(play.position_ms >= 30_000, "the song goes on");
        for (name, playing) in [('b', true), ('1', true), ('1', false)] {
            soloist_reports(&mut app, name, playing);
            assert!(app.smart_shuffle_shown(app.playing_context_uri().as_deref()));
            assert!(app.is_suggested(&uri('1')), "{name} {playing}");
        }
        assert!(app.backend.take_smart_asks().is_empty(), "asked once");
        app.backend.shutdown();
    }

    /// Soloist resumes the last run's list, and nothing says it was Liked
    /// Songs. The button offers Smart Shuffle all the same.
    #[test]
    fn a_resumed_list_of_liked_songs_is_recognised() {
        let liked = crate::link::liked_songs_uri("listener");
        let (ctx, mut app) = liked_on_soloist("smart-soloist-unknown");
        soloist_reports(&mut app, 'b', true);
        assert_eq!(app.playing_context_uri(), None);
        app.apply(Action::ToggleShuffle, &ctx);
        assert_eq!(app.smart_shuffle_context().as_ref(), Some(&liked));
        assert!(app.smart_shuffle_offered(app.smart_shuffle_context().as_deref()));
        app.apply(Action::SmartShuffle, &ctx);
        assert!(matches!(app.dialog, Some(Dialog::SmartShuffleAccess)));
        app.handle_playback(LocalPlayback::Ready {
            device_id: "built-in".into(),
        });
        assert_eq!(app.backend.take_smart_asks().len(), 1);

        // Any other song, or one with others after it, is from elsewhere.
        app.queue = Loadable::Loaded(crate::api::models::Queue {
            currently_playing: None,
            queue: vec![PlayableItem::Track(Track {
                uri: uri('x'),
                ..Default::default()
            })],
        });
        assert_eq!(app.smart_shuffle_context(), None);
        app.queue = Loadable::NotLoaded;
        soloist_reports(&mut app, 'x', true);
        assert_eq!(app.smart_shuffle_context(), None);
        app.backend.shutdown();
    }
}
