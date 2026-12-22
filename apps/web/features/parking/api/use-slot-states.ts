/**
 * features/parking/api/use-slot-states.ts
 * ---------------------------------------
 * Purpose:    Physical and logical state for every slot in the selected lot.
 * Dependencies: @tanstack/react-query, client.ts, query-keys.ts
 * Scope:      Parking availability page.
 */

"use client";

import { useQuery } from "@tanstack/react-query";
import type { SlotState } from "@/features/parking/types";
import { requestJson } from "./client";
import { parkingKeys } from "./query-keys";

export function useSlotStates(lotId: string | null) {
  return useQuery({
    queryKey: parkingKeys.slotStates(lotId),
    queryFn: ({ signal }) =>
      requestJson<SlotState[]>(
        `/api/parking/lots/${encodeURIComponent(lotId!)}/states`,
        { signal },
      ),
    enabled: Boolean(lotId),
    retry: false,
    staleTime: 5_000,
    refetchInterval: 5_000,
  });
}
