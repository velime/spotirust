//! Puts an uncensored recording in the original's place.
//!
//! librespot plays the original as ever and hands its sound here first. Once
//! the song's recording is on disk, each packet's samples are exchanged for
//! the recording's from the same moment. The original still keeps the time,
//! so seeking, pausing, the lyrics and the next song need nothing of their
//! own, and the equalizer and the volume come after.

use std::fs::File;
use std::io::{ErrorKind, Read, Seek};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use librespot_metadata::audio::{AudioItem, UniqueFields};
use librespot_playback::audio_backend::{Sink, SinkResult};
use librespot_playback::convert::Converter;
use librespot_playback::decoder::{
    AudioDecoder, AudioPacket, AudioPacketPosition, DecoderError, DecoderResult, SymphoniaDecoder,
};
use librespot_playback::player::PlayerEvent;
use librespot_playback::{NUM_CHANNELS, SAMPLE_RATE};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::Decoder;
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::probe::Hint;
use symphonia::core::units::TimeBase;
use tokio::sync::mpsc::UnboundedReceiver;

use super::{Service, Wanted};

/// A recording longer or shorter than this is another version of the song.
pub const LENGTH_TOLERANCE_MS: u32 = 3_000;
/// How far the player's position may be from the count kept here before it is
/// believed: it is rounded, and told again on every pause.
const DRIFT_MS: u32 = 400;
/// The change from the original to a recording that arrived midway.
const FADE_FRAMES: usize = 2_048;
const CHANNELS: usize = NUM_CHANNELS as usize;

/// The player's events, which can be had only once the player exists, and
/// the player only once its sink does.
pub type Events = Arc<Mutex<Option<UnboundedReceiver<PlayerEvent>>>>;

/// Told the song whose original is being replaced, or `None` for no longer.
pub type Told = Box<dyn Fn(Option<&str>)>;

impl Wanted {
    /// What the list is asked about `item`; `None` for an episode or a file.
    pub fn of(item: &AudioItem) -> Option<Self> {
        let UniqueFields::Track { artists, .. } = &item.unique_fields else {
            return None;
        };
        Some(Self {
            uri: item.uri.clone(),
            title: item.name.clone(),
            artists: artists.iter().map(|a| a.name.clone()).collect(),
            duration_ms: item.duration_ms,
        })
    }
}

fn frames(ms: u32) -> u64 {
    u64::from(ms) * u64::from(SAMPLE_RATE) / 1000
}

fn open(path: &Path) -> Result<Box<dyn AudioDecoder>> {
    let mut file = File::open(path)?;
    // The files have no extensions, so what is inside tells.
    let mut start = [0; 8];
    file.read_exact(&mut start)?;
    file.rewind()?;
    Ok(if &start[4..] == b"ftyp" {
        Box::new(M4a::new(file)?)
    } else {
        Box::new(SymphoniaDecoder::new(file, Hint::new()).context("not a recording this can play")?)
    })
}

fn probe(file: File) -> Result<Box<dyn FormatReader>> {
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let options = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let probed = symphonia::default::get_probe().format(
        &Hint::new(),
        stream,
        &options,
        &Default::default(),
    )?;
    Ok(probed.format)
}

/// AAC in an MP4 file, which librespot's decoder turns down: it wants the
/// number of channels from the file's header, and there only the sound says.
struct M4a {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track: u32,
    time_base: TimeBase,
}

impl M4a {
    /// AAC needs the packet before the one wanted, for their overlap.
    const LEAD_IN_MS: u32 = 50;

    fn new(file: File) -> Result<Self> {
        let format = probe(file)?;
        let track = format.default_track().context("no sound in it")?;
        let about = &track.codec_params;
        // Nearly all are, and the rest keep their original.
        ensure!(about.sample_rate == Some(SAMPLE_RATE), "not at 44.1 kHz");
        let decoder = symphonia::default::get_codecs().make(about, &Default::default())?;
        Ok(Self {
            track: track.id,
            time_base: about.time_base.context("no time in it")?,
            decoder,
            format,
        })
    }

    fn ms(&self, timestamp: u64) -> u32 {
        let time = self.time_base.calc_time(timestamp);
        (time.seconds * 1000) as u32 + (time.frac * 1000.0) as u32
    }
}

