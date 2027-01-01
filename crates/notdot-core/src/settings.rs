use serde::{Deserialize, Serialize};
use std::path::Path;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Startup {
    #[default]
    Manual,
    Login,
    WithCodex,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub name: String,
    pub model: String,
    pub effort: String,
    pub hue: u16,
    pub voice_id: String,
    pub voice_provider: String,
    pub speech_language: String,
    pub stt_provider: String,
    /// Try Codex for ordinary owner speech. Never changes the fallback service.
    pub codex_voice: bool,
    pub voice_name: String,
    pub memory_enabled: bool,
    pub conversation_history: bool,
    pub history_days: u16,
    pub session_control: crate::session_control::Mode,
    pub task_notifications: bool,
    pub initiative: crate::initiative::Policy,
    pub onboarding_complete: bool,
    pub thread_id: Option<String>,
    pub startup: Startup,
    pub open_desktop: bool,
    pub automatic_updates: bool,
    pub followup_enabled: bool,
    pub followup_seconds: u32,
    pub wake_enabled: bool,
    pub wake_name_only: bool,
    /// Detect speech during replies using webview echo cancellation.
    /// Independent of wake listening; uses the selected recognition backend.
    pub interrupt_enabled: bool,
    pub microphone_muted: bool,
    /// Codex live web search for the owner's own companion. Off by default.
    /// Members, shared rosters and trusted-voice mode keep web search off.
    pub live_web_search: bool,
    /// Owner preferences for Codex Browser Use and Computer Use: on by default
    /// (the owner's product choice), including for settings saved before they
    /// existed; an explicit off choice is kept. A preference is not readiness:
    /// notdot's own tools reach Codex only when `notdot_host::readiness`
    /// reports the capability ready (see `bridge::ThreadOptions`).
    pub browser_use: bool,
    pub computer_use: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            name: "notdot".into(),
            model: crate::models::Selection::default().model,
            effort: crate::models::Selection::default().effort,
            hue: 192,
            voice_id: String::new(),
            voice_provider: "elevenlabs".into(),
            speech_language: "en".into(),
            stt_provider: "voice".into(),
            codex_voice: false,
            voice_name: String::new(),
            memory_enabled: false,
            conversation_history: false,
            history_days: 0,
            session_control: crate::session_control::Mode::ReadOnly,
            task_notifications: false,
            initiative: crate::initiative::Policy::default(),
            onboarding_complete: false,
            thread_id: None,
            startup: Startup::Manual,
            open_desktop: false,
            automatic_updates: true,
            followup_enabled: false,
            followup_seconds: 8,
            wake_enabled: false,
            wake_name_only: false,
            interrupt_enabled: false,
            microphone_muted: false,
            live_web_search: false,
            browser_use: true,
            computer_use: true,
        }
    }
}
impl Settings {
    /// Runtime prompts and the chat-tool helper capture these values at connect time.
    pub fn requires_reconnect(&self, previous: &Self) -> bool {
        self.name != previous.name
            || self.selection() != previous.selection()
            || self.session_control != previous.session_control
            || self.live_web_search != previous.live_web_search
            || self.browser_use != previous.browser_use
            || self.computer_use != previous.computer_use
    }

