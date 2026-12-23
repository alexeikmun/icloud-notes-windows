//! iCloud Notes desktop wrapper for Windows.

mod cookies;
#[cfg(windows)]
mod cookies_webview2;
#[cfg(windows)]
mod session_refresh;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;
use url::Url;

const APP_NAME: &str = "iCloud Notes";
const APP_URL: &str = "https://www.icloud.com/notes";
const MAIN_WINDOW_LABEL: &str = "main";
const REFRESH_SESSION_ARG: &str = "--refresh-session";

static HOME_REDIRECTED: AtomicBool = AtomicBool::new(false);
static REFRESH_ONLY: AtomicBool = AtomicBool::new(false);

const SAFARI_UA: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

/// Safari UA makes iCloud request Apple fonts. Remap to Segoe UI on Windows WebView2.
const FONT_FIX_SCRIPT: &str = r#"
(function () {
  var css = [
    '@font-face{font-family:"-apple-system";src:local("Segoe UI"),local("Arial");}',
    '@font-face{font-family:"BlinkMacSystemFont";src:local("Segoe UI"),local("Arial");}',
    '@font-face{font-family:"SF Pro Text";src:local("Segoe UI"),local("Arial");}',
    '@font-face{font-family:"SF Pro Display";src:local("Segoe UI"),local("Arial");}',
    '@font-face{font-family:"SF Pro";src:local("Segoe UI"),local("Arial");}',
    '@font-face{font-family:"SFNS Text";src:local("Segoe UI"),local("Arial");}',
    '@font-face{font-family:"SFNSDisplay";src:local("Segoe UI"),local("Arial");}',
    '@font-face{font-family:".SF NS Text";src:local("Segoe UI"),local("Arial");}',
    '@font-face{font-family:".SF NS Display";src:local("Segoe UI"),local("Arial");}',
    '@font-face{font-family:"Helvetica Neue";src:local("Segoe UI"),local("Arial");}',
    '@font-face{font-family:"Apple Color Emoji";src:local("Segoe UI Emoji"),local("Segoe UI Symbol");}',
    'html,body,p,span,div,li,td,th,input,textarea,[contenteditable],.ck-content,.ProseMirror{',
    'font-family:"Segoe UI","Helvetica Neue",Arial,sans-serif !important;',
    '}'
  ].join('');
  function inject() {
    var s = document.getElementById('icloud-win-font-fix');
    if (!s) {
      s = document.createElement('style');
      s.id = 'icloud-win-font-fix';
      (document.head || document.documentElement).appendChild(s);
    }
    s.textContent = css;
  }
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', inject, {once: true});
  } else inject();
})();
"#;

/// Select Apple's longer sign-in option once if offered. Leave 2FA and trust to the user.
const KEEP_SIGNED_IN_SCRIPT: &str = r#"
(function () {
  var h = (location.hostname || '').toLowerCase();
  if (location.protocol !== 'https:' || !['idmsa.apple.com', 'appleid.apple.com', 'signin.apple.com'].includes(h)) return;

  var LABEL_RE = /keep[\s_-]*me[\s_-]*signed[\s_-]*in|stay[\s_-]*signed[\s_-]*in|remember[\s_-]*me|mantener.*sesi[oó]n|rester connect[eé]/i;

  function labelTextFor(el, root) {
    var parts = [el.getAttribute('aria-label') || '', el.name || '', el.id || ''];
    for (const id of (el.getAttribute('aria-labelledby') || '').split(/\s+/)) {
      if (id) parts.push(root.getElementById(id)?.textContent || '');
    }
    if (el.id && root.querySelector) {
      try {
        var lbl = root.querySelector('label[for="' + CSS.escape(el.id) + '"]');
        if (lbl) parts.push(lbl.textContent || '');
      } catch (_) {}
    }
    var parentLabel = el.closest ? el.closest('label') : null;
    if (parentLabel) parts.push(parentLabel.textContent || '');
    return parts.join(' ');
  }

  const options = {
    childList: true, subtree: true, attributes: true,
    attributeFilter: ['disabled', 'aria-disabled', 'aria-label', 'aria-labelledby']
  };
  function scan(root) {
    if (!root || !root.querySelectorAll) return;
    var boxes = root.querySelectorAll('input[type="checkbox"], [role="checkbox"][aria-checked]');
    for (var i = 0; i < boxes.length; i++) {
      var cb = boxes[i];
      if (cb.disabled || cb.getAttribute('aria-disabled') === 'true' || cb.dataset.icloudAutoRemember) continue;
      if (cb.querySelector('input[type="checkbox"]')) continue;
      if (cb.id === 'remember-me' || LABEL_RE.test(labelTextFor(cb, root))) {
        cb.dataset.icloudAutoRemember = '1';
        if (!cb.checked && cb.getAttribute('aria-checked') !== 'true') cb.click();
      }
    }
    var all = root.querySelectorAll('*');
    for (var j = 0; j < all.length; j++) {
      const shadow = all[j].shadowRoot;
      if (shadow) {
        window.__icloudKeepSignedInObserver.observe(shadow, options);
        scan(shadow);
      }
    }
  }

  if (!window.__icloudKeepSignedInObserver) {
    var scheduled = false;
    window.__icloudKeepSignedInObserver = new MutationObserver(function () {
      if (scheduled) return;
      scheduled = true;
      requestAnimationFrame(function () {
        scheduled = false;
        scan(document);
      });
    });
    var target = document.documentElement || document;
    window.__icloudKeepSignedInObserver.observe(target, options);
    scan(document);
  }
})();
"#;

