//! Lets the DJ speak between songs.
//!
//! Lines wait here decoded. When a song starts, what is said before it goes
//! out ahead of its first sound, after what is said once the song before it
//! ended. The equalizer, the volume and the picture follow, as for a song.
//!
//! The player's own thread writes the line, so nothing it is told is done
//! until the line ends. [`Booth::hush`] ends it at once for what this
//! window asks; a phone's request waits for the last word.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result, bail, ensure};
use librespot_playback::audio_backend::{Sink, SinkResult};
use librespot_playback::convert::Converter;
use librespot_playback::decoder::AudioPacket;
use librespot_playback::player::PlayerEvent;
use librespot_playback::{NUM_CHANNELS, SAMPLE_RATE};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::errors::Error;
use symphonia::core::io::MediaSourceStream;

use super::{Cue, Line};
use crate::anticensor::swap::Events;

const CHANNELS: usize = NUM_CHANNELS as usize;
/// How much is written before asking whether to go on: a twentieth of a second.
const STEP: usize = SAMPLE_RATE as usize / 20 * CHANNELS;
/// How loud Spotify plays, and how it measures lines that do not say.
const TARGET_LUFS: f64 = -14.0;
const USUAL_LOUDNESS: (f64, f64) = (-16.0, -3.0);
/// Only the lines around the next songs matter.
const MOST_LINES: usize = 12;

/// A line as it sounds.
#[derive(Debug, PartialEq)]
pub struct Clip {
    /// Left and right in turn, at the player's own rate.
    samples: Vec<f32>,
    loudness: (f64, f64),
}

impl Clip {
    pub fn new(sound: Vec<u8>, line: &Line) -> Result<Self> {
        Ok(Self {
            samples: decode(sound)?,
            loudness: line.loudness.unwrap_or(USUAL_LOUDNESS),
        })
    }

    /// Brings the line to the level of the music, kept below full scale.
    /// Music that is left as it was mastered has its line left as well.
    fn gain(&self, level: bool) -> f64 {
        let ratio = |db: f64| 10f64.powf(db / 20.0);
        let (loudness, peak) = self.loudness;
        if level {
            ratio(TARGET_LUFS - loudness).min(ratio(-peak))
        } else {
            1.0
        }
    }
}

fn decode(sound: Vec<u8>) -> Result<Vec<f32>> {
    let stream = MediaSourceStream::new(Box::new(Cursor::new(sound)), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(
            &Default::default(),
            stream,
            &Default::default(),
            &Default::default(),
        )?
        .format;
    let track = format.default_track().context("no sound in it")?;
    let id = track.id;
    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &Default::default())?;
    let mut samples = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(packet) if packet.track_id() != id => continue,
            Ok(packet) => packet,
            Err(Error::IoError(_)) => break,
            Err(error) => return Err(error.into()),
        };
        let sound = decoder.decode(&packet)?;
        let about = *sound.spec();
        ensure!(about.rate == SAMPLE_RATE, "at {} Hz", about.rate);
        let mut packet = SampleBuffer::<f32>::new(sound.capacity() as u64, about);
        packet.copy_interleaved_ref(sound);
        match about.channels.count() {
            // The DJ has one microphone.
            1 => samples.extend(packet.samples().iter().flat_map(|&s| [s, s])),
            CHANNELS => samples.extend_from_slice(packet.samples()),
            other => bail!("{other} channels"),
        }
    }
    ensure!(!samples.is_empty(), "an empty line");
    Ok(samples)
}

#[derive(Debug, Default)]
struct Lines {
    ready: HashMap<(String, Cue), Arc<Clip>>,
    /// The song the listener jumped to, which has other words before it.
    jumped: Option<String>,
}

/// Where lines wait for their song. The app keeps one for all its players.
#[derive(Debug, Default)]
pub struct Booth {
    lines: Mutex<Lines>,
    speaking: AtomicBool,
    hushed: AtomicBool,
}

