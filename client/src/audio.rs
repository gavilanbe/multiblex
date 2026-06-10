//! Procedural audio: engine drone, SFX, and a tiny chiptune music loop.
//!
//! All audio is generated at runtime from sine/saw/noise oscillators — no
//! audio files are bundled. The Audio struct creates an `OutputStream` once,
//! and exposes methods that the game loop calls when events happen.
//!
//! If the system has no audio output (headless / SSH / docker), `Audio::try_new`
//! returns None and every method becomes a no-op via Option-wrapping.

use rodio::source::Source;
use rodio::{OutputStream, OutputStreamHandle, Sink};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

const SR: u32 = 44_100;

pub struct Audio {
    _stream: OutputStream,
    handle: OutputStreamHandle,
    engine_freq: Arc<AtomicU32>,
    engine_active: Arc<AtomicBool>,
    screech_level: Arc<AtomicU32>,
    grass_level: Arc<AtomicU32>,
    music_on: Arc<AtomicBool>,
}

impl Audio {
    pub fn try_new() -> Option<Self> {
        let (stream, handle) = OutputStream::try_default().ok()?;

        let engine_freq = Arc::new(AtomicU32::new(60_f32.to_bits()));
        let engine_active = Arc::new(AtomicBool::new(false));
        let screech_level = Arc::new(AtomicU32::new(0_f32.to_bits()));
        let grass_level = Arc::new(AtomicU32::new(0_f32.to_bits()));
        let music_on = Arc::new(AtomicBool::new(true));

        // Engine drone — runs forever, frequency mutated via atomic.
        let engine_sink = Sink::try_new(&handle).ok()?;
        engine_sink.set_volume(0.30);
        engine_sink.append(EngineSource {
            freq: engine_freq.clone(),
            active: engine_active.clone(),
            phase: 0.0,
            phase2: 0.0,
        });
        engine_sink.detach();

        // Tire screech — continuous filtered noise, gated by an atomic intensity 0..1.
        let screech_sink = Sink::try_new(&handle).ok()?;
        screech_sink.set_volume(0.55);
        screech_sink.append(ContinuousNoise::new(screech_level.clone(), 0.32, 8200.0));
        screech_sink.detach();

        // Grass scrape — low-frequency rumble, controlled the same way.
        let grass_sink = Sink::try_new(&handle).ok()?;
        grass_sink.set_volume(0.35);
        grass_sink.append(ContinuousNoise::new(grass_level.clone(), 0.65, 1400.0));
        grass_sink.detach();

        // Background chiptune — also runs forever.
        let music_sink = Sink::try_new(&handle).ok()?;
        music_sink.set_volume(0.07);
        music_sink.append(MusicSource::new(music_on.clone()));
        music_sink.detach();

        Some(Self {
            _stream: stream,
            handle,
            engine_freq,
            engine_active,
            screech_level,
            grass_level,
            music_on,
        })
    }