fn unreadable(error: impl std::fmt::Display) -> DecoderError {
    DecoderError::SymphoniaDecoder(error.to_string())
}

impl AudioDecoder for M4a {
    fn seek(&mut self, position_ms: u32) -> std::result::Result<u32, DecoderError> {
        let to = SeekTo::Time {
            time: Duration::from_millis(position_ms.saturating_sub(Self::LEAD_IN_MS).into()).into(),
            track_id: Some(self.track),
        };
        let at = self.format.seek(SeekMode::Accurate, to)?.actual_ts;
        self.decoder.reset();
        Ok(self.ms(at))
    }

    fn next_packet(&mut self) -> DecoderResult<Option<(AudioPacketPosition, AudioPacket)>> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(packet) if packet.track_id() != self.track => continue,
                Ok(packet) => packet,
                Err(Error::IoError(error)) if error.kind() == ErrorKind::UnexpectedEof => {
                    return Ok(None);
                }
                Err(error) => return Err(error.into()),
            };
            let position = AudioPacketPosition {
                position_ms: self.ms(packet.ts()),
                skipped: false,
            };
            let sound = self.decoder.decode(&packet)?;
            let (about, room) = (*sound.spec(), sound.capacity() as u64);
            let mut samples = SampleBuffer::<f64>::new(room, about);
            samples.copy_interleaved_ref(sound);
            let samples = match about.channels.count() {
                CHANNELS => samples.samples().to_vec(),
                1 => samples.samples().iter().flat_map(|&s| [s, s]).collect(),
                other => return Err(unreadable(format!("{other} channels"))),
            };
            return Ok(Some((position, AudioPacket::Samples(samples))));
        }
    }
}

/// How long the recording at `path` is. Reads its headers, or, when those do
/// not say, all of it.
pub(super) fn length_ms(path: &Path) -> Result<u32> {
    let format = probe(File::open(path)?)?;
    let track = format.default_track().context("no sound in it")?;
    let about = &track.codec_params;
    // Playable at all, before the player's own thread is given it.
    let mut decoder = open(path)?;
    // An MP4 made for streaming says 0.
    let count = about.n_frames.filter(|&count| count > 0);
    if let (Some(count), Some(base)) = (count, about.time_base) {
        ensure!(next(&mut *decoder)?.is_some(), "an empty recording");
        let time = base.calc_time(count);
        return Ok((time.seconds * 1000) as u32 + (time.frac * 1000.0) as u32);
    }
    let mut samples = 0;
    while let Some(packet) = next(&mut *decoder)? {
        samples += packet.len();
    }
    Ok((samples as u64 * 1000 / (CHANNELS as u64 * u64::from(SAMPLE_RATE))) as u32)
}

fn next(decoder: &mut dyn AudioDecoder) -> Result<Option<Vec<f64>>> {
    match decoder.next_packet()? {
        Some((_, AudioPacket::Samples(samples))) => Ok(Some(samples)),
        Some((_, AudioPacket::Raw(_))) => anyhow::bail!("not decoded"),
        None => Ok(None),
    }
}

struct Recording {
    decoder: Box<dyn AudioDecoder>,
    /// Decoded and not played yet, from `used` on.
    samples: Vec<f64>,
    used: usize,
    ended: bool,
    /// Frames of the change from the original still to come.
    fade: usize,
}

impl Recording {
    /// Opened at `frame`.
    fn new(path: &Path, frame: u64) -> Result<Self> {
        let mut made = Self {
            decoder: open(path)?,
            samples: Vec::new(),
            used: 0,
            ended: false,
            fade: if frame == 0 { 0 } else { FADE_FRAMES },
        };
        if frame > 0 {
            made.seek(frame)?;
        }
        Ok(made)
    }

    fn seek(&mut self, frame: u64) -> Result<()> {
        self.samples.clear();
        self.used = 0;
        self.ended = false;
        let ms = (frame * 1000 / u64::from(SAMPLE_RATE)) as u32;
        // It lands on a packet, usually a little before.
        let at = frames(self.decoder.seek(ms)?);
        let mut early = frame.saturating_sub(at) as usize * CHANNELS;
        while early > 0 && self.fill()? {
            let skipped = early.min(self.samples.len());
            self.used = skipped;
            early -= skipped;
        }
        Ok(())
    }

