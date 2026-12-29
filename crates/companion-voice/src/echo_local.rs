//! Optional client for a separately running Echo-compatible local speech server.
//!
//! The public wire protocol is documented by upstream Echo. This independent
//! implementation never downloads weights, runs installers, controls the
//! service, or connects to a remote host.

use std::time::Duration;

use async_trait::async_trait;
use companion_protocol::{AsrOptions, TtsOptions};
use serde::Deserialize;

use crate::{to_16k_mono, AsrEngine, AudioClip, Transcript, TtsEngine, VoiceError};

const MAX_TRANSCRIPT_BYTES: usize = 64 * 1024;
const MAX_TTS_BYTES: usize = 24_000 * 2 * 120;
const MAX_AUDIO_BYTES: usize = 16_000 * 2 * 60;

/// One local-only service client usable as ASR or TTS.
pub struct EchoLocalSpeech {
    base: String,
    client: reqwest::Client,
}

impl EchoLocalSpeech {
    pub fn new(base: Option<&str>) -> Result<Self, VoiceError> {
        let input = base
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("http://127.0.0.1:8793");
        let url = reqwest::Url::parse(input)
            .map_err(|_| VoiceError::InvalidInput("invalid local speech URL".into()))?;
        if url.scheme() != "http"
            || url.host_str() != Some("127.0.0.1")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(VoiceError::InvalidInput(
                "Echo speech requires a literal HTTP loopback root (127.0.0.1)".into(),
            ));
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|_| VoiceError::Provider("could not initialize local speech client".into()))?;
        Ok(Self {
            base: url.as_str().trim_end_matches('/').into(),
            client,
        })
    }

    /// A short, body-free GET checks the separately managed local service.
    pub async fn probe(&self) -> bool {
        self.client
            .get(&self.base)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    }

    async fn post(
        &self,
        path: &str,
        content_type: &str,
        body: Vec<u8>,
        limit: usize,
    ) -> Result<Vec<u8>, VoiceError> {
        let mut response = self
            .client
            .post(format!("{}{}", self.base, path))
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(body)
            .send()
            .await
            .map_err(|_| VoiceError::Provider("local Echo speech service is unavailable".into()))?;
        if !response.status().is_success() {
            return Err(VoiceError::Provider(format!(
                "local Echo speech returned HTTP {}",
                response.status()
            )));
        }
        if response
            .content_length()
            .is_some_and(|size| size > limit as u64)
        {
            return Err(VoiceError::Provider(
                "local speech response exceeded size limit".into(),
            ));
        }
        let mut output = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| VoiceError::Provider("local speech response could not be read".into()))?
        {
            if chunk.len() > limit.saturating_sub(output.len()) {
                return Err(VoiceError::Provider(
                    "local speech response exceeded size limit".into(),
                ));
            }
            output.extend_from_slice(&chunk);
        }
        Ok(output)
    }
}

fn encode_pcm16(samples: &[f32]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|sample| {
            let sample = if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            ((sample * 32767.0) as i16).to_le_bytes()
        })
        .collect()
}

fn decode_pcm16(bytes: &[u8]) -> Result<Vec<f32>, VoiceError> {
    if bytes.is_empty() || bytes.len() & 1 != 0 {
        return Err(VoiceError::Audio(
            "invalid local speech PCM16 payload".into(),
        ));
    }
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32768.0)
        .collect())
}

#[async_trait]
impl AsrEngine for EchoLocalSpeech {
    fn name(&self) -> &str {
        "echo-local-asr"
    }

    async fn transcribe(
        &self,
        pcm: &[f32],
        sample_rate: u32,
        _options: &AsrOptions,
    ) -> Result<Transcript, VoiceError> {
        if !(8_000..=192_000).contains(&sample_rate)
            || pcm.is_empty()
            || pcm.len() as u64 > u64::from(sample_rate) * 60
        {
            return Err(VoiceError::InvalidInput(
                "local speech accepts up to one minute of mono audio".into(),
            ));
        }
        let samples = to_16k_mono(pcm, sample_rate);
        let body = encode_pcm16(&samples);
        if body.len() > MAX_AUDIO_BYTES {
            return Err(VoiceError::InvalidInput(
                "local speech audio exceeded size limit".into(),
            ));
        }
        let bytes = self
            .post(
                "/transcribe?rate=16000",
                "application/octet-stream",
                body,
                MAX_TRANSCRIPT_BYTES,
            )
            .await?;
        #[derive(Deserialize)]
        struct Answer {
            text: String,
        }
        let answer: Answer = serde_json::from_slice(&bytes).map_err(|_| {
            VoiceError::Provider("local speech returned an invalid transcript".into())
        })?;
        Ok(Transcript::new(
            answer.text,
            None,
            samples.len() as u64 * 1000 / 16_000,
        ))
    }
}

#[async_trait]
impl TtsEngine for EchoLocalSpeech {
    fn name(&self) -> &str {
        "echo-local-tts"
    }

    async fn synthesize(&self, text: &str, _options: &TtsOptions) -> Result<AudioClip, VoiceError> {
        let text = text.trim();
        if text.is_empty() || text.len() > 4000 {
            return Err(VoiceError::InvalidInput(
                "local speech accepts 1..4000 UTF-8 bytes".into(),
            ));
        }
        let bytes = self
            .post(
                "/speak",
                "text/plain; charset=utf-8",
                text.as_bytes().to_vec(),
                MAX_TTS_BYTES,
            )
            .await?;
        Ok(AudioClip {
            pcm: decode_pcm16(&bytes)?,
            sample_rate: 24_000,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Bytes, routing::post, Json, Router};
    use serde_json::json;

    #[test]
    fn rejects_remote_or_credentialed_urls_and_invalid_pcm() {
        for url in [
            "https://127.0.0.1:8793",
            "http://localhost:8793",
            "http://example.org",
            "http://user:pass@127.0.0.1",
            "http://127.0.0.1/path",
        ] {
            assert!(EchoLocalSpeech::new(Some(url)).is_err(), "{url}");
        }
        assert!(decode_pcm16(&[1]).is_err());
        assert_eq!(decode_pcm16(&[0x00, 0x80]).unwrap(), vec![-1.0]);
    }

    #[tokio::test]
    async fn exchanges_raw_pcm_and_utf8_with_a_local_mock() {
        let app = Router::new()
            .route(
                "/transcribe",
                post(|bytes: Bytes| async move {
                    assert_eq!(bytes.len(), 320);
                    Json(json!({ "text": "hola" }))
                }),
            )
            .route(
                "/speak",
                post(|bytes: Bytes| async move {
                    assert_eq!(bytes.as_ref(), b"hello");
                    vec![0u8, 0, 0xff, 0x7f]
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let speech = EchoLocalSpeech::new(Some(&base)).unwrap();
        let result = speech
            .transcribe(&[0.0; 160], 16_000, &AsrOptions::default())
            .await
            .unwrap();
        assert_eq!(result.text, "hola");
        assert_eq!(result.duration_ms, 10);
        let clip = speech
            .synthesize("hello", &TtsOptions::default())
            .await
            .unwrap();
        assert_eq!(clip.sample_rate, 24_000);
        assert_eq!(clip.pcm.len(), 2);
        handle.abort();
    }
}
