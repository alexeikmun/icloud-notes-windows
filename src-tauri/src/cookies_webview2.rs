//! Read WebView2 cookies without losing host-only scope or the session flag.
//! Batch updates on the UI thread and wait only on worker threads.

use std::sync::mpsc;
use std::time::Duration;

use tauri::WebviewWindow;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2Cookie, ICoreWebView2CookieManager, ICoreWebView2_2,
    COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX, COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE,
    COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT,
};
use webview2_com::{take_pwstr, GetCookiesCompletedHandler};
use windows::core::{Interface, BOOL, HSTRING, PCWSTR, PWSTR};

use crate::cookies::{LiveCookie, StoredCookie};

const WEBVIEW_TIMEOUT: Duration = Duration::from_secs(5);

/// Read all cookies directly from WebView2 without `cookie::Cookie` stripping leading `.`.
/// Must be called from a non-WebView2 worker thread.
pub fn get_all_cookies(window: &WebviewWindow) -> Result<Vec<LiveCookie>, String> {
    let (tx, rx) = mpsc::channel();
    window
        .with_webview(move |webview| {
            let tx_err = tx.clone();
            let start = unsafe { start_get_all_cookies(&webview, tx) };
            if let Err(e) = start {
                let _ = tx_err.send(Err(e));
            }
        })
        .map_err(|e| format!("with_webview: {e}"))?;
    rx.recv_timeout(WEBVIEW_TIMEOUT)
        .map_err(|e| format!("get cookies wait: {e}"))?
}

/// Apply a batch of cookies in a single UI-thread dispatch.
/// Must be called from a non-WebView2 worker thread.
pub fn set_stored_cookies(
    window: &WebviewWindow,
    cookies: &[StoredCookie],
) -> Result<usize, String> {
    if cookies.is_empty() {
        return Ok(0);
    }
    let batch = cookies.to_vec();
    let (tx, rx) = mpsc::channel();
    window
        .with_webview(move |webview| {
            let result = unsafe { set_cookies_on_manager(&webview, &batch) };
            let _ = tx.send(result);
        })
        .map_err(|e| format!("with_webview: {e}"))?;
    rx.recv_timeout(WEBVIEW_TIMEOUT)
        .map_err(|e| format!("cookie batch wait: {e}"))?
}

unsafe fn cookie_manager(
    webview: &tauri::webview::PlatformWebview,
) -> Result<ICoreWebView2CookieManager, String> {
    let core = webview
        .controller()
        .CoreWebView2()
        .map_err(|e| format!("CoreWebView2: {e}"))?;
    let core2: ICoreWebView2_2 = core.cast().map_err(|e| format!("ICoreWebView2_2: {e}"))?;
    core2
        .CookieManager()
        .map_err(|e| format!("CookieManager: {e}"))
}

unsafe fn start_get_all_cookies(
    webview: &tauri::webview::PlatformWebview,
    tx: mpsc::Sender<Result<Vec<LiveCookie>, String>>,
) -> Result<(), String> {
    let manager = cookie_manager(webview)?;
    let handler = GetCookiesCompletedHandler::create(Box::new(move |error_code, list| {
        let res = (|| -> Result<Vec<LiveCookie>, String> {
            error_code.map_err(|e| format!("GetCookies cb: {e}"))?;
            let Some(list) = list else {
                return Err("WebView2 returned no cookie list".into());
            };
            let mut count = 0u32;
            list.Count(&mut count).map_err(|e| format!("Count: {e}"))?;
            let mut out = Vec::with_capacity(count as usize);
            for idx in 0..count {
                let cookie = list
                    .GetValueAtIndex(idx)
                    .map_err(|e| format!("GetValueAtIndex: {e}"))?;
                out.push(read_win32_cookie(&cookie)?);
            }
            Ok(out)
        })();
        let _ = tx.send(res);
        Ok(())
    }));
    manager
        .GetCookies(PCWSTR::null(), &handler)
        .map_err(|e| format!("GetCookies: {e}"))
}

unsafe fn read_win32_cookie(cookie: &ICoreWebView2Cookie) -> Result<LiveCookie, String> {
    let mut name = PWSTR::null();
    cookie.Name(&mut name).map_err(|e| format!("Name: {e}"))?;
    let name = take_pwstr(name);

    let mut value = PWSTR::null();
    cookie
        .Value(&mut value)
        .map_err(|e| format!("Value: {e}"))?;
    let value = take_pwstr(value);

    let mut domain = PWSTR::null();
    cookie
        .Domain(&mut domain)
        .map_err(|e| format!("Domain: {e}"))?;
    let domain = take_pwstr(domain);

    let mut path = PWSTR::null();
    cookie.Path(&mut path).map_err(|e| format!("Path: {e}"))?;
    let path = take_pwstr(path);

    let mut http_only = BOOL::from(false);
    cookie
        .IsHttpOnly(&mut http_only)
        .map_err(|e| format!("IsHttpOnly: {e}"))?;

    let mut secure = BOOL::from(false);
    cookie
        .IsSecure(&mut secure)
        .map_err(|e| format!("IsSecure: {e}"))?;

    let mut same_site = COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX;
    cookie
        .SameSite(&mut same_site)
        .map_err(|e| format!("SameSite: {e}"))?;
    let same_site = match same_site {
        COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE => "no_restriction",
        COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT => "strict",
        _ => "lax",
    }
    .to_string();

    let mut is_session = BOOL::from(false);
    cookie
        .IsSession(&mut is_session)
        .map_err(|e| format!("IsSession: {e}"))?;

    let mut expires = -1.0f64;
    cookie
        .Expires(&mut expires)
        .map_err(|e| format!("Expires: {e}"))?;

    Ok(LiveCookie {
        name,
        value,
        domain,
        path,
        secure: secure.as_bool(),
        http_only: http_only.as_bool(),
        same_site,
        expiration_date: (!is_session.as_bool()).then_some(expires as i64),
    })
}

unsafe fn set_cookies_on_manager(
    webview: &tauri::webview::PlatformWebview,
    cookies: &[StoredCookie],
) -> Result<usize, String> {
    let manager = cookie_manager(webview)?;
    let mut applied = 0usize;
    for stored in cookies {
        let name = HSTRING::from(stored.name.as_str());
        let value = HSTRING::from(stored.value.as_str());
        let domain = HSTRING::from(stored.domain.as_str());
        let path = HSTRING::from(stored.path.as_str());
        let cookie = match manager.CreateCookie(&name, &value, &domain, &path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[cookies] CreateCookie {}: {e}", stored.name);
                continue;
            }
        };

        let same_site = match stored.same_site.as_str() {
            "no_restriction" | "none" => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE,
            "strict" => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT,
            _ => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX,
        };

        if let Err(e) = cookie
            .SetExpires(stored.expiration_date as f64)
            .and_then(|()| cookie.SetIsHttpOnly(stored.http_only))
            .and_then(|()| cookie.SetIsSecure(stored.secure))
            .and_then(|()| cookie.SetSameSite(same_site))
            .and_then(|()| manager.AddOrUpdateCookie(&cookie))
        {
            eprintln!("[cookies] AddOrUpdateCookie {}: {e}", stored.name);
            continue;
        }
        applied += 1;
    }
    Ok(applied)
}
