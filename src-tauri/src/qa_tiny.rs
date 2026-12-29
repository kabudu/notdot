//! Debug-only offline streaming recogniser. A cancelled stream drops its
//! child. Only a fully consumed final frame can return a worker to the pool.
use crate::local_voice::invalid;
use notdot_voice::{VoiceError, VoiceErrorKind};
use std::{
    path::PathBuf,
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
    time::timeout,
};

static IDLE: Mutex<Option<Worker>> = Mutex::const_new(None);
static READY: AtomicBool = AtomicBool::new(false);
const LIMIT: Duration = Duration::from_secs(12);
pub fn root() -> Option<PathBuf> {
    std::env::var_os("NOTDOT_QA_TINYASR_DIR").map(PathBuf::from)
}
pub fn ready() -> bool {
    READY.load(Ordering::Acquire)
}
pub struct Worker {
    _child: Child,
    input: ChildStdin,
    output: ChildStdout,
}
impl Worker {
    async fn launch(dir: PathBuf) -> std::io::Result<Self> {
        if !dir.is_absolute() {
            return Err(std::io::Error::other(
                "Expected an absolute model directory",
            ));
        }
        let mut child = Command::new(dir.join("notdot-tinyasr"))
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("Missing input"))?;
        let mut output = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("Missing output"))?;
        let mut banner = [0; 4];
        output.read_exact(&mut banner).await?;
        if &banner != b"TAS1" {
            return Err(std::io::Error::other("Unexpected worker"));
        }
        Ok(Self {
            _child: child,
            input,
            output,
        })
    }
    async fn acquire() -> Result<Self, VoiceError> {
        if !crate::isolated_stt_vault() {
            return Err(invalid());
        }
        let mut idle = IDLE.lock().await;
        if let Some(worker) = idle.take() {
            return Ok(worker);
        }
        let result = timeout(LIMIT, Self::launch(root().ok_or_else(invalid)?)).await;
        READY.store(matches!(result, Ok(Ok(_))), Ordering::Release);
        result.map_err(|_| invalid())?.map_err(|_| invalid())
    }
    async fn recycle(self) {
        *IDLE.lock().await = Some(self);
    }
    pub async fn start(rate: u32) -> Result<Self, VoiceError> {
        let mut worker = Self::acquire().await?;
        worker
            .input
            .write_u32_le(rate)
            .await
            .map_err(|_| invalid())?;
        Ok(worker)
    }
    pub async fn send(&mut self, pcm: &[u8]) -> Result<bool, VoiceError> {
        timeout(LIMIT, async {
            let mut heard = false;
            for chunk in pcm.chunks(384000) {
                self.input.write_u32_le((chunk.len() / 2) as u32).await?;
                self.input.write_all(chunk).await?;
                heard |= self.output.read_u8().await? == 1;
            }
            Ok::<_, std::io::Error>(heard)
        })
        .await
        .map_err(|_| invalid())?
        .map_err(|_| invalid())
    }
    pub async fn finish(mut self) -> Result<String, VoiceError> {
        let text = timeout(LIMIT, async {
            self.input.write_u32_le(0).await.map_err(|_| invalid())?;
            let len = self.output.read_u32_le().await.map_err(|_| invalid())? as usize;
            if len > 65536 {
                return Err(invalid());
            }
            let mut buf = vec![0; len];
            self.output
                .read_exact(&mut buf)
                .await
                .map_err(|_| invalid())?;
            String::from_utf8(buf).map_err(|_| invalid())
        })
        .await
        .map_err(|_| invalid())??;
        self.recycle().await;
        if text.trim().is_empty() {
            return Err(VoiceError::new(VoiceErrorKind::NoSpeech, "No speech heard"));
        }
        Ok(text)
    }
}
pub async fn warm() {
    if let Ok(worker) = Worker::acquire().await {
        worker.recycle().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reject_untrusted_relative_helper_path() {
        assert!(Worker::launch("relative".into()).await.is_err());
    }
    #[tokio::test]
    #[ignore = "requires a separately prepared and pinned TinyASR runtime"]
    async fn synthetic_stream_reuse_silence_and_cancel() {
        let dir = PathBuf::from(std::env::var_os("NOTDOT_TEST_TINYASR_DIR").unwrap());
        let mut worker = Worker::launch(dir.clone()).await.unwrap();
        let mut wav = hound::WavReader::new(std::io::Cursor::new(include_bytes!(
            "../tests/fixtures/hey-ava.wav"
        )))
        .unwrap();
        let pcm: Vec<u8> = wav
            .samples::<i16>()
            .map(Result::unwrap)
            .flat_map(i16::to_le_bytes)
            .collect();
        worker.input.write_u32_le(16000).await.unwrap();
        for chunk in pcm.chunks(2560) {
            worker.send(chunk).await.unwrap();
        }
        assert!(!worker.finish().await.unwrap().trim().is_empty());
        let mut worker = IDLE.lock().await.take().unwrap();
        worker.input.write_u32_le(44100).await.unwrap();
        worker.send(&vec![0; 88200]).await.unwrap();
        assert_eq!(
            worker.finish().await.unwrap_err().kind,
            VoiceErrorKind::NoSpeech
        );
        let mut worker = IDLE.lock().await.take().unwrap();
        worker.input.write_u32_le(16000).await.unwrap();
        worker.send(&pcm).await.unwrap();
        drop(worker);
        assert!(IDLE.lock().await.is_none());
    }
}
