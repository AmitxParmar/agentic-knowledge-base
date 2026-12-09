/**
 * features/parking/api/use-reservation.ts
 * ---------------------------------------
 * Purpose:    One reservation with its slot and lot names.
 * Dependencies: @tanstack/react-query, client.ts, query-keys.ts
 * Scope:      Reservation status page; SSE invalidation plus polling fallback.
 */

"use client";

import { useQuery } from "@tanstack/react-query";
import type { ReservationView } from "@/features/parking/types";
import { requestJson } from "./client";
import { parkingKeys } from "./query-keys";

export function useReservation(id: string) {
  return useQuery({
    queryKey: parkingKeys.reservation(id),
    queryFn: ({ signal }) =>
      requestJson<ReservationView>(
        `/api/parking/reservations/${encodeURIComponent(id)}`,
        { signal },
      ),
    enabled: id.length > 0,
    retry: false,
    staleTime: 3_000,
    refetchInterval: 5_000,
  });
}