    pub fn transcription_id(&self) -> &str {
        if self.stt_provider == "voice" {
            &self.voice_provider
        } else {
            &self.stt_provider
        }
    }
    pub fn selection(&self) -> crate::models::Selection {
        crate::models::Selection {
            model: self.model.clone(),
            effort: self.effort.clone(),
        }
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(bytes) => {
                // Windows editors and PowerShell often save UTF-8 with a byte-order mark.
                let json = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
                let mut settings: Self =
                    serde_json::from_slice(json).map_err(|e| format!("Read settings: {e}"))?;
                settings.validate_history()?;
                if settings.voice_id.is_empty() {
                    settings.voice_name.clear();
                }
                Ok(settings)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("Read settings: {e}")),
        }
    }
    pub fn validate_history(&self) -> Result<(), String> {
        match self.history_days {
            0 | 7 | 30 | 90 => Ok(()),
            _ => Err("Choose a valid conversation history period.".into()),
        }
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate_history()?;
        if !(3..=20).contains(&self.followup_seconds) {
            return Err("Choose a follow-up window between 3 and 20 seconds".into());
        }
        if !matches!(self.stt_provider.as_str(), "voice" | "deepgram")
            || (self.stt_provider == "deepgram" && self.speech_language != "en")
            || !matches!(self.speech_language.as_str(), "en" | "auto")
            || self.model.is_empty()
            || self.model.len() > 200
            || self.effort.is_empty()
            || self.effort.len() > 32
            || !self.initiative.valid()
            || self.name.chars().any(char::is_control)
            || self.name.trim().is_empty()
            || self.name.len() > 80
            || self.hue > 360
            || self.voice_id.len() > 128
            || self.voice_provider.len() > 64
            || self.voice_name.len() > 512
        {
            return Err("Invalid name, hue or voice".into());
        }
        let dir = path.parent().ok_or("Settings directory missing")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let temp = path.with_extension("tmp");
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        use std::io::Write;
        let mut file = std::fs::File::create(&temp).map_err(|e| e.to_string())?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| e.to_string())?;
        std::fs::rename(temp, path).map_err(|e| e.to_string())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runtime_settings_refresh_in_both_permission_directions() {
        use crate::session_control::Mode;
        let original = Settings::default();
        for mode in [Mode::Confirm, Mode::WhenAsked] {
            let mut changed = original.clone();
            changed.session_control = mode;
            assert!(changed.requires_reconnect(&original));
            assert!(original.requires_reconnect(&changed));
        }
        let mut cosmetic = original.clone();
        cosmetic.hue = 42;
        assert!(!cosmetic.requires_reconnect(&original));
        cosmetic.name = "Luna".into();
        assert!(cosmetic.requires_reconnect(&original));
        let mut search = original.clone();
        search.live_web_search = true;
        assert!(
            search.requires_reconnect(&original),
            "thread config changes"
        );
    }
    #[test]
    fn live_web_search_is_off_by_default_and_for_older_settings() {
        assert!(!Settings::default().live_web_search);
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("settings.json");
        std::fs::write(&path, br#"{"name":"Ava"}"#).unwrap();
        assert!(!Settings::load(&path).unwrap().live_web_search);
    }

    #[test]
    fn settings_saved_with_a_utf8_byte_order_mark_still_load() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("settings.json");
        std::fs::write(
            &path,
            b"\xEF\xBB\xBF{\"name\":\"Juniper\",\"wake_enabled\":true}",
        )
        .unwrap();
        let loaded = Settings::load(&path).unwrap();
        assert_eq!(loaded.name, "Juniper");
        assert!(loaded.wake_enabled);
        // Only a leading mark is accepted; other damage is still reported.
        std::fs::write(&path, b"{\"name\":\"Juniper\"\xEF\xBB\xBF}").unwrap();
        assert!(Settings::load(&path).is_err());
    }
    #[test]
    fn session_control_defaults_to_read_only_and_all_modes_persist() {
        use crate::session_control::Mode;
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(
            Settings::load(&path).unwrap().session_control,
            Mode::ReadOnly
        );
        for mode in [Mode::ReadOnly, Mode::Confirm, Mode::WhenAsked] {
            let s = Settings {
                session_control: mode,
                ..Settings::default()
            };
            s.save(&path).unwrap();
            assert_eq!(Settings::load(&path).unwrap().session_control, mode);
        }
        std::fs::write(&path, r#"{"session_control":"allow_everything"}"#).unwrap();
        assert!(Settings::load(&path).is_err());
    }
    #[test]
    fn settings_survive_restart_and_reject_invalid() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        let mut s = Settings {
            name: "Aster".into(),
            ..Settings::default()
        };
        assert!(!s.task_notifications);
        s.task_notifications = true;
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p).unwrap().name, "Aster");
        assert!(Settings::load(&p).unwrap().task_notifications);
        s.startup = Startup::WithCodex;
        s.open_desktop = true;
        s.automatic_updates = false;
        s.save(&p).unwrap();
        let restored = Settings::load(&p).unwrap();
        assert_eq!(restored.startup, Startup::WithCodex);
        assert!(restored.open_desktop);
        assert!(!restored.automatic_updates);
        for mode in [Startup::Login, Startup::Manual] {
            s.startup = mode;
            s.save(&p).unwrap();
            assert_eq!(Settings::load(&p).unwrap().startup, mode);
        }
        let legacy: Settings = serde_json::from_str(r#"{"name":"Legacy"}"#).unwrap();
        assert_eq!(legacy.startup, Startup::Manual);
        assert_eq!(legacy.stt_provider, "voice");
        assert!(!legacy.codex_voice);
        assert_eq!(legacy.transcription_id(), legacy.voice_provider);
        assert_eq!(legacy.selection(), crate::models::Selection::default());
        s.model = "runtime-model".into();
        s.effort = "high".into();
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p).unwrap().selection(), s.selection());
        assert_eq!(
            legacy.initiative.behaviour,
            crate::initiative::Behaviour::Reactive
        );
        assert!(legacy.initiative.valid());
        assert!(legacy.automatic_updates);
        assert!(!legacy.followup_enabled);
        assert_eq!(legacy.followup_seconds, 8);
        s.followup_enabled = true;
        s.followup_seconds = 12;
        s.save(&p).unwrap();
        let restored = Settings::load(&p).unwrap();
        assert!(restored.followup_enabled);
        assert_eq!(restored.followup_seconds, 12);
        for invalid in [0, 2, 21, u32::MAX] {
            s.followup_seconds = invalid;
            assert!(s.save(&p).is_err());
            assert_eq!(Settings::load(&p).unwrap().followup_seconds, 12);
        }
        s.followup_seconds = 8;
        assert!(!legacy.wake_enabled);
        assert!(!legacy.wake_name_only);
        assert!(!legacy.microphone_muted);
        s.wake_enabled = true;
        s.wake_name_only = true;
        s.microphone_muted = true;
        s.save(&p).unwrap();
        let restored = Settings::load(&p).unwrap();
        assert!(restored.wake_enabled && restored.wake_name_only && restored.microphone_muted);

        s.codex_voice = true;
        s.stt_provider = "deepgram".into();
        s.speech_language = "en".into();
        s.save(&p).unwrap();
        assert!(Settings::load(&p).unwrap().codex_voice);
        assert_eq!(Settings::load(&p).unwrap().transcription_id(), "deepgram");
        s.speech_language = "auto".into();
        assert!(s.save(&p).is_err());
        assert_eq!(Settings::load(&p).unwrap().speech_language, "en");
        s.stt_provider = "voice".into();
        s.speech_language = "en".into();
        s.hue = 500;
        assert!(s.save(&p).is_err());
        assert_eq!(Settings::load(&p).unwrap().hue, 192);
    }
}

#[cfg(test)]
mod control_settings_tests {
    use super::*;
    #[test]
    fn control_preferences_default_on_and_saved_choices_survive() {
        let legacy: Settings = serde_json::from_str(r#"{"name":"Ava"}"#).unwrap();
        assert!(legacy.browser_use && legacy.computer_use);
        assert!(Settings::default().browser_use && Settings::default().computer_use);
        let off: Settings =
            serde_json::from_str(r#"{"browser_use":false,"computer_use":true}"#).unwrap();
        let restored: Settings =
            serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!restored.browser_use && restored.computer_use);
        let mut browser = legacy.clone();
        browser.browser_use = false;
        assert!(browser.requires_reconnect(&legacy));
        let mut computer = legacy.clone();
        computer.computer_use = false;
        assert!(computer.requires_reconnect(&legacy));
    }
}
