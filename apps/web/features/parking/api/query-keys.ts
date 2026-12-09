/**
 * features/parking/api/query-keys.ts
 * ----------------------------------
 * Purpose:    One place for cache keys so mutations invalidate exactly the
 *             parking views they change.
 * Dependencies: none
 * Scope:      TanStack Query keys.
 */

export const parkingKeys = {
  all: ["parking"] as const,
  lots: ["parking", "lots"] as const,
  availability: (lotId: string | null, from: string | null, to: string | null) =>
    ["parking", "availability", lotId, from, to] as const,
  slotStates: (lotId: string | null) =>
    ["parking", "slot-states", lotId] as const,
  reservations: ["parking", "reservations"] as const,
  reservation: (id: string) => ["parking", "reservation", id] as const,
  incidents: ["parking", "incidents"] as const,
  actions: (status: string | null) =>
    ["parking", "actions", status] as const,
};