    /// Decodes the next packet once the last is used up. `false` at the end.
    fn fill(&mut self) -> Result<bool> {
        while !self.ended {
            match next(&mut *self.decoder)? {
                Some(samples) if samples.is_empty() => {}
                Some(samples) => {
                    self.samples = samples;
                    self.used = 0;
                    return Ok(true);
                }
                None => self.ended = true,
            }
        }
        Ok(false)
    }

    /// Exchanges `sound` for as much of the recording, at `gain`. Past its
    /// end there is silence, not the last words of the original again.
    fn replace(&mut self, sound: &mut [f64], gain: f64) -> Result<()> {
        // Decoded first, so a failure leaves the original whole.
        let mut taken = Vec::with_capacity(sound.len());
        while taken.len() < sound.len() {
            if self.used == self.samples.len() && !self.fill()? {
                break;
            }
            let more = (sound.len() - taken.len()).min(self.samples.len() - self.used);
            taken.extend_from_slice(&self.samples[self.used..self.used + more]);
            self.used += more;
        }
        taken.resize(sound.len(), 0.0);
        let (pairs, _) = sound.as_chunks_mut::<CHANNELS>();
        let (news, _) = taken.as_chunks::<CHANNELS>();
        for (original, new) in pairs.iter_mut().zip(news) {
            let old = self.fade as f64 / FADE_FRAMES as f64;
            self.fade = self.fade.saturating_sub(1);
            for (original, new) in original.iter_mut().zip(new) {
                *original = *original * old + new * gain * (1.0 - old);
            }
        }
        Ok(())
    }
}

enum Voice {
    /// The original, until a recording arrives.
    Original,
    Recording(Box<Recording>),
    /// The original to the end: the recording failed.
    GivenUp,
}

struct Song {
    uri: String,
    /// The frame the next packet starts at.
    frame: u64,
    voice: Voice,
}

pub struct Swapping {
    inner: Box<dyn Sink>,
    events: Events,
    service: Arc<Service>,
    /// What librespot multiplied the original by to even out loudness.
    normalisation: Arc<AtomicU64>,
    told: Told,
    song: Option<Song>,
}

impl Swapping {
    pub fn new(
        inner: Box<dyn Sink>,
        events: Events,
        service: Arc<Service>,
        normalisation: Arc<AtomicU64>,
        told: Told,
    ) -> Self {
        Self {
            inner,
            events,
            service,
            normalisation,
            told,
            song: None,
        }
    }

    /// What happened since the last packet. The player sends its events from
    /// the thread that writes here, so each is in before the sound it is
    /// about.
    fn catch_up(&mut self) {
        loop {
            let event = {
                let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
                events.as_mut().and_then(|events| events.try_recv().ok())
            };
            let Some(event) = event else { return };
            match event {
                PlayerEvent::TrackChanged { audio_item } => {
                    if self.is_replacing() {
                        (self.told)(None);
                    }
                    self.song = Wanted::of(&audio_item).map(|wanted| {
                        let uri = wanted.uri.clone();
                        self.service.want(wanted);
                        Song {
                            uri,
                            frame: 0,
                            voice: Voice::Original,
                        }
                    });
                }
                PlayerEvent::Seeked { position_ms, .. } => self.move_to(position_ms, 0),
                PlayerEvent::Playing { position_ms, .. }
                | PlayerEvent::Paused { position_ms, .. }
                | PlayerEvent::PositionCorrection { position_ms, .. } => {
                    self.move_to(position_ms, DRIFT_MS);
                }
                _ => {}
            }
        }
    }

    fn is_replacing(&self) -> bool {
        self.song
            .as_ref()
            .is_some_and(|song| matches!(song.voice, Voice::Recording(_)))
    }

