/**
 * features/parking/api/use-reservations.ts
 * ----------------------------------------
 * Purpose:    Recent reservation list for returning to a status page.
 * Dependencies: @tanstack/react-query, client.ts, query-keys.ts
 * Scope:      Parking availability page.
 */

"use client";

import { useQuery } from "@tanstack/react-query";
import type { ReservationView } from "@/features/parking/types";
import { requestJson } from "./client";
import { parkingKeys } from "./query-keys";

export function useReservations(limit = 12) {
  return useQuery({
    queryKey: parkingKeys.reservations,
    queryFn: ({ signal }) =>
      requestJson<ReservationView[]>(
        `/api/parking/reservations?limit=${limit}`,
        { signal },
      ),
    retry: false,
    staleTime: 5_000,
    refetchInterval: 10_000,
  });
}
