//! Account policy for X and Discord, ported from ARTIKA 1.3.14
//! `desktop/src/main/account-policy.js` (`isRestrictedAccountUrl`, `isRestrictedAccountRequest`).
//!
//! Only `super_admin` is unrestricted. Everyone else may use X and Discord normally but
//! must not change who can sign in to a shared ID (username, email, phone, password,
//! sessions, two-factor, deactivation) or sign the shared session out.

use regex::Regex;
use std::sync::OnceLock;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    X,
    Discord,
}

/// True only for the role that bypasses the policy.
pub fn is_unrestricted(role: &str) -> bool {
    role == "super_admin"
}

pub fn site_of(url: &Url) -> Option<Site> {
    let host = url.host_str()?.to_ascii_lowercase();
    let host = host.trim_end_matches('.');
    let under = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    if under("x.com") || under("twitter.com") {
        Some(Site::X)
    } else if under("discord.com") || under("discordapp.com") {
        Some(Site::Discord)
    } else {
        None
    }
}

/// Lenient percent-decoding: malformed escapes are kept as they are.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Decode up to three times, turn backslashes into slashes, collapse repeated
/// slashes and lower-case — the same steps as the JS `normalizedPath`.
pub fn normalized_path(url: &Url) -> String {
    let mut path = url.path().to_string();
    for _ in 0..3 {
        let decoded = percent_decode(&path);
        if decoded == path {
            break;
        }
        path = decoded;
    }
    let path = path.replace('\\', "/");
    let mut collapsed = String::with_capacity(path.len());
    let mut last_slash = false;
    for c in path.chars() {
        if c == '/' && last_slash {
            continue;
        }
        last_slash = c == '/';
        collapsed.push(c);
    }
    collapsed.to_lowercase()
}

struct Rules {
    x_account_settings: Regex,
    x_flow: Regex,
    x_logout: Regex,
    discord_settings_path: Regex,
    discord_settings_hash: Regex,
    api_path: Regex,
    x_account_change: Regex,
    x_account_section: Regex,
    x_change_endpoint: Regex,
    x_graphql_mutation: Regex,
    x_account_logout: Regex,
    x_shared_settings: Regex,
    x_account_fields: Regex,
    discord_logout: Regex,
    discord_me_write: Regex,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| {
        let re = |pattern: &str| Regex::new(pattern).expect("valid policy regex");
        Rules {
            x_account_settings: re(r"^/(?:i/)?settings/(?:account|your_twitter_data|password|screen_name|email|phone|country|gender|age|deactivate|download_your_data|security_and_account_access|security|account_access|login_verification|sessions|applications|connected_apps|connected_accounts|delegate)(?:/|$)"),
            x_flow: re(r"^/i/flow/(?:settings|password_reset|deactivate)"),
            x_logout: re(r"^/(?:i/flow/)?logout/?$"),
            discord_settings_path: re(r"(?:^|/)settings(?:/|$)"),
            discord_settings_hash: re(r"(?i)(?:^#?/?|/)settings(?:/|$)"),
            api_path: re(r"^/(?:i/)?api(?:/|$)"),
            x_account_change: re(r"/(?:account|account_settings)/(?:update|change|deactivate|delete|remove)(?:\.|/|$)"),
            x_account_section: re(r"/account/(?:sessions|login_verification|password|change_password|email|phone|screen_name|username|deactivate)"),
            x_change_endpoint: re(r"/(?:change_password|password_reset|change_email|change_phone|change_screen_name)(?:\.|/|$)"),
            x_graphql_mutation: re(r"/graphql/[^/]+/[^/]*(?:updateaccount|changepassword|deactivateaccount|revokesession|logout|changeemail|changephone|changescreenname|changeusername)"),
            x_account_logout: re(r"/account/logout(?:\.|/|$)"),
            x_shared_settings: re(r"/(?:account|account_settings)/settings(?:\.|/|$)"),
            x_account_fields: re(r#"(?i)(?:^|[?&{,\s"])"?(?:screen_name|username|email|email_address|phone|phone_number|password|current_password|new_password|password_confirmation)"?\s*[=:]"#),
            discord_logout: re(r"^/api/v\d+/auth/logout/?$"),
            discord_me_write: re(r"^/api/v\d+/users/@me(?:$|/(?:settings|settings-proto|profile|connections|mfa|delete|disable|password|billing|phone|email|consent)(?:/|$))"),
        }
    })
}

