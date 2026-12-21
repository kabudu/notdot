//! Opt-in Mac QA only. Keep the model warm without opening a local network port.
use super::local_voice::invalid;
use notdot_voice::{VoiceError, VoiceErrorKind};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
    time::timeout,
};

struct Worker {
    _child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
static WORKER: Mutex<Option<Worker>> = Mutex::const_new(None);
pub fn root() -> Option<PathBuf> {
    std::env::var_os("NOTDOT_QA_MLX_DIR").map(PathBuf::from)
}
impl Worker {
    async fn line(&mut self) -> Result<String, VoiceError> {
        let mut line = String::new();
        (&mut self.output)
            .take(65536)
            .read_line(&mut line)
            .await
            .map_err(|_| invalid())?;
        if !line.ends_with('\n') {
            return Err(invalid());
        }
        Ok(line)
    }
    async fn start() -> Result<Self, VoiceError> {
        let root = root().filter(|p| p.is_absolute()).ok_or_else(invalid)?;
        if !crate::isolated_stt_vault() {
            return Err(invalid());
        }
        let mut child = Command::new(root.join("env/bin/python"))
            .env_clear()
            .env("HF_HUB_OFFLINE", "1")
            .env("OPENBLAS_NUM_THREADS", "1")
            .args(["-I", "-u", "-c", include_str!("qa_mlx.py")])
            .arg(root.join("base.en"))
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| invalid())?;
        let mut worker = Self {
            input: child.stdin.take().ok_or_else(invalid)?,
            output: BufReader::new(child.stdout.take().ok_or_else(invalid)?),
            _child: child,
        };
        if worker.line().await?.trim() != "ready" {
            return Err(invalid());
        }
        Ok(worker)
    }
    async fn run(&mut self, rate: u32, pcm: &[u8]) -> Result<(String, bool), VoiceError> {
        self.input.write_u32_le(rate).await.map_err(|_| invalid())?;
        self.input
            .write_u32_le((pcm.len() / 2) as u32)
            .await
            .map_err(|_| invalid())?;
        self.input.write_all(pcm).await.map_err(|_| invalid())?;
        serde_json::from_str(&self.line().await?).map_err(|_| invalid())
    }
}
pub async fn warm() {
    let mut slot = WORKER.lock().await;
    if slot.is_none() {
        *slot = timeout(Duration::from_secs(45), Worker::start())
            .await
            .ok()
            .and_then(Result::ok);
    }
}
pub fn ready() -> bool {
    WORKER.try_lock().map_or(true, |slot| slot.is_some())
}
pub async fn decode(rate: u32, pcm: &[u8]) -> Result<(String, bool), VoiceError> {
    let mut slot = WORKER.lock().await;
    // Cancellation or a timeout drops the child with its pending answer.
    let mut worker = match slot.take() {
        Some(worker) => worker,
        None => timeout(Duration::from_secs(45), Worker::start())
            .await
            .map_err(|_| invalid())??,
    };
    let result = timeout(Duration::from_secs(12), worker.run(rate, pcm))
        .await
        .map_err(|_| invalid())??;
    *slot = Some(worker);
    if result.0.is_empty() {
        return Err(VoiceError::new(VoiceErrorKind::NoSpeech, "No speech heard"));
    }
    Ok(result)
}