// Validation is best effort. Only Apple can issue fresh cookies.
const SESSION_KEEPALIVE_PING_SCRIPT: &str = r#"
(function () {
  if (window !== window.top || location.origin !== 'https://www.icloud.com') return;
  window.__icloudValidation = 0;
  if (!navigator.onLine) { window.__icloudValidation = -1; return; }
  const endpoint = 'https://setup.icloud.com/setup/ws/1/validate';
  const entry = performance.getEntriesByType('resource').reverse().find(
    e => e.name === endpoint || e.name.startsWith(endpoint + '?')
  );
  // Keep iCloud's client/build parameters but never replay an earlier request ID.
  const url = new URL(entry ? entry.name : endpoint);
  url.searchParams.set('requestId', crypto.randomUUID());
  fetch(url.href, {
    method: 'POST', credentials: 'include', redirect: 'error',
    signal: AbortSignal.timeout(15000)
  }).then(async response => {
    if (!response.ok) {
      window.__icloudValidation = response.status >= 500 || response.status === 408 ? -1 : -2;
      return;
    }
    // A successful HTTP response can still be a signed-out page. Only
    // expose a status code to Rust, never the account response.
    const data = await response.json();
    window.__icloudValidation = !(data?.dsInfo && data?.webservices) ? -2 : data.isExtendedLogin ? 2 : 1;
  }).catch(() => { window.__icloudValidation = -1; });
})();
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppleSession {
    SignedOut,
    /// Signed in without "Keep me signed in". Apple ends these within hours.
    Short,
    Extended,
}

/// WebView2's eval callback doesn't await promises. Wait for just the result
/// code on a worker thread so even a hidden refresh can finish before exit.
fn validate_session(window: &WebviewWindow) -> Result<AppleSession, String> {
    window
        .eval(SESSION_KEEPALIVE_PING_SCRIPT)
        .map_err(|e| e.to_string())?;
    for _ in 0..32 {
        std::thread::sleep(Duration::from_millis(500));
        let (tx, rx) = std::sync::mpsc::channel();
        window
            .eval_with_callback("window.__icloudValidation", move |status| {
                let _ = tx.send(status);
            })
            .map_err(|e| e.to_string())?;
        match rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|e| e.to_string())?
            .as_str()
        {
            "0" => continue,
            "1" => return Ok(AppleSession::Short),
            "2" => return Ok(AppleSession::Extended),
            "-2" => return Ok(AppleSession::SignedOut),
            _ => return Err("validation unavailable".into()),
        }
    }
    Err("validation timed out".into())
}