impl Booth {
    fn lines(&self) -> MutexGuard<'_, Lines> {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn put(&self, uri: &str, cue: Cue, clip: Clip) {
        let mut lines = self.lines();
        if lines.ready.len() >= MOST_LINES {
            lines.ready.clear();
        }
        lines.ready.insert((uri.to_owned(), cue), Arc::new(clip));
    }

    pub fn has(&self, uri: &str, cue: Cue) -> bool {
        self.lines().ready.contains_key(&(uri.to_owned(), cue))
    }

    /// The listener asks for `uri` instead of what was coming.
    pub fn jump_to(&self, uri: &str) {
        self.lines().jumped = Some(uri.to_owned());
    }

    /// Another DJ, or none.
    pub fn clear(&self) {
        *self.lines() = Lines::default();
    }

    /// Ends the line being spoken.
    pub fn hush(&self) {
        if self.speaking() {
            self.hushed.store(true, Ordering::SeqCst);
        }
    }

    pub fn speaking(&self) -> bool {
        self.speaking.load(Ordering::SeqCst)
    }

    /// What is said before `uri`, once.
    fn opening(&self, uri: &str) -> Option<Arc<Clip>> {
        let mut lines = self.lines();
        let jumped = lines.jumped.take().is_some_and(|jumped| jumped == uri);
        let intro = lines.ready.remove(&(uri.to_owned(), Cue::Intro));
        let jump = lines.ready.remove(&(uri.to_owned(), Cue::Jump));
        if jumped {
            jump.or(intro)
        } else {
            intro.or(jump)
        }
    }

    /// What is said after `uri`, once.
    fn closing(&self, uri: &str) -> Option<Arc<Clip>> {
        self.lines().ready.remove(&(uri.to_owned(), Cue::Outro))
    }
}

/// The sink that says the lines waiting in a [`Booth`].
pub struct Talking {
    inner: Box<dyn Sink>,
    events: Events,
    booth: Arc<Booth>,
    /// Whether the music is brought to one level.
    level: bool,
    /// Told when a line starts and when it ends.
    told: Box<dyn Fn(bool)>,
    song: Option<String>,
    /// Whether the song was heard to its end.
    ended: bool,
    due: Vec<Arc<Clip>>,
}

impl Talking {
    pub fn new(
        inner: Box<dyn Sink>,
        events: Events,
        booth: Arc<Booth>,
        level: bool,
        told: Box<dyn Fn(bool)>,
    ) -> Self {
        Self {
            inner,
            events,
            booth,
            level,
            told,
            song: None,
            ended: false,
            due: Vec::new(),
        }
    }

    /// What happened since the last packet. As in AntiCensor's sink, each
    /// event is in before the sound it is about.
    fn catch_up(&mut self) {
        loop {
            let event = {
                let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
                events.as_mut().and_then(|events| events.try_recv().ok())
            };
            let Some(event) = event else { return };
            match event {
                PlayerEvent::TrackChanged { audio_item } => {
                    let uri = audio_item.uri.clone();
                    let before = self.song.replace(uri.clone());
                    self.due.clear();
                    if std::mem::take(&mut self.ended)
                        && let Some(before) = before
                    {
                        self.due.extend(self.booth.closing(&before));
                    }
                    self.due.extend(self.booth.opening(&uri));
                }
                PlayerEvent::EndOfTrack { .. } => self.ended = true,
                // A song picked up midway was introduced already.
                PlayerEvent::Playing { position_ms, .. }
                | PlayerEvent::Paused { position_ms, .. }
                | PlayerEvent::Seeked { position_ms, .. }
                    if position_ms > 0 =>
                {
                    self.due.clear();
                }
                _ => {}
            }
        }
    }

    fn speak(&mut self, converter: &mut Converter) -> SinkResult<()> {
        self.booth.hushed.store(false, Ordering::SeqCst);
        self.booth.speaking.store(true, Ordering::SeqCst);
        (self.told)(true);
        let result = self.say(converter);
        self.booth.speaking.store(false, Ordering::SeqCst);
        (self.told)(false);
        result
    }

