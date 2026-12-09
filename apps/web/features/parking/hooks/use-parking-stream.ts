/**
 * features/parking/hooks/use-parking-stream.ts
 * --------------------------------------------
 * Purpose:    Subscribe to the hub's parking domain stream through the
 *             same-origin proxy and invalidate TanStack Query caches when a
 *             reservation or action event arrives.
 * Dependencies: @tanstack/react-query, api/query-keys
 * Scope:      Parking prototype live freshness; polling remains the fallback.
 */

"use client";

import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { parkingKeys } from "@/features/parking/api/query-keys";

export type ParkingStreamStatus =
  | "connecting"
  | "live"
  | "reconnecting"
  | "unsupported";

export function useParkingStream(enabled = true): ParkingStreamStatus {
  const queryClient = useQueryClient();
  const [status, setStatus] = useState<ParkingStreamStatus>("connecting");

  useEffect(() => {
    if (!enabled) return;
    if (typeof window === "undefined" || typeof EventSource === "undefined") {
      setStatus("unsupported");
      return;
    }

    const source = new EventSource("/api/parking/stream");

    const onOpen = () => setStatus("live");
    const onEvent = () => {
      setStatus("live");
      // The events are small and the prototype has a handful of views. One
      // invalidation keeps availability, slot state, status and approvals
      // consistent without duplicating event-to-query mapping in the client.
      void queryClient.invalidateQueries({ queryKey: parkingKeys.all });
    };
    const onResync = () => {
      setStatus("live");
      void queryClient.invalidateQueries({ queryKey: parkingKeys.all });
    };
    const onError = () => setStatus("reconnecting");

    source.addEventListener("open", onOpen);
    source.addEventListener("reservation.updated", onEvent);
    source.addEventListener("action.updated", onEvent);
    source.addEventListener("incident.updated", onEvent);
    source.addEventListener("parking.event", onEvent);
    source.addEventListener("resync", onResync);
    source.addEventListener("error", onError);

    return () => {
      source.removeEventListener("open", onOpen);
      source.removeEventListener("reservation.updated", onEvent);
      source.removeEventListener("action.updated", onEvent);
      source.removeEventListener("incident.updated", onEvent);
      source.removeEventListener("parking.event", onEvent);
      source.removeEventListener("resync", onResync);
      source.removeEventListener("error", onError);
      source.close();
    };
  }, [enabled, queryClient]);

  return status;
}