#[cfg(windows)]
const WINDOW_CHROME_SCRIPT: &str = r#"
(function () {
  if (window !== window.top) return;
  if (window.__icloudWinChrome) return;
  window.__icloudWinChrome = true;

  var STYLE_ID = 'icloud-win-chrome-style';
  var ROOT_ID = 'icloud-win-chrome';
  var css = [
    // Keep Apple's managed nodes attached during sign-in and app mounting.
    '.cloudos-toolbar-view,header.cloudos-toolbar{display:none!important;}',
    'html{--icloud-win-chrome-h:28px;height:100%!important;overflow:hidden!important;}',
    'body{',
    'height:100%!important;max-height:100%!important;margin:0!important;',
    'padding-top:var(--icloud-win-chrome-h)!important;box-sizing:border-box!important;',
    'overflow:hidden!important;',
    '}',
    '#' + ROOT_ID + '{',
    'position:fixed;top:0;left:0;right:0;height:var(--icloud-win-chrome-h);z-index:2147483646;',
    'display:flex;align-items:stretch;justify-content:flex-end;',
    'box-sizing:border-box;pointer-events:none;',
    'background:#121212;color:#b3b3b3;',
    'border-bottom:1px solid rgba(255,255,255,0.08);',
    'font-family:"Segoe UI",system-ui,sans-serif;',
    '}',
    '#' + ROOT_ID + ' .icloud-win-chrome-drag{',
    'flex:1 1 auto;min-width:0;pointer-events:auto;',
    '-webkit-app-region:drag;app-region:drag;',
    '}',
    '#' + ROOT_ID + ' .icloud-win-chrome-controls{',
    'display:flex;align-items:stretch;flex:0 0 auto;height:100%;',
    'pointer-events:auto;-webkit-app-region:no-drag;app-region:no-drag;',
    '}',
    '@media (prefers-color-scheme: light){',
    '#' + ROOT_ID + '{background:#f5f5f7;color:#6e6e73;',
    'border-bottom-color:rgba(0,0,0,0.08);}',
    '}',
    '#' + ROOT_ID + ' .icloud-win-chrome-btn{',
    'width:46px;border:0;background:transparent;color:inherit;cursor:default;',
    'display:inline-flex;align-items:center;justify-content:center;padding:0;',
    '-webkit-app-region:no-drag;app-region:no-drag;',
    '}',
    '#' + ROOT_ID + ' .icloud-win-chrome-btn:hover{',
    'background:rgba(255,255,255,0.08);color:#fff;',
    '}',
    '@media (prefers-color-scheme: light){',
    '#' + ROOT_ID + ' .icloud-win-chrome-btn:hover{',
    'background:rgba(0,0,0,0.06);color:#1d1d1f;}',
    '}',
    '#' + ROOT_ID + ' .icloud-win-chrome-btn--close:hover{',
    'background:#e5484d;color:#fff;',
    '}',
    '#' + ROOT_ID + ' svg{display:block;pointer-events:none;width:10px;height:10px;}'
  ].join('');

  function ensureStyle() {
    var s = document.getElementById(STYLE_ID);
    if (!s) {
      s = document.createElement('style');
      s.id = STYLE_ID;
      (document.head || document.documentElement).appendChild(s);
    }
    if (s.textContent !== css) s.textContent = css;
  }

  var CHROME_PATH = '/__icloud_win_chrome__/';
  var lastActionAt = 0;
  function action(name) {
    var now = Date.now();
    if (now - lastActionAt < 250) return;
    lastActionAt = now;
    try {
      var u = new URL(window.location.href);
      u.pathname = CHROME_PATH + name;
      u.search = '';
      u.hash = '';
      window.location.assign(u.href);
    } catch (_) {}
  }

  function ensureChrome() {
    ensureStyle();
    var root = document.getElementById(ROOT_ID);
    if (root) return;
    root = document.createElement('div');
    root.id = ROOT_ID;
    root.setAttribute('role', 'banner');
    root.setAttribute('aria-label', 'Window');
    root.innerHTML = [
      '<div class="icloud-win-chrome-drag" aria-hidden="true"></div>',
      '<div class="icloud-win-chrome-controls">',
      '<button type="button" class="icloud-win-chrome-btn" data-action="minimize" title="Minimize" aria-label="Minimize">',
      '<svg viewBox="0 0 10 10"><path fill="currentColor" d="M1 5h8v1H1z"/></svg></button>',
      '<button type="button" class="icloud-win-chrome-btn" data-action="maximize" title="Maximize" aria-label="Maximize">',
      '<svg viewBox="0 0 10 10"><path fill="currentColor" d="M1.5 1.5h7v7h-7zm1 1v5h5v-5z"/></svg></button>',
      '<button type="button" class="icloud-win-chrome-btn icloud-win-chrome-btn--close" data-action="close" title="Close" aria-label="Close">',
      '<svg viewBox="0 0 10 10"><path fill="currentColor" d="M1.2 2.1 2.1 1.2 5 4.1 7.9 1.2 8.8 2.1 5.9 5l2.9 2.9-.9.9L5 5.9 2.1 8.8l-.9-.9L4.1 5z"/></svg></button>',
      '</div>'
    ].join('');
    function onControl(e) {
      if (e.button != null && e.button !== 0) return;
      var btn = e.target && e.target.closest ? e.target.closest('[data-action]') : null;
      if (!btn || !root.contains(btn)) return;
      e.preventDefault();
      e.stopPropagation();
      action(btn.getAttribute('data-action'));
    }
    root.addEventListener('pointerdown', onControl, true);
    root.addEventListener('click', onControl, true);
    (document.body || document.documentElement).appendChild(root);
  }

  function boot() {
    ensureChrome();
    if (!window.__icloudWinChromeObserver) {
      var scheduled = false;
      window.__icloudWinChromeObserver = new MutationObserver(function () {
        if (scheduled) return;
        scheduled = true;
        requestAnimationFrame(function () {
          scheduled = false;
          ensureChrome();
        });
      });
      window.__icloudWinChromeObserver.observe(document.documentElement, {
        childList: true,
        subtree: true
      });
    }
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot);
  } else {
    boot();
  }
})();
"#;

