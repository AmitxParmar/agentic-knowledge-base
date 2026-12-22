/**
 * features/parking/api/use-hold.ts
 * --------------------------------
 * Purpose:    Create a temporary hold. The caller generates the idempotency
 *             key so a retry cannot silently become a second booking.
 * Dependencies: @tanstack/react-query, client.ts, query-keys.ts
 * Scope:      Parking booking flow.
 */

"use client";

import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { HoldRequest, Reservation } from "@/features/parking/types";
import { requestJson } from "./client";
import { parkingKeys } from "./query-keys";

export function useHold() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (request: HoldRequest) =>
      requestJson<Reservation>("/api/parking/reservations", {
        method: "POST",
        body: request,
      }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: parkingKeys.all });
    },
  });
}
