/**
 * app/api/parking/reservations/route.ts
 * -------------------------------------
 * Purpose:    Same-origin proxy for the reservation list and hold endpoint.
 * Dependencies: lib/devicehub.ts
 * Scope:      Transport only; the hub validates the booking.
 */

import { proxyJson } from "@/lib/devicehub";

export const dynamic = "force-dynamic";

const FORWARDED = ["user_id", "status", "lot_id", "from", "to", "limit"] as const;

export async function GET(request: Request): Promise<Response> {
  const incoming = new URL(request.url).searchParams;
  const query = new URLSearchParams();

  for (const key of FORWARDED) {
    const value = incoming.get(key);
    if (value !== null) query.set(key, value);
  }

  const serialised = query.toString();
  return proxyJson(
    `/v1/parking/reservations${serialised ? `?${serialised}` : ""}`,
  );
}

export async function POST(request: Request): Promise<Response> {
  const body = await request.text();
  return proxyJson("/v1/parking/reservations", { method: "POST", body });
}
