//! Navigation policy, ported from artika-control-plane desktop/src/main/account-policy.js
//! (isRestrictedAccountUrl). M0 treats every user as restricted (not super_admin).

use regex::Regex;
use std::sync::OnceLock;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    X,
    Discord,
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

/// Same normalisation as the JS: decode up to 3 times, backslashes to slashes,
/// collapse repeated slashes, lower-case.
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
        if c == '/' {
            if !last_slash {
                collapsed.push(c);
            }
            last_slash = true;
        } else {
            collapsed.push(c);
            last_slash = false;
        }
    }
    collapsed.to_lowercase()
}

struct Rules {
    x_account_settings: Regex,
    x_flow: Regex,
    x_logout: Regex,
    discord_settings_path: Regex,
    discord_settings_hash: Regex,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| Rules {
        x_account_settings: Regex::new(r"^/(?:i/)?settings/(?:account|your_twitter_data|password|screen_name|email|phone|country|gender|age|deactivate|download_your_data|security_and_account_access|security|account_access|login_verification|sessions|applications|connected_apps|connected_accounts|delegate)(?:/|$)").unwrap(),
        x_flow: Regex::new(r"^/i/flow/(?:settings|password_reset|deactivate)").unwrap(),
        x_logout: Regex::new(r"^/(?:i/flow/)?logout/?$").unwrap(),
        discord_settings_path: Regex::new(r"(?:^|/)settings(?:/|$)").unwrap(),
        discord_settings_hash: Regex::new(r"(?i)(?:^#?/?|/)settings(?:/|$)").unwrap(),
    })
}

/// True when a restricted user must not open this URL.
pub fn is_restricted_url(url: &Url) -> bool {
    let r = rules();
    let path = normalized_path(url);
    match site_of(url) {
        Some(Site::X) => {
            r.x_account_settings.is_match(&path) || r.x_flow.is_match(&path) || r.x_logout.is_match(&path)
        }
        Some(Site::Discord) => {
            let hash = url.fragment().unwrap_or("");
            r.discord_settings_path.is_match(&path) || r.discord_settings_hash.is_match(hash)
        }
        None => false,
    }
}

/// Where a blocked navigation is sent instead.
pub fn fallback_for(url: &Url) -> &'static str {
    match site_of(url) {
        Some(Site::X) => "https://x.com/settings/privacy_and_safety",
        _ => "https://discord.com/channels/@me",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(s: &str) -> bool {
        is_restricted_url(&Url::parse(s).unwrap())
    }

    #[test]
    fn x_account_sections_are_blocked() {
        assert!(blocked("https://x.com/settings/password"));
        assert!(blocked("https://x.com/i/settings/email"));
        assert!(blocked("https://twitter.com/settings/sessions/"));
        assert!(blocked("https://x.com/i/flow/password_reset"));
        assert!(blocked("https://x.com/logout"));
        assert!(blocked("https://X.COM/SETTINGS/Account"));
    }

    #[test]
    fn x_encoded_and_doubled_paths_are_blocked() {
        assert!(blocked("https://x.com/settings/%70assword"));
        assert!(blocked("https://x.com//settings//password"));
        assert!(blocked("https://x.com/settings%2Fpassword"));
    }

    #[test]
    fn x_ordinary_pages_are_allowed() {
        assert!(!blocked("https://x.com/home"));
        assert!(!blocked("https://x.com/settings/privacy_and_safety"));
        assert!(!blocked("https://x.com/settings/display"));
        assert!(!blocked("https://x.com/someone/status/1"));
    }

    #[test]
    fn discord_settings_are_blocked() {
        assert!(blocked("https://discord.com/settings/account"));
        assert!(blocked("https://discord.com/channels/@me#settings"));
        assert!(!blocked("https://discord.com/channels/@me"));
    }

    #[test]
    fn other_sites_are_allowed() {
        assert!(!blocked("https://example.com/settings/password"));
    }
}