const CHROME_PATH_MARKER: &str = "/__icloud_win_chrome__/";

fn chrome_action_name(name: &str) -> Option<&str> {
    match name {
        "minimize" | "maximize" | "close" => Some(name),
        _ => None,
    }
}

fn chrome_action(url: &Url) -> Option<&str> {
    if let Some(idx) = url.path().find(CHROME_PATH_MARKER) {
        let rest = &url.path()[idx + CHROME_PATH_MARKER.len()..];
        let action = rest.split('/').next().unwrap_or("").trim_matches('/');
        return chrome_action_name(action);
    }
    None
}

fn handle_chrome_action(app: &AppHandle, action: &str) {
    if action == "close" {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(window) = handle.get_webview_window(MAIN_WINDOW_LABEL) {
                let _ = window.close();
            }
        });
        return;
    }
    let handle = app.clone();
    let action = action.to_string();
    let _ = app.run_on_main_thread(move || {
        let Some(window) = handle.get_webview_window(MAIN_WINDOW_LABEL) else {
            return;
        };
        match action.as_str() {
            "minimize" => {
                let _ = window.minimize();
            }
            "maximize" => {
                let maximized = window.is_maximized().unwrap_or(false);
                if maximized {
                    let _ = window.unmaximize();
                } else {
                    let _ = window.maximize();
                }
            }
            _ => {}
        }
    });
}

fn unique_download_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let parent = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("download");
    let ext = path.extension().and_then(|s| s.to_str());
    for i in 1..10_000 {
        let name = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    path
}

fn downloads_destination(app: &AppHandle, suggested: &Path, url: &Url) -> PathBuf {
    let dir = app.path().download_dir().unwrap_or_else(|_| {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Downloads")
    });
    let _ = std::fs::create_dir_all(&dir);

    let name = suggested
        .file_name()
        .map(|n| n.to_os_string())
        .filter(|n| !n.is_empty())
        .or_else(|| {
            url.path_segments()
                .and_then(|mut parts| parts.next_back())
                .filter(|s| !s.is_empty() && *s != "/")
                .map(OsString::from)
        })
        .unwrap_or_else(|| OsString::from("download"));

    unique_download_path(dir.join(name))
}

fn notify_download(app: &AppHandle, app_name: &str, path: Option<&Path>, success: bool) {
    let file_name = path
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let (title, body) = if success {
        (
            format!("{app_name} download complete"),
            format!("{file_name} saved to Downloads"),
        )
    } else {
        (
            format!("{app_name} download failed"),
            format!("Could not download {file_name}"),
        )
    };
    let _ = app.notification().builder().title(title).body(body).show();
}

fn is_icloud_home(url: &Url) -> bool {
    url.scheme() == "https"
        && matches!(url.host_str(), Some("www.icloud.com" | "icloud.com"))
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
}

