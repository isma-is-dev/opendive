//! Sample-level helpers: resampling, WAV coding and level measurement.
//!
//! Everything in the engine moves mono `f32` samples in `[-1.0, 1.0]` at a
//! declared sample rate. WAV coding is 16-bit PCM mono for encoding;
//! decoding accepts any channel count hound can read and mixes to mono.

use std::io::Cursor;

use hound::{WavReader, WavSpec, WavWriter};

use crate::VoiceError;

/// Resample `input` from `from_hz` to `to_hz` with linear interpolation.
///
/// Output length is `round(len * to_hz / from_hz)` (at least one sample for
/// non-empty input). Returns an empty vector when either rate is zero.
/// Linear interpolation is not a substitute for a proper anti-aliasing
/// filter, but it is adequate for speech at 16 kHz and keeps the engine
/// dependency-free; providers receive 16 kHz mono audio either way.
pub fn resample_linear(input: &[f32], from_hz: u32, to_hz: u32) -> Vec<f32> {
    if input.is_empty() || from_hz == 0 || to_hz == 0 {
        return Vec::new();
    }
    if from_hz == to_hz {
        return input.to_vec();
    }
    let ratio = from_hz as f64 / to_hz as f64;
    let out_len = ((input.len() as f64 / ratio).round() as usize).max(1);
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let a = input[idx.min(input.len() - 1)];
        let b = input[(idx + 1).min(input.len() - 1)];
        out.push(a + (b - a) * frac);
    }
    out
}

/// Mix interleaved multi-channel samples down to mono by averaging.
/// Frames with a trailing partial sample group are averaged over the
/// samples that are present.
pub(crate) fn mix_to_mono(samples: &[f32], channels: u16) -> Vec<f32> {
    if channels <= 1 {
        return samples.to_vec();
    }
    let ch = channels as usize;
    samples
        .chunks(ch)
        .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
        .collect()
}

/// Convert samples captured at `sample_rate` to the 16 kHz mono stream the
/// ASR providers expect. Input is assumed mono already; multi-channel input
/// must be mixed with the mixdown used by capture before calling this.
pub fn to_16k_mono(samples: &[f32], sample_rate: u32) -> Vec<f32> {
    if sample_rate == 16000 {
        samples.to_vec()
    } else {
        resample_linear(samples, sample_rate, 16000)
    }
}

/// Encode mono `f32` samples as a 16-bit PCM WAV byte stream.
///
/// Samples are clamped to `[-1.0, 1.0]` before quantisation.
pub fn encode_wav(samples: &[f32], sample_rate: u32) -> Result<Vec<u8>, VoiceError> {
    if sample_rate == 0 {
        return Err(VoiceError::InvalidInput(
            "sample rate must be greater than zero".to_string(),
        ));
    }
    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = WavWriter::new(&mut cursor, spec)
            .map_err(|e| VoiceError::Audio(format!("wav encode failed: {e}")))?;
        for &s in samples {
            let clamped = s.clamp(-1.0, 1.0);
            writer
                .write_sample((clamped * i16::MAX as f32) as i16)
                .map_err(|e| VoiceError::Audio(format!("wav encode failed: {e}")))?;
        }
        writer
            .finalize()
            .map_err(|e| VoiceError::Audio(format!("wav encode failed: {e}")))?;
    }
    Ok(cursor.into_inner())
}

/// Decode a WAV byte stream to mono `f32` samples plus its sample rate.
///
/// Integer samples are scaled by their bit depth, float samples pass
/// through, and every channel group is averaged into a single mono sample.
pub fn decode_wav(bytes: &[u8]) -> Result<(Vec<f32>, u32), VoiceError> {
    let mut reader = WavReader::new(Cursor::new(bytes))
        .map_err(|e| VoiceError::Audio(format!("wav decode failed: {e}")))?;
    let spec = reader.spec();
    if matches!(spec.sample_format, hound::SampleFormat::Float) && spec.bits_per_sample == 64 {
        return Err(VoiceError::Audio(
            "64-bit float WAV files are not supported by hound".to_string(),
        ));
    }
    let raw: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, _) => {
            reader.samples::<f32>().map(|s| s.unwrap_or(0.0)).collect()
        }
        (hound::SampleFormat::Int, 16) => reader
            .samples::<i16>()
            .map(|s| s.unwrap_or(0) as f32 / i16::MAX as f32)
            .collect(),
        (hound::SampleFormat::Int, bits) => {
            let scale = 2f64.powi(bits.saturating_sub(1).min(31) as i32);
            reader
                .samples::<i32>()
                .map(|s| s.unwrap_or(0) as f32 / scale as f32)
                .collect()
        }
    };
    Ok((mix_to_mono(&raw, spec.channels), spec.sample_rate))
}

/// Root-mean-square level of `samples`; `0.0` for empty input.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mean_square = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
    mean_square.sqrt()
}

