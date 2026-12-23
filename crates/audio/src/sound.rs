//! Scene ambient audio playback (`kind=Sound` objects in `scene.json`).
//!
//! Decodes `.mp3`, `.ogg`/Vorbis, `.wav`, and `.flac` tracks embedded in `.pkg` archives
//! via pure-Rust `rodio` (`symphonia` codecs) and streams them to the default Windows
//! WASAPI output device, pausing cleanly whenever the wallpaper pauses (fullscreen,
//! maximized window, Battery Saver, or lock screen).

use std::io::Cursor;
use std::sync::Arc;
use std::time::Instant;

#[cfg(target_os = "linux")]
use crate::linux::output::{DeviceSinkBuilder, MixerDeviceSink};
use rodio::mixer::Mixer;
use rodio::{Decoder, Player, Source};
#[cfg(not(target_os = "linux"))]
use rodio::{DeviceSinkBuilder, MixerDeviceSink};

/// Wallpaper Engine `playbackmode` for a `kind=Sound` scene object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoundPlaybackMode {
    /// Loop continuously (`"loop"`).
    #[default]
    Loop,
    /// Play a random track, pause for a random time, repeat (`"random"`).
    Random,
    /// Play once (`"single"`).
    Single,
}

impl SoundPlaybackMode {
    /// Parses a `scene.json` `playbackmode` string (`"loop"`, `"random"`, `"single"`).
    #[must_use]
    pub fn parse_str(raw: Option<&str>) -> Self {
        match raw.unwrap_or("loop").trim().to_ascii_lowercase().as_str() {
            "random" => Self::Random,
            "single" => Self::Single,
            _ => Self::Loop,
        }
    }
}

/// One sound layer's raw encoded audio payloads extracted from a scene `.pkg` or folder.
#[derive(Debug, Clone)]
pub struct SoundLayerSpec {
    /// Human-readable layer name (e.g. `"ChillLofi-Suburbs_1.mp3"`).
    pub name: String,
    /// Raw encoded audio file bytes (`.mp3`, `.ogg`, `.wav`, `.flac`).
    pub tracks: Vec<Vec<u8>>,
    /// Per-layer volume (`0.0..=1.0`).
    pub volume: f32,
    /// Playback repetition mode.
    pub mode: SoundPlaybackMode,
    /// When `true` (`"startsilent": true`), stay silent until explicitly triggered by SceneScript `layer.play()`.
    pub start_silent: bool,
    /// Shortest and longest pause in seconds between plays in [`SoundPlaybackMode::Random`].
    pub delay_range: (f32, f32),
}

/// An encoded sound file, shared by the layer and every voice that is playing it.
type Track = Arc<[u8]>;

/// Picks what a layer plays next, and when.
struct TrackCycle {
    tracks: Vec<Track>,
    /// Pause between plays in seconds; `(0.0, 0.0)` for looping layers with several tracks.
    delay_range: (f32, f32),
    /// Seconds left before the next play, once the current track has ended.
    wait: Option<f32>,
    rng: u64,
}

impl TrackCycle {
    fn new(tracks: Vec<Track>, delay_range: (f32, f32), seed: u64) -> Self {
        Self {
            tracks,
            delay_range,
            wait: None,
            rng: seed | 1,
        }
    }

