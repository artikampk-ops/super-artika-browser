// Role names and the hierarchy rules of the ARTIKA server (server/artika_admin.py:
// ROLE_RANK, PARENT_ROLES and the creator roles in _app_user_mutate). The server is the
// authority; these only decide which buttons and choices the screens offer.
import type { DirectoryUser, Role } from './api';

export const ROLE_LABEL: Record<string, string> = {
  super_admin: 'Super Admin',
  admin: 'Admin',
  sales_head: 'Sale Head',
  team_lead: 'Team Lead',
  assistant_team_lead: 'Assistant TL',
  employee: 'Employee',
};

export const ROLE_RANK: Record<string, number> = { employee: 0, assistant_team_lead: 1, team_lead: 2, sales_head: 3, admin: 4, super_admin: 5 };

const PARENT_ROLES: Record<string, string[]> = {
  sales_head: ['admin', 'super_admin'],
  team_lead: ['admin', 'super_admin', 'sales_head'],
  assistant_team_lead: ['team_lead'],
  employee: ['sales_head', 'team_lead', 'assistant_team_lead'],
};

/** The one account the server allows to be Sale Head. */
export const SALES_HEAD_USERNAME = 'ST-001SE01';

export const roleLabel = (role: Role) => ROLE_LABEL[role] ?? role;
export const isAdmin = (role: Role) => role === 'admin' || role === 'super_admin';
export const displayName = (u: { employee_name?: string | null; username: string }) => u.employee_name?.trim() || u.username;

/** Roles `actor` may give to people they create or edit. */
export function creatableRoles(actor: Role, username = ''): string[] {
  if (isAdmin(actor)) return [...(username.trim() === SALES_HEAD_USERNAME ? ['sales_head'] : []), 'team_lead', 'assistant_team_lead', 'employee'];
  if (actor === 'sales_head') return ['team_lead', 'assistant_team_lead', 'employee'];
  if (actor === 'team_lead') return ['assistant_team_lead', 'employee'];
  if (actor === 'assistant_team_lead') return ['employee'];
  return [];
}

/** Who a person with `role` may report to, among the people the actor can see. */
export function parentChoices(role: string, people: DirectoryUser[], editing?: DirectoryUser | null): DirectoryUser[] {
  const allowed = PARENT_ROLES[role] ?? [];
  return people.filter(p => allowed.includes(p.role) && p.id !== editing?.id);
}

export const canManage = (actor: Role) => creatableRoles(actor).length > 0;
export const canEdit = (actor: { id: number; role: Role }, target: DirectoryUser) =>
  target.id !== actor.id && !isAdmin(target.role) && creatableRoles(actor.role, target.username).includes(target.role);
export const canDelete = (actor: { id: number; role: Role }, target: DirectoryUser) => target.id !== actor.id && !isAdmin(target.role) && canManage(actor.role);
/** Lock/unlock and password reset need a higher rank than the target. */
export const outranks = (actor: { id: number; role: Role }, target: DirectoryUser) =>
  target.id !== actor.id && (ROLE_RANK[target.role] ?? 99) < (ROLE_RANK[actor.role] ?? -1);

/** Admins first, then by rank (highest first), then by name. */
export function byRank(a: DirectoryUser, b: DirectoryUser) {
  return (ROLE_RANK[b.role] ?? -1) - (ROLE_RANK[a.role] ?? -1) || displayName(a).localeCompare(displayName(b));
}
