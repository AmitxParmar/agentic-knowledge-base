/**
 * app/api/parking/incidents/[id]/resolve/route.ts
 * -----------------------------------------------
 * Purpose:    Same-origin proxy for incident resolution.
 * Dependencies: lib/devicehub.ts
 * Scope:      Transport only; the hub validates the resolution value.
 */

import { proxyJson } from "@/lib/devicehub";

export const dynamic = "force-dynamic";

export async function POST(
  request: Request,
  { params }: { params: Promise<{ id: string }> },
): Promise<Response> {
  const { id } = await params;
  const body = await request.text();
  return proxyJson(`/v1/incidents/${encodeURIComponent(id)}/resolve`, {
    method: "POST",
    body,
    role: "operator",
  });
}