    /// Uniform value in `[0, 1)` (xorshift64*).
    fn random(&mut self) -> f32 {
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn pick(&mut self) -> usize {
        ((self.random() * self.tracks.len() as f32) as usize).min(self.tracks.len() - 1)
    }

    /// Advances the pause by `dt` seconds after a track ended. Returns the track to play now.
    fn advance(&mut self, dt: f32) -> Option<usize> {
        let (min, max) = self.delay_range;
        let left = match self.wait {
            Some(left) => left - dt,
            None => min + self.random() * (max - min),
        };
        if left > 0.0 {
            self.wait = Some(left);
            return None;
        }
        self.wait = None;
        Some(self.pick())
    }
}

/// Whether `bytes` is a sound file `rodio` can read.
fn decodes(bytes: &Track, layer: &str) -> bool {
    Decoder::new(Cursor::new(Arc::clone(bytes)))
        .inspect_err(|err| tracing::warn!(layer, error = %err, "skipping scene sound track"))
        .is_ok()
}

fn append_track(player: &Player, bytes: &Track, repeat: bool, layer: &str) -> bool {
    match Decoder::new(Cursor::new(Arc::clone(bytes))) {
        Ok(src) if repeat => player.append(src.repeat_infinite()),
        Ok(src) => player.append(src),
        Err(err) => {
            tracing::warn!(layer, error = %err, "failed to decode scene sound track");
            return false;
        }
    }
    true
}

/// Most copies of one effect that sound at the same time.
const MAX_VOICES: usize = 4;

/// One `kind=Sound` layer and what it is doing now.
struct SoundLayer {
    name: String,
    tracks: Vec<Track>,
    base_volume: f32,
    mode: SoundPlaybackMode,
    start_silent: bool,
    /// What is sounding, or paused.
    voices: Vec<Player>,
    /// Set for layers that choose their next track when one ends.
    cycle: Option<TrackCycle>,
    /// The layer is meant to sound, also while a `random` one waits for its next play.
    running: bool,
    /// Paused by a script; the wallpaper's own pause is tracked by the player.
    paused: bool,
    next_track: usize,
    /// Last state told to the caller through [`SceneSoundPlayer::playing_changes`].
    reported: bool,
}

impl SoundLayer {
    /// Whether `isPlaying()` is true for a script.
    fn is_playing(&self) -> bool {
        if !self.running || self.paused {
            return false;
        }
        match self.mode {
            SoundPlaybackMode::Single => self.voices.iter().any(|voice| !voice.empty()),
            SoundPlaybackMode::Loop | SoundPlaybackMode::Random => true,
        }
    }
}

/// Manages live playback of all `kind=Sound` layers in an active scene wallpaper.
///
/// Opens an OS audio output sink lazily only when at least one valid track is supplied.
pub struct SceneSoundPlayer {
    // Keep `_sink` alive for the lifetime of `layers` (dropping `_sink` stops output).
    _sink: Option<MixerDeviceSink>,
    /// Where voices are added; `None` without an output device.
    mixer: Option<Mixer>,
    layers: Vec<SoundLayer>,
    master_volume: f32,
    paused: bool,
    last_tick: Instant,
}

/// Adds a voice for `bytes` to the mixer, at `volume` and paused if `paused`.
fn new_voice(
    mixer: &Mixer,
    bytes: &Track,
    repeat: bool,
    volume: f32,
    paused: bool,
    layer: &str,
) -> Option<Player> {
    let voice = Player::connect_new(mixer);
    voice.set_volume(volume);
    if paused {
        voice.pause();
    }
    append_track(&voice, bytes, repeat, layer).then_some(voice)
}

impl SceneSoundPlayer {
    /// Starts playback for all valid `specs` at `master_volume` (`0.0..=1.0`).
    ///
    /// Returns an empty inert player (zero audio threads) if `specs` is empty or
    /// if the system has no available audio output device.
    #[must_use]
    pub fn start(specs: Vec<SoundLayerSpec>, master_volume: f32, start_paused: bool) -> Self {
        if specs.is_empty() {
            return Self::with_mixer(specs, None, master_volume, start_paused);
        }
        let mut sink = match DeviceSinkBuilder::open_default_sink() {
            Ok(sink) => sink,
            Err(err) => {
                tracing::warn!(error = %err, "no audio output device available for scene sound layers");
                return Self::with_mixer(Vec::new(), None, master_volume, start_paused);
            }
        };
        // Avoid printing rodio's default drop message to stderr on clean Ctrl-C exit.
        sink.log_on_drop(false);
        let mixer = sink.mixer().clone();
        let mut player = Self::with_mixer(specs, Some(mixer), master_volume, start_paused);
        player._sink = Some(sink);
        player
    }

    fn with_mixer(
        specs: Vec<SoundLayerSpec>,
        mixer: Option<Mixer>,
        master_volume: f32,
        start_paused: bool,
    ) -> Self {
        let mut player = Self {
            _sink: None,
            mixer,
            layers: Vec::new(),
            master_volume: master_volume.clamp(0.0, 1.0),
            paused: start_paused,
            last_tick: Instant::now(),
        };
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64);
        for (idx, spec) in specs.into_iter().enumerate() {
            // One broken track must not silence its layer, nor be decoded again on every `play()`.
            let mut tracks: Vec<Track> = spec.tracks.into_iter().map(Track::from).collect();
            tracks.retain(|bytes| decodes(bytes, &spec.name));
            if tracks.is_empty() {
                continue;
            }
            // Looping one track is gapless; anything that has to choose goes through a cycle.
            let cycle = match spec.mode {
                SoundPlaybackMode::Random => Some(spec.delay_range),
                SoundPlaybackMode::Loop if tracks.len() > 1 => Some((0.0, 0.0)),
                SoundPlaybackMode::Loop | SoundPlaybackMode::Single => None,
            }
            .map(|delay| {
                let layer_seed = (idx as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                TrackCycle::new(tracks.clone(), delay, seed ^ layer_seed)
            });
            player.layers.push(SoundLayer {
                name: spec.name,
                tracks,
                base_volume: spec.volume.clamp(0.0, 1.0),
                mode: spec.mode,
                start_silent: spec.start_silent,
                voices: Vec::new(),
                cycle,
                running: false,
                paused: false,
                next_track: 0,
                reported: false,
            });
            if !spec.start_silent {
                let last = player.layers.len() - 1;
                player.begin(last);
                player.layers[last].reported = player.layers[last].is_playing();
            }
        }
        player
    }

