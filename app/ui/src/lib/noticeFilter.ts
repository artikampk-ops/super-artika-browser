import type { Notice } from './api';

/** What a notification is about, from its text: a message, a follow, or anything else. */
export type NoticeType = 'message' | 'follow' | 'other';

export function noticeType(n: Notice): NoticeType {
  const text = `${n.title} ${n.body}`.toLowerCase();
  if (/followed you|follows you|followed back|started following/.test(text)) return 'follow';
  if (n.kind === 'discord' || /message|sent you|\bdm\b/.test(text)) return 'message';
  return 'other';
}

export const NOTICE_TYPE_LABEL: Record<NoticeType, string> = { message: 'Message', follow: 'Followed you', other: 'Notification' };

/** Which notifications are shown and popped up (Team Leader notification panel).
 *  mine: the signed-in user's own IDs; all: also every ID of their team (all rooms);
 *  id: one ID only (its profile key). X and Discord, and each type, are switched separately. */
export interface NoticeFilter {
  mode: 'mine' | 'all' | 'id';
  id: string;
  x: boolean;
  discord: boolean;
  message: boolean;
  follow: boolean;
  other: boolean;
}

const KEY = 'artika.noticeFilter';
const DEFAULT: NoticeFilter = { mode: 'all', id: '', x: true, discord: true, message: true, follow: true, other: true };

export function loadNoticeFilter(): NoticeFilter {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    if (saved && typeof saved === 'object') {
      const mode = saved.mode === 'mine' || saved.mode === 'id' ? saved.mode : 'all';
      const on = (k: string) => saved[k] !== false;
      return { mode, id: typeof saved.id === 'string' ? saved.id : '', x: on('x'), discord: on('discord'), message: on('message'), follow: on('follow'), other: on('other') };
    }
  } catch {
    /* the default */
  }
  return { ...DEFAULT };
}

export function saveNoticeFilter(f: NoticeFilter) {
  try {
    localStorage.setItem(KEY, JSON.stringify(f));
  } catch {
    /* kept for this run only */
  }
}

/** Whether `n` passes the filter for the signed-in user `me`. */
export function passesNoticeFilter(n: Notice, f: NoticeFilter, me: number): boolean {
  if (n.kind === 'x' ? !f.x : !f.discord) return false;
  if (!f[noticeType(n)]) return false;
  if (f.mode === 'mine') return n.owner === me;
  if (f.mode === 'id') return !f.id || n.key === f.id;
  return true;
}
