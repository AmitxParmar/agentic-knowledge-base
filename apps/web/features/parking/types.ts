/**
 * features/parking/types.ts
 * -------------------------
 * Purpose:    Wire types returned by the parking read/write API in `apps/hub`.
 *             Mirrors the Rust structs in `parking.rs`, `parking_events.rs`,
 *             `actions.rs` and `incidents.rs`.
 * Dependencies: none (type-only; safe to import from client components)
 * Scope:      Parking prototype UI.
 */

export type ReservationStatus =
  | "HELD"
  | "CONFIRMED"
  | "CHECKED_IN"
  | "COMPLETED"
  | "EXPIRED"
  | "CANCELLED"
  | "NO_SHOW";

export interface LotSummary {
  id: string;
  name: string;
  status: string;
  slots: number;
}

export interface SlotAvailability {
  slot_id: string;
  code: string;
  zone: string;
  kind: string;
  lifecycle: string;
  available: boolean;
}

export interface SlotState {
  slot_id: string;
  code: string;
  zone: string;
  physical: string;
  logical: string;
  version: number;
  updated_at: string;
}

/** Create/transition response. The detail endpoint adds the join fields. */
export interface Reservation {
  id: string;
  slot_id: string;
  user_id: string | null;
  vehicle_plate: string | null;
  status: ReservationStatus;
  starts_at: string;
  ends_at: string;
  hold_expires_at: string | null;
  checked_in_at: string | null;
  checked_out_at: string | null;
  created_at: string;
  updated_at: string;
}

/** `GET /v1/parking/reservations/{id}` and the list endpoint. */
export interface ReservationView extends Reservation {
  slot_code: string;
  zone: string;
  lot_id: string;
  lot_name: string;
}

export interface HoldRequest {
  slot_id: string;
  starts_at: string;
  ends_at: string;
  idempotency_key: string;
  user_id?: string | null;
  vehicle_plate?: string | null;
}

export type ReservationAction = "confirm" | "cancel" | "check-in" | "check-out";

export interface Incident {
  id: string;
  tenant_id: string;
  rule_id: string;
  subject_type: string;
  subject_id: string;
  device_id: string | null;
  severity: string;
  status: string;
  title: string;
  detail: Record<string, unknown>;
  occurrence_count: number;
  opened_at: string;
  updated_at: string;
  resolved_at: string | null;
  resolution: string | null;
}

export type IncidentResolution =
  | "fixed"
  | "false_positive"
  | "duplicate"
  | "accepted_risk";

export interface ActionRequest {
  id: string;
  tenant_id: string;
  incident_id: string | null;
  type: string;
  risk: "low" | "consequential" | string;
  target_type: string;
  target_id: string;
  parameters: Record<string, unknown>;
  rationale: string;
  requested_by_kind: string;
  requested_by: string;
  status: string;
  idempotency_key: string;
  expires_at: string;
  result: Record<string, unknown> | null;
  claimed_at: string | null;
  attempts: number;
  created_at: string;
  updated_at: string;
}

export interface DecisionResponse {
  decision: string;
  status: string;
  action: ActionRequest;
}

/**
 * Envelope pushed on `/api/parking/stream`. The event name is
 * `reservation.updated`, `action.updated`, `incident.updated` or
 * `parking.event`; `event_type` keeps the precise `parking.*` source type.
 */
export interface ParkingDomainEvent {
  id: number;
  event_id: string;
  tenant_id: string;
  event_type: string;
  schema_version: number;
  producer: string;
  occurred_at: string;
  recorded_at: string;
  correlation_id: string | null;
  causation_id: string | null;
  subject_type: string;
  subject_id: string;
  payload: Record<string, unknown>;
}
