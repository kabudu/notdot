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
    has_signal: bool,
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
            has_signal: false,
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
        self.has_signal = self.has_signal || pcm.iter().any(|b| *b != 0);
        self.pcm.extend_from_slice(pcm);
        Ok(())
    }
    async fn commit(&mut self) -> Result<String, VoiceError> {
        let pcm = std::mem::take(&mut self.pcm);
        if !std::mem::take(&mut self.has_signal) {
            return Err(VoiceError::new(
                VoiceErrorKind::NoSpeech,
                "No speech detected.",
            ));
        }
        let mut clip = tempfile::Builder::new()
            .suffix(".wav")
            .tempfile_in(&self.scratch)
            .map_err(|_| invalid())?;
        write_clip(clip.as_file_mut(), self.rate, &pcm).map_err(|_| invalid())?;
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

// The capture stream already contains mono signed 16-bit little-endian PCM.
// Keep it in zeroising memory until commit, then write it in one pass without
// converting every sample back to i16 and serialising it again.
fn write_clip(mut out: impl std::io::Write, rate: u32, pcm: &[u8]) -> std::io::Result<()> {
    let mut header = *b"RIFF....WAVEfmt \x10\0\0\0\x01\0\x01\0........\x02\0\x10\0data....";
    let size = u32::try_from(pcm.len()).map_err(|_| std::io::ErrorKind::InvalidInput)?;
    header[4..8].copy_from_slice(
        &size
            .checked_add(36)
            .ok_or(std::io::ErrorKind::InvalidInput)?
            .to_le_bytes(),
    );
    header[24..28].copy_from_slice(&rate.to_le_bytes());
    header[28..32].copy_from_slice(
        &rate
            .checked_mul(2)
            .ok_or(std::io::ErrorKind::InvalidInput)?
            .to_le_bytes(),
    );
    header[40..44].copy_from_slice(&size.to_le_bytes());
    out.write_all(&header)?;
    out.write_all(pcm)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completed_clip_keeps_every_sample_and_the_capture_clock() {
        let samples = [i16::MIN, -1, 0, 1, i16::MAX];
        let pcm = samples
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect::<Vec<_>>();
        for rate in [8000, 16000, 44100, 48000, 192000] {
            let mut bytes = Vec::new();
            write_clip(&mut bytes, rate, &pcm).unwrap();
            let mut r = hound::WavReader::new(std::io::Cursor::new(bytes)).unwrap();
            assert_eq!(r.spec().sample_rate, rate);
            assert_eq!(r.spec().channels, 1);
            assert_eq!(
                r.samples::<i16>().collect::<Result<Vec<_>, _>>().unwrap(),
                samples
            );
        }
    }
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