const RESTORE_RETRY_DELAYS_MS: [u64; 8] = [50, 100, 200, 400, 800, 1600, 3200, 5000];

fn is_apple_family_url(url: &Url) -> bool {
    url.host_str()
        .map(cookies::is_apple_family_domain)
        .unwrap_or(false)
}

fn is_apple_sign_in_url(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("idmsa.apple.com") | Some("appleid.apple.com") | Some("signin.apple.com")
    )
}

fn restore_session_then_navigate(
    app: AppHandle,
    window: WebviewWindow,
    url: Url,
    refresh_loaded: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        for delay_ms in RESTORE_RETRY_DELAYS_MS {
            std::thread::sleep(Duration::from_millis(delay_ms));
            match cookies::load_persisted_cookies(&app, &window) {
                Ok(()) => break,
                Err(e) => eprintln!("[cookies] restore retry: {e}"),
            }
        }

        if REFRESH_ONLY.load(Ordering::SeqCst) {
            match cookies::webview_has_primary_session(&window) {
                Ok(true) => {}
                result => {
                    if REFRESH_ONLY.load(Ordering::SeqCst) {
                        // Distinguish a missing session from successful validation.
                        app.exit(if result.is_err() { 1 } else { 2 });
                        return;
                    }
                }
            }
        }

        if let Err(e) = window.navigate(url) {
            eprintln!("[cookies] navigate after restore: {e}");
            if REFRESH_ONLY.load(Ordering::SeqCst) {
                app.exit(1);
                return;
            }
        }
        if REFRESH_ONLY.load(Ordering::SeqCst) {
            for _ in 0..30 {
                if refresh_loaded.load(Ordering::SeqCst) || !REFRESH_ONLY.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            if REFRESH_ONLY.load(Ordering::SeqCst) {
                let valid = refresh_loaded.load(Ordering::SeqCst)
                    && matches!(
                        validate_session(&window),
                        Ok(AppleSession::Short | AppleSession::Extended)
                    );
                let saved = cookies::save_persisted_cookies(&window);
                if REFRESH_ONLY.load(Ordering::SeqCst) {
                    app.exit(i32::from(!valid || !matches!(saved, Ok(true))));
                    return;
                }
            }
        }
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        cookies::start_cookie_poller(app, window);
    });
}