    /// Follows the player to `ms`, unless that is within `tolerance`.
    fn move_to(&mut self, ms: u32, tolerance: u32) {
        let Some(song) = &mut self.song else { return };
        let frame = frames(ms);
        if tolerance > 0 && song.frame.abs_diff(frame) <= frames(tolerance) {
            return;
        }
        song.frame = frame;
        if let Voice::Recording(recording) = &mut song.voice
            && let Err(error) = recording.seek(frame)
        {
            self.give_up(&error);
        }
    }

    fn give_up(&mut self, error: &anyhow::Error) {
        log::warn!("back to the original: {error:#}");
        if self.is_replacing() {
            (self.told)(None);
        }
        if let Some(song) = &mut self.song {
            self.service.refuse(&song.uri);
            song.voice = Voice::GivenUp;
        }
    }

    fn exchange(&mut self, samples: &mut [f64]) -> Result<()> {
        let Some(song) = &mut self.song else {
            return Ok(());
        };
        let frame = song.frame;
        song.frame += (samples.len() / CHANNELS) as u64;
        if matches!(song.voice, Voice::Original)
            && let Some(path) = self.service.ready(&song.uri)
        {
            song.voice = Voice::Recording(Box::new(Recording::new(&path, frame)?));
            (self.told)(Some(&song.uri));
        }
        if let Voice::Recording(recording) = &mut song.voice {
            let gain = f64::from_bits(self.normalisation.load(Ordering::Relaxed));
            recording.replace(samples, gain)?;
        }
        Ok(())
    }
}

impl Sink for Swapping {
    fn start(&mut self) -> SinkResult<()> {
        self.inner.start()
    }

    fn stop(&mut self) -> SinkResult<()> {
        self.inner.stop()
    }

