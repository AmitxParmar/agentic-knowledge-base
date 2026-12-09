/**
 * features/parking/utils/time.ts
 * ------------------------------
 * Purpose:    Local datetime-input values and the ISO strings the hub expects.
 * Dependencies: none
 * Scope:      Parking booking and status views.
 */

function toInputValue(date: Date): string {
  const pad = (value: number) => String(value).padStart(2, "0");
  return [
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`,
    `${pad(date.getHours())}:${pad(date.getMinutes())}`,
  ].join("T");
}

/** Next full hour plus two hours, rounded to the minute. */
export function defaultWindow(): { start: string; end: string } {
  const start = new Date();
  start.setSeconds(0, 0);
  start.setMinutes(0);
  start.setHours(start.getHours() + 1);

  const end = new Date(start);
  end.setHours(end.getHours() + 2);

  return { start: toInputValue(start), end: toInputValue(end) };
}

export function toIso(local: string): string | null {
  if (!local) return null;
  const date = new Date(local);
  if (Number.isNaN(date.getTime())) return null;
  return date.toISOString();
}

export function isValidWindow(startLocal: string, endLocal: string): boolean {
  const start = toIso(startLocal);
  const end = toIso(endLocal);
  if (!start || !end) return false;
  return new Date(end).getTime() > new Date(start).getTime();
}

export function formatDateTime(iso: string | null): string {
  if (!iso) return "—";
  return new Date(iso).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function formatTime(iso: string | null): string {
  if (!iso) return "—";
  return new Date(iso).toLocaleTimeString(undefined, {
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function formatWindow(startsAt: string, endsAt: string): string {
  return `${formatDateTime(startsAt)} – ${formatTime(endsAt)}`;
}

export function formatRelative(iso: string | null): string {
  if (!iso) return "—";
  const milliseconds = new Date(iso).getTime() - Date.now();
  const minutes = Math.round(milliseconds / 60_000);

  if (Math.abs(minutes) < 1) return "now";
  if (minutes > 0) return `in ${minutes} min`;
  return `${Math.abs(minutes)} min ago`;
}
