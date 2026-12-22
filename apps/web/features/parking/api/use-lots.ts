/**
 * features/parking/api/use-lots.ts
 * --------------------------------
 * Purpose:    Lot selector data.
 * Dependencies: @tanstack/react-query, client.ts, query-keys.ts
 * Scope:      Parking availability page.
 */

"use client";

import { useQuery } from "@tanstack/react-query";
import type { LotSummary } from "@/features/parking/types";
import { requestJson } from "./client";
import { parkingKeys } from "./query-keys";

export function useLots() {
  return useQuery({
    queryKey: parkingKeys.lots,
    queryFn: ({ signal }) =>
      requestJson<LotSummary[]>("/api/parking/lots", { signal }),
    retry: false,
    staleTime: 30_000,
  });
}