    fn write(&mut self, mut packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        self.catch_up();
        if let AudioPacket::Samples(samples) = &mut packet
            && let Err(error) = self.exchange(samples)
        {
            self.give_up(&error);
        }
        self.inner.write(packet, converter)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::tests::{Folder, has};
    use super::*;
    use librespot_core::SpotifyUri;
    use librespot_metadata::artist::{ArtistWithRole, ArtistsWithRole};

    const URI: &str = "spotify:track:2L9M3x9RTHoJ313ajYr0dg";

    struct Heard(Arc<Mutex<Vec<f64>>>);

    impl Sink for Heard {
        fn write(&mut self, packet: AudioPacket, _: &mut Converter) -> SinkResult<()> {
            let samples = packet.samples().unwrap();
            self.0.lock().unwrap().extend_from_slice(samples);
            Ok(())
        }
    }

    /// Everything around a [`Swapping`], with a recording whose every frame
    /// says when it is: it rises from 0 to 0.5 over its three seconds.
    struct Bench {
        folder: Folder,
        service: Arc<Service>,
        sink: Swapping,
        events: tokio::sync::mpsc::UnboundedSender<PlayerEvent>,
        heard: Arc<Mutex<Vec<f64>>>,
        told: Arc<Mutex<Vec<Option<String>>>>,
        converter: Converter,
    }

    const SECONDS: usize = 3;
    const LENGTH: usize = SECONDS * SAMPLE_RATE as usize;

    fn rising(frame: usize) -> f64 {
        0.5 * frame as f64 / LENGTH as f64
    }

    /// A FLAC file of `frames` rising frames, each block stored as it is.
    pub(crate) fn flac(frames: usize) -> Vec<u8> {
        const BLOCK: usize = 4096;
        let mut out = b"fLaC\x80\x00\x00\x22".to_vec();
        out.extend((BLOCK as u16).to_be_bytes());
        out.extend((BLOCK as u16).to_be_bytes());
        out.extend([0; 6]);
        let about = u64::from(SAMPLE_RATE) << 44 | 1 << 41 | 15 << 36 | frames as u64;
        out.extend(about.to_be_bytes());
        out.extend([0; 16]);
        for (number, start) in (0..frames).step_by(BLOCK).enumerate() {
            let count = BLOCK.min(frames - start);
            let mut block = vec![0xff, 0xf8, 0x79, 0x18];
            if number < 0x80 {
                block.push(number as u8);
            } else {
                block.extend([0xc0 | (number >> 6) as u8, 0x80 | (number & 0x3f) as u8]);
            }
            block.extend(((count - 1) as u16).to_be_bytes());
            block.push(crc(&block, 8, 0x07) as u8);
            for _ in 0..CHANNELS {
                block.extend([0x02]);
                for frame in start..start + count {
                    let value = (rising(frame) * 32768.0).round() as i16;
                    block.extend(value.to_be_bytes());
                }
            }
            let sum = crc(&block, 16, 0x8005);
            block.extend(sum.to_be_bytes());
            out.extend(block);
        }
        out
    }

    fn crc(bytes: &[u8], bits: u32, polynomial: u16) -> u16 {
        let top = 1u32 << (bits - 1);
        let mut crc = 0u32;
        for &byte in bytes {
            crc ^= u32::from(byte) << (bits - 8);
            for _ in 0..8 {
                let carry = crc & top != 0;
                crc = (crc << 1) & ((top << 1) - 1);
                if carry {
                    crc ^= u32::from(polynomial);
                }
            }
        }
        crc as u16
    }

    impl Bench {
        fn new() -> Self {
            let folder = Folder::new();
            let service = Service::new(folder.0.clone());
            let (events, inbox) = tokio::sync::mpsc::unbounded_channel();
            let heard = Arc::new(Mutex::new(Vec::new()));
            let told = Arc::new(Mutex::new(Vec::new()));
            let tell = Arc::clone(&told);
            let sink = Swapping::new(
                Box::new(Heard(Arc::clone(&heard))),
                Arc::new(Mutex::new(Some(inbox))),
                Arc::clone(&service),
                Arc::new(AtomicU64::new(1.0f64.to_bits())),
                Box::new(move |uri| tell.lock().unwrap().push(uri.map(str::to_owned))),
            );
            Self {
                folder,
                service,
                sink,
                events,
                heard,
                told,
                converter: Converter::new(None),
            }
        }

        fn arrive(&self) {
            let path = self.folder.0.join("recording");
            std::fs::write(&path, flac(LENGTH)).unwrap();
            has(&self.service, URI, &path);
        }

        fn track(&self) {
            self.song("Song", &[], SECONDS as u32 * 1000);
        }

        fn song(&self, title: &str, artists: &[&str], duration_ms: u32) {
            let track_id = SpotifyUri::from_uri(URI).unwrap();
            let artists = artists.iter().map(|&name| ArtistWithRole {
                id: SpotifyUri::from_uri("spotify:artist:1H1zBr7TXFwTwsHU5kX9gW").unwrap(),
                name: name.into(),
                role: Default::default(),
            });
            self.tell(PlayerEvent::TrackChanged {
                audio_item: Box::new(AudioItem {
                    track_id,
                    uri: URI.into(),
                    files: Default::default(),
                    name: title.into(),
                    covers: vec![],
                    language: vec![],
                    duration_ms,
                    is_explicit: false,
                    availability: Ok(()),
                    alternatives: None,
                    unique_fields: UniqueFields::Track {
                        artists: ArtistsWithRole(artists.collect()),
                        album: String::new(),
                        album_artists: vec![],
                        popularity: 0,
                        number: 1,
                        disc_number: 1,
                    },
                }),
            });
        }

        fn tell(&self, event: PlayerEvent) {
            self.events.send(event).unwrap();
        }

        fn seek(&self, position_ms: u32) {
            self.tell(PlayerEvent::Seeked {
                play_request_id: 1,
                track_id: SpotifyUri::from_uri(URI).unwrap(),
                position_ms,
            });
        }

        /// Plays `count` frames of the original, all at -0.5, and returns
        /// the left side of what came out.
        fn play(&mut self, count: usize) -> Vec<f64> {
            self.heard.lock().unwrap().clear();
            let mut left = count;
            while left > 0 {
                let some = left.min(1000);
                let packet = AudioPacket::Samples(vec![-0.5; some * CHANNELS]);
                self.sink.write(packet, &mut self.converter).unwrap();
                left -= some;
            }
            let heard = self.heard.lock().unwrap();
            assert_eq!(heard.len(), count * CHANNELS, "as much as the original");
            heard.iter().step_by(CHANNELS).copied().collect()
        }

        fn told(&self) -> Vec<Option<String>> {
            std::mem::take(&mut self.told.lock().unwrap())
        }
    }

    fn is_from(heard: &[f64], frame: usize) {
        for (index, heard) in heard.iter().enumerate().step_by(97) {
            let wanted = rising(frame + index);
            assert!(
                (heard - wanted).abs() < 0.0005,
                "frame {index}: {heard}, not {wanted}"
            );
        }
    }

    #[test]
    fn the_test_recording_has_its_length() {
        let folder = Folder::new();
        let path = folder.0.join("a");
        std::fs::write(&path, flac(LENGTH)).unwrap();
        assert_eq!(length_ms(&path).unwrap(), SECONDS as u32 * 1000);
        std::fs::write(&path, b"<html>404</html>").unwrap();
        assert!(length_ms(&path).is_err());
    }

    #[test]
    fn a_local_override_checks_length_and_preserves_the_original_file() {
        let folder = Folder::new();
        let path = folder.0.join("version.flac");
        std::fs::write(&path, flac(LENGTH)).unwrap();
        let ms = SECONDS as u32 * 1000;
        assert!(crate::anticensor::check_local(&path, ms).is_ok());
        assert!(crate::anticensor::check_local(&path, ms + 3001).is_err());
        let uri = "spotify:track:localversion";
        let service = crate::anticensor::Service::with_files(
            folder.0.join("cache"),
            &[(uri.to_owned(), path.clone())].into(),
        );
        assert_eq!(service.ready(uri), Some(path.clone()));
        service.refuse(uri);
        assert_eq!(length_ms(&path).unwrap(), ms);
    }

    #[test]
    fn a_song_without_a_recording_is_left_as_it_is() {
        let mut bench = Bench::new();
        bench.track();
        assert!(bench.play(5000).iter().all(|&sample| sample == -0.5));
        assert!(bench.told().is_empty());
    }

    #[test]
    fn a_recording_plays_from_the_first_sample_in_the_originals_time() {
        let mut bench = Bench::new();
        bench.arrive();
        bench.track();
        is_from(&bench.play(50_000), 0);
        is_from(&bench.play(10_000), 50_000);
        assert_eq!(bench.told(), [Some(URI.to_owned())]);
    }

    #[test]
    fn one_that_arrives_midway_takes_over_at_the_same_moment() {
        let mut bench = Bench::new();
        bench.track();
        assert!(bench.play(30_000).iter().all(|&sample| sample == -0.5));
        bench.arrive();
        let heard = bench.play(20_000);
        assert!(heard[0] < -0.45, "it starts from the original");
        let step = heard
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0, f64::max);
        assert!(step < 0.002, "no click: {step}");
        is_from(&heard[FADE_FRAMES..], 30_000 + FADE_FRAMES);
    }