    /// 0.0 = silent, 1.0 = full screech. Tied to lateral g-force.
    pub fn set_screech(&self, level: f32) {
        self.screech_level
            .store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
    pub fn set_grass(&self, level: f32) {
        self.grass_level
            .store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// One blip in the item-pickup slot machine reel. `idx` rotates through a
    /// few melodic pitches so consecutive ticks have a "slot reel" character.
    pub fn slot_tick(&self, idx: u32) {
        let pitches = [880.0, 988.0, 1108.0, 1244.0, 1397.0];
        let f = pitches[(idx as usize) % pitches.len()];
        let src = Envelope::ad(
            AdditiveSineSource::new(vec![(f, 1.0), (f * 2.0, 0.35)]),
            2,
            55,
        )
        .amplify(0.32);
        let _ = self.handle.play_raw(src);
    }

    /// Final "got it!" chime when the slot reel settles on the picked item.
    pub fn slot_settle(&self) {
        let notes = [(880.0, 70), (1046.50, 70), (1318.51, 220)];
        let src = SequenceSource::new(notes.to_vec()).amplify(0.36);
        let _ = self.handle.play_raw(src);
    }

    /// Triumphant 5-note ascending arpeggio when the local player crosses the
    /// finish line in 1st place.
    pub fn victory_fanfare(&self) {
        let notes = [
            (523.25, 160), // C5
            (659.26, 160), // E5
            (783.99, 160), // G5
            (1046.50, 180), // C6
            (1318.51, 400), // E6
        ];
        let src = SequenceSource::new(notes.to_vec()).amplify(0.32);
        let _ = self.handle.play_raw(src);
    }

    /// Brief descending sting for non-winners.
    pub fn finish_sting(&self) {
        let notes = [(523.25, 140), (440.0, 140), (349.23, 280)];
        let src = SequenceSource::new(notes.to_vec()).amplify(0.24);
        let _ = self.handle.play_raw(src);
    }

    /// Tie engine RPM to speed. `active=false` mutes the drone (between races).
    pub fn set_engine(&self, speed: f32, active: bool) {
        let freq = (55.0 + speed.abs() * 7.5).clamp(40.0, 320.0);
        self.engine_freq.store(freq.to_bits(), Ordering::Relaxed);
        self.engine_active.store(active, Ordering::Relaxed);
    }

    pub fn music(&self, on: bool) {
        self.music_on.store(on, Ordering::Relaxed);
    }

    /// One-shot SFX dispatched on the output stream handle so they overlap freely.

    pub fn pickup(&self) {
        // Bright bell: two sine partials with a fast decay.
        let partials = vec![(880.0, 1.0), (1320.0, 0.55), (1760.0, 0.25)];
        let src = Envelope::ad(AdditiveSineSource::new(partials), 5, 280).amplify(0.30);
        let _ = self.handle.play_raw(src);
    }

    pub fn boost(&self) {
        // Pitch-sweep upward — short whoosh.
        let src = Envelope::ad(PitchSweepSource::new(180.0, 700.0, 380), 10, 380).amplify(0.30);
        let _ = self.handle.play_raw(src);
    }

    pub fn crash(&self) {
        // Noise burst with envelope.
        let src = Envelope::ad(NoiseSource::new(), 5, 220).amplify(0.35);
        let _ = self.handle.play_raw(src);
    }

    pub fn banana(&self) {
        // Cartoony "boing" — descending sine.
        let src = Envelope::ad(PitchSweepSource::new(520.0, 180.0, 280), 10, 280).amplify(0.30);
        let _ = self.handle.play_raw(src);
    }

    /// "Click" of a starting-light bulb illuminating — warm low-frequency thump,
    /// like a relay closing on an F1 starting tower.
    pub fn traffic_click(&self) {
        let src = Envelope::ad(
            AdditiveSineSource::new(vec![(165.0, 1.0), (220.0, 0.55), (330.0, 0.18)]),
            3,
            110,
        )
        .amplify(0.55);
        let _ = self.handle.play_raw(src);
    }

    /// "GO!" sweep — bright pitch sweep that lifts off, replaces the old beep_high.
    /// Fires at the moment the starting lights turn green.
    pub fn traffic_go(&self) {
        let src = Envelope::ad(
            PitchSweepSource::new(440.0, 1320.0, 480),
            6,
            520,
        )
        .amplify(0.55);
        let _ = self.handle.play_raw(src);
    }
}

/// Linear attack + linear decay-to-end envelope. Wraps any infinite `Source`
/// and cuts it off (returns None) after `total_ms`.
struct Envelope<I> {
    inner: I,
    samples: u32,
    attack: u32,
    total: u32,
}

impl<I: Iterator<Item = f32>> Envelope<I> {
    fn ad(inner: I, attack_ms: u32, total_ms: u32) -> Self {
        Self {
            inner,
            samples: 0,
            attack: (SR * attack_ms / 1000).max(1),
            total: (SR * total_ms / 1000).max(1),
        }
    }
}

impl<I: Iterator<Item = f32>> Iterator for Envelope<I> {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.samples >= self.total {
            return None;
        }
        let s = self.inner.next()?;
        let env = if self.samples < self.attack {
            self.samples as f32 / self.attack as f32
        } else {
            // Linear decay from 1.0 at end-of-attack to 0.0 at total.
            let remaining = self.total - self.samples;
            let decay_len = self.total - self.attack;
            remaining as f32 / decay_len.max(1) as f32
        };
        self.samples += 1;
        Some(s * env)
    }
}

impl<I: Source<Item = f32>> Source for Envelope<I> {
    fn current_frame_len(&self) -> Option<usize> { None }
    fn channels(&self) -> u16 { self.inner.channels() }
    fn sample_rate(&self) -> u32 { self.inner.sample_rate() }
    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_micros((self.total as u64 * 1_000_000) / SR as u64))
    }
}

