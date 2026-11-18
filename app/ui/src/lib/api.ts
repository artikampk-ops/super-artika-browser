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

export interface LivePage {
  key: string;
  kind: PageKind;
  id: number;
}

export interface PagesView {
  active: string | null;
  live: LivePage[];
}

export const pageKey = (userId: number, kind: PageKind, id: number) => (kind === 'x' ? `x-u${userId}-p${id}` : `d-u${userId}-a${id}`);

export const api = {
  startup: () => invoke<StartupView>('startup'),
  login: (username: string, password: string) => invoke<SessionView>('login', { username, password }),
  logout: () => invoke<void>('logout'),
  setPageBounds: (x: number, y: number, width: number, height: number) => invoke<void>('set_page_bounds', { x, y, width, height }),
  showHome: () => invoke<void>('show_home'),
  openProfile: (kind: PageKind, id: number) => invoke<void>('open_profile', { kind, id }),
  pageAction: (action: 'back' | 'forward' | 'reload') => invoke<void>('page_action', { action }),
};

export const events = {
  pages: (fn: (v: PagesView) => void): Promise<UnlistenFn> => listen<PagesView>('pages', e => fn(e.payload)),
  session: (fn: (v: SessionView) => void): Promise<UnlistenFn> => listen<SessionView>('session', e => fn(e.payload)),
  forcedLogout: (fn: (reason: string) => void): Promise<UnlistenFn> => listen<string>('forced-logout', e => fn(e.payload)),
  connection: (fn: (online: boolean) => void): Promise<UnlistenFn> => listen<boolean>('connection', e => fn(e.payload)),
  blocked: (fn: (url: string) => void): Promise<UnlistenFn> => listen<string>('blocked', e => fn(e.payload)),
};

export function errorText(error: unknown): string {
  return typeof error === 'string' ? error : error instanceof Error ? error.message : 'Something went wrong.';
}
