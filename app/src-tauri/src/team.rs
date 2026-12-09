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

// ---------------- managers' teams and search ----------------

/// Sales heads, team leads and assistant team leads: they receive the sign-ins sent for
/// their whole branch, and search it.
pub fn is_manager(role: &str) -> bool {
    matches!(role, "sales_head" | "team_lead" | "assistant_team_lead")
}

/// The signed-in manager's branch and each member's workspace (the server lists only the
/// branch, and refuses workspaces outside it).
pub async fn fetch_team(api: &Client, me: i64) -> Result<(Vec<DirectoryUser>, Vec<(i64, Workspace)>), ApiError> {
    let users: Vec<DirectoryUser> = api.users().await?.into_iter().filter(|u| u.id != me).collect();
    let mut workspaces = Vec::with_capacity(users.len());
    for user in &users {
        match api.workspace(Some(user.id)).await {
            Ok(ws) => workspaces.push((user.id, ws)),
            // A member who was just moved or deleted: leave them out this time.
            Err(ApiError::Forbidden { .. }) | Err(ApiError::Rejected { .. }) => {}
            Err(e) => return Err(e),
        }
    }
    Ok((users, workspaces))
}

/// Keeps a fetched team in the session (only if the same user is still signed in).
pub fn store_team(state: &AppState, me: i64, users: Vec<DirectoryUser>, workspaces: Vec<(i64, Workspace)>) {
    let mut s = state.session.lock().unwrap();
    if s.current.as_ref().map(|c| c.user.id) != Some(me) {
        return;
    }
    let members: std::collections::HashSet<i64> = users.iter().map(|u| u.id).collect();
    s.viewed.retain(|id, _| members.contains(id));
    for (id, ws) in workspaces {
        s.viewed.insert(id, ws);
    }
    s.team = users;
}

/// One X profile or Discord account the signed-in user can reach, for the search bars.
#[derive(Clone, serde::Serialize)]
pub struct IndexEntry {
    pub kind: String,
    pub profile: i64,
    pub name: String,
    pub owner: i64,
    pub owner_username: String,
    pub owner_name: Option<String>,
    pub owner_role: String,
}

fn entries_of(ws: &Workspace, owner: &DirectoryUser, out: &mut Vec<IndexEntry>) {
    let entry = |kind: &str, profile: i64, name: &str| IndexEntry {
        kind: kind.into(),
        profile,
        name: name.into(),
        owner: owner.id,
        owner_username: owner.username.clone(),
        owner_name: owner.employee_name.clone(),
        owner_role: owner.role.clone(),
    };
    out.extend(ws.profiles.iter().map(|p| entry("x", p.id, &p.name)));
    if ws.discord_accounts.is_empty() {
        out.push(entry("discord", 0, "Discord"));
    } else {
        out.extend(ws.discord_accounts.iter().map(|a| entry("discord", a.id, &a.name)));
    }
}

/// Every X profile and Discord account in the signed-in user's reach: their own; a
/// manager's whole branch; everyone's for admins. The UI filters it as people type.
#[tauri::command]
pub async fn search_index(state: State<'_, AppState>) -> Result<Vec<IndexEntry>, String> {
    let (me, role, own) = {
        let s = state.session.lock().unwrap();
        let c = s.current.as_ref().ok_or("Not signed in")?;
        (c.user.clone(), c.user.role.clone(), c.workspace.clone())
    };
    let me_entry = DirectoryUser { id: me.id, username: me.username.clone(), employee_name: me.employee_name.clone(), role: role.clone(), application_role: None, parent_id: me.parent_id, maintenance: false, online: true, created_at: None, phone: None };
    let mut out = Vec::new();
    entries_of(&own, &me_entry, &mut out);
    if matches!(role.as_str(), "admin" | "super_admin") {
        let data = client(&state).await.admin_data().await.map_err(describe)?;
        let users: std::collections::HashMap<i64, &DirectoryUser> = data.users.iter().map(|u| (u.id, u)).collect();
        for p in &data.profiles {
            for uid in &p.user_ids {
                if let (Some(u), true) = (users.get(uid), *uid != me.id) {
                    out.push(IndexEntry { kind: "x".into(), profile: p.id, name: p.name.clone(), owner: u.id, owner_username: u.username.clone(), owner_name: u.employee_name.clone(), owner_role: u.role.clone() });
                }
            }
        }
        let mut with_accounts = std::collections::HashSet::new();
        for a in &data.discord_accounts {
            with_accounts.insert(a.user_id);
            if let (Some(u), true) = (users.get(&a.user_id), a.user_id != me.id) {
                out.push(IndexEntry { kind: "discord".into(), profile: a.id, name: a.name.clone(), owner: u.id, owner_username: u.username.clone(), owner_name: u.employee_name.clone(), owner_role: u.role.clone() });
            }
        }
        for u in data.users.iter().filter(|u| u.id != me.id && !with_accounts.contains(&u.id)) {
            out.push(IndexEntry { kind: "discord".into(), profile: 0, name: "Discord".into(), owner: u.id, owner_username: u.username.clone(), owner_name: u.employee_name.clone(), owner_role: u.role.clone() });
        }
    } else if is_manager(&role) {
        let have_team = !state.session.lock().unwrap().team.is_empty();
        if !have_team {
            let api = client(&state).await;
            let (users, workspaces) = fetch_team(&api, me.id).await.map_err(describe)?;
            store_team(&state, me.id, users, workspaces);
        }
        let s = state.session.lock().unwrap();
        for u in &s.team {
            if let Some(ws) = s.viewed.get(&u.id) {
                entries_of(ws, u, &mut out);
            }
        }
    }
    Ok(out)
}