// ---------------- Oscillators / sources ----------------

/// Engine drone: sawtooth + sub-octave sine for a meaty low end. Always returns
/// `Some(sample)` — never ends — so it's safe to `append` once and forget.
struct EngineSource {
    freq: Arc<AtomicU32>,
    active: Arc<AtomicBool>,
    phase: f32,
    phase2: f32,
}

impl Iterator for EngineSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let active = self.active.load(Ordering::Relaxed);
        let freq = f32::from_bits(self.freq.load(Ordering::Relaxed));
        let step = freq / SR as f32;
        self.phase += step;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        self.phase2 += step * 0.5; // sub-octave
        if self.phase2 >= 1.0 {
            self.phase2 -= 1.0;
        }
        if !active {
            return Some(0.0);
        }
        // Sawtooth body + softened sub sine for warmth.
        let saw = self.phase * 2.0 - 1.0;
        let sub = (self.phase2 * std::f32::consts::TAU).sin();
        Some((saw * 0.45 + sub * 0.35) * 0.6)
    }
}

impl Source for EngineSource {
    fn current_frame_len(&self) -> Option<usize> { None }
    fn channels(&self) -> u16 { 1 }
    fn sample_rate(&self) -> u32 { SR }
    fn total_duration(&self) -> Option<Duration> { None }
}

/// Sum of sine partials. Each `(freq, amp)` contributes to the output.
struct AdditiveSineSource {
    partials: Vec<(f32, f32)>,
    phases: Vec<f32>,
}

impl AdditiveSineSource {
    fn new(partials: Vec<(f32, f32)>) -> Self {
        let phases = vec![0.0; partials.len()];
        Self { partials, phases }
    }
}

impl Iterator for AdditiveSineSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let mut sum = 0.0;
        let mut total_amp = 0.0;
        for (i, (freq, amp)) in self.partials.iter().enumerate() {
            self.phases[i] += freq / SR as f32;
            if self.phases[i] >= 1.0 {
                self.phases[i] -= 1.0;
            }
            sum += (self.phases[i] * std::f32::consts::TAU).sin() * amp;
            total_amp += amp;
        }
        Some(sum / total_amp.max(0.001))
    }
}

impl Source for AdditiveSineSource {
    fn current_frame_len(&self) -> Option<usize> { None }
    fn channels(&self) -> u16 { 1 }
    fn sample_rate(&self) -> u32 { SR }
    fn total_duration(&self) -> Option<Duration> { None }
}

/// Sine wave whose frequency linearly sweeps from `f0` to `f1` over the
/// specified duration (in ms).
struct PitchSweepSource {
    f0: f32,
    f1: f32,
    phase: f32,
    samples_elapsed: u32,
    total_samples: u32,
}

impl PitchSweepSource {
    fn new(f0: f32, f1: f32, duration_ms: u32) -> Self {
        Self {
            f0,
            f1,
            phase: 0.0,
            samples_elapsed: 0,
            total_samples: SR * duration_ms / 1000,
        }
    }
}

impl Iterator for PitchSweepSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let t = (self.samples_elapsed as f32) / (self.total_samples.max(1) as f32);
        let freq = self.f0 + (self.f1 - self.f0) * t.clamp(0.0, 1.0);
        self.phase += freq / SR as f32;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        self.samples_elapsed += 1;
        // Sine + a touch of square for "synth" character.
        let sine = (self.phase * std::f32::consts::TAU).sin();
        let sq = if self.phase < 0.5 { 1.0 } else { -1.0 };
        Some(sine * 0.7 + sq * 0.15)
    }
}

impl Source for PitchSweepSource {
    fn current_frame_len(&self) -> Option<usize> { None }
    fn channels(&self) -> u16 { 1 }
    fn sample_rate(&self) -> u32 { SR }
    fn total_duration(&self) -> Option<Duration> { None }
}

/// A multi-note one-shot melody, played sequentially. Each note has its own
/// short attack + decay envelope to articulate them.
struct SequenceSource {
    notes: Vec<(f32, u32)>, // (freq_hz, duration_ms)
    cur: usize,
    phase: f32,
    samples_in_note: u32,
    samples_per_note: u32,
}

