//! The People and Profiles screens: managers see and manage their team, admins see and
//! manage everyone plus profiles and Discord accounts. The server enforces every rule
//! (who may create, edit, lock or delete whom); these commands only pass requests on and
//! keep the local state in step.

use crate::{close_owner_pages, prune_pages, workspace_changed, AppState};
use artika_api::{ActionResult, AdminAction, AdminData, ApiError, Client, DirectoryUser, UserAction, Workspace};
use tauri::{AppHandle, State};

/// A copy of the signed-in client, so slow admin calls don't hold up other requests.
async fn client(state: &State<'_, AppState>) -> Client {
    state.api.lock().await.clone()
}

fn describe(error: ApiError) -> String {
    match error {
        ApiError::Rejected { message } => message,
        ApiError::Forbidden { .. } => "You don't have access to this.".into(),
        ApiError::Unauthorized { .. } | ApiError::NotSignedIn => "You are signed out. Sign in again.".into(),
        ApiError::Network(_) => "Can't reach the ARTIKA server. Check the internet connection.".into(),
        ApiError::RateLimited { .. } => "Too many requests. Wait a moment and try again.".into(),
        other => other.to_string(),
    }
}

/// The people the signed-in user may see: everyone for admins, otherwise their own team.
#[tauri::command]
pub async fn team_users(state: State<'_, AppState>) -> Result<Vec<DirectoryUser>, String> {
    client(&state).await.users().await.map_err(describe)
}

/// Users, profiles with assignments and Discord accounts (admins only).
#[tauri::command]
pub async fn admin_data(state: State<'_, AppState>) -> Result<AdminData, String> {
    client(&state).await.admin_data().await.map_err(describe)
}

/// Another user's workspace (their profiles and Discord accounts). The server allows it
/// for admins and for that user's managers. Afterwards their profiles can be opened here.
#[tauri::command]
pub async fn user_workspace(app: AppHandle, state: State<'_, AppState>, user_id: i64) -> Result<Workspace, String> {
    let workspace = client(&state).await.workspace(Some(user_id)).await.map_err(describe)?;
    let own = {
        let mut s = state.session.lock().unwrap();
        let own = s.current.as_ref().is_some_and(|c| c.user.id == user_id);
        if !own {
            s.viewed.insert(user_id, workspace.clone());
        }
        own
    };
    if own {
        workspace_changed(&app, workspace.clone());
    } else {
        prune_pages(&app, &workspace);
    }
    Ok(workspace)
}

#[tauri::command]
pub async fn user_action(app: AppHandle, state: State<'_, AppState>, action: UserAction) -> Result<ActionResult, String> {
    let api = client(&state).await;
    let result = api.user_action(&action).await.map_err(describe)?;
    if let UserAction::DeleteUser { user_id } = action {
        forget(&app, &state, user_id);
    }
    Ok(result)
}

#[tauri::command]
pub async fn admin_action(app: AppHandle, state: State<'_, AppState>, action: AdminAction) -> Result<ActionResult, String> {
    let api = client(&state).await;
    let result = api.admin_action(&action).await.map_err(describe)?;
    // Assignments may have changed the signed-in user's own profiles, or those of a team
    // member whose page is open here: apply that at once rather than at the next check.
    if let Ok(workspace) = api.workspace(None).await {
        workspace_changed(&app, workspace);
    }
    for owner in open_team_owners(&state) {
        match api.workspace(Some(owner)).await {
            Ok(workspace) => {
                state.session.lock().unwrap().viewed.insert(owner, workspace.clone());
                prune_pages(&app, &workspace);
            }
            Err(ApiError::Forbidden { .. }) => forget(&app, &state, owner),
            Err(_) => {}
        }
    }
    Ok(result)
}

/// Other people who have tabs here (shown or suspended).
fn open_team_owners(state: &State<'_, AppState>) -> Vec<i64> {
    let me = state.session.lock().unwrap().current.as_ref().map(|c| c.user.id);
    let mut owners: Vec<i64> = state.pages.lock().unwrap().tabs.all().iter().map(|t| t.owner).filter(|o| Some(*o) != me).collect();
    owners.sort_unstable();
    owners.dedup();
    owners
}

/// A deleted user: close their pages and drop their workspace.
fn forget(app: &AppHandle, state: &State<'_, AppState>, user_id: i64) {
    state.session.lock().unwrap().viewed.remove(&user_id);
    close_owner_pages(app, user_id);
}
