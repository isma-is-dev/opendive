//! Energy-based voice activity detection over pushed audio frames.
//!
//! [`EnergyVad`] consumes fixed-size frames (20 ms of 16 kHz mono audio by
//! default), measures each frame's level in dBFS and maintains an adaptive
//! noise floor: quiet frames pull the floor toward their level with an EWMA,
//! and a frame counts as speech only when it clears both the absolute
//! threshold and, when adaptation is on, the floor plus a margin.
//!
//! Speech must persist for `speech_start_ms` before a
//! [`VadEvent::SpeechStart`] fires (brief blips are dropped), and a segment
//! ends after `hangover_ms` of continuous silence. Segments that run longer
//! than `max_speech_ms` are force-closed and a new segment starts at once if
//! speech continues.
//!
//! Adaptation note: the floor starts at −60 dBFS so speech that begins
//! immediately is detected. Quiet frames adapt the floor quickly, speech
//! frames adapt it slowly; a steady loud background therefore opens at
//! most one segment, raises the floor past its own level, and is then
//! ignored instead of re-triggering forever. (A loud sound that starts
//! after enable is, for any energy detector, indistinguishable from
//! speech onset — that first segment is the known cost.)

use crate::pcm::rms;

/// Detector configuration. See [`VadConfig::default`] for the defaults:
/// 16 kHz, 20 ms frames, absolute threshold −44 dBFS, adaptive floor with a
/// 6 dB margin, 100 ms minimum speech, 1200 ms hangover, 30 s maximum
/// segment. The lower values keep soft, quiet speech visible without
/// amplifying the background into false triggers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadConfig {
    pub sample_rate: u32,
    pub frame_ms: u32,
    /// Absolute speech gate in dBFS.
    pub speech_threshold_db: f32,
    pub adaptive_noise_floor: bool,
    /// Speech must exceed the adapted floor by at least this many dB.
    pub noise_margin_db: f32,
    pub speech_start_ms: u32,
    pub hangover_ms: u32,
    pub max_speech_ms: u32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            sample_rate: 16000,
            frame_ms: 20,
            speech_threshold_db: -44.0,
            adaptive_noise_floor: true,
            noise_margin_db: 6.0,
            speech_start_ms: 100,
            hangover_ms: 1200,
            max_speech_ms: 30000,
        }
    }
}

/// Events emitted by [`EnergyVad::push_frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VadEvent {
    SpeechStart,
    SpeechEnd { duration_ms: u32 },
}

/// EWMA weight applied to the noise floor on each non-speech frame.
const FLOOR_ALPHA: f32 = 0.15;
/// Slower EWMA weight during speech, so a persistent loud background can
/// still raise the floor without eating genuine speech.
const SPEECH_FLOOR_ALPHA: f32 = 0.02;
/// Initial noise floor (dBFS): low enough that immediate speech triggers.
const INITIAL_FLOOR_DB: f32 = -60.0;
/// Lowest level (dBFS) the floor tracking ever reports.
const MIN_DB: f32 = -90.0;

/// Stateful energy VAD. Feed it frames with [`EnergyVad::push_frame`] and
/// collect the events each frame produces (usually none, occasionally one,
/// two when a maximum-length segment is force-closed and restarted).
#[derive(Debug, Clone)]
pub struct EnergyVad {
    config: VadConfig,
    noise_floor_db: f32,
    steady_level_db: f32,
    steady_ms: u32,
    frame_remainder: u64,
    in_speech: bool,
    pending_speech_ms: u32,
    pending_silence_ms: u32,
    current_speech_ms: u32,
}

impl EnergyVad {
    pub fn new(config: VadConfig) -> Self {
        Self {
            config,
            noise_floor_db: INITIAL_FLOOR_DB,
            steady_level_db: INITIAL_FLOOR_DB,
            steady_ms: 0,
            frame_remainder: 0,
            in_speech: false,
            pending_speech_ms: 0,
            pending_silence_ms: 0,
            current_speech_ms: 0,
        }
    }

    pub fn config(&self) -> &VadConfig {
        &self.config
    }

    /// Whether a speech segment is currently open.
    pub fn is_speaking(&self) -> bool {
        self.in_speech
    }

    /// Consecutive quiet time within the current turn.
    pub fn silence_ms(&self) -> u32 {
        self.pending_silence_ms
    }

    /// Current adapted noise floor in dBFS.
    pub fn noise_floor_db(&self) -> f32 {
        self.noise_floor_db
    }

    fn frame_duration_ms(&mut self, samples: &[f32]) -> u32 {
        if self.config.sample_rate == 0 {
            return self.config.frame_ms;
        }
        // Carry fractional milliseconds across callbacks (e.g. 128 frames
        // at 48 kHz). Rounding each packet shifts both onset and endpoint.
        let rate = u64::from(self.config.sample_rate);
        let scaled = samples.len() as u64 * 1000 + self.frame_remainder;
        self.frame_remainder = scaled % rate;
        (scaled / rate) as u32
    }

