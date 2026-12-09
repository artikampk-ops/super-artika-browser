//! Following counter. inject.js notes each follow X confirms in a page; notify.rs picks it
//! up with the page's notifications and hands it here. Follows are sent to the ARTIKA server
//! in small reports (at most one every few seconds) and counted there for the signed-in
//! user, so Team Leaders see their team's follows today and in all.
//!
//! Follows wait here while the server can't be reached (up to KEEP of them, the oldest
//! dropped first). A follow is only ever reported for the user who was signed in when it
//! was made; if they sign out before it is sent, it is dropped.

use crate::AppState;
use artika_api::{ApiError, Follow, FollowCounts, FollowReport, MAX_FOLLOWS_PER_REQUEST};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

const KEEP: usize = 2000;
const TICK: Duration = Duration::from_secs(5);
/// After a failed report, wait this long before trying again.
const RETRY: Duration = Duration::from_secs(60);

struct Waiting {
    user: i64,
    follow: Follow,
}

static QUEUE: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());

/// A follow made by `user` in X profile `profile`; `at_ms` is when the page saw it.
pub fn note(user: i64, profile: i64, target: &str, at_ms: i64) {
    if profile <= 0 || target.is_empty() || target.len() > 20 || !target.bytes().all(|b| b.is_ascii_digit()) {
        return;
    }
    let mut queue = QUEUE.lock().unwrap();
    queue.push(Waiting { user, follow: Follow { profile_id: profile, target: target.to_string(), at: at_ms / 1000 } });
    let extra = queue.len().saturating_sub(KEEP);
    queue.drain(..extra);
}

/// The next report for `user`: follows of anyone else (signed out since) are dropped.
fn next_batch(user: Option<i64>) -> Vec<Follow> {
    let mut queue = QUEUE.lock().unwrap();
    queue.retain(|w| Some(w.user) == user);
    queue.iter().take(MAX_FOLLOWS_PER_REQUEST).map(|w| w.follow.clone()).collect()
}

/// Removes the first `count` follows of `user` (the batch the server accepted).
fn sent(user: i64, count: usize) {
    let mut queue = QUEUE.lock().unwrap();
    let mut left = count;
    queue.retain(|w| {
        if left > 0 && w.user == user {
            left -= 1;
            false
        } else {
            true
        }
    });
}

pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(TICK).await;
            let state = app.state::<AppState>();
            let user = state.session.lock().unwrap().current.as_ref().map(|c| c.user.id);
            let batch = next_batch(user);
            let Some(user) = user.filter(|_| !batch.is_empty()) else { continue };
            let api = state.api.lock().await.clone();
            match api.record_follows(&batch).await {
                Ok(_) => sent(user, batch.len()),
                // The server refused the report itself (it skips bad follows on its own).
                Err(ApiError::Rejected { .. }) => sent(user, batch.len()),
                // Offline, signed out, or a server without the counter yet: keep them.
                Err(_) => tokio::time::sleep(RETRY).await,
            }
        }
    });
}

/// Follows by the signed-in user's team (everyone, for admins). `utc_offset_minutes` is
/// the PC's offset east of UTC, so "today" is the local day.
#[tauri::command]
pub async fn follow_counts(state: State<'_, AppState>, utc_offset_minutes: i32) -> Result<FollowCounts, String> {
    let api = state.api.lock().await.clone();
    api.follow_counts(utc_offset_minutes).await.map_err(|e| match e {
        ApiError::Server { status: 404, .. } => "The following counter is not on the ARTIKA server yet.".to_string(),
        ApiError::Network(_) => "Can't reach the ARTIKA server. Check the internet connection.".to_string(),
        other => other.to_string(),
    })
}

/// The following report for one work day ("2026-12-09": 11:00 that day to 11:00 the next,
/// local time) for the signed-in user's team (everyone, for admins).
#[tauri::command]
pub async fn follow_report(state: State<'_, AppState>, date: String, utc_offset_minutes: i32) -> Result<FollowReport, String> {
    let api = state.api.lock().await.clone();
    api.follow_report(&date, utc_offset_minutes).await.map_err(|e| match e {
        ApiError::Server { status: 404, .. } => "The following report is not on the ARTIKA server yet.".to_string(),
        ApiError::Network(_) => "Can't reach the ARTIKA server. Check the internet connection.".to_string(),
        other => other.to_string(),
    })
}
