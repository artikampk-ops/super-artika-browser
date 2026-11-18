//! M0 probe: can unread counts be read for an X profile with no page loaded,
//! using only that profile's cookies? This is what would replace 1.3.14's
//! "keep every X profile open in the background" approach.

use serde::Serialize;

/// The public bearer token that x.com's own web client sends with every API call.
/// It identifies the web app, not a user; the user is identified by the cookies.
const WEB_BEARER: &str = "AAAAAAAAAAAAAAAAAAAAANRILgAAAAAAnNwIzUejRCOuH5E6I8xnZz4puTs%3D1Zv7ttfk8LF81IUq16cHjhLTvJu4FA33AGWWjCpTnA";
const BADGE_URL: &str = "https://x.com/i/api/2/badge_count/badge_count.json?supports_ntab_urt=1";

#[derive(Debug, Clone, Serialize)]
pub struct BadgeResult {
    pub ok: bool,
    pub status: u16,
    pub body: String,
    pub millis: u128,
}

/// `cookies` are (name, value) pairs for x.com. Needs at least auth_token and ct0.
pub async fn poll(cookies: &[(String, String)], user_agent: &str) -> Result<BadgeResult, String> {
    let ct0 = cookies
        .iter()
        .find(|(n, _)| n == "ct0")
        .map(|(_, v)| v.clone())
        .ok_or("no ct0 cookie (profile not signed in to X?)")?;
    if !cookies.iter().any(|(n, _)| n == "auth_token") {
        return Err("no auth_token cookie (profile not signed in to X?)".into());
    }
    let cookie_header = cookies
        .iter()
        .map(|(n, v)| format!("{n}={v}"))
        .collect::<Vec<_>>()
        .join("; ");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let started = std::time::Instant::now();
    let response = client
        .get(BADGE_URL)
        .header("authorization", format!("Bearer {WEB_BEARER}"))
        .header("x-csrf-token", ct0)
        .header("x-twitter-auth-type", "OAuth2Session")
        .header("x-twitter-active-user", "yes")
        .header("cookie", cookie_header)
        .header("user-agent", user_agent)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    let mut body = response.text().await.unwrap_or_default();
    body.truncate(400);
    Ok(BadgeResult { ok: (200..300).contains(&status), status, body, millis: started.elapsed().as_millis() })
}