    fn level_db(&self, samples: &[f32]) -> f32 {
        let level = rms(samples);
        if level <= 0.0 {
            MIN_DB
        } else {
            (20.0 * level.log10()).clamp(MIN_DB, 0.0)
        }
    }

    /// Push one frame of mono samples and return any events it produced.
    pub fn push_frame(&mut self, samples: &[f32]) -> Vec<VadEvent> {
        let mut events = Vec::new();
        if samples.is_empty() {
            return events;
        }
        let duration_ms = self.frame_duration_ms(samples);
        let db = self.level_db(samples);

        let floor = self.noise_floor_db;

        let threshold = if self.config.adaptive_noise_floor {
            self.config
                .speech_threshold_db
                .max(floor + self.config.noise_margin_db)
        } else {
            self.config.speech_threshold_db
        };
        // Softer trailing syllables can sustain an open turn without
        // making background noise more likely to start a new one.
        let is_speech = db > threshold - if self.in_speech { 4.0 } else { 0.0 };

        if self.config.adaptive_noise_floor {
            // Speech fluctuates from syllable to syllable. Learning its
            // peaks as noise eventually cuts off a long, uninterrupted turn.
            if (db - self.steady_level_db).abs() > 3.0 {
                self.steady_level_db = db;
                self.steady_ms = 0;
            }
            self.steady_ms = self.steady_ms.saturating_add(duration_ms);
            let alpha = if self.steady_ms >= 500 && db > floor {
                SPEECH_FLOOR_ALPHA
            } else if (is_speech || self.in_speech) && db > floor {
                0.0
            } else {
                FLOOR_ALPHA
            };
            // CPAL packet sizes vary by device. Keep the same adaptation
            // time constant for 5 ms callbacks as for reference 20 ms frames.
            let weight = 1.0 - (1.0 - alpha).powf(duration_ms as f32 / 20.0);
            self.noise_floor_db = floor + weight * (db - floor);
        }

        if is_speech {
            self.pending_silence_ms = 0;
            self.current_speech_ms += duration_ms;
            if !self.in_speech {
                self.pending_speech_ms += duration_ms;
                if self.pending_speech_ms >= self.config.speech_start_ms {
                    self.in_speech = true;
                    self.pending_speech_ms = 0;
                    events.push(VadEvent::SpeechStart);
                }
            } else if self.current_speech_ms >= self.config.max_speech_ms {
                // Force-close the over-long segment and immediately open a
                // new one because speech is still present.
                events.push(VadEvent::SpeechEnd {
                    duration_ms: self.current_speech_ms,
                });
                self.current_speech_ms = 0;
                events.push(VadEvent::SpeechStart);
            }
        } else {
            self.pending_speech_ms = 0;
            if self.in_speech {
                self.pending_silence_ms += duration_ms;
                if self.pending_silence_ms >= self.config.hangover_ms {
                    self.in_speech = false;
                    self.pending_silence_ms = 0;
                    events.push(VadEvent::SpeechEnd {
                        duration_ms: self.current_speech_ms,
                    });
                    self.current_speech_ms = 0;
                }
            } else {
                self.current_speech_ms = 0;
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: usize = 320; // 20 ms at 16 kHz

    fn tone(amplitude: f32, frames: usize) -> Vec<Vec<f32>> {
        let mut phase = 0.0f32;
        (0..frames)
            .map(|_| {
                (0..FRAME)
                    .map(|_| {
                        phase += 2.0 * std::f32::consts::PI * 440.0 / 16000.0;
                        phase.sin() * amplitude
                    })
                    .collect()
            })
            .collect()
    }

    fn silence(frames: usize) -> Vec<Vec<f32>> {
        vec![vec![0.0; FRAME]; frames]
    }

    fn feed(vad: &mut EnergyVad, frames: &[Vec<f32>]) -> Vec<VadEvent> {
        let mut all = Vec::new();
        for f in frames {
            all.extend(vad.push_frame(f));
        }
        all
    }

    #[test]
    fn silence_produces_no_events() {
        let mut vad = EnergyVad::new(VadConfig::default());
        assert!(feed(&mut vad, &silence(100)).is_empty());
        assert!(!vad.is_speaking());
    }

    #[test]
    fn one_second_speech_then_silence_starts_and_ends() {
        let mut vad = EnergyVad::new(VadConfig::default());
        let events = feed(&mut vad, &tone(0.5, 50)); // 1 s loud tone
        assert_eq!(events, vec![VadEvent::SpeechStart]);
        let events = feed(&mut vad, &silence(70)); // 1.4 s silence > 1.2 s hangover
        assert_eq!(events.len(), 1);
        match events[0] {
            VadEvent::SpeechEnd { duration_ms } => {
                assert!(
                    (900..=1100).contains(&duration_ms),
                    "duration {duration_ms}ms should be ~1000ms"
                );
            }
            other => panic!("expected SpeechEnd, got {other:?}"),
        }
    }

    #[test]
    fn short_blip_does_not_start_speech() {
        let mut vad = EnergyVad::new(VadConfig::default());
        let mut events = feed(&mut vad, &silence(10));
        events.extend(feed(&mut vad, &tone(0.5, 3))); // 60 ms < 100 ms minimum
        events.extend(feed(&mut vad, &silence(50)));
        assert!(events.is_empty(), "blip produced events: {events:?}");
    }

    #[test]
    fn steady_loud_noise_adapts_and_does_not_trigger_endlessly() {
        let mut vad = EnergyVad::new(VadConfig::default());
        // Constant loud noise: at most one start while the floor adapts up,
        // then no further triggers once calibrated.
        let events = feed(&mut vad, &tone(0.1, 250));
        let starts = events
            .iter()
            .filter(|e| matches!(e, VadEvent::SpeechStart))
            .count();
        assert!(starts <= 1, "steady noise triggered repeatedly: {events:?}");
        let floor = vad.noise_floor_db();
        assert!(
            floor > -30.0,
            "floor should adapt up to the noise, got {floor}"
        );
        // And it stays quiet: further identical noise produces nothing.
        let later = feed(&mut vad, &tone(0.1, 50));
        assert!(later.is_empty(), "adapted noise re-triggered: {later:?}");
    }

    #[test]
    fn two_segments_separated_by_silence_produce_two_pairs() {
        let mut vad = EnergyVad::new(VadConfig::default());
        let mut events = Vec::new();
        events.extend(feed(&mut vad, &silence(5)));
        events.extend(feed(&mut vad, &tone(0.5, 25))); // 500 ms speech
        events.extend(feed(&mut vad, &silence(70))); // 1.4 s silence > hangover
        events.extend(feed(&mut vad, &tone(0.5, 25)));
        events.extend(feed(&mut vad, &silence(70)));
        let starts = events
            .iter()
            .filter(|e| matches!(e, VadEvent::SpeechStart))
            .count();
        let ends = events
            .iter()
            .filter(|e| matches!(e, VadEvent::SpeechEnd { .. }))
            .count();
        assert_eq!((starts, ends), (2, 2), "events: {events:?}");
    }

    #[test]
    fn overlong_segment_is_force_closed_and_restarted() {
        let config = VadConfig {
            max_speech_ms: 200,
            ..Default::default()
        };
        let mut vad = EnergyVad::new(config);
        // 600 ms of continuous speech with a 200 ms cap.
        let events = feed(&mut vad, &tone(0.5, 30));
        let kinds: Vec<&str> = events
            .iter()
            .map(|e| match e {
                VadEvent::SpeechStart => "start",
                VadEvent::SpeechEnd { .. } => "end",
            })
            .collect();
        assert_eq!(kinds.first(), Some(&"start"));
        assert!(kinds.contains(&"end"), "events: {events:?}");
        // Every forced end is immediately followed by a new start.
        for pair in kinds.windows(2) {
            if pair[0] == "end" {
                assert_eq!(pair[1], "start", "events: {events:?}");
            }
        }
    }

    #[test]
    fn non_adaptive_mode_uses_absolute_threshold_only() {
        let config = VadConfig {
            adaptive_noise_floor: false,
            ..Default::default()
        };
        let mut vad = EnergyVad::new(config);
        let events = feed(&mut vad, &tone(0.5, 25));
        assert_eq!(events, vec![VadEvent::SpeechStart]);
    }

    #[test]
    fn natural_pause_shorter_than_hangover_keeps_one_utterance() {
        let mut vad = EnergyVad::new(VadConfig::default());
        let mut events = Vec::new();
        events.extend(feed(&mut vad, &tone(0.5, 15))); // 300 ms speech
        events.extend(feed(&mut vad, &silence(30))); // 600 ms pause (was > old 400 ms)
        events.extend(feed(&mut vad, &tone(0.5, 15))); // continue same phrase
        events.extend(feed(&mut vad, &silence(70))); // 1.4 s silence ends it
        let starts = events
            .iter()
            .filter(|e| matches!(e, VadEvent::SpeechStart))
            .count();
        let ends = events
            .iter()
            .filter(|e| matches!(e, VadEvent::SpeechEnd { .. }))
            .count();
        assert_eq!((starts, ends), (1, 1), "events: {events:?}");
    }

    #[test]
    fn defaults_match_spec() {
        let c = VadConfig::default();
        assert_eq!(c.sample_rate, 16000);
        assert_eq!(c.frame_ms, 20);
        assert_eq!(c.speech_threshold_db, -44.0);
        assert!(c.adaptive_noise_floor);
        assert_eq!(c.noise_margin_db, 6.0);
        assert_eq!(c.speech_start_ms, 100);
        assert_eq!(c.hangover_ms, 1200);
        assert_eq!(c.max_speech_ms, 30000);
    }
}
