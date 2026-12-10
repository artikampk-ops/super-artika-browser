import type { Notice } from './api';

/** Which notifications are shown and popped up (Team Leader notification panel).
 *  mine: the signed-in user's own IDs; all: also every ID of their team (all rooms);
 *  id: one ID only (its profile key). X and Discord are switched separately. */
export interface NoticeFilter {
  mode: 'mine' | 'all' | 'id';
  id: string;
  x: boolean;
  discord: boolean;
}

const KEY = 'artika.noticeFilter';
const DEFAULT: NoticeFilter = { mode: 'all', id: '', x: true, discord: true };

export function loadNoticeFilter(): NoticeFilter {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    if (saved && typeof saved === 'object') {
      const mode = saved.mode === 'mine' || saved.mode === 'id' ? saved.mode : 'all';
      return { mode, id: typeof saved.id === 'string' ? saved.id : '', x: saved.x !== false, discord: saved.discord !== false };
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
  if (f.mode === 'mine') return n.owner === me;
  if (f.mode === 'id') return !f.id || n.key === f.id;
  return true;
}
