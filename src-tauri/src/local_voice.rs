//! English local recognition experiment. Only linked into debug builds.
//! Accept one pinned Whisper base.en file, no download or network fallback.
use notdot_voice::{
    VoiceError, VoiceErrorKind,
    realtime::{StreamStats, StreamingTranscriber},
};
use ring::digest::{SHA256, digest};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::{path::PathBuf, sync::OnceLock};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};
use zeroize::Zeroizing;

pub fn provider() -> &'static str {
    if crate::qa_mlx::root().is_some() {
        "mlx_whisper"
    } else {
        "local_whisper"
    }
}
pub fn model() -> Option<PathBuf> {
    let path = crate::qa_mlx::root()
        .or_else(|| std::env::var_os("NOTDOT_QA_WHISPER_BASE_EN").map(PathBuf::from))?;
    crate::isolated_stt_vault().then_some(path)
}

pub(crate) fn invalid() -> VoiceError {
    VoiceError::new(
        VoiceErrorKind::InvalidInput,
        "Local recognition couldn’t finish. Check the English voice model and try again.",
    )
}

pub struct LocalVoice {
    path: PathBuf,
    rate: u32,
    pcm: Zeroizing<Vec<u8>>,
    stats: StreamStats,
}

impl LocalVoice {
    pub fn new(path: PathBuf, rate: u32) -> Self {
        Self {
            path,
            rate,
            pcm: Zeroizing::default(),
            stats: StreamStats::default(),
        }
    }
}

fn decode(
    path: PathBuf,
    rate: u32,
    samples: Zeroizing<Vec<f32>>,
) -> Result<(String, bool), VoiceError> {
    static MODEL: OnceLock<WhisperContext> = OnceLock::new();
    if samples.is_empty() || !samples.iter().any(|x| x.abs() > 0.0001) {
        return Err(VoiceError::new(VoiceErrorKind::NoSpeech, "No speech heard"));
    }
    if MODEL.get().is_none() {
        if !path.is_absolute()
            || !path.is_file()
            || path.metadata().map_err(|_| invalid())?.len() > 160_000_000
        {
            return Err(invalid());
        }
        let bytes = std::fs::read(path).map_err(|_| invalid())?;
        if digest(&SHA256, &bytes).as_ref()
            != [
                0xa0, 0x37, 0x79, 0xc8, 0x6d, 0xf3, 0x32, 0x30, 0x75, 0xf5, 0xe7, 0x96, 0xcb, 0x2c,
                0xe5, 0x02, 0x9f, 0x00, 0xec, 0x88, 0x69, 0xee, 0xe3, 0xfd, 0xfb, 0x89, 0x7a, 0xfe,
                0x36, 0xc6, 0xd0, 0x02,
            ]
        {
            return Err(invalid());
        }
        whisper_rs::install_logging_hooks();
        let mut config = WhisperContextParameters::default();
        config.use_gpu(false);
        let _ = MODEL.set(
            WhisperContext::new_from_buffer_with_params(&bytes, config).map_err(|_| invalid())?,
        );
    }
    let audio = if rate == 16000 {
        samples
    } else {
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 128,
            window: WindowFunction::BlackmanHarris2,
        };
        let mut resampler =
            SincFixedIn::<f32>::new(16000. / f64::from(rate), 1., params, samples.len(), 1)
                .map_err(|_| invalid())?;
        Zeroizing::new(
            resampler
                .process(&[samples.as_slice()], None)
                .map_err(|_| invalid())?
                .remove(0),
        )
    };
    let context = MODEL.get().ok_or_else(invalid)?;
    let mut state = context.create_state().map_err(|_| invalid())?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(4);
    params.set_language(Some("en"));
    params.set_no_context(true);
    params.set_temperature_inc(0.);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_print_special(false);
    state.full(params, &audio).map_err(|_| invalid())?;
    let mut text = String::new();
    let mut uncertain = false;
    for segment in state.as_iter() {
        if segment.no_speech_probability() > 0.6 {
            return Err(VoiceError::new(VoiceErrorKind::NoSpeech, "No speech heard"));
        }
        uncertain |= (0..segment.n_tokens())
            .filter_map(|i| segment.get_token(i))
            // Timestamp/control tokens are timing predictions, not words.
            .filter(|token| token.token_id() < context.token_eot())
            .filter(|token| {
                token
                    .to_str()
                    .is_ok_and(|s| s.chars().any(char::is_alphanumeric))
            })
            .any(|token| token.token_probability() < 0.2);
        text.push_str(segment.to_str().map_err(|_| invalid())?);
    }
    if text.trim().is_empty() {
        return Err(VoiceError::new(VoiceErrorKind::NoSpeech, "No speech heard"));
    }
    Ok((text.trim().into(), uncertain))
}

#[async_trait::async_trait]
impl StreamingTranscriber for LocalVoice {
    fn continuous_turn(&self) -> bool {
        true
    }
    async fn send(&mut self, pcm: &[u8]) -> Result<(), VoiceError> {
        if !(8000..=192000).contains(&self.rate)
            || !pcm.len().is_multiple_of(2)
            || self.pcm.len().saturating_add(pcm.len()) > 8_000_000
        {
            return Err(invalid());
        }
        // MLX consumes the microphone's original little-endian PCM directly.
        self.pcm.extend_from_slice(pcm);
        self.stats.audio_chunks += 1;
        Ok(())
    }
    async fn commit(&mut self) -> Result<String, VoiceError> {
        let (path, rate, pcm) = (self.path.clone(), self.rate, std::mem::take(&mut self.pcm));
        let (text, uncertain) = if crate::qa_mlx::root().is_some() {
            if !pcm
                .chunks_exact(2)
                .any(|x| i16::from_le_bytes([x[0], x[1]]).unsigned_abs() >= 4)
            {
                return Err(VoiceError::new(VoiceErrorKind::NoSpeech, "No speech heard"));
            }
            let start = std::time::Instant::now();
            let result = crate::qa_mlx::decode(rate, &pcm).await;
            self.stats.local_decode_ms = Some(start.elapsed().as_millis() as u64);
            result?
        } else {
            tokio::task::spawn_blocking(move || {
                let samples = Zeroizing::new(
                    pcm.chunks_exact(2)
                        .map(|x| f32::from(i16::from_le_bytes([x[0], x[1]])) / 32768.)
                        .collect(),
                );
                decode(path, rate, samples)
            })
            .await
            .map_err(|_| invalid())??
        };
        self.stats.uncertain = uncertain;
        self.stats.committed_segments += 1;
        Ok(text)
    }
    fn stats(&self) -> StreamStats {
        self.stats
    }
    async fn close(&mut self) {
        self.pcm = Zeroizing::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn malformed_audio_and_unverified_models_fail_closed() {
        let mut v = LocalVoice::new(PathBuf::from("unknown"), 16000);
        assert!(v.send(&[0]).await.is_err());
        v.send(&[0; 320]).await.unwrap();
        assert_eq!(v.commit().await.unwrap_err().kind, VoiceErrorKind::NoSpeech);
        v.send(&[123; 320]).await.unwrap();
        assert_eq!(
            v.commit().await.unwrap_err().kind,
            VoiceErrorKind::InvalidInput
        );
        assert!(v.pcm.is_empty());
    }
}
