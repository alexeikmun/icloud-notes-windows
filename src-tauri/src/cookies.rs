//! WebView2 owns the session across restarts. Import the legacy JSON snapshot once.
//! Apple controls server-side validity and explicit cookie expirations.

use serde::Deserialize;
use std::collections::HashSet;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, WebviewWindow};

#[cfg(windows)]
use crate::cookies_webview2::{
    get_all_cookies as snapshot_live_cookies, set_stored_cookies as apply_stored_cookies,
};
#[cfg(not(windows))]
use {cookie::SameSite, tauri::webview::Cookie, time::OffsetDateTime};

const PERSIST_COOKIE_TTL_SECS: i64 = 399 * 24 * 60 * 60;
const KEEPALIVE_INTERVAL_SECS: i64 = 45 * 60;

static SAVE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Default)]
pub struct Quitting(pub AtomicBool);

impl Quitting {
    pub fn get(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Marks quitting and returns true only on the first caller.
    pub fn begin(&self) -> bool {
        !self.0.swap(true, Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    #[serde(rename = "httpOnly")]
    pub http_only: bool,
    #[serde(rename = "expirationDate")]
    pub expiration_date: i64,
    #[serde(rename = "sameSite")]
    pub same_site: String,
}

#[derive(Debug, Clone)]
pub(crate) struct LiveCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: String,
    pub expiration_date: Option<i64>,
}

pub fn is_apple_family_domain(domain: &str) -> bool {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    d == "icloud.com"
        || d.ends_with(".icloud.com")
        || d == "apple.com"
        || d.ends_with(".apple.com")
        || d == "icloud.com.cn"
        || d.ends_with(".icloud.com.cn")
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Apple's 2FA trusted-browser cookie on `idmsa.apple.com` is `DES<64-hex>` (or `DES`).
fn is_des_trust_cookie_name(upper: &str) -> bool {
    upper == "DES"
        || (upper.starts_with("DES")
            && upper.len() >= 19
            && upper[3..].bytes().all(|b| b.is_ascii_hexdigit()))
}

// Sign-in hints and 2FA trust alone don't justify a background request.
fn is_primary_icloud_session_cookie(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n == "X-APPLE-WEBAUTH-TOKEN" || n.starts_with("X-APPLE-DS-WEB-SESSION")
}

fn is_session_related(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n.starts_with("X-APPLE-WEBAUTH")
        || n.starts_with("X-APPLE-DS-WEB-SESSION")
        || is_des_trust_cookie_name(&n)
        || matches!(
            n.as_str(),
            "X-APPLE-UNIQUE-CLIENT-ID" | "X-APPLE-WEB-KB" | "DSID" | "PCV"
        )
}

/// Fallback domain normalization when reading via Tauri's `cookie::Cookie` (non-Windows).
#[cfg_attr(windows, allow(dead_code))]
fn persist_domain(domain: &str) -> String {
    let trimmed = domain.trim();
    if trimmed.starts_with('.') {
        return trimmed.to_ascii_lowercase();
    }
    let d = trimmed.to_ascii_lowercase();
    if d == "icloud.com" || d == "apple.com" || d == "icloud.com.cn" {
        format!(".{d}")
    } else {
        d
    }
}

fn cookie_key(name: &str, domain: &str, path: &str) -> (String, String, String) {
    let p = if path.is_empty() { "/" } else { path };
    (
        name.to_string(),
        domain.trim().to_ascii_lowercase(),
        p.to_string(),
    )
}

fn has_primary_icloud_session(cookies: &[LiveCookie], now: i64) -> bool {
    cookies.iter().any(|c| {
        !c.value.is_empty()
            && c.secure
            && c.expiration_date.is_none_or(|exp| exp > now)
            && is_apple_family_domain(&c.domain)
            && is_primary_icloud_session_cookie(&c.name)
    })
}

#[cfg(not(windows))]
fn same_site_str(cookie: &Cookie<'_>) -> String {
    match cookie.same_site() {
        Some(SameSite::None) => "no_restriction".into(),
        Some(SameSite::Strict) => "strict".into(),
        Some(SameSite::Lax) | None => "lax".into(),
    }
}

/// Persist session-only login cookies, leaving Apple's explicit expirations intact.
fn plan_poll_promotion(live: &[LiveCookie], now: i64) -> Vec<StoredCookie> {
    live.iter()
        .filter(|c| {
            c.expiration_date.is_none()
                && c.secure
                && !c.value.is_empty()
                && is_apple_family_domain(&c.domain)
                && is_session_related(&c.name)
        })
        .map(|c| StoredCookie {
            name: c.name.clone(),
            value: c.value.clone(),
            domain: c.domain.clone(),
            path: c.path.clone(),
            secure: c.secure,
            http_only: c.http_only,
            expiration_date: now + PERSIST_COOKIE_TTL_SECS,
            same_site: c.same_site.clone(),
        })
        .collect()
}

/// Never combine a rotated live session with stale credentials from an old snapshot.
fn plan_startup_restore(
    live: &[LiveCookie],
    disk: Vec<StoredCookie>,
    now: i64,
) -> Vec<StoredCookie> {
    // An earlier partial import may have installed the token but missed its
    // companion cookies. Only fill those gaps for a matching session.
    if live.iter().any(|current| {
        is_apple_family_domain(&current.domain)
            && (is_primary_icloud_session_cookie(&current.name)
                || current.name.eq_ignore_ascii_case("X-APPLE-WEBAUTH-USER"))
            && !disk.iter().any(|old| {
                old.name == current.name
                    && old.domain.eq_ignore_ascii_case(&current.domain)
                    && old.path == current.path
                    && old.value == current.value
                    && old.expiration_date > now
                    && old.secure
            })
    }) {
        return Vec::new();
    }
    let mut seen: HashSet<_> = live
        .iter()
        .map(|c| cookie_key(&c.name, &c.domain, &c.path))
        .collect();
    let mut missing = Vec::new();
    for mut c in disk {
        if !c.secure
            || c.value.is_empty()
            || c.expiration_date <= now
            || !is_apple_family_domain(&c.domain)
            || !is_session_related(&c.name)
            || !seen.insert(cookie_key(&c.name, &c.domain, &c.path))
        {
            continue;
        }
        c.domain = c.domain.trim().to_ascii_lowercase();
        if c.path.is_empty() {
            c.path = "/".to_string();
        }
        missing.push(c);
    }
    missing
}

#[cfg(not(windows))]
fn snapshot_live_cookies(window: &WebviewWindow) -> Result<Vec<LiveCookie>, String> {
    let all = window.cookies().map_err(|e| format!("cookies(): {e}"))?;
    Ok(all
        .iter()
        .filter_map(|c| {
            let domain = persist_domain(c.domain()?);
            let exp = c.expires_datetime().map(|dt| dt.unix_timestamp());
            Some(LiveCookie {
                name: c.name().to_string(),
                value: c.value().to_string(),
                domain,
                path: c.path().unwrap_or("/").to_string(),
                secure: c.secure().unwrap_or(true),
                http_only: c.http_only().unwrap_or(false),
                same_site: same_site_str(c),
                expiration_date: exp,
            })
        })
        .collect())
}

#[cfg(not(windows))]
fn to_tauri_cookie(stored: &StoredCookie) -> Cookie<'static> {
    let same_site = match stored.same_site.as_str() {
        "no_restriction" | "none" => SameSite::None,
        "strict" => SameSite::Strict,
        _ => SameSite::Lax,
    };

    let expires = OffsetDateTime::from_unix_timestamp(stored.expiration_date)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);

    Cookie::build((stored.name.clone(), stored.value.clone()))
        .domain(stored.domain.clone())
        .path(stored.path.clone())
        .secure(stored.secure)
        .http_only(stored.http_only)
        .same_site(same_site)
        .expires(expires)
        .build()
}

#[cfg(not(windows))]
fn apply_stored_cookies(window: &WebviewWindow, cookies: &[StoredCookie]) -> Result<usize, String> {
    for stored in cookies {
        window
            .set_cookie(to_tauri_cookie(stored))
            .map_err(|e| e.to_string())?;
    }
    Ok(cookies.len())
}

pub fn webview_has_primary_session(window: &WebviewWindow) -> Result<bool, String> {
    Ok(has_primary_icloud_session(
        &snapshot_live_cookies(window)?,
        now_unix(),
    ))
}

/// Import older releases' plaintext backup before the first navigation. Never
/// write a second copy that could undo sign-out on the next launch.
pub fn load_persisted_cookies(app: &AppHandle, window: &WebviewWindow) -> Result<(), String> {
    let path = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("cookies.json");
    let raw = match fs::read(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    let disk = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    let live = snapshot_live_cookies(window)?;
    let missing = plan_startup_restore(&live, disk, now_unix());
    if !missing.is_empty() {
        if apply_stored_cookies(window, &missing)? != missing.len() {
            return Err("incomplete cookie import".into());
        }
        let saved = snapshot_live_cookies(window)?;
        if !missing.iter().all(|c| {
            saved.iter().any(|s| {
                s.name == c.name
                    && s.domain == c.domain
                    && s.path == c.path
                    && s.value == c.value
                    && s.expiration_date.is_some()
            })
        }) {
            return Err("cookie import not confirmed".into());
        }
    }
    fs::remove_file(path).map_err(|e| format!("retire legacy snapshot: {e}"))
}

pub fn save_persisted_cookies(window: &WebviewWindow) -> Result<bool, String> {
    let _guard = SAVE_LOCK.lock().map_err(|e| e.to_string())?;
    let live = snapshot_live_cookies(window)?;
    let now = now_unix();
    let changes = plan_poll_promotion(&live, now);
    if !changes.is_empty() && apply_stored_cookies(window, &changes)? != changes.len() {
        return Err("incomplete cookie save".into());
    }
    Ok(has_primary_icloud_session(&live, now))
}

fn is_quitting(app: &AppHandle) -> bool {
    app.try_state::<Quitting>()
        .map(|q| q.get())
        .unwrap_or(false)
}

/// Keep Apple in control of the cookie jar while signing in and loading Notes.
/// Only persist session-only credentials on close or after validation.
pub fn start_cookie_poller(app: AppHandle, window: WebviewWindow) {
    std::thread::spawn(move || {
        let mut deadline = now_unix() + KEEPALIVE_INTERVAL_SECS;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(5));
            if is_quitting(&app) {
                break;
            }
            let now = now_unix();
            if now < deadline && deadline - now <= KEEPALIVE_INTERVAL_SECS {
                continue;
            }
            let result = webview_has_primary_session(&window).and_then(|signed_in| {
                if signed_in && crate::validate_session(&window)? && !is_quitting(&app) {
                    save_persisted_cookies(&window)?;
                }
                Ok(())
            });
            deadline = now_unix()
                + if result.is_ok() {
                    KEEPALIVE_INTERVAL_SECS
                } else {
                    5 * 60
                };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_auth_cookie() -> StoredCookie {
        StoredCookie {
            name: "X-APPLE-WEBAUTH-TOKEN".into(),
            value: "secret".into(),
            domain: ".icloud.com".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            expiration_date: 2_000_000_000,
            same_site: "lax".into(),
        }
    }

    fn sample_live(name: &str, value: &str, domain: &str, exp: Option<i64>) -> LiveCookie {
        LiveCookie {
            name: name.into(),
            value: value.into(),
            domain: domain.into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: "lax".into(),
            expiration_date: exp,
        }
    }

    #[test]
    fn only_live_tokens_trigger_validation() {
        let now = 1_800_000_000;
        for name in [
            "X-APPLE-WEBAUTH-USER",
            "X-APPLE-WEBAUTH-LOGIN",
            "DES",
            "aasp",
        ] {
            assert!(!has_primary_icloud_session(
                &[sample_live(name, "v", ".icloud.com", None)],
                now
            ));
        }
        let token = "X-APPLE-WEBAUTH-TOKEN";
        assert!(!has_primary_icloud_session(
            &[
                sample_live(token, "", ".icloud.com", None),
                sample_live(token, "v", ".icloud.com", Some(now)),
                sample_live(token, "v", "noticloud.com", None),
            ],
            now
        ));
        assert!(has_primary_icloud_session(
            &[sample_live(token, "v", ".icloud.com", Some(now + 1))],
            now
        ));
    }

    #[test]
    fn startup_restore_does_not_mix_in_stale_account_cookies() {
        let live = [sample_live(
            "X-APPLE-WEBAUTH-TOKEN",
            "rotated",
            ".icloud.com",
            None,
        )];
        let old = vec![
            sample_auth_cookie(),
            StoredCookie {
                name: "X-APPLE-WEBAUTH-USER".into(),
                ..sample_auth_cookie()
            },
        ];
        assert!(plan_startup_restore(&live, old, 1_800_000_000).is_empty());
    }

    #[test]
    fn matching_legacy_session_fills_missing_companions_only() {
        let live = [sample_live(
            "X-APPLE-WEBAUTH-TOKEN",
            "secret",
            ".icloud.com",
            None,
        )];
        let companion = StoredCookie {
            name: "X-APPLE-WEB-KB".into(),
            ..sample_auth_cookie()
        };
        let disk = vec![sample_auth_cookie(), companion.clone()];
        assert_eq!(
            plan_startup_restore(&live, disk, 1_800_000_000),
            vec![companion]
        );
    }

    #[test]
    fn legacy_import_skips_expired_spoofed_and_duplicate_cookies() {
        let now = 1_800_000_000;
        let disk = vec![
            StoredCookie {
                expiration_date: now,
                ..sample_auth_cookie()
            },
            StoredCookie {
                domain: "apple.com.example".into(),
                ..sample_auth_cookie()
            },
            sample_auth_cookie(),
            sample_auth_cookie(),
        ];
        assert_eq!(
            plan_startup_restore(&[], disk, now),
            vec![sample_auth_cookie()]
        );
    }

    #[test]
    fn persist_session_only_auth_without_changing_explicit_expiry_or_scope() {
        let now = 1_800_000_000;
        let live = [
            sample_live("X-APPLE-WEBAUTH-TOKEN", "tok", ".icloud.com", None),
            sample_live(
                "DES5c14858a1b2c3d4e5f60718293a4b5c6",
                "trust",
                "idmsa.apple.com",
                None,
            ),
            sample_live("DES", "trust", "idmsa.apple.com", Some(now + 30 * 86_400)),
            sample_live(
                "X-APPLE-WEBAUTH-HSA-TRUST",
                "hsa",
                ".icloud.com",
                Some(now - 1),
            ),
            sample_live("pref", "dark", ".icloud.com", None),
            sample_live("X-APPLE-WEBAUTH-TOKEN", "x", "evil-icloud.com", None),
        ];
        let saved = plan_poll_promotion(&live, now);
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].domain, ".icloud.com");
        assert_eq!(saved[1].domain, "idmsa.apple.com");
        assert!(saved.iter().all(|c| c.secure
            && c.http_only
            && c.same_site == "lax"
            && c.expiration_date == now + 399 * 86_400));
    }

    #[test]
    fn apple_domain_matching_rejects_spoofed_hosts() {
        assert!(is_apple_family_domain(".icloud.com"));
        assert!(is_apple_family_domain("www.icloud.com"));
        assert!(is_apple_family_domain("idmsa.apple.com"));
        assert!(is_apple_family_domain(".apple.com"));
        assert!(is_apple_family_domain("www.icloud.com.cn"));
        assert!(!is_apple_family_domain("evil-apple.com"));
        assert!(!is_apple_family_domain("noticloud.com"));
    }

    #[test]
    fn persist_domain_adds_leading_dot_for_apex_only() {
        assert_eq!(persist_domain("icloud.com"), ".icloud.com");
        assert_eq!(persist_domain(".icloud.com"), ".icloud.com");
        assert_eq!(persist_domain("www.icloud.com"), "www.icloud.com");
        assert_eq!(persist_domain("idmsa.apple.com"), "idmsa.apple.com");
        assert_eq!(persist_domain("apple.com"), ".apple.com");
    }

    #[test]
    fn quitting_begin_is_one_shot() {
        let q = Quitting::default();
        assert!(!q.get());
        assert!(q.begin());
        assert!(q.get());
        assert!(!q.begin());
    }

    #[test]
    fn persisted_session_survives_months_without_rewriting_it() {
        let now = 1_800_000_000;
        let mut token = sample_live("X-APPLE-WEBAUTH-TOKEN", "tok", ".icloud.com", None);
        let saved = plan_poll_promotion(&[token.clone()], now);
        token.expiration_date = Some(saved[0].expiration_date);
        let later = now + 180 * 86_400;
        assert!(has_primary_icloud_session(&[token.clone()], later));
        assert!(plan_poll_promotion(&[token], later).is_empty());
    }
}
