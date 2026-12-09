use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::Url;
use tauri::State;
use tauri_plugin_updater::UpdaterBuilder;

use super::Updates;
use std::sync::Arc;

const IDENTIFIER: &str = "com.kabudu.notdot.phonebeta";
const PATH: &str = "/windows/beta/";
const ACCESS_REQUIRED: &str = "Enter your beta access code in Settings, then check again.";

pub(super) fn is_beta(app: &tauri::AppHandle) -> bool {
    app.config().identifier == IDENTIFIER
}

fn parse_origin(raw: &str) -> Result<Url, String> {
    let origin = Url::parse(raw).map_err(|_| "Invalid beta update server address")?;
    if origin.scheme() != "https"
        || origin.host_str().is_none()
        || !origin.username().is_empty()
        || origin.password().is_some()
        || origin.port_or_known_default() != Some(443)
        || origin.query().is_some()
        || origin.fragment().is_some()
        || origin.path() != "/"
    {
        return Err("Invalid beta update server address".into());
    }
    Ok(origin)
}

fn origin() -> Result<Url, String> {
    if !cfg!(all(windows, target_arch = "x86_64")) {
        return Err("This beta update channel is for Windows x64".into());
    }
    parse_origin(
        option_env!("NOTDOT_BETA_UPDATE_ORIGIN")
            .filter(|value| !value.is_empty())
            .ok_or("This installer is not linked to a beta update server")?,
    )
}

fn credential() -> Result<keyring::Entry, String> {
    keyring::Entry::new(IDENTIFIER, "beta-updater")
        .map_err(|_| "Could not open the Windows credential store for beta updates".into())
}

fn valid_code(code: &str) -> bool {
    fn valid_part(value: &str) -> bool {
        !value.is_empty()
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }

    code.len() <= 160
        && code.split_once(':').is_some_and(|(name, secret)| {
            valid_part(name) && secret.len() >= 32 && valid_part(secret)
        })
}

pub(super) async fn configure(builder: UpdaterBuilder) -> Result<UpdaterBuilder, String> {
    let endpoint = origin()?
        .join(&format!("{PATH}latest.json"))
        .map_err(|e| e.to_string())?;
    let code = tauri::async_runtime::spawn_blocking(|| {
        credential()?
            .get_password()
            .map_err(|_| ACCESS_REQUIRED.to_owned())
    })
    .await
    .map_err(|_| ACCESS_REQUIRED.to_owned())??;
    if !valid_code(&code) {
        return Err(ACCESS_REQUIRED.into());
    }
    builder
        .endpoints(vec![endpoint])
        .and_then(|builder| {
            builder.header("Authorization", format!("Basic {}", STANDARD.encode(code)))
        })
        .map(|builder| {
            builder.configure_client(|client| {
                client.redirect(reqwest_updater::redirect::Policy::none())
            })
        })
        .map_err(|_| "Could not configure private beta updates".into())
}

pub(super) fn check_package(url: &Url, version: &str) -> Result<(), String> {
    validate_package(url, version, &origin()?)
}

fn validate_package(url: &Url, version: &str, origin: &Url) -> Result<(), String> {
    let expected =
        |release| format!("{PATH}releases/{release}/notdot_{release}_windows-x86_64-setup.exe");
    let is_beta_version = version
        .split_once("-beta.")
        .is_some_and(|(release, build)| {
            release.split('.').count() == 3
                && release.split('.').all(|part| part.parse::<u64>().is_ok())
                && build.parse::<u64>().is_ok_and(|n| n > 0)
        });
    if !is_beta_version
        || url.origin() != origin.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != expected(version)
    {
        return Err("The update does not match the private Windows beta channel".into());
    }
    Ok(())
}

pub(super) fn supported() -> bool {
    origin().is_ok()
}

#[tauri::command]
pub fn beta_update_available(app: tauri::AppHandle) -> bool {
    is_beta(&app) && supported()
}

#[tauri::command]
pub async fn save_beta_update_code(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    updates: State<'_, Arc<Updates>>,
    code: String,
) -> Result<(), String> {
    if !beta_update_available(app)
        || !window.is_visible().unwrap_or(false)
        || !window.is_focused().unwrap_or(false)
    {
        return Err("Open notdot Settings to manage access to beta updates".into());
    }
    let code = code.trim();
    if !valid_code(code) {
        return Err("That beta access code does not look right".into());
    }
    let _guard = updates
        .operation
        .try_lock()
        .map_err(|_| "Wait for the current update check to finish")?;
    let code = code.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        credential()?
            .set_password(&code)
            .map_err(|_| "Could not save the beta access code".to_owned())
    })
    .await
    .map_err(|_| "Could not save the beta access code".to_owned())??;

    let mut inner = updates.lock_state();
    inner.update = None;
    inner.consent = None;
    inner.status = super::Status::default();
    inner.journal.last_check = 0;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beta_update_cannot_cross_origin_track_or_package() {
        let origin = parse_origin("https://beta.example.test").unwrap();
        let good = "https://beta.example.test/windows/beta/releases/0.9.0-beta.3/notdot_0.9.0-beta.3_windows-x86_64-setup.exe";
        assert!(validate_package(&Url::parse(good).unwrap(), "0.9.0-beta.3", &origin).is_ok());
        for url in [
            good.replace("beta.example.test", "stable.example.test"),
            good.replace("/beta/", "/stable/"),
            good.replace("x86_64", "aarch64"),
            format!("{good}?access=secret"),
        ] {
            assert!(validate_package(&Url::parse(&url).unwrap(), "0.9.0-beta.3", &origin).is_err());
        }
        assert!(validate_package(&Url::parse(good).unwrap(), "0.9.0", &origin).is_err());
    }

    #[test]
    fn malformed_server_urls_and_access_codes_are_refused() {
        for raw in [
            "http://beta.example.test",
            "https://beta.example.test/private",
            "https://user@beta.example.test",
            "https://beta.example.test:3000",
        ] {
            assert!(parse_origin(raw).is_err());
        }
        assert!(valid_code("tester-1:ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef"));
        assert!(!valid_code("tester-1:short"));
        assert!(!valid_code("tester-1:ABCDE\r\nABCDEFGHIJKLMNOPQRSTUVWXYZ"));
    }
}
