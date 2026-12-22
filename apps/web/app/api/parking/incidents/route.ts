/**
 * app/api/parking/incidents/route.ts
 * ----------------------------------
 * Purpose:    Same-origin proxy for the operator incident list.
 * Dependencies: lib/devicehub.ts
 * Scope:      Transport only.
 */

import { proxyJson } from "@/lib/devicehub";

export const dynamic = "force-dynamic";

const FORWARDED = ["status", "limit"] as const;

export async function GET(request: Request): Promise<Response> {
  const incoming = new URL(request.url).searchParams;
  const query = new URLSearchParams();

  for (const key of FORWARDED) {
    const value = incoming.get(key);
    if (value !== null) query.set(key, value);
  }

  const serialised = query.toString();
  return proxyJson(`/v1/incidents${serialised ? `?${serialised}` : ""}`);
}
