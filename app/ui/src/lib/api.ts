// Typed wrappers around the Rust commands in app/src-tauri/src/main.rs.
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

export type Role = 'super_admin' | 'admin' | 'sales_head' | 'team_lead' | 'assistant_team_lead' | 'employee' | string;

export interface User {
  id: number;
  username: string;
  employee_name?: string | null;
  role: Role;
  parent_id?: number | null;
}

export interface Profile {
  id: number;
  name: string;
}

export interface DiscordAccount {
  id: number;
  user_id: number;
  name: string;
}

export interface Workspace {
  user_id: number;
  actor_role: Role;
  username: string;
  employee_name?: string | null;
  maintenance: boolean;
  profiles: Profile[];
  discord_accounts: DiscordAccount[];
}

export interface SessionView {
  user: User;
  workspace: Workspace;
}

export interface StartupView {
  version: string;
  server: string;
  device_id: string | null;
  device_error: string | null;
  session: SessionView | null;
  offline: boolean;
}

export type PageKind = 'x' | 'discord';

/** A tab: one page of one profile. Only a few tabs are live; the rest reload when shown. */
export interface TabView {
  id: number;
  /** The profile's storage key, e.g. x-u3-p12. */
  key: string;
  kind: PageKind;
  /** X profile id or Discord account id. */
  profile: number;
  /** Whose workspace the profile belongs to. */
  owner: number;
  url: string;
  title: string;
  live: boolean;
  /** Page zoom of the tab's site, 1 = 100%. */
  zoom: number;
}

/** A person the signed-in user can see (everyone for admins, else their own team). */
/** One X profile or Discord account for the ID search bars. */
export interface IndexEntry {
  kind: PageKind;
  profile: number;
  name: string;
  owner: number;
  owner_username: string;
  owner_name: string | null;
  owner_role: string;
}

export interface DirectoryUser {
  id: number;
  username: string;
  employee_name?: string | null;
  role: Role;
  application_role?: string | null;
  parent_id?: number | null;
  maintenance: boolean;
  online: boolean;
  created_at?: string | null;
  /** Admins only ("" for others). */
  phone?: string | null;
}

export interface FollowCounts {
  total: number;
  today: number;
  members: { user_id: number; total: number; today: number }[];
  /** Days with follows in the last 14, oldest first ("2026-12-09"). */
  days: { day: string; count: number }[];
  /** Per person and X ID: total, today and the last follow (seconds since 1970). */
  profiles?: { user_id: number; profile_id: number | null; name: string; total: number; today: number; last_at: number | null }[];
}

/** One work day's following report (11:00 that day to 11:00 the next, local time). */
export interface FollowReport {
  date: string;
  start: number;
  end: number;
  total: number;
  members: {
    user_id: number;
    /** The agent code. */
    username: string;
    employee_name: string;
    role: Role;
    /** "ST-001" for ST-001SE01; "" when the username has none. */
    room: string;
    team_lead_id: number | null;
    total: number;
    profiles: { profile_id: number | null; name: string; count: number; last_at?: number | null }[];
  }[];
  rooms: { room: string; total: number }[];
  team_leads: { user_id: number; username: string; employee_name: string }[];
}


/** The central record of one X profile (Accounts panel). Secrets are only flagged. */
export interface AccountRecord {
  profile_id: number;
  name: string;
  type: 'Active' | 'Reserve' | 'Deleted';
  agents: { user_id: number; username: string; employee_name: string; room: string }[];
  x_username: string;
  discord_username: string;
  has_x_password: boolean;
  has_discord_password: boolean;
  has_2fa: boolean;
  status: string;
  updated_at: number;
}

export interface AccountsView {
  accounts: AccountRecord[];
  statuses: string[];
  can_edit: boolean;
  sheet: { configured: boolean; service_account: string; last_sync: number; rows: number; error: string };
}

export interface AccountSecrets {
  x_username: string;
  discord_username: string;
  x_password: string;
  discord_password: string;
  totp_secret: string;
  /** The current 2FA code and how many seconds it stays valid. */
  code: string | null;
  code_seconds: number | null;
}

export interface AccountChanges {
  x_username?: string;
  x_password?: string;
  discord_username?: string;
  discord_password?: string;
  totp_secret?: string;
  status?: string;
}
export interface AdminProfile {
  id: number;
  name: string;
  user_ids: number[];
}

export interface AdminData {
  users: DirectoryUser[];
  profiles: AdminProfile[];
  discord_accounts: DiscordAccount[];
}

export type UserAction =
  | { action: 'create-user'; username: string; employee_name: string; password: string; role: string; parent_id: number | null; phone?: string }
  | { action: 'update-user'; user_id: number; username: string; employee_name: string; role: string; parent_id: number | null; phone?: string }
  | { action: 'delete-user'; user_id: number }
  | { action: 'maintenance'; user_id: number; locked: boolean }
  | { action: 'reset-password'; user_id: number; password: string; current_password?: string | null };