/// True when `role` must not open this page.
pub fn is_restricted_url(url: &Url, role: &str) -> bool {
    if is_unrestricted(role) {
        return false;
    }
    let r = rules();
    let path = normalized_path(url);
    match site_of(url) {
        Some(Site::X) => r.x_account_settings.is_match(&path) || r.x_flow.is_match(&path) || r.x_logout.is_match(&path),
        Some(Site::Discord) => {
            r.discord_settings_path.is_match(&path) || r.discord_settings_hash.is_match(url.fragment().unwrap_or(""))
        }
        None => false,
    }
}

/// True when `role` must not send this request. `body` is the request's form or JSON
/// text when it can be read; an unreadable save to X's shared settings call is
/// treated as an account change, as in 1.3.14.
pub fn is_restricted_request(url: &Url, method: &str, role: &str, body: Option<&str>) -> bool {
    if is_unrestricted(role) {
        return false;
    }
    let r = rules();
    let path = normalized_path(url);
    if is_restricted_url(url, role) && !r.api_path.is_match(&path) {
        return true;
    }
    if ["GET", "HEAD", "OPTIONS"].iter().any(|m| m.eq_ignore_ascii_case(method)) {
        return false;
    }
    match site_of(url) {
        Some(Site::X) => {
            if r.x_account_change.is_match(&path)
                || r.x_account_section.is_match(&path)
                || r.x_change_endpoint.is_match(&path)
                || r.x_graphql_mutation.is_match(&path)
                || r.x_account_logout.is_match(&path)
            {
                return true;
            }
            if r.x_shared_settings.is_match(&path) {
                return match body {
                    None => true,
                    Some(text) => r.x_account_fields.is_match(&percent_decode(&text.replace('+', " "))),
                };
            }
            false
        }
        Some(Site::Discord) => r.discord_logout.is_match(&path) || r.discord_me_write.is_match(&path),
        None => false,
    }
}

/// Where a blocked page navigation is sent instead.
pub fn fallback_for(url: &Url) -> &'static str {
    match site_of(url) {
        Some(Site::X) => "https://x.com/settings/privacy_and_safety",
        _ => "https://discord.com/channels/@me",
    }
}

