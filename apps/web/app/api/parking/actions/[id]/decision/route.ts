/**
 * app/api/parking/actions/[id]/decision/route.ts
 * ----------------------------------------------
 * Purpose:    Same-origin proxy for the human approval decision.
 *             This uses the server-only operator token, never the browser.
 * Dependencies: lib/devicehub.ts
 * Scope:      Transport only; the hub re-checks the role and target.
 */

import { proxyJson } from "@/lib/devicehub";

export const dynamic = "force-dynamic";

export async function POST(
  request: Request,
  { params }: { params: Promise<{ id: string }> },
): Promise<Response> {
  const { id } = await params;
  const body = await request.text();
  return proxyJson(`/v1/actions/${encodeURIComponent(id)}/decision`, {
    method: "POST",
    body,
    role: "operator",
  });
}
