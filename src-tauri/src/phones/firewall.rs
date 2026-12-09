//! The local owner may grant the desktop listener access on private LANs.
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{os::windows::ffi::OsStrExt, path::PathBuf, process::Stdio, time::Duration};

static PROMPT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn encode(units: impl IntoIterator<Item = u16>) -> String {
    STANDARD.encode(
        units
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    )
}

pub(super) async fn allow_private_network() -> Result<(), String> {
    let _prompt = PROMPT
        .try_lock()
        .map_err(|_| "A Windows permission request is already open.")?;
    let application =
        std::env::current_exe().map_err(|_| "Couldn't find this installation of notdot.")?;
    let powershell = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("Couldn't find the Windows permission tool.")?
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");

    // Only base64 is interpolated. The path is data, even if it contains
    // spaces, quotes or PowerShell metacharacters.
    let path = encode(application.as_os_str().encode_wide());
    let edit = format!(
        "$application = [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('{path}'))\n{}",
        include_str!("private_network.ps1")
    );
    let edit = encode(edit.encode_utf16());
    let launch = format!(
        r#"
        $ErrorActionPreference = 'Stop'
        try {{
            $child = Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile -NonInteractive -EncodedCommand {edit}'
            exit $child.ExitCode
        }} catch {{
            if ($_.Exception.NativeErrorCode -eq 1223 -or $_.Exception.InnerException.NativeErrorCode -eq 1223) {{ exit 2 }}
            exit 1
        }}
        "#
    );
    let mut command = tokio::process::Command::new(powershell);
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &encode(launch.encode_utf16()),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .creation_flags(CREATE_NO_WINDOW);
    let result = tokio::time::timeout(Duration::from_secs(150), command.status())
        .await
        .map_err(
            |_| "Windows didn't finish the permission request. Check for a prompt and try again.",
        )?
        .map_err(|_| "Couldn't open the Windows permission request.")?;
    match result.code() {
        Some(0) => Ok(()),
        Some(2) => Err("Windows permission was cancelled. Choose Allow on private networks to try again.".into()),
        _ => Err("Windows couldn't grant private-network permission. Try again or ask your Windows administrator.".into()),
    }
}