    #[test]
    fn seeking_moves_the_recording_too() {
        let mut bench = Bench::new();
        bench.arrive();
        bench.track();
        bench.play(4000);
        bench.seek(2000);
        is_from(&bench.play(10_000), frames(2000) as usize);
        bench.seek(500);
        is_from(&bench.play(10_000), frames(500) as usize);
    }

    /// Resuming names a rounded position, which must not make it jump.
    #[test]
    fn a_pause_does_not_shift_it() {
        let mut bench = Bench::new();
        bench.arrive();
        bench.track();
        bench.play(44_100);
        bench.tell(PlayerEvent::Playing {
            play_request_id: 1,
            track_id: SpotifyUri::from_uri(URI).unwrap(),
            position_ms: 990,
        });
        is_from(&bench.play(5000), 44_100);
    }

    #[test]
    fn past_its_end_there_is_silence() {
        let mut bench = Bench::new();
        bench.arrive();
        bench.track();
        let heard = bench.play(LENGTH + 5000);
        assert!(heard[LENGTH..].iter().all(|&sample| sample == 0.0));
    }

    #[test]
    fn a_file_that_cannot_be_played_leaves_the_original() {
        let mut bench = Bench::new();
        let path = bench.folder.0.join("broken");
        std::fs::write(&path, b"not sound").unwrap();
        has(&bench.service, URI, &path);
        bench.track();
        assert!(bench.play(5000).iter().all(|&sample| sample == -0.5));
        assert!(bench.told().is_empty(), "nothing was ever replaced");
        assert_eq!(bench.service.ready(URI), None, "and it is not tried again");
    }