/// Raise a quiet captured utterance toward a healthy ASR input level.
///
/// This is applied only after the voice activity detector has already
/// segmented an utterance, so it cannot amplify room noise into false
/// speech. It only boosts (never attenuates) and caps the gain and samples.
/// Returns the gain that was applied.
pub fn boost_for_asr(samples: &mut [f32], target_rms: f32, max_gain: f32) -> f32 {
    if samples.is_empty() || target_rms <= 0.0 || max_gain <= 1.0 {
        return 1.0;
    }
    let level = rms(samples);
    if level <= 1e-6 {
        return 1.0;
    }
    let gain = (target_rms / level).clamp(1.0, max_gain);
    if gain > 1.0 {
        for sample in samples.iter_mut() {
            *sample = (*sample * gain).clamp(-1.0, 1.0);
        }
    }
    gain
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq_hz: f32, sample_rate: u32, secs: f32) -> Vec<f32> {
        let n = (sample_rate as f32 * secs) as usize;
        (0..n)
            .map(|i| {
                (2.0 * std::f32::consts::PI * freq_hz * i as f32 / sample_rate as f32).sin() * 0.5
            })
            .collect()
    }

    #[test]
    fn wav_roundtrip_preserves_samples_and_rate() {
        let samples = sine(440.0, 16000, 0.25);
        let bytes = encode_wav(&samples, 16000).expect("encode");
        let (decoded, rate) = decode_wav(&bytes).expect("decode");
        assert_eq!(rate, 16000);
        assert_eq!(decoded.len(), samples.len());
        for (a, b) in samples.iter().zip(&decoded) {
            assert!((a - b).abs() < 0.001, "expected {a}, got {b}");
        }
    }

    #[test]
    fn wav_roundtrip_clamps_out_of_range_samples() {
        let bytes = encode_wav(&[2.0, -2.0, 0.0], 22050).expect("encode");
        let (decoded, rate) = decode_wav(&bytes).expect("decode");
        assert_eq!(rate, 22050);
        assert!(decoded[0] <= 1.0 && decoded[0] > 0.99);
        assert!(decoded[1] >= -1.0 && decoded[1] < -0.99);
    }

    #[test]
    fn stereo_wav_decodes_mixed_to_mono() {
        let spec = WavSpec {
            channels: 2,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut w = WavWriter::new(&mut cursor, spec).unwrap();
            for _ in 0..100 {
                w.write_sample(16383i16).unwrap();
                w.write_sample(0i16).unwrap();
            }
            w.finalize().unwrap();
        }
        let (mono, rate) = decode_wav(&cursor.into_inner()).unwrap();
        assert_eq!(rate, 8000);
        assert_eq!(mono.len(), 100);
        assert!((mono[0] - 0.25).abs() < 0.01, "got {}", mono[0]);
    }

    #[test]
    fn resample_lengths_match_rate_ratio() {
        let one_sec_48k = sine(440.0, 48000, 1.0);
        assert_eq!(resample_linear(&one_sec_48k, 48000, 16000).len(), 16000);
        assert_eq!(resample_linear(&one_sec_48k, 48000, 48000).len(), 48000);
        let one_sec_8k = sine(440.0, 8000, 1.0);
        assert_eq!(resample_linear(&one_sec_8k, 8000, 16000).len(), 16000);
        assert_eq!(resample_linear(&one_sec_8k, 8000, 24000).len(), 24000);
    }

    #[test]
    fn resample_identity_and_edges() {
        let input = vec![0.0, 0.5, -0.5, 1.0];
        assert_eq!(resample_linear(&input, 16000, 16000), input);
        assert!(resample_linear(&[], 48000, 16000).is_empty());
        assert!(resample_linear(&input, 0, 16000).is_empty());
        assert!(resample_linear(&input, 16000, 0).is_empty());
        assert_eq!(to_16k_mono(&input, 16000), input);
        assert_eq!(to_16k_mono(&sine(440.0, 48000, 0.1), 48000).len(), 1600);
    }

    #[test]
    fn rms_reports_level() {
        assert_eq!(rms(&[]), 0.0);
        assert!((rms(&[0.5, -0.5, 0.5, -0.5]) - 0.5).abs() < 1e-6);
        assert!(rms(&sine(440.0, 16000, 0.5)) > 0.3);
    }

    #[test]
    fn quiet_speech_is_boosted_for_asr_but_loud_or_silent_audio_is_not() {
        let mut quiet = sine(440.0, 16000, 0.5);
        for sample in &mut quiet {
            *sample *= 0.012; // about 0.006 RMS
        }
        let before = rms(&quiet);
        let gain = boost_for_asr(&mut quiet, 0.06, 8.0);
        assert!(gain > 4.0 && gain <= 8.0);
        assert!(rms(&quiet) > before * 3.0);
        assert!(quiet.iter().all(|s| s.abs() <= 1.0));

        let mut loud = sine(440.0, 16000, 0.5);
        let unchanged = loud.clone();
        assert_eq!(boost_for_asr(&mut loud, 0.06, 8.0), 1.0);
        assert_eq!(loud, unchanged);

        let mut silence = vec![0.0; 1600];
        assert_eq!(boost_for_asr(&mut silence, 0.06, 8.0), 1.0);
    }

    #[test]
    fn encode_rejects_zero_rate_and_decode_rejects_garbage() {
        assert!(matches!(
            encode_wav(&[0.0], 0),
            Err(VoiceError::InvalidInput(_))
        ));
        assert!(matches!(
            decode_wav(b"not a wav"),
            Err(VoiceError::Audio(_))
        ));
    }
}