impl SequenceSource {
    fn new(notes: Vec<(f32, u32)>) -> Self {
        let samples_per_note = (SR * notes.first().map(|(_, d)| *d).unwrap_or(200)) / 1000;
        Self {
            notes,
            cur: 0,
            phase: 0.0,
            samples_in_note: 0,
            samples_per_note,
        }
    }
}

impl Iterator for SequenceSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.cur >= self.notes.len() {
            return None;
        }
        let (freq, _dur) = self.notes[self.cur];
        self.phase += freq / SR as f32;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        let sine = (self.phase * std::f32::consts::TAU).sin();
        let sq = if self.phase < 0.5 { 1.0 } else { -1.0 };
        let mix = sine * 0.75 + sq * 0.20;
        // Per-note attack (4%) and long decay (40% from end).
        let t = self.samples_in_note as f32 / self.samples_per_note.max(1) as f32;
        let env = if t < 0.04 {
            t / 0.04
        } else if t > 0.6 {
            ((1.0 - t) / 0.4).max(0.0)
        } else {
            1.0
        };
        self.samples_in_note += 1;
        if self.samples_in_note >= self.samples_per_note {
            self.cur += 1;
            self.samples_in_note = 0;
            self.phase = 0.0;
            if self.cur < self.notes.len() {
                self.samples_per_note = (SR * self.notes[self.cur].1) / 1000;
            }
        }
        Some(mix * env)
    }
}

impl Source for SequenceSource {
    fn current_frame_len(&self) -> Option<usize> { None }
    fn channels(&self) -> u16 { 1 }
    fn sample_rate(&self) -> u32 { SR }
    fn total_duration(&self) -> Option<Duration> { None }
}

/// Continuous noise source whose amplitude is controlled by an atomic level
/// (f32 bits). Used for tire screech and grass scrape. `tone_freq` mixes in a
/// tonal component for character (screech = high pitched, grass = low rumble).
struct ContinuousNoise {
    level: Arc<AtomicU32>,
    tone_amount: f32,
    tone_freq: f32,
    state: u32,
    phase: f32,
    smoothed: f32,
}

impl ContinuousNoise {
    fn new(level: Arc<AtomicU32>, tone_amount: f32, tone_freq: f32) -> Self {
        Self {
            level,
            tone_amount,
            tone_freq,
            state: 0x12345678,
            phase: 0.0,
            smoothed: 0.0,
        }
    }
}

impl Iterator for ContinuousNoise {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let target = f32::from_bits(self.level.load(Ordering::Relaxed));
        // Smooth amplitude transitions to avoid clicks.
        self.smoothed += (target - self.smoothed) * 0.0025;
        if self.smoothed < 0.0005 {
            // Still advance noise state and phase so it stays "alive".
            let mut x = self.state;
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            self.state = x;
            return Some(0.0);
        }
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        let noise = (x as i32) as f32 / i32::MAX as f32;
        self.phase += self.tone_freq / SR as f32;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        let tone = (self.phase * std::f32::consts::TAU).sin();
        let mix = noise * (1.0 - self.tone_amount) + tone * self.tone_amount;
        Some(mix * self.smoothed)
    }
}

impl Source for ContinuousNoise {
    fn current_frame_len(&self) -> Option<usize> { None }
    fn channels(&self) -> u16 { 1 }
    fn sample_rate(&self) -> u32 { SR }
    fn total_duration(&self) -> Option<Duration> { None }
}

/// Cheap pseudo-random white noise with a xorshift state.
struct NoiseSource {
    state: u32,
}

impl NoiseSource {
    fn new() -> Self {
        Self { state: 0xACE1u32.wrapping_mul(1664525).wrapping_add(1013904223) }
    }
}

impl Iterator for NoiseSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        // Map to [-1, 1]
        let u = (x as i32) as f32 / i32::MAX as f32;
        Some(u)
    }
}

impl Source for NoiseSource {
    fn current_frame_len(&self) -> Option<usize> { None }
    fn channels(&self) -> u16 { 1 }
    fn sample_rate(&self) -> u32 { SR }
    fn total_duration(&self) -> Option<Duration> { None }
}

