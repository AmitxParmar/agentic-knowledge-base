/**
 * features/parking/api/use-reservation-transition.ts
 * --------------------------------------------------
 * Purpose:    Confirm, cancel, check in or check out a reservation.
 * Dependencies: @tanstack/react-query, client.ts, query-keys.ts
 * Scope:      Reservation status page.
 */

"use client";

import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { Reservation, ReservationAction } from "@/features/parking/types";
import { requestJson } from "./client";
import { parkingKeys } from "./query-keys";

export interface TransitionRequest {
  id: string;
  action: ReservationAction;
}

export function useReservationTransition() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ id, action }: TransitionRequest) =>
      requestJson<Reservation>(
        `/api/parking/reservations/${encodeURIComponent(id)}/${action}`,
        { method: "POST" },
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: parkingKeys.all });
    },
  });
}