export type AdminAction =
  | { action: 'profile'; id?: number | null; name: string; user_ids?: number[] }
  | { action: 'delete-profile'; id: number }
  | { action: 'assign'; profile_id: number; user_ids: number[] }
  | { action: 'discord-account'; user_id: number; id?: number | null; name: string }
  | { action: 'delete-discord-account'; user_id: number; id: number };

export interface ActionResult {
  success: boolean;
  id?: number | null;
  message?: string | null;
}

/** A file a page downloaded: opened in its program, or shown in the Downloads folder. */
export interface DownloadView {
  name: string;
  opened: boolean;
  success: boolean;
}

export interface PagesView {
  /** The shown tab, or null for Home and the other shell screens. */
  active: number | null;
  tabs: TabView[];
  /** A closed tab can be brought back (Ctrl+Shift+T). */
  can_reopen: boolean;
}

export interface Notice {
  id: number;
  key: string;
  kind: PageKind;
  profile: number;
  owner: number;
  title: string;
  body: string;
  /** Milliseconds since 1970. */
  at: number;
  read: boolean;
  /** From a team member's ID (team leaders, sales heads, admins), with their name, the
   *  ID's name and their room. */
  team: boolean;
  owner_name: string;
  profile_name: string;
  room: string;
  /** The agent's team leader (team notices). */
  team_lead_id: number | null;
  team_lead: string;
}

export interface InboxView {
  items: Notice[];
  /** Unread count per profile key, as X or Discord shows it. */
  counts: Record<string, number>;
}

/** A super admin's saved X/Discord login (the password is only revealed on request). */
export interface SavedLogin {
  service: PageKind;
  profile: number;
  username: string;
}

/** A newer version, downloaded and verified, waiting for a restart. */
export interface UpdateReady {
  version: string;
  notes?: string | null;
}

export interface TransferProgress {
  done: number;
  total: number;
  sent: number;
  failed: string[];
}

export const pageKey = (userId: number, kind: PageKind, id: number) => (kind === 'x' ? `x-u${userId}-p${id}` : `d-u${userId}-a${id}`);

