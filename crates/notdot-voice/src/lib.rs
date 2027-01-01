#![forbid(unsafe_code)]
//! Voice-provider boundary. Providers own HTTP protocols and audio formats; the app owns credentials.
mod deepgram;
pub mod quota;
pub mod realtime;
pub mod usage;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
pub use usage::{UsageReport, VoiceError, VoiceErrorKind};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Voice {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(skip_serializing)]
    pub preview_url: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VoicePage {
    pub voices: Vec<Voice>,
    pub next_cursor: Option<String>,
}
#[derive(Clone, Debug)]
pub struct AudioClip {
    pub bytes: Vec<u8>,
    pub mime: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct ProviderInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub streaming_transcription: bool,
}
/// Receives ordered bytes on successful HTTP responses only.
pub type SpeechSink<'a> = dyn Fn(&[u8]) -> Result<(), VoiceError> + Send + Sync + 'a;
#[async_trait]
pub trait VoiceBackend: Send + Sync {
    /// A streaming backend delivers ordered MP3 chunks from the same request.
    /// Other providers keep their normal complete-clip path.
    async fn speech_chunks(
        &self,
        text: &str,
        voice: &str,
        previous: Option<&str>,
        _sink: Option<&SpeechSink<'_>>,
    ) -> Result<AudioClip, VoiceError> {
        self.synthesize_after(text, voice, previous).await
    }

    fn info(&self) -> ProviderInfo;
    async fn usage(&self) -> Result<UsageReport, VoiceError> {
        Err(VoiceError::new(
            VoiceErrorKind::Unsupported,
            "This backend does not expose usage",
        ))
    }
    async fn voices(&self, search: &str, cursor: Option<&str>) -> Result<VoicePage, VoiceError>;
    async fn transcribe(&self, clip: AudioClip) -> Result<String, VoiceError>;
    async fn start_transcription(
        &self,
        _sample_rate: u32,
    ) -> Result<Box<dyn realtime::StreamingTranscriber>, VoiceError> {
        Err(VoiceError::new(
            VoiceErrorKind::Unsupported,
            "This voice backend uses batch transcription",
        ))
    }

