/**
 * features/parking/components/reservation-table.tsx
 * -------------------------------------------------
 * Purpose:    Recent reservations with a link back to each status page.
 * Dependencies: types.ts, status-chip, utils/time.ts, utils/status.ts
 * Scope:      Parking availability page.
 */

"use client";

import Link from "next/link";
import type { ReservationView } from "@/features/parking/types";
import { formatRelative, formatWindow } from "@/features/parking/utils/time";
import { reservationTone } from "@/features/parking/utils/status";
import { ParkingEmpty, ParkingError, ParkingLoading } from "./parking-state";
import { StatusChip } from "./status-chip";
import styles from "./reservation-table.module.css";

export function ReservationTable({
  reservations,
  isPending,
  error,
  onRetry,
}: {
  reservations: ReservationView[];
  isPending: boolean;
  error: unknown;
  onRetry: () => void;
}) {
  return (
    <section className={styles.section} aria-label="Recent reservations">
      <header className={styles.head}>
        <div>
          <h2 className={styles.title}>Recent reservations</h2>
          <p className={styles.subtitle}>
            Newest first. Open a row to confirm, cancel or check in.
          </p>
        </div>
        <span className={styles.count}>{reservations.length}</span>
      </header>

      {isPending ? <ParkingLoading label="Loading reservations…" /> : null}
      {!isPending && error ? (
        <ParkingError error={error} onRetry={onRetry} />
      ) : null}

      {!isPending && !error && reservations.length === 0 ? (
        <ParkingEmpty
          title="No reservations yet"
          detail="Hold a slot above. It will appear here with its live status."
        />
      ) : null}

      {!isPending && !error && reservations.length > 0 ? (
        <div className={styles.tableWrap}>
          <table className={styles.table}>
            <thead>
              <tr>
                <th scope="col">Slot</th>
                <th scope="col">Window</th>
                <th scope="col">Status</th>
                <th scope="col">Updated</th>
                <th scope="col" aria-label="Open" />
              </tr>
            </thead>
            <tbody>
              {reservations.map((reservation) => (
                <tr key={reservation.id}>
                  <td>
                    <span className={styles.slot}>{reservation.slot_code}</span>
                    <span className={styles.meta}>
                      {reservation.lot_name} · {reservation.zone}
                    </span>
                  </td>
                  <td className={styles.window}>
                    {formatWindow(reservation.starts_at, reservation.ends_at)}
                  </td>
                  <td>
                    <StatusChip
                      label={reservation.status}
                      tone={reservationTone(reservation.status)}
                    />
                  </td>
                  <td className={styles.meta}>
                    {formatRelative(reservation.updated_at)}
                  </td>
                  <td className={styles.actionCell}>
                    <Link
                      className={styles.link}
                      href={`/parking/reservations/${reservation.id}`}
                    >
                      Open →
                    </Link>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
    </section>
  );
}