export const api = {
  startup: () => invoke<StartupView>('startup'),
  login: (username: string, password: string) => invoke<SessionView>('login', { username, password }),
  logout: () => invoke<void>('logout'),
  setPageBounds: (x: number, y: number, width: number, height: number, ratio: number) => invoke<void>('set_page_bounds', { x, y, width, height, ratio }),
  showHome: () => invoke<void>('show_home'),
  openProfile: (kind: PageKind, id: number, owner?: number) => invoke<void>('open_profile', { kind, id, owner: owner ?? null }),
  pageAction: (action: 'back' | 'forward' | 'reload' | 'chat' | 'image-pick') => invoke<void>('page_action', { action }),
  /** Zooms the shown tab's site; the new level arrives with the pages event. */
  zoomPage: (direction: 'in' | 'out' | 'reset') => invoke<number>('zoom_page', { direction }).then(() => {}),
  showTab: (id: number) => invoke<void>('show_tab', { id }),
  closeTab: (id: number) => invoke<void>('close_tab', { id }),
  reopenTab: () => invoke<void>('reopen_tab'),
  openInProfile: (kind: PageKind, id: number, owner?: number) => invoke<void>('open_in_profile', { kind, id, owner: owner ?? null }),
  moveTab: (id: number, target: number, after: boolean) => invoke<void>('move_tab', { id, target, after }),
  newTab: (url?: string) => invoke<void>('new_tab', { url: url ?? null }),
  cycleTab: (forward: boolean) => invoke<void>('cycle_tab', { forward }),
  navigate: (address: string) => invoke<void>('navigate', { address }),
  inbox: () => invoke<InboxView>('inbox'),
  inboxRead: (id?: number) => invoke<void>('inbox_read', { id: id ?? null }),
  inboxDismiss: (id: number) => invoke<void>('inbox_dismiss', { id }),
  inboxClear: () => invoke<void>('inbox_clear'),
  /** Admins: send a profile's sign-in (as stored on this PC) to the person's devices. */
  sendSession: (kind: PageKind, owner: number, profile: number, withLogin = false) => invoke<{ devices: number }>('send_session', { kind, owner, profile, withLogin }),
  /** Moves an X profile to agent `to` or to Reserve Accounts (`to` null), taking its sign-in along. Rejects with "NO_SIGN_IN" when this PC cannot reach one. */
  moveProfile: (profile: number, to: number | null, withoutSignIn = false) => invoke<{ signed_in: boolean; devices: number; note?: string | null }>('move_profile', { profile, to, withoutSignIn }),
  /** Signs out, then clears caches and non-X/Discord cookies in every profile. */
  runBooster: () => invoke<{ profiles: number; failed: number; cookies_removed: number }>('run_booster'),
  reportActivity: () => invoke<void>('report_activity'),
  sendAllSessions: (owner: number, withLogin = false, service?: PageKind) => invoke<TransferProgress>('send_all_sessions', { owner, withLogin, service: service ?? null }),
  savedLogins: () => invoke<SavedLogin[]>('list_saved_logins'),
  revealSavedLogin: (service: PageKind, profile: number) => invoke<string>('reveal_saved_login', { service, profile }),
  saveLogin: (service: PageKind, profile: number, username: string, password: string, totp = '') => invoke<void>('save_login', { service, profile, username, password, totp: totp || null }),
  forgetLogin: (service: PageKind, profile: number) => invoke<void>('forget_login', { service, profile }),
  accounts: () => invoke<AccountsView>('accounts'),
  accountHistory: (profile: number) => invoke<{ at: number; actor: string; action: string; details: string }[]>('account_history', { profile }),
  saveAccount: (profile: number, changes: AccountChanges) => invoke<void>('save_account', { profile, changes }),
  revealAccount: (profile: number) => invoke<AccountSecrets>('reveal_account', { profile }),
  toggleIdManager: () => invoke<void>('toggle_id_manager'),
  updateReady: () => invoke<UpdateReady | null>('update_ready'),
  installUpdate: () => invoke<void>('install_update'),
  focusMain: () => invoke<void>('focus_main'),
  currentView: () => invoke<SessionView | null>('current_view'),
  closeProfile: (key: string) => invoke<void>('close_profile', { key }),
  pagesView: () => invoke<void>('pages_view'),
  teamUsers: () => invoke<DirectoryUser[]>('team_users'),
  adminData: () => invoke<AdminData>('admin_data'),
  /** Follows by the signed-in user's team (everyone, for admins); "today" is the PC's local day. */
  followCounts: () => invoke<FollowCounts>('follow_counts', { utcOffsetMinutes: -new Date().getTimezoneOffset() }),
  /** The following report for the work day starting at 11:00 on `date` (YYYY-MM-DD). */
  followReport: (date: string) => invoke<FollowReport>('follow_report', { date, utcOffsetMinutes: -new Date().getTimezoneOffset() }),
  saveExport: (name: string, text: string) => invoke<string>('save_export', { name, text }),
  desktopNotify: (title: string, body: string) => invoke<void>('desktop_notify', { title, body }),
  restoreTabs: () => invoke<number>('restore_closed_tabs'),
  imageSearchUpload: (name: string, mime: string, data: string) => invoke<void>('image_search_upload', { name, mime, data }),
  userWorkspace: (userId: number) => invoke<Workspace>('user_workspace', { userId }),
  /** Every X profile and Discord account the signed-in user can reach (own, branch, or all for admins). */
  searchIndex: () => invoke<IndexEntry[]>('search_index'),
  userAction: (action: UserAction) => invoke<ActionResult>('user_action', { action }),
  adminAction: (action: AdminAction) => invoke<ActionResult>('admin_action', { action }),
};

export const events = {
  pages: (fn: (v: PagesView) => void): Promise<UnlistenFn> => listen<PagesView>('pages', e => fn(e.payload)),
  session: (fn: (v: SessionView) => void): Promise<UnlistenFn> => listen<SessionView>('session', e => fn(e.payload)),
  forcedLogout: (fn: (reason: string) => void): Promise<UnlistenFn> => listen<string>('forced-logout', e => fn(e.payload)),
  connection: (fn: (online: boolean) => void): Promise<UnlistenFn> => listen<boolean>('connection', e => fn(e.payload)),
  blocked: (fn: (url: string) => void): Promise<UnlistenFn> => listen<string>('blocked', e => fn(e.payload)),
  updateReady: (fn: (v: UpdateReady) => void): Promise<UnlistenFn> => listen<UpdateReady>('update-ready', e => fn(e.payload)),
  transferProgress: (fn: (v: TransferProgress) => void): Promise<UnlistenFn> => listen<TransferProgress>('transfer-progress', e => fn(e.payload)),
  download: (fn: (v: DownloadView) => void): Promise<UnlistenFn> => listen<DownloadView>('download', e => fn(e.payload)),
  inbox: (fn: (v: InboxView) => void): Promise<UnlistenFn> => listen<InboxView>('inbox', e => fn(e.payload)),
  noticePopup: (fn: (n: Notice) => void): Promise<UnlistenFn> => listen<Notice>('notice-popup', e => fn(e.payload)),
  /** A shortcut pressed inside a page: home, address, profile-1..9. */
  shortcut: (fn: (name: string) => void): Promise<UnlistenFn> => listen<string>('shortcut', e => fn(e.payload)),
};

export function errorText(error: unknown): string {
  return typeof error === 'string' ? error : error instanceof Error ? error.message : 'Something went wrong.';
}
