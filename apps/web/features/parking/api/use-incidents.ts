/**
 * features/parking/api/use-incidents.ts
 * -------------------------------------
 * Purpose:    Operator incident queue.
 * Dependencies: @tanstack/react-query, client.ts, query-keys.ts
 * Scope:      Operator prototype page.
 */

"use client";

import { useQuery } from "@tanstack/react-query";
import type { Incident } from "@/features/parking/types";
import { requestJson } from "./client";
import { parkingKeys } from "./query-keys";

export function useIncidents(status: string | null = null) {
  return useQuery({
    queryKey: [...parkingKeys.incidents, status] as const,
    queryFn: ({ signal }) => {
      const query = new URLSearchParams({ limit: "50" });
      if (status) query.set("status", status);
      return requestJson<Incident[]>(`/api/parking/incidents?${query}`, {
        signal,
      });
    },
    retry: false,
    staleTime: 5_000,
    refetchInterval: 10_000,
  });
}
