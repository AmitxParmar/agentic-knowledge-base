/**
 * app/api/parking/lots/route.ts
 * -----------------------------
 * Purpose:    Same-origin proxy for `GET /v1/parking/lots`.
 * Dependencies: lib/devicehub.ts
 * Scope:      Transport only.
 */

import { proxyJson } from "@/lib/devicehub";

export const dynamic = "force-dynamic";

export async function GET(): Promise<Response> {
  return proxyJson("/v1/parking/lots");
}