fn build_main_window(
    app: &AppHandle,
    refresh_only: bool,
    refresh_loaded: Arc<AtomicBool>,
) -> tauri::Result<WebviewWindow> {
    let webview_data = app.path().app_data_dir()?.join("webview");
    std::fs::create_dir_all(&webview_data)?;

    let app_url = Url::parse(APP_URL).expect("valid app url");
    let blank_url = Url::parse("about:blank").expect("about:blank");
    let app_for_chrome = app.clone();
    let app_for_chrome_nw = app.clone();
    let app_for_open = app.clone();
    let app_for_download = app.clone();
    let app_for_auth_window = app.clone();

    let mut builder =
        WebviewWindowBuilder::new(app, MAIN_WINDOW_LABEL, WebviewUrl::External(blank_url))
            .title(APP_NAME)
            .inner_size(1280.0, 800.0)
            .resizable(true)
            .visible(false)
            .user_agent(SAFARI_UA)
            .data_directory(webview_data)
            .initialization_script(include_str!("notes-startup.js"))
            .initialization_script_for_all_frames(FONT_FIX_SCRIPT)
            .initialization_script_for_all_frames(KEEP_SIGNED_IN_SCRIPT)
            .initialization_script_for_all_frames(include_str!("extended-login.js"));

    if refresh_only {
        builder = builder.skip_taskbar(true);
    }

    #[cfg(windows)]
    {
        builder = builder
            .decorations(false)
            .shadow(true)
            .additional_browser_args("--disable-features=msWebOOUI,msPdfOOUI")
            .initialization_script(WINDOW_CHROME_SCRIPT);
    }

    let window = builder
        .on_page_load(move |window, payload| {
            if payload.event() != PageLoadEvent::Finished {
                return;
            }
            if payload.url().host_str() == Some("www.icloud.com") {
                refresh_loaded.store(true, Ordering::SeqCst);
            }
            // A sign-in redirect can be transient. Never interrupt it or a Notes
            // window that has already moved on since the home page finished.
            if is_icloud_home(payload.url()) {
                let win = window.clone();
                let target = app_url.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(1));
                    if cookies::webview_has_primary_session(&win).unwrap_or(false)
                        && win.url().is_ok_and(|url| is_icloud_home(&url))
                        && !HOME_REDIRECTED.swap(true, Ordering::Relaxed)
                    {
                        let _ = win.navigate(target);
                    }
                });
            }
        })
        .on_navigation(move |url| {
            if let Some(action) = chrome_action(url) {
                handle_chrome_action(&app_for_chrome, action);
                return false;
            }
            true
        })
        .on_download(move |_webview, event| match event {
            DownloadEvent::Requested { url, destination } => {
                *destination = downloads_destination(&app_for_download, destination, &url);
                true
            }
            DownloadEvent::Finished { path, success, .. } => {
                notify_download(&app_for_download, APP_NAME, path.as_deref(), success);
                true
            }
            _ => true,
        })
        .on_new_window(move |url, _features| {
            if let Some(action) = chrome_action(&url) {
                handle_chrome_action(&app_for_chrome_nw, action);
                return NewWindowResponse::Deny;
            }
            if is_apple_family_url(&url) || is_apple_sign_in_url(&url) {
                let handle = app_for_auth_window.clone();
                let target = url.clone();
                std::thread::spawn(move || {
                    if let Some(w) = handle.get_webview_window(MAIN_WINDOW_LABEL) {
                        if let Err(e) = w.navigate(target) {
                            eprintln!("[cookies] navigate auth window: {e}");
                        }
                    }
                });
                return NewWindowResponse::Deny;
            }
            let href = url.as_str().to_string();
            if href != "about:blank#blocked" && !href.starts_with("about:blank") {
                let _ = app_for_open.opener().open_url(href, None::<&str>);
            }
            NewWindowResponse::Deny
        })
        .build()?;

    #[cfg(windows)]
    {
        let _ = window.set_decorations(false);
        let _ = window.set_shadow(true);
        let _ = window.set_background_color(Some(tauri::window::Color::from((
            255u8, 255u8, 255u8, 255u8,
        ))));
    }

    Ok(window)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app_url = Url::parse(APP_URL).expect("valid app url");
    let app_url_setup = app_url.clone();
    let refresh_only = std::env::args_os().any(|a| a == REFRESH_SESSION_ARG);
    REFRESH_ONLY.store(refresh_only, Ordering::SeqCst);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            // Headless scheduled refresh should not wake or steal focus from an open window.
            if argv.iter().any(|a| a == REFRESH_SESSION_ARG) {
                return;
            }
            let was_hidden = REFRESH_ONLY.swap(false, Ordering::SeqCst);
            if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                if was_hidden {
                    let _ = window.set_skip_taskbar(false);
                }
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .setup(move |app| {
            let handle = app.handle().clone();
            app.manage(cookies::Quitting::default());

            let refresh_loaded = Arc::new(AtomicBool::new(false));
            let window = build_main_window(
                &handle,
                REFRESH_ONLY.load(Ordering::SeqCst),
                Arc::clone(&refresh_loaded),
            )?;
            restore_session_then_navigate(handle, window, app_url_setup, refresh_loaded);

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let handle = window.app_handle().clone();
                let first_close = handle
                    .try_state::<cookies::Quitting>()
                    .map(|q| q.begin())
                    .unwrap_or(true);
                api.prevent_close();
                if !first_close {
                    return;
                }
                // Flush cookies off the WebView2 UI thread so GetCookies never deadlocks.
                let _ = window.hide();
                let win = window.clone();
                std::thread::spawn(move || {
                    if let Some(wv) = handle.get_webview_window(MAIN_WINDOW_LABEL) {
                        cookies::save_on_close(&wv);
                    }
                    let _ = win.destroy();
                });
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    #[cfg(windows)]
    if refresh_only {
        // Wry exits the loop with zero even for app.exit(1). Pass the requested
        // status to Task Scheduler after the event loop has cleaned up.
        let requested = std::rc::Rc::new(std::cell::Cell::new(None));
        let output = requested.clone();
        let code = app.run_return(move |_, event| {
            if let tauri::RunEvent::ExitRequested {
                code: Some(code), ..
            } = event
            {
                output.set(Some(code));
            }
        });
        std::process::exit(requested.get().unwrap_or(code));
    }
    app.run(|_, _| {});
}
