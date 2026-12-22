/**
 * features/parking/hooks/use-booking-window.ts
 * --------------------------------------------
 * Purpose:    Owns the datetime-local window and derives the validated ISO
 *             values used by the availability query and hold mutation.
 * Dependencies: react, utils/time.ts
 * Scope:      Parking booking flow.
 */

"use client";

import { useMemo, useState } from "react";
import {
  defaultWindow,
  isValidWindow,
  toIso,
} from "@/features/parking/utils/time";

export function useBookingWindow() {
  const initial = useMemo(() => defaultWindow(), []);
  const [startLocal, setStartLocal] = useState(initial.start);
  const [endLocal, setEndLocal] = useState(initial.end);

  const validWindow = isValidWindow(startLocal, endLocal);
  const startIso = validWindow ? toIso(startLocal) : null;
  const endIso = validWindow ? toIso(endLocal) : null;

  return {
    startLocal,
    endLocal,
    startIso,
    endIso,
    validWindow,
    setStart: setStartLocal,
    setEnd: setEndLocal,
  };
}