    /// Starts the layer at `index` from silence.
    fn begin(&mut self, index: usize) {
        let Some(mixer) = &self.mixer else {
            return;
        };
        let (master, paused) = (self.master_volume, self.paused);
        let layer = &mut self.layers[index];
        let track = match &mut layer.cycle {
            Some(cycle) => {
                cycle.wait = None;
                cycle.pick()
            }
            None => {
                let track = layer.next_track % layer.tracks.len();
                layer.next_track = layer.next_track.wrapping_add(1);
                track
            }
        };
        let repeat = layer.cycle.is_none() && matches!(layer.mode, SoundPlaybackMode::Loop);
        let volume = layer.base_volume * master;
        if let Some(voice) = new_voice(
            mixer,
            &layer.tracks[track],
            repeat,
            volume,
            paused,
            &layer.name,
        ) {
            layer.voices.push(voice);
            layer.running = true;
        }
    }

    fn index_of(&self, name: &str) -> Option<usize> {
        self.layers.iter().position(|layer| layer.name == name)
    }

    /// SceneScript `layer.play()`.
    ///
    /// Resumes a paused layer and does nothing to one that already plays, except that a silent
    /// `single` layer is an effect, which may overlap itself.
    pub fn play(&mut self, name: &str) {
        let Some(index) = self.index_of(name) else {
            return;
        };
        let device_paused = self.paused;
        // Copies are only added while they can be heard, so that they do not pile up behind a mute.
        let audible = !device_paused && self.master_volume > 1e-4;
        let layer = &mut self.layers[index];
        // A layer with a cycle keeps its one voice and appends the next track to it.
        if layer.cycle.is_none() {
            layer.voices.retain(|voice| !voice.empty());
        }
        if layer.paused {
            layer.paused = false;
            if !device_paused {
                layer.voices.iter().for_each(Player::play);
            }
        }
        let is_effect = layer.start_silent && layer.mode == SoundPlaybackMode::Single;
        let idle = match layer.mode {
            SoundPlaybackMode::Single => layer.voices.is_empty(),
            SoundPlaybackMode::Loop | SoundPlaybackMode::Random => !layer.running,
        };
        if idle || (is_effect && audible && layer.voices.len() < MAX_VOICES) {
            self.begin(index);
        }
        self.layers[index].reported = true;
    }

    /// SceneScript `layer.stop()`.
    pub fn stop_layer(&mut self, name: &str) {
        let Some(index) = self.index_of(name) else {
            return;
        };
        let layer = &mut self.layers[index];
        layer.voices.iter().for_each(Player::stop);
        layer.voices.clear();
        layer.running = false;
        layer.paused = false;
        layer.reported = false;
    }

    /// SceneScript `layer.pause()`.
    pub fn pause_layer(&mut self, name: &str) {
        let Some(index) = self.index_of(name) else {
            return;
        };
        let layer = &mut self.layers[index];
        if layer.running {
            layer.paused = true;
            layer.voices.iter().for_each(Player::pause);
        }
        layer.reported = false;
    }

    /// SceneScript `layer.volume = v` and volume scripts.
    pub fn set_layer_volume(&mut self, name: &str, volume: f32) {
        let Some(index) = self.index_of(name) else {
            return;
        };
        let master = self.master_volume;
        let layer = &mut self.layers[index];
        layer.base_volume = volume.clamp(0.0, 1.0);
        for voice in &layer.voices {
            voice.set_volume(layer.base_volume * master);
        }
    }

    /// Every layer with what `isPlaying()` answers for it and its volume.
    #[must_use]
    pub fn layer_states(&self) -> Vec<(String, bool, f32)> {
        self.layers
            .iter()
            .map(|layer| (layer.name.clone(), layer.is_playing(), layer.base_volume))
            .collect()
    }

