/**
 * features/parking/api/use-actions.ts
 * -----------------------------------
 * Purpose:    Operator approval queue.
 * Dependencies: @tanstack/react-query, client.ts, query-keys.ts
 * Scope:      Operator prototype page.
 */

"use client";

import { useQuery } from "@tanstack/react-query";
import type { ActionRequest } from "@/features/parking/types";
import { requestJson } from "./client";
import { parkingKeys } from "./query-keys";

export function useActions(status: string | null = "pending_approval") {
  return useQuery({
    queryKey: parkingKeys.actions(status),
    queryFn: ({ signal }) => {
      const query = new URLSearchParams({ limit: "50" });
      if (status) query.set("status", status);
      return requestJson<ActionRequest[]>(`/api/parking/actions?${query}`, {
        signal,
      });
    },
    retry: false,
    staleTime: 5_000,
    refetchInterval: 10_000,
  });
}
