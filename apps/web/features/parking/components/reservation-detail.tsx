/**
 * features/parking/components/reservation-detail.tsx
 * --------------------------------------------------
 * Purpose:    Reservation status, hold expiry and the legal next actions.
 * Dependencies: api/use-reservation-transition.ts, api/client.ts,
 *               status-chip, utils/time.ts, utils/status.ts
 * Scope:      Reservation status page.
 */

"use client";

import Link from "next/link";
import { useReservationTransition } from "@/features/parking/api/use-reservation-transition";
import { describeParkingError } from "@/features/parking/api/client";
import type {
  ReservationAction,
  ReservationView,
} from "@/features/parking/types";
import {
  formatDateTime,
  formatRelative,
  formatWindow,
} from "@/features/parking/utils/time";
import { reservationTone } from "@/features/parking/utils/status";
import { StatusChip } from "./status-chip";
import styles from "./reservation-detail.module.css";

const ACTIONS: Record<
  string,
  { action: ReservationAction; label: string; primary?: boolean }[]
> = {
  HELD: [
    { action: "confirm", label: "Confirm", primary: true },
    { action: "cancel", label: "Cancel" },
  ],
  CONFIRMED: [
    { action: "check-in", label: "Check in", primary: true },
    { action: "cancel", label: "Cancel" },
  ],
  CHECKED_IN: [
    { action: "check-out", label: "Check out", primary: true },
  ],
};

export function ReservationDetail({
  reservation,
}: {
  reservation: ReservationView;
}) {
  const transition = useReservationTransition();
  const legalActions = ACTIONS[reservation.status] ?? [];
  const holdExpired =
    reservation.status === "HELD" &&
    reservation.hold_expires_at !== null &&
    new Date(reservation.hold_expires_at).getTime() <= Date.now();
  const failure = transition.error
    ? describeParkingError(transition.error)
    : null;

  function run(action: ReservationAction) {
    transition.mutate({ id: reservation.id, action });
  }

  return (
    <div className={styles.stack}>
      <section className={styles.card} aria-label="Reservation status">
        <div className={styles.cardHead}>
          <div>
            <p className={styles.eyebrow}>{reservation.lot_name}</p>
            <h1 className={styles.title}>{reservation.slot_code}</h1>
            <p className={styles.subtitle}>
              {reservation.zone} · reservation{" "}
              <span className={styles.mono}>{reservation.id}</span>
            </p>
          </div>
          <StatusChip
            label={reservation.status}
            tone={reservationTone(reservation.status)}
          />
        </div>

        {holdExpired ? (
          <p className={styles.warning} role="status">
            This hold has passed its expiry time. The worker will release the
            slot; create a new hold to book it.
          </p>
        ) : null}

        <dl className={styles.metrics}>
          <div className={styles.metric}>
            <dt>Window</dt>
            <dd>{formatWindow(reservation.starts_at, reservation.ends_at)}</dd>
          </div>
          <div className={styles.metric}>
            <dt>Hold expires</dt>
            <dd>
              {formatDateTime(reservation.hold_expires_at)}
              {reservation.hold_expires_at
                ? ` · ${formatRelative(reservation.hold_expires_at)}`
                : ""}
            </dd>
          </div>
          <div className={styles.metric}>
            <dt>Vehicle</dt>
            <dd>{reservation.vehicle_plate ?? "not provided"}</dd>
          </div>
          <div className={styles.metric}>
            <dt>Checked in</dt>
            <dd>{formatDateTime(reservation.checked_in_at)}</dd>
          </div>
          <div className={styles.metric}>
            <dt>Checked out</dt>
            <dd>{formatDateTime(reservation.checked_out_at)}</dd>
          </div>
          <div className={styles.metric}>
            <dt>Updated</dt>
            <dd>{formatRelative(reservation.updated_at)}</dd>
          </div>
        </dl>

        {failure ? (
          <p className={styles.error} role="alert">
            <strong>{failure.title}.</strong> {failure.detail}
          </p>
        ) : null}

        <div className={styles.actions}>
          {legalActions.length > 0 ? (
            legalActions.map((item) => (
              <button
                key={item.action}
                type="button"
                className={`${styles.action} ${
                  item.primary ? styles.primary : ""
                }`}
                onClick={() => run(item.action)}
                disabled={transition.isPending}
              >
                {transition.isPending &&
                transition.variables?.action === item.action
                  ? "Working…"
                  : item.label}
              </button>
            ))
          ) : (
            <p className={styles.terminal}>
              This reservation is terminal. No further actions are available.
            </p>
          )}

          <Link className={styles.link} href="/parking">
            ← Availability
          </Link>
        </div>
      </section>

      <section className={styles.help} aria-label="What happens next">
        <h2 className={styles.helpTitle}>What happens next</h2>
        <p className={styles.helpText}>
          Confirm before the hold expires. Check-in opens 15 minutes before the
          start time. A confirmed booking with no check-in becomes a no-show 15
          minutes after it starts.
        </p>
      </section>
    </div>
  );
}
