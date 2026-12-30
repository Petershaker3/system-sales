//! Commands that act on the running application itself.
//!
//! Two commands, one reason each:
//!
//! * `restart_app` — a restore replaces `shop.db` on disk while the pool that
//!   read it is closed for good (`commands::backup::restore_backup`). The
//!   restored database is opened by the *next* process, so the operator has to
//!   restart — and the panel that ran the restore offers that as one button
//!   instead of asking them to hunt for the window's close box.
//! * `open_external_url` — a WhatsApp chat does not live inside the till. The
//!   receipt is sent by opening the shop's own WhatsApp, which is a browser
//!   (`wa.me`) or the WhatsApp Desktop app, never a page inside this window.
//!   `window.open` from a Tauri webview does not reach the operating system's
//!   browser by itself, so the click that used to do nothing now has a door.

use serde::Serialize;
use tauri::State;

use crate::domain::identity::Permission;
use crate::services::identity::session as identity_session;
use crate::services::identity::IdentityContext;

/// Why a URL was not opened. Codes, not sentences: the screen writes the Arabic
/// (`src/api/errors.ts`, `describeError`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenUrlError {
    pub code: &'static str,
}

/// The hosts a chat link may point at.
///
/// This is the whole security surface of the command: without it, a `String`
/// from the WebView would be handed to the operating system's shell, and
/// `shell:...` or a `file:` path would be a way out of the app. A chat link is
/// `https` on one of three WhatsApp hosts and nothing else.
const CHAT_HOSTS: [&str; 3] = ["wa.me", "api.whatsapp.com", "web.whatsapp.com"];

/// Is this a WhatsApp chat link, and only that?
///
/// Pure on purpose: it is the one rule standing between a WebView string and the
/// operating system, so it is proven by unit tests instead of by reading it.
pub fn is_chat_link(url: &str) -> bool {
    // A URL that is longer than a receipt message is not one this app built.
    if url.len() > 4096 {
        return false;
    }
    // A space or a control character is how a second command hides inside a
    // shell argument; both are refused before the string is looked at further.
    // So are the shell metacharacters: `https://wa.me/1?x=1&calc.exe` has no
    // space, yet `cmd` would read the `&` as a command separator (security
    // review §4). The Windows path below no longer goes through `cmd` at
    // all, and this refusal is the second wall, not the only one.
    if url
        .chars()
        .any(|c| c.is_control() || c == ' ' || matches!(c, '&' | '|' | '^' | '<' | '>' | '"' | '\'' | '`' | '$' | ';' | '\\' | '(' | ')' | '{' | '}'))
    {
        return false;
    }
    // `%` only as percent-encoding (`%D8%A3…`), which is how every Arabic
    // receipt message arrives. A bare `%NAME%` is `cmd` variable expansion
    // and is refused; refusing `%` outright would break every receipt.
    let bytes = url.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'%'
            && !(index + 2 < bytes.len()
                && bytes[index + 1].is_ascii_hexdigit()
                && bytes[index + 2].is_ascii_hexdigit())
        {
            return false;
        }
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    // No userinfo, and a port only if it is a real port: `wa.me@evil.com`
    // and `wa.me:calc` are not chat links however they read.
    if authority.contains('@') {
        return false;
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if let Some(port) = port {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    CHAT_HOSTS.contains(&host.to_ascii_lowercase().as_str())
}

/// Open a WhatsApp chat in the machine's own browser (`ADR-022` §2.3).
///
/// A selling session is required: this command hands a string to the
/// operating system, so it is not a door for a locked screen or a stray
/// WebView script. The open till resolves as a selling session, so receipts
/// keep working before the owner claims an account.
#[tauri::command]
pub async fn open_external_url(
    ctx: State<'_, IdentityContext>,
    url: String,
) -> Result<(), OpenUrlError> {
    let session = identity_session::resolve(&ctx.pool, ctx.tokens.as_ref())
        .await
        .map_err(|error| OpenUrlError { code: error.code() })?;
    session
        .authorize(Permission::Sell)
        .map_err(|error| OpenUrlError { code: error.code() })?;
    if !is_chat_link(&url) {
        return Err(OpenUrlError {
            code: "EXTERNAL_URL_NOT_ALLOWED",
        });
    }
    open_in_system_browser(&url).map_err(|_| OpenUrlError {
        code: "EXTERNAL_OPEN_FAILED",
    })
}

/// Hand the URL to the OS. Spawned, not waited on: the browser outlives the click.
fn open_in_system_browser(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // No `cmd`: `cmd /C start` parses the URL as shell text, and an
        // unquoted `&` in it is a second command. `rundll32`'s
        // FileProtocolHandler receives the URL as one argument and asks the
        // shell association to open it — no shell ever tokenises it.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(url).spawn().map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map(|_| ())
    }
    // Android: hand the link to the OS as a VIEW intent, so WhatsApp (or the
    // browser) opens on the chat. No shell plugin is bundled, so this goes
    // through the system `am` tool with the URL as one argument — it was
    // already proven a wa.me link above, and no shell ever parses it. When
    // `am` is unreachable from the app sandbox the error reaches the screen,
    // which says so in Arabic and copies the message for manual pasting
    // instead of pretending the chat opened.
    #[cfg(target_os = "android")]
    {
        let status = std::process::Command::new("/system/bin/am")
            .args(["start", "-a", "android.intent.action.VIEW", "-d", url])
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "android VIEW intent was refused",
            ))
        }
    }
}

/// Restart the application (the current process exits and a new one starts).
///
/// Deliberately takes no session and checks no permission. After a restore the
/// pool is closed, so any command that resolved a session would answer
/// `LOCAL_STORAGE_UNAVAILABLE` — the very failure this button exists to end.
/// Restarting changes no data: `shop.db` on disk is already whatever the last
/// committed operation made it, and a restart is the only way back to it.
#[tauri::command]
pub fn restart_app(app: tauri::AppHandle) {
    // `AppHandle::restart` never returns: it hands the process to a new instance.
    app.restart();
}