/// A simple looping 4/4 chiptune. Two voices (bass + lead), 120 BPM.
///
/// Each beat lasts 0.5 sec. Pattern repeats every 16 beats (8 sec).
/// Notes are MIDI-ish: 0 = C2, then semitone steps up. None = rest.
struct MusicSource {
    on: Arc<AtomicBool>,
    phase_b: f32,
    phase_l: f32,
    samples_in_beat: u32,
    samples_per_beat: u32,
    beat: usize,
}

const SCALE_HZ: &[f32] = &[
    65.41, 69.30, 73.42, 77.78, 82.41, 87.31, 92.50, 98.00,    // C2..B2
    103.83, 110.00, 116.54, 123.47, 130.81, 138.59, 146.83, 155.56,
    164.81, 174.61, 185.00, 196.00, 207.65, 220.00, 233.08, 246.94,
    261.63, 277.18, 293.66, 311.13, 329.63, 349.23, 369.99, 392.00,
    415.30, 440.00, 466.16, 493.88, 523.25, 554.37, 587.33, 622.25,
    659.26, 698.46, 739.99, 783.99, 830.61, 880.00, 932.33, 987.77,
];

// Pattern: (bass_idx, lead_idx) per beat. Idx into SCALE_HZ; None = silent.
const PATTERN: &[(Option<usize>, Option<usize>)] = &[
    (Some(0),  Some(24)),  // C2  C4
    (None,     Some(28)),  //     E4
    (Some(0),  Some(31)),  // C2  G4
    (None,     Some(36)),  //     C5
    (Some(7),  Some(26)),  // G2  D4
    (None,     Some(31)),  //     G4
    (Some(7),  Some(35)),  // G2  B4
    (None,     Some(38)),  //     D5
    (Some(5),  Some(24)),  // F2  C4
    (None,     Some(28)),  //     E4
    (Some(5),  Some(33)),  // F2  A4
    (None,     Some(36)),  //     C5
    (Some(7),  Some(26)),  // G2  D4
    (None,     Some(29)),  //     F4
    (Some(2),  Some(33)),  // D2  A4
    (None,     None),
];

impl MusicSource {
    fn new(on: Arc<AtomicBool>) -> Self {
        let samples_per_beat = SR * 60 / (120 * 2); // 0.5 sec at 120 BPM
        Self {
            on,
            phase_b: 0.0,
            phase_l: 0.0,
            samples_in_beat: 0,
            samples_per_beat,
            beat: 0,
        }
    }
}

impl Iterator for MusicSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if !self.on.load(Ordering::Relaxed) {
            self.samples_in_beat = self.samples_in_beat.wrapping_add(1);
            if self.samples_in_beat >= self.samples_per_beat {
                self.samples_in_beat = 0;
                self.beat = (self.beat + 1) % PATTERN.len();
            }
            return Some(0.0);
        }

        let (bass_i, lead_i) = PATTERN[self.beat];

        // Bass voice: square wave (8-bit chiptune feel)
        let bass = if let Some(i) = bass_i {
            self.phase_b += SCALE_HZ[i] / SR as f32;
            if self.phase_b >= 1.0 {
                self.phase_b -= 1.0;
            }
            if self.phase_b < 0.5 { 1.0 } else { -1.0 }
        } else {
            self.phase_b = 0.0;
            0.0
        };

        // Lead voice: sine with light vibrato.
        let lead = if let Some(i) = lead_i {
            self.phase_l += SCALE_HZ[i] / SR as f32;
            if self.phase_l >= 1.0 {
                self.phase_l -= 1.0;
            }
            (self.phase_l * std::f32::consts::TAU).sin()
        } else {
            self.phase_l = 0.0;
            0.0
        };

        // Per-beat envelope: short attack + decay so each note is articulated.
        let t = self.samples_in_beat as f32 / self.samples_per_beat as f32;
        let env = if t < 0.05 { t / 0.05 } else { (1.0 - (t - 0.05) / 0.95).max(0.05) };

        self.samples_in_beat += 1;
        if self.samples_in_beat >= self.samples_per_beat {
            self.samples_in_beat = 0;
            self.beat = (self.beat + 1) % PATTERN.len();
        }

        Some((bass * 0.35 + lead * 0.5) * env * 0.7)
    }
}

impl Source for MusicSource {
    fn current_frame_len(&self) -> Option<usize> { None }
    fn channels(&self) -> u16 { 1 }
    fn sample_rate(&self) -> u32 { SR }
    fn total_duration(&self) -> Option<Duration> { None }
}