    fn say(&mut self, converter: &mut Converter) -> SinkResult<()> {
        for clip in std::mem::take(&mut self.due) {
            let gain = clip.gain(self.level);
            for part in clip.samples.chunks(STEP) {
                if self.booth.hushed.load(Ordering::SeqCst) {
                    return Ok(());
                }
                let part = part.iter().map(|&s| f64::from(s) * gain).collect();
                self.inner.write(AudioPacket::Samples(part), converter)?;
            }
        }
        Ok(())
    }
}

impl Sink for Talking {
    fn start(&mut self) -> SinkResult<()> {
        self.inner.start()
    }

    fn stop(&mut self) -> SinkResult<()> {
        self.inner.stop()
    }

    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        self.catch_up();
        if !self.due.is_empty() {
            self.speak(converter)?;
        }
        self.inner.write(packet, converter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use librespot_core::SpotifyUri;
    use librespot_metadata::artist::ArtistsWithRole;
    use librespot_metadata::audio::{AudioItem, UniqueFields};
    use tokio::sync::mpsc::UnboundedSender;

    const FIRST: &str = "spotify:track:2L9M3x9RTHoJ313ajYr0dg";
    const SECOND: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";

    type Heard = Arc<Mutex<Vec<f64>>>;

    /// Notes the first sample of each packet.
    struct Ear {
        heard: Heard,
        booth: Arc<Booth>,
        hush_at: Option<usize>,
    }

    impl Sink for Ear {
        fn write(&mut self, packet: AudioPacket, _: &mut Converter) -> SinkResult<()> {
            let mut heard = self.heard.lock().unwrap();
            heard.push(packet.samples().unwrap()[0]);
            if self.hush_at == Some(heard.len()) {
                self.booth.hush();
            }
            Ok(())
        }
    }

    struct Bench {
        sink: Talking,
        booth: Arc<Booth>,
        events: UnboundedSender<PlayerEvent>,
        heard: Heard,
        told: Arc<Mutex<Vec<bool>>>,
    }

    impl Bench {
        fn new(hush_at: Option<usize>) -> Self {
            let (events, inbox) = tokio::sync::mpsc::unbounded_channel();
            let (heard, told) = (Heard::default(), Arc::<Mutex<Vec<bool>>>::default());
            let booth = Arc::<Booth>::default();
            let tell = Arc::clone(&told);
            let ear = Ear {
                heard: Arc::clone(&heard),
                booth: Arc::clone(&booth),
                hush_at,
            };
            let sink = Talking::new(
                Box::new(ear),
                Arc::new(Mutex::new(Some(inbox))),
                Arc::clone(&booth),
                false,
                Box::new(move |on| tell.lock().unwrap().push(on)),
            );
            Self {
                sink,
                booth,
                events,
                heard,
                told,
            }
        }

        fn starts(&self, uri: &str, position_ms: u32) {
            let track_id = SpotifyUri::from_uri(uri).unwrap();
            let audio_item = Box::new(AudioItem {
                track_id: track_id.clone(),
                uri: uri.into(),
                files: Default::default(),
                name: String::new(),
                covers: Vec::new(),
                language: Vec::new(),
                duration_ms: 1000,
                is_explicit: false,
                availability: Ok(()),
                alternatives: None,
                unique_fields: UniqueFields::Track {
                    artists: ArtistsWithRole(Vec::new()),
                    album: String::new(),
                    album_artists: Vec::new(),
                    popularity: 0,
                    number: 1,
                    disc_number: 1,
                },
            });
            let _ = self.events.send(PlayerEvent::TrackChanged { audio_item });
            let _ = self.events.send(PlayerEvent::Playing {
                play_request_id: 1,
                track_id,
                position_ms,
            });
        }

        fn ends(&self, uri: &str) {
            let _ = self.events.send(PlayerEvent::EndOfTrack {
                play_request_id: 1,
                track_id: SpotifyUri::from_uri(uri).unwrap(),
            });
        }

        /// A packet of the song, which sounds like a 1.
        fn plays(&mut self) -> Vec<f64> {
            let packet = AudioPacket::Samples(vec![1.0; 8]);
            self.sink.write(packet, &mut Converter::new(None)).unwrap();
            std::mem::take(&mut self.heard.lock().unwrap())
        }
    }

    fn clip(sound: f32, parts: usize) -> Clip {
        Clip {
            samples: vec![sound; STEP * parts],
            loudness: USUAL_LOUDNESS,
        }
    }

    #[test]
    fn the_dj_speaks_between_songs_and_once() {
        let mut bench = Bench::new(None);
        bench.booth.put(FIRST, Cue::Intro, clip(0.25, 2));
        bench.booth.put(FIRST, Cue::Outro, clip(0.5, 1));
        bench.booth.put(SECOND, Cue::Intro, clip(0.75, 1));
        bench.starts(FIRST, 0);
        assert_eq!(bench.plays(), [0.25, 0.25, 1.0]);
        assert_eq!(bench.plays(), [1.0]);
        bench.ends(FIRST);
        bench.starts(SECOND, 0);
        assert_eq!(bench.plays(), [0.5, 0.75, 1.0]);
        assert_eq!(*bench.told.lock().unwrap(), [true, false, true, false]);
        assert!(!bench.booth.speaking());
        // The same song again has nothing left to be said about it.
        bench.starts(SECOND, 0);
        assert_eq!(bench.plays(), [1.0]);
    }

    #[test]
    fn a_skipped_song_gets_no_last_word_and_a_jump_its_own_first() {
        let mut bench = Bench::new(None);
        bench.booth.put(FIRST, Cue::Outro, clip(0.5, 1));
        bench.booth.put(SECOND, Cue::Intro, clip(0.25, 1));
        bench.booth.put(SECOND, Cue::Jump, clip(0.75, 1));
        bench.starts(FIRST, 0);
        assert_eq!(bench.plays(), [1.0]);
        bench.booth.jump_to(SECOND);
        bench.starts(SECOND, 0);
        assert_eq!(bench.plays(), [0.75, 1.0]);
    }

    #[test]
    fn a_song_picked_up_midway_is_not_introduced() {
        let mut bench = Bench::new(None);
        bench.booth.put(FIRST, Cue::Intro, clip(0.25, 1));
        bench.starts(FIRST, 30_000);
        assert_eq!(bench.plays(), [1.0]);
    }

    #[test]
    fn a_hushed_line_gives_way_to_the_song() {
        let mut bench = Bench::new(Some(2));
        bench.booth.put(FIRST, Cue::Intro, clip(0.25, 9));
        // With nothing being said there is nothing to end.
        bench.booth.hush();
        bench.starts(FIRST, 0);
        assert_eq!(bench.plays(), [0.25, 0.25, 1.0]);
    }

    #[test]
    fn a_line_is_as_loud_as_the_music() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let mut clip = clip(0.0, 1);
        // From -16 to -14 LUFS.
        assert!(near(clip.gain(true), 10f64.powf(0.1)));
        assert!(near(clip.gain(false), 1.0));
        // A peak at -1 leaves room for no more.
        clip.loudness = (-20.0, -1.0);
        assert!(near(clip.gain(true), 10f64.powf(0.05)));
    }

    #[test]
    fn one_microphone_is_heard_in_both_ears() {
        let sound = crate::anticensor::swap::tests::flac(5_000);
        let samples = decode(sound).unwrap();
        assert_eq!(samples.len(), 10_000);
        assert_eq!(samples[4_000], samples[4_001]);
        assert!(decode(b"not a sound".to_vec()).is_err());
    }
}
