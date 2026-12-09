/**
 * features/parking/api/use-action-decision.ts
 * -------------------------------------------
 * Purpose:    Human approval or rejection. The proxy attaches the operator
 *             token server-side; the browser never sees it.
 * Dependencies: @tanstack/react-query, client.ts, query-keys.ts
 * Scope:      Operator prototype page.
 */

"use client";

import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { DecisionResponse } from "@/features/parking/types";
import { requestJson } from "./client";
import { parkingKeys } from "./query-keys";

export interface DecisionRequest {
  id: string;
  decision: "approved" | "rejected";
  note?: string;
}

export function useActionDecision() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ id, decision, note }: DecisionRequest) =>
      requestJson<DecisionResponse>(
        `/api/parking/actions/${encodeURIComponent(id)}/decision`,
        {
          method: "POST",
          body: { decision, note },
        },
      ),
    onSuccess: () => {
      // Approval can change a slot's lifecycle and open/close an incident.
      void queryClient.invalidateQueries({ queryKey: parkingKeys.all });
    },
  });
}