    #[test]
    fn the_next_song_starts_as_its_original() {
        let mut bench = Bench::new();
        bench.arrive();
        bench.track();
        bench.play(1000);
        bench.service.refuse(URI);
        bench.track();
        assert!(bench.play(1000).iter().all(|&sample| sample == -0.5));
        assert_eq!(bench.told(), [Some(URI.to_owned()), None]);
    }

    /// Loudness evened out for the original goes for the recording as well.
    #[test]
    fn the_recording_is_as_loud_as_the_original_was_made() {
        let mut bench = Bench::new();
        bench
            .sink
            .normalisation
            .store(0.5f64.to_bits(), Ordering::Relaxed);
        bench.arrive();
        bench.track();
        bench.seek(1500);
        let heard = bench.play(FADE_FRAMES + 1000);
        let wanted = rising(frames(1500) as usize + FADE_FRAMES) / 2.0;
        assert!((heard[FADE_FRAMES] - wanted).abs() < 0.0005);
    }

    /// The whole way with the real list and real recordings, one MP3 and two
    /// M4A: found by title, fetched, and played from the original's moment.
    #[test]
    #[ignore = "fetches the list and three recordings (15 MB)"]
    fn real_recordings_are_found_and_take_over() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let http = crate::http::Http::from_proxy(&crate::settings::ProxyConfig::System).unwrap();
        for (title, artists, duration_ms) in [
            ("Грусть 2", &["OG Buda", "MAYOT"][..], 144_000),
            (
                "Not My Type",
                &["FRIENDLY THUG 52 NGG", "kizaru"][..],
                134_440,
            ),
            ("Штрафная", &["Fat X"][..], 122_690),
        ] {
            let mut bench = Bench::new();
            bench
                .service
                .connect(http.clone(), runtime.handle().clone());
            // Asked directly first, as this says what went wrong.
            let wanted = Wanted {
                uri: URI.into(),
                title: title.into(),
                artists: artists.iter().map(|&name| name.into()).collect(),
                duration_ms,
            };
            let found = runtime.block_on(bench.service.find(&http, &wanted));
            assert!(matches!(found, Ok(Some(_))), "{title}: {found:?}");
            bench.song(title, artists, duration_ms);
            assert!(bench.play(1000).iter().all(|&sample| sample == -0.5));
            let started = std::time::Instant::now();
            while bench.service.ready(URI).is_none() {
                assert!(started.elapsed().as_secs() < 60, "{title}: never ready");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let fetched = started.elapsed();

            // Ten seconds through, then the same ones again after a seek.
            let through = bench.play(10 * SAMPLE_RATE as usize);
            assert_eq!(bench.told(), [Some(URI.to_owned())]);
            bench.seek(5000);
            let again = bench.play(3 * SAMPLE_RATE as usize);
            let power =
                |sound: &[f64]| sound.iter().map(|s| s * s).sum::<f64>() / sound.len() as f64;
            assert!(power(&through[FADE_FRAMES..]) > 1e-6, "{title}: silent");
            // `through` starts at frame 1000. The best match of a stretch
            // after the seek says how far off the seek was.
            let stretch = &again[SAMPLE_RATE as usize..][..SAMPLE_RATE as usize / 2];
            let there = frames(6000) as usize - 1000;
            let (off, error) = (-4000_isize..=4000)
                .map(|off| {
                    let from = there.saturating_add_signed(off);
                    let error = stretch.iter().zip(&through[from..]).step_by(16);
                    (off, error.map(|(a, b)| (a - b).powi(2)).sum::<f64>())
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            println!(
                "{title}: ready in {fetched:?}, a seek is {off} frames off, error {error:.2e}"
            );
            assert!(off.unsigned_abs() < 2500, "{title}: {off} frames off");

            // The end comes when the original's does.
            bench.seek(duration_ms - 2000);
            bench.play(2 * SAMPLE_RATE as usize);
            assert!(bench.told().is_empty(), "{title}: it never fell back");
        }
    }
}
