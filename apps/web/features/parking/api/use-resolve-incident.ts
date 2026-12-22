/**
 * features/parking/api/use-resolve-incident.ts
 * --------------------------------------------
 * Purpose:    Operator resolution of an incident.
 * Dependencies: @tanstack/react-query, client.ts, query-keys.ts
 * Scope:      Operator prototype page.
 */

"use client";

import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { Incident, IncidentResolution } from "@/features/parking/types";
import { requestJson } from "./client";
import { parkingKeys } from "./query-keys";

export interface ResolveRequest {
  id: string;
  resolution: IncidentResolution;
}

export function useResolveIncident() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ id, resolution }: ResolveRequest) =>
      requestJson<Incident>(
        `/api/parking/incidents/${encodeURIComponent(id)}/resolve`,
        {
          method: "POST",
          body: { resolution },
        },
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: parkingKeys.incidents });
    },
  });
}