    /// Layers whose `isPlaying()` changed on its own since the last call, such as a track that
    /// ended. Commands given through this player are not reported back.
    pub fn playing_changes(&mut self) -> Vec<(String, bool)> {
        let mut changes = Vec::new();
        for layer in &mut self.layers {
            let playing = layer.is_playing();
            if playing != layer.reported {
                layer.reported = playing;
                changes.push((layer.name.clone(), playing));
            }
        }
        changes
    }

    /// Starts the next track of `random` layers, and of looping layers with several tracks, once the
    /// current one has ended. Call it regularly; time spent paused does not count.
    pub fn tick(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32();
        self.last_tick = now;
        if self.paused {
            return;
        }
        for layer in &mut self.layers {
            if layer.running
                && !layer.paused
                && let Some(cycle) = &mut layer.cycle
                && let Some(voice) = layer.voices.first()
                && voice.empty()
                && let Some(track) = cycle.advance(dt)
            {
                append_track(voice, &cycle.tracks[track], false, &layer.name);
            }
        }
    }

    /// Number of actively playing/ready scene sound layers (ambient + triggerable).
    #[must_use]
    pub fn active_layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Pauses or resumes all scene sound layers cleanly (no-op if state is unchanged).
    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if !paused {
            // The paused loop does not call `tick`: without this the whole pause would be
            // taken off the wait before the next random track.
            self.last_tick = Instant::now();
        }
        for layer in &self.layers {
            for voice in &layer.voices {
                if paused {
                    voice.pause();
                } else if !layer.paused {
                    voice.play();
                }
            }
        }
    }

    /// Updates master output volume (`0.0..=1.0`) across all sound layers.
    pub fn set_master_volume(&mut self, volume: f32) {
        self.master_volume = volume.clamp(0.0, 1.0);
        for layer in &self.layers {
            for voice in &layer.voices {
                voice.set_volume(layer.base_volume * self.master_volume);
            }
        }
    }

