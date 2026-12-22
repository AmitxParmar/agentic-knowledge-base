/**
 * features/parking/utils/status.ts
 * --------------------------------
 * Purpose:    UI tone for reservation, incident and action labels.
 * Dependencies: none
 * Scope:      Parking prototype UI.
 */

export type Tone = "neutral" | "positive" | "warning" | "danger" | "active";

export function reservationTone(status: string): Tone {
  switch (status) {
    case "CONFIRMED":
    case "CHECKED_IN":
      return "positive";
    case "HELD":
      return "warning";
    case "EXPIRED":
    case "CANCELLED":
    case "NO_SHOW":
      return "danger";
    case "COMPLETED":
      return "neutral";
    default:
      return "neutral";
  }
}

export function incidentTone(status: string): Tone {
  switch (status) {
    case "resolved":
    case "closed":
      return "neutral";
    case "awaiting_approval":
      return "warning";
    case "mitigating":
    case "investigating":
      return "active";
    default:
      return "danger";
  }
}

export function severityTone(severity: string): Tone {
  switch (severity) {
    case "critical":
    case "high":
      return "danger";
    case "medium":
      return "warning";
    case "low":
    case "info":
      return "neutral";
    default:
      return "neutral";
  }
}

export function actionTone(status: string): Tone {
  switch (status) {
    case "completed":
      return "positive";
    case "pending_approval":
    case "approved":
    case "executing":
      return "warning";
    case "failed":
    case "expired":
    case "cancelled":
      return "danger";
    default:
      return "neutral";
  }
}

export function isActiveIncident(status: string): boolean {
  return ["open", "investigating", "awaiting_approval", "mitigating"].includes(
    status,
  );
}

export function physicalTone(physical: string): Tone {
  switch (physical) {
    case "FREE":
      return "positive";
    case "OCCUPIED":
      return "warning";
    default:
      return "neutral";
  }
}

export function logicalTone(logical: string): Tone {
  switch (logical) {
    case "AVAILABLE":
      return "positive";
    case "HELD":
      return "warning";
    case "CONFIRMED":
    case "OCCUPIED_LOGICAL":
      return "active";
    case "BLOCKED":
    case "MAINTENANCE":
      return "danger";
    default:
      return "neutral";
  }
}