#[cfg(test)]
mod tests {
    //! Cases copied from 1.3.14's security-fixes.test.js and workspace-shortcuts.test.js.
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }
    fn page(s: &str, role: &str) -> bool {
        is_restricted_url(&u(s), role)
    }
    fn req(s: &str, method: &str, role: &str, body: Option<&str>) -> bool {
        is_restricted_request(&u(s), method, role, body)
    }

    #[test]
    fn signing_out_shared_sessions_is_reserved_for_super_admins() {
        for role in ["employee", "team_lead", "admin"] {
            assert!(req("https://discord.com/api/v9/auth/logout", "POST", role, None));
            assert!(req("https://x.com/i/api/1.1/account/logout.json", "POST", role, None));
            assert!(page("https://x.com/logout", role));
        }
        assert!(!req("https://discord.com/api/v9/auth/logout", "POST", "super_admin", None));
        assert!(!page("https://x.com/logout", "super_admin"));
    }

    #[test]
    fn everyday_actions_stay_allowed() {
        for (url, method) in [
            ("https://x.com/i/api/graphql/abc/FavoriteTweet", "POST"),
            ("https://x.com/i/api/1.1/friendships/create.json", "POST"),
            ("https://x.com/i/api/1.1/dm/new2.json", "POST"),
            ("https://discord.com/api/v9/channels/1/messages", "POST"),
            ("https://discord.com/api/v9/auth/login", "POST"),
            ("https://x.com/home", "GET"),
        ] {
            assert!(!req(url, method, "employee", None), "{url}");
        }
    }

    #[test]
    fn public_profile_editing_is_allowed_but_not_security() {
        assert!(!page("https://x.com/settings/profile", "employee"));
        for endpoint in ["update_profile", "update_profile_image", "update_profile_banner"] {
            assert!(!req(&format!("https://x.com/i/api/1.1/account/{endpoint}.json"), "POST", "employee", None), "{endpoint}");
        }
        assert!(req("https://x.com/i/api/1.1/account/settings.json", "POST", "employee", None));
        assert!(page("https://x.com/settings/password", "employee"));
    }

    #[test]
    fn x_settings_open_except_account_and_security() {
        for route in ["/settings", "/settings/notifications", "/settings/privacy_and_safety", "/settings/content_you_see", "/settings/monetization", "/settings/display", "/i/display", "/settings/accessibility_display_and_languages"] {
            assert!(!page(&format!("https://x.com{route}"), "employee"), "{route}");
        }
        for route in ["/settings/account", "/settings/your_twitter_data/account", "/settings/password", "/settings/screen_name", "/settings/email", "/settings/phone", "/settings/deactivate", "/settings/security_and_account_access", "/settings/account/login_verification", "/settings/sessions"] {
            assert!(page(&format!("https://x.com{route}"), "employee"), "{route}");
            assert!(!page(&format!("https://x.com{route}"), "super_admin"), "{route}");
        }
    }

    #[test]
    fn shared_settings_call_checks_the_body() {
        let shared = "https://x.com/i/api/1.1/account/settings.json";
        assert!(!req(shared, "POST", "employee", Some("protected=false&allow_media_tagging=all")));
        for body in [Some("screen_name=other"), Some("email=a%40b.c"), Some(r#"{"email":"a@b.c"}"#), Some("phone_number=1"), None] {
            assert!(req(shared, "POST", "employee", body), "{body:?}");
        }
        for url in ["https://x.com/i/api/1.1/account/change_password.json", "https://x.com/i/api/graphql/abc/ChangePassword", "https://x.com/i/api/1.1/account/sessions/revoke_all"] {
            assert!(req(url, "POST", "employee", Some("{}")), "{url}");
        }
        assert!(!req("https://x.com/i/api/graphql/abc/UpdateNotificationSettings", "POST", "employee", Some("{}")));
    }

    #[test]
    fn encoded_and_doubled_paths_are_blocked() {
        assert!(page("https://x.com/settings/%70assword", "employee"));
        assert!(page("https://x.com/settings/%2570assword", "employee"));
        assert!(page("https://x.com//settings//password", "employee"));
        assert!(page("https://X.COM/SETTINGS/Account", "employee"));
        assert!(page("https://mobile.twitter.com/settings/email", "employee"));
    }

    #[test]
    fn discord_settings_and_account_writes_are_blocked() {
        assert!(page("https://discord.com/settings/account", "employee"));
        assert!(page("https://discord.com/channels/@me#settings", "employee"));
        assert!(!page("https://discord.com/channels/@me", "employee"));
        assert!(req("https://discord.com/api/v10/users/@me", "PATCH", "employee", Some("{}")));
        assert!(req("https://discord.com/api/v9/users/@me/mfa/totp/enable", "POST", "employee", Some("{}")));
        assert!(!req("https://discord.com/api/v9/users/@me", "GET", "employee", None));
    }

    #[test]
    fn page_loads_of_blocked_pages_are_blocked_for_any_method() {
        assert!(req("https://x.com/settings/password", "GET", "employee", None));
        assert!(!req("https://x.com/settings/privacy_and_safety", "GET", "employee", None));
    }

    #[test]
    fn other_sites_are_never_restricted() {
        assert!(!page("https://example.com/settings/password", "employee"));
        assert!(!req("https://example.com/account/logout", "POST", "employee", None));
    }
}
