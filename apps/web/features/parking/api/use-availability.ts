/**
 * features/parking/api/use-availability.ts
 * ----------------------------------------
 * Purpose:    Slot availability for the selected lot and booking window.
 * Dependencies: @tanstack/react-query, client.ts, query-keys.ts
 * Scope:      Parking availability page; SSE invalidation plus polling fallback.
 */

"use client";

import { useQuery } from "@tanstack/react-query";
import type { SlotAvailability } from "@/features/parking/types";
import { requestJson } from "./client";
import { parkingKeys } from "./query-keys";

export function useAvailability(
  lotId: string | null,
  from: string | null,
  to: string | null,
) {
  return useQuery({
    queryKey: parkingKeys.availability(lotId, from, to),
    queryFn: ({ signal }) => {
      const query = new URLSearchParams({
        lot_id: lotId!,
        from: from!,
        to: to!,
      });
      return requestJson<SlotAvailability[]>(
        `/api/parking/availability?${query.toString()}`,
        { signal },
      );
    },
    enabled: Boolean(lotId && from && to),
    retry: false,
    staleTime: 5_000,
    refetchInterval: 10_000,
  });
}