    async fn synthesize(&self, text: &str, voice: &str) -> Result<AudioClip, VoiceError>;
    /// Synthesize one part of a longer reply. `previous` is the end of the
    /// part before it, as context only, so a backend that supports it can keep
    /// pace and prosody consistent across separately synthesized sentences.
    async fn synthesize_after(
        &self,
        text: &str,
        voice: &str,
        previous: Option<&str>,
    ) -> Result<AudioClip, VoiceError> {
        let _ = previous;
        self.synthesize(text, voice).await
    }
    async fn preview(&self, voice: &str) -> Result<AudioClip, VoiceError>;
}
/// Largest `previous` context sent with a sentence, in bytes.
pub const MAX_SPEECH_CONTEXT: usize = 400;
pub fn providers() -> Vec<ProviderInfo> {
    vec![ProviderInfo {
        id: "elevenlabs",
        name: "ElevenLabs",
        streaming_transcription: true,
    }]
}
pub fn provider(
    id: &str,
    key: String,
    client: reqwest::Client,
) -> Result<Box<dyn VoiceBackend>, String> {
    provider_with_language(id, key, client, None)
}
pub fn provider_with_language(
    id: &str,
    key: String,
    client: reqwest::Client,
    language: Option<&str>,
) -> Result<Box<dyn VoiceBackend>, String> {
    if language
        .is_some_and(|l| !(2..=3).contains(&l.len()) || !l.bytes().all(|c| c.is_ascii_lowercase()))
    {
        return Err("Choose a supported spoken language".into());
    }
    match id {
        "elevenlabs" => Ok(Box::new(ElevenLabs {
            key: sensitive_key(&key)?,
            client,
            endpoint: "https://api.elevenlabs.io".into(),
            language: language.map(str::to_owned),
        })),
        _ => Err(format!("Voice backend {id:?} is not installed")),
    }
}
/// Recognition may use a different service from speech playback.
pub fn transcription_provider(
    id: &str,
    key: String,
    client: reqwest::Client,
    language: Option<&str>,
) -> Result<Box<dyn VoiceBackend>, String> {
    if id == "deepgram" {
        if language != Some("en") {
            return Err(
                "Deepgram Flux currently supports English in notdot. Choose English in Settings."
                    .into(),
            );
        }
        return Ok(Box::new(deepgram::Deepgram {
            key: sensitive_key(&format!("Token {key}"))?,
        }));
    }
    provider_with_language(id, key, client, language)
}
pub fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())
}
struct ElevenLabs {
    key: reqwest::header::HeaderValue,
    client: reqwest::Client,
    endpoint: String,
    language: Option<String>,
}
fn sensitive_key(key: &str) -> Result<reqwest::header::HeaderValue, String> {
    let mut value = reqwest::header::HeaderValue::from_str(key)
        .map_err(|_| "Voice key contains invalid characters")?;
    value.set_sensitive(true);
    Ok(value)
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}
async fn body(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, VoiceError> {
    read_body(response, limit, None).await
}
async fn read_body(
    mut response: reqwest::Response,
    limit: usize,
    sink: Option<&SpeechSink<'_>>,
) -> Result<Vec<u8>, VoiceError> {
    let status = response.status();
    let limit = if status.is_success() {
        limit
    } else {
        64 * 1024
    };
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(if status.is_success() {
            VoiceError::from("Voice service response exceeded the size limit")
        } else {
            usage::response_error(status.as_u16(), &[])
        });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| {
        VoiceError::new(
            VoiceErrorKind::Network,
            "Voice service response interrupted",
        )
    })? {
        if bytes.len() + chunk.len() > limit {
            return Err(if status.is_success() {
                VoiceError::from("Voice service response exceeded the size limit")
            } else {
                usage::response_error(status.as_u16(), &[])
            });
        }
        if status.is_success()
            && let Some(push) = sink
            && !chunk.is_empty()
        {
            push(&chunk)?;
        }
        bytes.extend_from_slice(&chunk);
    }
    if !status.is_success() {
        return Err(usage::response_error(status.as_u16(), &bytes));
    }
    Ok(bytes)
}
impl ElevenLabs {
    async fn page(
        &self,
        search: &str,
        cursor: Option<&str>,
        voice: Option<&str>,
    ) -> Result<VoicePage, VoiceError> {
        if search.len() > 200 || cursor.is_some_and(|c| c.len() > 2048) {
            return Err("Voice search is too long".into());
        }
        let mut request = self
            .client
            .get(format!("{}/v2/voices", self.endpoint))
            .header("xi-api-key", self.key.clone())
            .query(&[
                ("page_size", "100"),
                ("include_total_count", "false"),
                ("sort", "name"),
                ("sort_direction", "asc"),
            ]);
        if !search.trim().is_empty() {
            request = request.query(&[("search", search)]);
        }
        if let Some(cursor) = cursor {
            request = request.query(&[("next_page_token", cursor)]);
        }
        if let Some(voice) = voice {
            request = request.query(&[("voice_ids", voice)]);
        }
        let response = request.send().await.map_err(|_| {
            VoiceError::new(
                VoiceErrorKind::Network,
                "Could not connect to the voice service",
            )
        })?;
        let value: Value = serde_json::from_slice(&body(response, 2_000_000).await?)
            .map_err(|_| "Voice service returned invalid JSON")?;
        let items = value["voices"]
            .as_array()
            .ok_or("Voice service returned no voice list")?;
        if items.len() > 200 {
            return Err("Voice service returned too many voices in one page".into());
        }
        let mut voices = Vec::new();
        for v in items {
            let Some(id) = v["voice_id"].as_str().filter(|id| valid_id(id)) else {
                continue;
            };
            let name = v["name"]
                .as_str()
                .unwrap_or("Unnamed voice")
                .chars()
                .take(100)
                .collect();
            let labels = v["labels"]
                .as_object()
                .map(|labels| {
                    labels
                        .values()
                        .filter_map(Value::as_str)
                        .take(4)
                        .collect::<Vec<_>>()
                        .join(" · ")
                })
                .unwrap_or_default();
            let description = v["description"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&labels)
                .chars()
                .take(240)
                .collect();
            voices.push(Voice {
                id: id.into(),
                name,
                description,
                preview_url: v["preview_url"].as_str().map(str::to_owned),
            });
        }
        let next_cursor = if value["has_more"].as_bool().unwrap_or(false) {
            Some(
                value["next_page_token"]
                    .as_str()
                    .filter(|c| !c.is_empty() && Some(*c) != cursor)
                    .ok_or("Voice service pagination did not advance")?
                    .to_string(),
            )
        } else {
            None
        };
        Ok(VoicePage {
            voices,
            next_cursor,
        })
    }
}
#[async_trait]
impl VoiceBackend for ElevenLabs {
    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: "elevenlabs",
            name: "ElevenLabs",
            streaming_transcription: true,
        }
    }
    async fn start_transcription(
        &self,
        sample_rate: u32,
    ) -> Result<Box<dyn realtime::StreamingTranscriber>, VoiceError> {
        Ok(Box::new(
            realtime::ElevenStream::connect(
                &self.endpoint,
                self.key.clone(),
                sample_rate,
                self.language.as_deref(),
            )
            .await?,
        ))
    }
    async fn usage(&self) -> Result<UsageReport, VoiceError> {
        let response = self
            .client
            .get(format!("{}/v1/user", self.endpoint))
            .timeout(Duration::from_secs(15))
            .header("xi-api-key", self.key.clone())
            .send()
            .await
            .map_err(|_| {
                VoiceError::new(
                    VoiceErrorKind::Network,
                    "Could not connect to usage service",
                )
            })?;
        let value: Value =
            serde_json::from_slice(&body(response, 256 * 1024).await.map_err(|error| {
                if error.kind == VoiceErrorKind::Permission {
                    VoiceError::new(VoiceErrorKind::Permission,
                        "This key cannot read account usage. Voice permissions are separate, so speech may still work. Allow read access to User in ElevenLabs key settings to show usage, or keep using voice without balance monitoring.")
                } else {
                    error
                }
            })?).map_err(|_| {
                VoiceError::new(
                    VoiceErrorKind::Provider,
                    "Usage service returned invalid JSON",
                )
            })?;
        usage::elevenlabs_usage(&value)
    }
    async fn voices(&self, search: &str, cursor: Option<&str>) -> Result<VoicePage, VoiceError> {
        self.page(search, cursor, None).await
    }
    async fn transcribe(&self, clip: AudioClip) -> Result<String, VoiceError> {
        if clip.bytes.is_empty() || clip.bytes.len() > 10_000_000 {
            return Err("Recording must contain audio and be under 10 MB".into());
        }
        let (mime, file) = match clip.mime.split(';').next().unwrap_or("") {
            "audio/mp4" => ("audio/mp4", "recording.mp4"),
            "audio/webm" => ("audio/webm", "recording.webm"),
            "audio/mpeg" => ("audio/mpeg", "recording.mp3"),
            "audio/wav" => ("audio/wav", "recording.wav"),
            _ => return Err("Unsupported recording format".into()),
        };
        let part = reqwest::multipart::Part::bytes(clip.bytes)
            .file_name(file)
            .mime_str(mime)
            .map_err(|e| e.to_string())?;
        let mut form = reqwest::multipart::Form::new()
            .text("model_id", "scribe_v2")
            .text("timestamps_granularity", "none")
            .text("tag_audio_events", "false")
            .text("temperature", "0")
            .part("file", part);
        if let Some(language) = &self.language {
            form = form.text("language_code", language.clone());
        }
        let response = self
            .client
            .post(format!("{}/v1/speech-to-text", self.endpoint))
            .header("xi-api-key", self.key.clone())
            .multipart(form)
            .send()
            .await
            .map_err(|_| {
                VoiceError::new(
                    VoiceErrorKind::Network,
                    "Could not connect to transcription service",
                )
            })?;
        let value: Value = serde_json::from_slice(&body(response, 1_000_000).await?)
            .map_err(|_| "Transcription returned invalid JSON")?;
        match value["text"].as_str() {
            Some(text) if text.len() > 24_000 => Err("Transcription exceeded its limit".into()),
            Some(text) if text.trim().is_empty() => Err(VoiceError::new(
                VoiceErrorKind::NoSpeech,
                "No speech was transcribed. Please try again.",
            )),
            Some(text) => Ok(text.to_owned()),
            None => Err("Transcription returned invalid text".into()),
        }
    }
    async fn synthesize(&self, text: &str, voice: &str) -> Result<AudioClip, VoiceError> {
        self.synthesize_after(text, voice, None).await
    }
    async fn synthesize_after(
        &self,
        text: &str,
        voice: &str,
        previous: Option<&str>,
    ) -> Result<AudioClip, VoiceError> {
        self.speech_chunks(text, voice, previous, None).await
    }
    async fn speech_chunks(
        &self,
        text: &str,
        voice: &str,
        previous: Option<&str>,
        sink: Option<&SpeechSink<'_>>,
    ) -> Result<AudioClip, VoiceError> {
        if !valid_id(voice) {
            return Err("Choose a voice in Settings".into());
        }
        if text.trim().is_empty() || text.len() > 12_000 {
            return Err("Speech text must contain 1–12,000 bytes".into());
        }
        let mut request = serde_json::json!({"text":text,"model_id":"eleven_flash_v2_5"});
        // Documented continuity context for concatenated generations. Bounded
        // and never spoken; only the sentence just before is sent.
        if let Some(previous) = previous
            .map(str::trim)
            .filter(|p| !p.is_empty() && p.len() <= MAX_SPEECH_CONTEXT)
        {
            request["previous_text"] = previous.into();
        }
        let suffix = if sink.is_some() {
            "/stream?output_format=mp3_44100_128"
        } else {
            ""
        };
        let response = self
            .client
            .post(format!(
                "{}/v1/text-to-speech/{voice}{suffix}",
                self.endpoint
            ))
            .header("xi-api-key", self.key.clone())
            .json(&request)
            .send()
            .await
            .map_err(|_| {
                VoiceError::new(
                    VoiceErrorKind::Network,
                    "Could not connect to speech service",
                )
            })?;
        Ok(AudioClip {
            bytes: read_body(response, 20_000_000, sink).await?,
            mime: "audio/mpeg".into(),
        })
    }
    async fn preview(&self, voice: &str) -> Result<AudioClip, VoiceError> {
        if !valid_id(voice) {
            return Err("Choose a voice to preview".into());
        }
        let page = self.page("", None, Some(voice)).await?;
        let selected = page
            .voices
            .into_iter()
            .find(|v| v.id == voice)
            .ok_or("This voice is no longer available")?;
        if let Some(url) = selected.preview_url.filter(|url| safe_preview_url(url)) {
            let response = self.client.get(url).send().await.map_err(|_| {
                VoiceError::new(
                    VoiceErrorKind::Network,
                    "Voice preview could not be downloaded",
                )
            })?;
            return Ok(AudioClip {
                bytes: body(response, 10_000_000).await?,
                mime: "audio/mpeg".into(),
            });
        }
        self.synthesize(
            "Hello. I'm your companion. How can I help you today?",
            voice,
        )
        .await
    }
}
fn safe_preview_url(value: &str) -> bool {
    reqwest::Url::parse(value).ok().is_some_and(|u| {
        u.scheme() == "https"
            && u.username().is_empty()
            && u.password().is_none()
            && u.port().is_none()
            && u.host_str().is_some_and(|h| {
                h == "storage.googleapis.com"
                    || h == "elevenlabs.io"
                    || h.ends_with(".elevenlabs.io")
            })
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_are_redacted_from_http_header_debug_output() {
        let value = sensitive_key("synthetic-private-key").unwrap();
        assert!(value.is_sensitive());
        assert!(!format!("{value:?}").contains("synthetic-private-key"));
        assert!(sensitive_key("bad\nkey").is_err());
    }
    #[test]
    fn preview_urls_cannot_reach_local_services() {
        for url in [
            "http://localhost/a",
            "https://127.0.0.1/a",
            "https://elevenlabs.io.evil.test/a",
            "https://user:password@storage.googleapis.com/a",
        ] {
            assert!(!safe_preview_url(url));
        }
        assert!(safe_preview_url(
            "https://storage.googleapis.com/eleven-public-prod/preview.mp3"
        ));
    }
    #[tokio::test]
    async fn invalid_inputs_fail_before_network() {
        let p = provider("elevenlabs", "fake".into(), http_client().unwrap()).unwrap();
        assert!(p.synthesize("hello", "../bad").await.is_err());
        assert!(
            p.transcribe(AudioClip {
                bytes: vec![],
                mime: "audio/mp4".into()
            })
            .await
            .is_err()
        );
        assert!(p.voices(&"x".repeat(201), None).await.is_err());
        assert!(provider("missing", "".into(), http_client().unwrap()).is_err());
    }
    #[tokio::test]
    async fn stream_delivers_before_completion_and_never_plays_error_bodies() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for success in [true, false] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let task = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut req = Vec::new();
                while !req.ends_with(b"\r\n\r\n") {
                    req.push(socket.read_u8().await.unwrap());
                }
                assert!(req.starts_with(
                    b"POST /v1/text-to-speech/voice1/stream?output_format=mp3_44100_128 "
                ));
                let size = String::from_utf8_lossy(&req)
                    .to_lowercase()
                    .lines()
                    .find_map(|s| {
                        s.strip_prefix("content-length: ")
                            .map(|n| n.parse::<usize>().unwrap())
                    })
                    .unwrap();
                socket.read_exact(&mut vec![0; size]).await.unwrap();
                let status = if success { "200 OK" } else { "403 Forbidden" };
                socket
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabc"
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                if success {
                    assert_eq!(
                        tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
                            .await
                            .unwrap()
                            .unwrap(),
                        b"abc"
                    );
                }
                socket.write_all(b"def").await.unwrap();
                rx
            });
            let p = ElevenLabs {
                key: sensitive_key("fake").unwrap(),
                client: http_client().unwrap(),
                endpoint: format!("http://{addr}"),
                language: None,
            };
            let result = p
                .speech_chunks(
                    "Hi",
                    "voice1",
                    None,
                    Some(&|part: &[u8]| {
                        tx.send(part.to_vec()).unwrap();
                        Ok(())
                    }),
                )
                .await;
            let mut rx = task.await.unwrap();
            if success {
                assert_eq!(result.unwrap().bytes, b"abcdef");
                assert_eq!(rx.try_recv().unwrap(), b"def");
            } else {
                assert!(result.is_err());
                assert!(rx.try_recv().is_err());
            }
        }
    }
    #[tokio::test]
    async fn sentence_context_is_sent_as_previous_text_and_never_spoken() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for previous in [Some("The first sentence."), None, Some("  ")] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let task = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                let body = loop {
                    let mut chunk = [0; 4096];
                    let n = socket.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                    if let Some(split) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..split]).to_ascii_lowercase();
                        let size: usize = headers
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length:")
                                    .map(|n| n.trim().parse().unwrap())
                            })
                            .unwrap();
                        if bytes.len() >= split + 4 + size {
                            break serde_json::from_slice::<serde_json::Value>(
                                &bytes[split + 4..split + 4 + size],
                            )
                            .unwrap();
                        }
                    }
                };
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nmp3",
                    )
                    .await
                    .unwrap();
                body
            });
            let p = ElevenLabs {
                key: sensitive_key("fake").unwrap(),
                client: http_client().unwrap(),
                endpoint: format!("http://{addr}"),
                language: None,
            };
            let clip = p
                .synthesize_after("The second sentence.", "voice1", previous)
                .await
                .unwrap();
            assert_eq!(clip.bytes, b"mp3");
            let body = task.await.unwrap();
            assert_eq!(
                body["text"], "The second sentence.",
                "only the sentence is spoken"
            );
            match previous.map(str::trim).filter(|p| !p.is_empty()) {
                Some(previous) => assert_eq!(body["previous_text"], previous),
                None => assert!(body.get("previous_text").is_none()),
            }
            assert!(body.get("next_text").is_none());
        }
    }
    #[tokio::test]
    async fn voice_search_decodes_pagination_and_sends_search() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 8192];
            let n = socket.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..n]);
            assert!(request.contains("search=warm"));
            assert!(request.contains("xi-api-key: fake"));
            let json = r#"{"voices":[{"voice_id":"abc","name":"Warm voice","labels":{"accent":"British"}}],"has_more":true,"next_page_token":"next"}"#;
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",json.len()).as_bytes()).await.unwrap();
        });
        let p = ElevenLabs {
            key: sensitive_key("fake").unwrap(),
            client: http_client().unwrap(),
            endpoint: format!("http://{addr}"),
            language: None,
        };
        let page = p.voices("warm", None).await.unwrap();
        assert_eq!(page.voices[0].name, "Warm voice");
        assert_eq!(page.next_cursor.as_deref(), Some("next"));
        task.await.unwrap();
    }
    #[tokio::test]
    async fn transcription_language_and_verbatim_options_reach_the_provider() {
        for language in [None, Some("en")] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                loop {
                    let mut chunk = [0; 4096];
                    let n = socket.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                    assert!(bytes.len() < 65536);
                    if let Some(split) = bytes.windows(4).position(|s| s == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..split]);
                        let size: usize = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|n| n.trim().parse().unwrap())
                            })
                            .unwrap();
                        if bytes.len() >= split + 4 + size {
                            break;
                        }
                    }
                }
                let request = String::from_utf8_lossy(&bytes);
                assert!(request.contains("name=\"tag_audio_events\"\r\n\r\nfalse"));
                assert!(request.contains("name=\"temperature\"\r\n\r\n0"));
                assert_eq!(
                    request.contains("name=\"language_code\""),
                    language.is_some()
                );
                if language.is_some() {
                    assert!(request.contains("name=\"language_code\"\r\n\r\nen"));
                }
                let body = r#"{"text":"I prefer peppermint tea."}"#;
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            });
            let provider = ElevenLabs {
                key: sensitive_key("fake").unwrap(),
                client: http_client().unwrap(),
                endpoint: format!("http://{address}"),
                language: language.map(str::to_owned),
            };
            assert_eq!(
                provider
                    .transcribe(AudioClip {
                        bytes: vec![0; 8],
                        mime: "audio/wav".into()
                    })
                    .await
                    .unwrap(),
                "I prefer peppermint tea."
            );
            server.await.unwrap();
        }
        assert!(
            provider_with_language(
                "elevenlabs",
                "fake".into(),
                http_client().unwrap(),
                Some("en&token=bad")
            )
            .is_err()
        );
    }
}