    /// Stops all sound layers immediately.
    pub fn stop(&mut self) {
        for layer in &self.layers {
            layer.voices.iter().for_each(Player::stop);
        }
        self.layers.clear();
        self.mixer = None;
        self._sink = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_minimal_wav_bytes(samples: u32) -> Vec<u8> {
        let data_len = samples * 2;
        let riff_len = 36 + data_len;
        let mut out = Vec::with_capacity((44 + data_len) as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_len.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM format
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&44100u32.to_le_bytes()); // sample rate
        out.extend_from_slice(&(44100u32 * 2).to_le_bytes()); // byte rate
        out.extend_from_slice(&2u16.to_le_bytes()); // block align
        out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        out.resize((44 + data_len) as usize, 0);
        out
    }

    #[test]
    fn decodes_synthetic_wav_and_handles_pause_volume_lifecycle() {
        let wav = build_minimal_wav_bytes(4410);
        let decoded = Decoder::new(Cursor::new(wav.clone()));
        assert!(decoded.is_ok(), "minimal PCM WAV should decode cleanly");

        let spec = SoundLayerSpec {
            name: "test-ambient.wav".into(),
            tracks: vec![wav.clone()],
            volume: 0.5,
            mode: SoundPlaybackMode::Loop,
            start_silent: false,
            delay_range: (1.0, 5.0),
        };
        let sfx = SoundLayerSpec {
            name: "jump".into(),
            tracks: vec![wav],
            volume: 1.0,
            mode: SoundPlaybackMode::Single,
            start_silent: true,
            delay_range: (1.0, 5.0),
        };
        let mut player = SceneSoundPlayer::start(vec![spec, sfx], 0.0, true);
        player.set_master_volume(0.25);
        player.set_paused(false);
        player.play("jump");
        player.set_paused(true);
        player.stop();
        assert_eq!(player.active_layer_count(), 0);
    }

    fn spec(name: &str, mode: SoundPlaybackMode, start_silent: bool) -> SoundLayerSpec {
        SoundLayerSpec {
            name: name.into(),
            tracks: vec![build_minimal_wav_bytes(4410)],
            volume: 1.0,
            mode,
            start_silent,
            delay_range: (0.0, 0.0),
        }
    }

    /// A player on a mixer that no device reads, so tests run without audio hardware.
    fn detached(specs: Vec<SoundLayerSpec>) -> (SceneSoundPlayer, rodio::mixer::MixerSource) {
        let (mixer, output) = rodio::mixer::mixer(
            std::num::NonZero::new(1).expect("one channel"),
            std::num::NonZero::new(44_100).expect("sample rate"),
        );
        (
            SceneSoundPlayer::with_mixer(specs, Some(mixer), 1.0, false),
            output,
        )
    }

    /// Lets half a second go by, more than the 0.1 s test sound lasts.
    fn play_through(output: &mut rodio::mixer::MixerSource) {
        output.take(22_050).for_each(drop);
    }

    fn playing(player: &SceneSoundPlayer) -> Vec<String> {
        player
            .layer_states()
            .into_iter()
            .filter_map(|(name, playing, _)| playing.then_some(name))
            .collect()
    }

    #[test]
    fn scripts_choose_which_music_layer_sounds() {
        let (mut player, _output) = detached(vec![
            spec("day", SoundPlaybackMode::Loop, true),
            spec("night", SoundPlaybackMode::Loop, true),
        ]);
        assert!(playing(&player).is_empty());
        // Scripts often call `play()` every frame: one voice all the same.
        player.play("day");
        player.play("day");
        assert_eq!(playing(&player), ["day"]);
        assert_eq!(player.layers[0].voices.len(), 1);

        player.stop_layer("day");
        player.play("night");
        assert_eq!(playing(&player), ["night"]);
        assert!(player.layers[0].voices.is_empty());

        player.pause_layer("night");
        assert!(playing(&player).is_empty());
        player.set_paused(true);
        player.set_paused(false);
        assert!(
            player.layers[1].voices[0].is_paused(),
            "a script's pause stays"
        );
        player.play("night");
        assert_eq!(playing(&player), ["night"]);
        assert_eq!(player.layers[1].voices.len(), 1);

        player.set_layer_volume("night", 0.25);
        assert!((player.layers[1].voices[0].volume() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn a_single_track_that_ends_is_reported_and_can_be_played_again() {
        let (mut player, mut output) =
            detached(vec![spec("song", SoundPlaybackMode::Single, true)]);
        player.play("song");
        assert!(player.playing_changes().is_empty());
        play_through(&mut output);
        assert_eq!(player.playing_changes(), [("song".to_string(), false)]);
        player.play("song");
        assert_eq!(playing(&player), ["song"]);
        assert_eq!(player.layers[0].voices.len(), 1);
    }

    #[test]
    fn effects_overlap_only_while_they_can_be_heard() {
        let (mut player, _output) = detached(vec![spec("click", SoundPlaybackMode::Single, true)]);
        (0..10).for_each(|_| player.play("click"));
        assert_eq!(player.layers[0].voices.len(), MAX_VOICES);
        player.stop_layer("click");
        player.set_master_volume(0.0);
        (0..10).for_each(|_| player.play("click"));
        assert_eq!(player.layers[0].voices.len(), 1);
    }

    #[test]
    fn a_waiting_random_layer_survives_play() {
        let mut random = spec("birds", SoundPlaybackMode::Random, false);
        random.delay_range = (60.0, 60.0);
        let (mut player, mut output) = detached(vec![random]);
        play_through(&mut output);
        player.play("birds");
        assert_eq!(player.layers[0].voices.len(), 1);
        assert_eq!(playing(&player), ["birds"]);
    }

    #[test]
    fn random_layers_wait_between_plays_and_use_every_track() {
        let mut cycle = TrackCycle::new(
            [[0], [1], [2]]
                .map(|byte| Track::from(byte.to_vec()))
                .to_vec(),
            (13.0, 40.0),
            7,
        );
        let mut played = [0usize; 3];
        let (mut elapsed, mut last) = (0.0f32, 0.0f32);
        while played.iter().sum::<usize>() < 60 {
            elapsed += 0.1;
            if let Some(track) = cycle.advance(0.1) {
                played[track] += 1;
                let pause = elapsed - last;
                assert!((12.9..=40.3).contains(&pause), "pause of {pause}s");
                last = elapsed;
            }
        }
        assert!(played.iter().all(|n| *n > 5), "{played:?}");
    }

    #[test]
    fn time_spent_paused_is_not_counted_against_the_next_track() {
        let mut player = SceneSoundPlayer::start(Vec::new(), 0.0, true);
        player.last_tick -= std::time::Duration::from_secs(60);
        player.set_paused(false);
        assert!(player.last_tick.elapsed().as_secs() < 1);
    }

    #[test]
    fn looping_layers_with_several_tracks_never_pause() {
        let mut cycle = TrackCycle::new(
            [[0], [1]].map(|byte| Track::from(byte.to_vec())).to_vec(),
            (0.0, 0.0),
            3,
        );
        assert!((0..50).all(|_| cycle.advance(0.0).is_some()));
    }
}
