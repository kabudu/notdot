//! Experimental completed-clip STT. Collect locally, then send once. The
//! temporary WAV exists only while the private Codex process needs its path.
use notdot_core::dictation::Dictation;
use notdot_voice::{
    VoiceError, VoiceErrorKind,
    realtime::{StreamStats, StreamingTranscriber},
};
use std::time::Duration;
use zeroize::Zeroizing;

pub struct CodexVoice {
    session: Dictation,
    scratch: tempfile::TempDir,
    rate: u32,
    pcm: Zeroizing<Vec<u8>>,
}
fn invalid() -> VoiceError {
    VoiceError::new(
        VoiceErrorKind::InvalidInput,
        "I couldn't read the recording. Please try again.",
    )
}
impl CodexVoice {
    pub async fn open(rate: u32) -> Result<Self, String> {
        if !(8000..=192000).contains(&rate) {
            return Err("Unsupported microphone rate".into());
        }
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let scratch = builder
            .prefix("notdot-voice-")
            .tempdir()
            .map_err(|_| "Private recording folder unavailable")?;
        let session = Dictation::connect(&crate::startup::runtime(), scratch.path()).await?;
        Ok(Self {
            session,
            scratch,
            rate,
            pcm: Zeroizing::default(),
        })
    }
}
#[async_trait::async_trait]
impl StreamingTranscriber for CodexVoice {
    fn continuous_turn(&self) -> bool {
        true
    }
    async fn send(&mut self, pcm: &[u8]) -> Result<(), VoiceError> {
        if !pcm.len().is_multiple_of(2)
            || self.pcm.len().saturating_add(pcm.len()) > self.rate as usize * 2 * 120
        {
            return Err(invalid());
        }
        self.pcm.extend_from_slice(pcm);
        Ok(())
    }
    async fn commit(&mut self) -> Result<String, VoiceError> {
        let pcm = std::mem::take(&mut self.pcm);
        if pcm.is_empty() || pcm.iter().all(|b| *b == 0) {
            return Err(VoiceError::new(
                VoiceErrorKind::NoSpeech,
                "No speech detected.",
            ));
        }
        let mut clip = tempfile::Builder::new()
            .suffix(".wav")
            .tempfile_in(&self.scratch)
            .map_err(|_| invalid())?;
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: self.rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::new(std::io::BufWriter::new(clip.as_file_mut()), spec)
            .map_err(|_| invalid())?;
        for pair in pcm.chunks_exact(2) {
            wav.write_sample(i16::from_le_bytes([pair[0], pair[1]]))
                .map_err(|_| invalid())?;
        }
        wav.finalize().map_err(|_| invalid())?;
        drop(pcm);
        // Once submitted, never send the same words to another provider.
        tokio::time::timeout(Duration::from_secs(9),self.session.transcribe(clip.path())).await
            .map_err(|_|VoiceError::new(VoiceErrorKind::InvalidInput,"Codex took too long to hear that. Try again or turn off Codex voice recognition."))?
            .map_err(|e|VoiceError::new(VoiceErrorKind::InvalidInput,e))
    }
    async fn close(&mut self) {}
    fn stats(&self) -> StreamStats {
        StreamStats::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires signed-in Codex and a synthetic WAV supplied by the tester"]
    async fn codex_voice_live() {
        let path = std::env::var("NOTDOT_SYNTHETIC_WAV").unwrap();
        let wav = std::fs::read(path).unwrap();
        let (rate, pcm) = crate::wav_pcm(&wav).unwrap();
        let start = std::time::Instant::now();
        let mut voice = CodexVoice::open(rate).await.unwrap();
        let dir = voice.scratch.path().to_owned();
        eprintln!("Ready in {:?}", start.elapsed());
        for chunk in pcm.chunks(4096) {
            voice.send(chunk).await.unwrap();
        }
        let text = voice.commit().await.unwrap();
        eprintln!("Transcript in {:?}: {text}", start.elapsed());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        drop(voice);
        assert!(!dir.exists());
        let normal = |s: &str| {
            s.to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
        };
        assert_eq!(
            normal(&text),
            normal(&std::env::var("NOTDOT_EXPECTED").unwrap())
        );
    }
}
