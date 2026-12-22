/**
 * app/api/parking/availability/route.ts
 * -------------------------------------
 * Purpose:    Same-origin proxy for `GET /v1/parking/availability`.
 *             Only the documented query parameters are forwarded, so the
 *             browser cannot inject arbitrary hub filters.
 * Dependencies: lib/devicehub.ts
 * Scope:      Transport only.
 */

import { proxyJson } from "@/lib/devicehub";

export const dynamic = "force-dynamic";

const FORWARDED = ["lot_id", "from", "to"] as const;

export async function GET(request: Request): Promise<Response> {
  const incoming = new URL(request.url).searchParams;
  const query = new URLSearchParams();

  for (const key of FORWARDED) {
    const value = incoming.get(key);
    if (value !== null) query.set(key, value);
  }

  const serialised = query.toString();
  return proxyJson(
    `/v1/parking/availability${serialised ? `?${serialised}` : ""}`,
  );
}
