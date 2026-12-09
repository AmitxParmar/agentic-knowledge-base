/**
 * app/api/parking/reservations/[id]/[action]/route.ts
 * ---------------------------------------------------
 * Purpose:    Same-origin proxy for reservation transitions:
 *             confirm, cancel, check-in and check-out.
 * Dependencies: lib/devicehub.ts
 * Scope:      Transport only; the hub owns state-machine validation.
 */

import { proxyJson } from "@/lib/devicehub";

export const dynamic = "force-dynamic";

const ACTIONS = new Set(["confirm", "cancel", "check-in", "check-out"]);

export async function POST(
  _request: Request,
  { params }: { params: Promise<{ id: string; action: string }> },
): Promise<Response> {
  const { id, action } = await params;

  if (!ACTIONS.has(action)) {
    return Response.json(
      { error: "unknown_action" },
      { status: 400, headers: { "cache-control": "no-store" } },
    );
  }

  return proxyJson(
    `/v1/parking/reservations/${encodeURIComponent(id)}/${action}`,
    { method: "POST" },
  );
}
