/**
 * features/parking/api/client.ts
 * ------------------------------
 * Purpose:    Browser client for the same-origin parking proxy routes.
 *             Keeps the hub's typed error codes so the UI can explain a taken
 *             slot, an expired hold, or a missing operator token.
 * Dependencies: none
 * Scope:      Parking prototype UI.
 */

export class ParkingError extends Error {
  constructor(
    readonly status: number,
    readonly code: string | undefined,
    message: string,
  ) {
    super(message);
    this.name = "ParkingError";
  }
}

interface RequestOptions {
  method?: string;
  body?: unknown;
  signal?: AbortSignal;
}

export async function requestJson<T>(
  path: string,
  options: RequestOptions = {},
): Promise<T> {
  let response: Response;

  try {
    response = await fetch(path, {
      method: options.method ?? "GET",
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
      headers:
        options.body === undefined
          ? { accept: "application/json" }
          : { accept: "application/json", "content-type": "application/json" },
      signal: options.signal,
      cache: "no-store",
    });
  } catch (error) {
    if (error instanceof DOMException && error.name === "AbortError") {
      throw error;
    }
    throw new ParkingError(
      0,
      undefined,
      error instanceof Error ? error.message : "request failed",
    );
  }

  const text = await response.text();
  let body: unknown = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    // Non-JSON error body; the status is still useful.
  }

  if (!response.ok) {
    const record =
      body && typeof body === "object"
        ? (body as Record<string, unknown>)
        : null;
    const code = typeof record?.error === "string" ? record.error : undefined;
    const message =
      typeof record?.message === "string"
        ? record.message
        : code ?? `request failed (${response.status})`;
    throw new ParkingError(response.status, code, message);
  }

  return body as T;
}

export function describeParkingError(error: unknown): {
  title: string;
  detail: string;
  retryable: boolean;
} {
  if (!(error instanceof ParkingError)) {
    return {
      title: "Something went wrong",
      detail: error instanceof Error ? error.message : "The request failed.",
      retryable: true,
    };
  }

  if (error.status === 0) {
    return {
      title: "Cannot reach the dashboard",
      detail: "Check that the Next.js dev server is running.",
      retryable: true,
    };
  }

  if (error.status === 504 || error.status === 503) {
    return {
      title:
        error.code === "unconfigured"
          ? "Operator token not configured"
          : "Waking the device hub",
      detail:
        error.code === "unconfigured"
          ? "Set HUB_OPERATOR_TOKEN for the web app to match the hub's operator token, then restart."
          : "The free-tier hub sleeps when idle. Retry in a moment.",
      retryable: error.code !== "unconfigured",
    };
  }

  if (error.status === 502 || error.status === 401 || error.status === 403) {
    return {
      title: "Hub rejected the token",
      detail:
        error.code === "not_allowed"
          ? "This route needs an operator token. Set HUB_OPERATOR_TOKEN on the web app."
          : "The web token does not match the hub. Check HUB_API_TOKEN and HUB_OPERATOR_TOKEN.",
      retryable: false,
    };
  }

  switch (error.code) {
    case "slot_taken":
      return {
        title: "That slot was just taken",
        detail: "Choose another slot or change the time window.",
        retryable: false,
      };
    case "hold_expired":
      return {
        title: "The hold expired",
        detail: "Holds last 10 minutes. Create a fresh hold for this slot.",
        retryable: false,
      };
    case "starts_at_in_past":
      return {
        title: "Start time is in the past",
        detail: "Choose a start time at least a moment in the future.",
        retryable: false,
      };
    case "invalid_window":
      return {
        title: "Check the time window",
        detail: "The end time must be after the start time.",
        retryable: false,
      };
    case "reservation_not_found":
    case "incident_not_found":
    case "action_not_found":
      return {
        title: "Not found",
        detail: "That item no longer exists in the hub.",
        retryable: false,
      };
    case "already_decided":
      return {
        title: "Already decided",
        detail: "Another operator has already answered this request.",
        retryable: false,
      };
    case "action_expired":
      return {
        title: "The request expired",
        detail: "Create a new action request before trying again.",
        retryable: false,
      };
    case "incident_not_active":
      return {
        title: "Incident is already closed",
        detail: "Refresh the queue to see its current state.",
        retryable: false,
      };
    default:
      return {
        title: "Request failed",
        detail: error.message,
        retryable: true,
      };
  }
}
