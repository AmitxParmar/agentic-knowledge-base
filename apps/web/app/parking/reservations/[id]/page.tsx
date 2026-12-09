/**
 * app/parking/reservations/[id]/page.tsx
 * --------------------------------------
 * Purpose:    Reservation status page. Polls the hub so hold expiry and
 *             no-show transitions appear without a manual reload.
 * Dependencies: use-reservation, reservation-detail, parking-state
 * Scope:      Presentation only; transitions are validated by the hub.
 */

"use client";

import Link from "next/link";
import { useParams } from "next/navigation";
import { useReservation } from "@/features/parking/api/use-reservation";
import {
  ParkingEmpty,
  ParkingError,
  ParkingLoading,
} from "@/features/parking/components/parking-state";
import { ReservationDetail } from "@/features/parking/components/reservation-detail";
import styles from "./reservation-page.module.css";

export default function ReservationPage() {
  const params = useParams<{ id: string }>();
  const id = typeof params.id === "string" ? params.id : "";
  const reservationQuery = useReservation(id);

  return (
    <main className={styles.page}>
      <header className={styles.header}>
        <div>
          <Link className={styles.back} href="/parking">
            ← Availability
          </Link>
          <p className={styles.eyebrow}>Reservation status</p>
          <h1 className={styles.title}>Booking</h1>
          <p className={styles.subtitle}>
            Status, hold expiry and the next legal action come from the hub.
          </p>
        </div>
        <button
          type="button"
          className={styles.refresh}
          onClick={() => void reservationQuery.refetch()}
          disabled={reservationQuery.isFetching}
        >
          {reservationQuery.isFetching ? "Refreshing…" : "Refresh"}
        </button>
      </header>

      {reservationQuery.isPending ? (
        <ParkingLoading label="Loading reservation…" />
      ) : null}

      {!reservationQuery.isPending && reservationQuery.error ? (
        <ParkingError
          error={reservationQuery.error}
          onRetry={() => void reservationQuery.refetch()}
        />
      ) : null}

      {!reservationQuery.isPending &&
      !reservationQuery.error &&
      !reservationQuery.data ? (
        <ParkingEmpty
          title="Reservation not found"
          detail="The booking may have been removed or the link is stale."
        />
      ) : null}

      {!reservationQuery.isPending &&
      !reservationQuery.error &&
      reservationQuery.data ? (
        <ReservationDetail reservation={reservationQuery.data} />
      ) : null}
    </main>
  );
}
