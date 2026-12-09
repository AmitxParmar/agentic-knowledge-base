/**
 * app/api/parking/actions/route.ts
 * --------------------------------
 * Purpose:    Same-origin proxy for the operator approval queue.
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
  return proxyJson(`/v1/actions${serialised ? `?${serialised}` : ""}`);
}
