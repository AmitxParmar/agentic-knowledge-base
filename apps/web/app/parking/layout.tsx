/**
 * app/parking/layout.tsx
 * ----------------------
 * Purpose:    Keep one parking domain stream open across the parking routes.
 * Dependencies: features/parking/hooks/use-parking-stream
 * Scope:      Cache invalidation only; pages still render from HTTP queries.
 */

"use client";

import type { ReactNode } from "react";
import { useParkingStream } from "@/features/parking/hooks/use-parking-stream";

export default function ParkingLayout({ children }: { children: ReactNode }) {
  useParkingStream();
  return children;
}
