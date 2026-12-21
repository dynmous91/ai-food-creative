const LANGUAGE = 'id-ID';

/** Today in this time zone, as 2026-12-31. */
export const isoDate = (date: Date): string =>
  `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;

export function addDays(iso: string, days: number): string {
  const [year, month, day] = iso.split('-').map(Number) as [number, number, number];
  return isoDate(new Date(year, month - 1, day + days));
}

const asDate = (iso: string): Date => new Date(`${iso}T00:00:00`);

export const longDate = (iso: string): string =>
  asDate(iso).toLocaleDateString(LANGUAGE, { weekday: 'long', day: 'numeric', month: 'long' });

export const monthName = (iso: string): string =>
  asDate(iso).toLocaleDateString(LANGUAGE, { month: 'long', year: 'numeric' });

export const moment = (iso: string): string =>
  new Date(iso).toLocaleString(LANGUAGE, { dateStyle: 'medium', timeStyle: 'short' });

export const minutes = (value: number | null | undefined): string => (value ? `${value} menit` : 'waktu tidak disebutkan');

/** The weeks of a month, Monday first, with empty places before and after it. */
export function weeksOf(iso: string): (string | null)[][] {
  const first = `${iso.slice(0, 7)}-01`;
  const before = (asDate(first).getDay() + 6) % 7;
  const days: (string | null)[] = Array<null>(before).fill(null);
  for (let day = first; day.slice(0, 7) === first.slice(0, 7); day = addDays(day, 1)) days.push(day);
  while (days.length % 7) days.push(null);
  return Array.from({ length: days.length / 7 }, (_, week) => days.slice(week * 7, week * 7 + 7));
}

/** Unaccounted source rows; negative values also indicate a mismatch. */
export function rowBalance(run: { rows_read: number; rows_loaded: number; set_aside: number; left_out: number }): number {
  return run.rows_read - run.rows_loaded - run.set_aside - run.left_out;
}

export function ageHours(iso: string, now = Date.now()): number {
  return Math.max(0, Math.floor((now - new Date(iso).getTime()) / 3_600_000));
}
