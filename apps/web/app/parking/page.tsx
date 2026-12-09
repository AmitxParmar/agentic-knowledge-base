/**
 * app/parking/page.tsx
 * --------------------
 * Purpose:    Parking availability and booking flow. Select a lot and window,
 *             inspect physical/logical state, then create a temporary hold.
 * Dependencies: features/parking hooks and components
 * Scope:      Presentation only; the hub owns booking and slot state.
 */

"use client";

import Link from "next/link";
import { useRouter } from "next/navigation";
import { useEffect, useMemo, useState } from "react";
import { useAvailability } from "@/features/parking/api/use-availability";
import { useHold } from "@/features/parking/api/use-hold";
import { useLots } from "@/features/parking/api/use-lots";
import { useReservations } from "@/features/parking/api/use-reservations";
import { useSlotStates } from "@/features/parking/api/use-slot-states";
import { AvailabilityBoard } from "@/features/parking/components/availability-board";
import { BookingPanel } from "@/features/parking/components/booking-panel";
import {
  ParkingEmpty,
  ParkingError,
  ParkingLoading,
} from "@/features/parking/components/parking-state";
import { ReservationTable } from "@/features/parking/components/reservation-table";
import { useBookingWindow } from "@/features/parking/hooks/use-booking-window";
import styles from "./parking.module.css";

export default function ParkingPage() {
  const router = useRouter();
  const lotsQuery = useLots();
  const lots = useMemo(() => lotsQuery.data ?? [], [lotsQuery.data]);

  const [lotId, setLotId] = useState("");
  const bookingWindow = useBookingWindow();
  const [selectedSlotId, setSelectedSlotId] = useState<string | null>(null);
  const [plate, setPlate] = useState("");

  useEffect(() => {
    const firstLot = lots[0];
    if (!lotId && firstLot) {
      setLotId(firstLot.id);
    }
  }, [lotId, lots]);

  const { validWindow, startIso, endIso } = bookingWindow;

  const availabilityQuery = useAvailability(
    lotId || null,
    startIso,
    endIso,
  );
  const statesQuery = useSlotStates(lotId || null);
  const reservationsQuery = useReservations();
  const hold = useHold();

  const slots = availabilityQuery.data ?? [];
  const states = statesQuery.data ?? [];
  const reservations = reservationsQuery.data ?? [];
  const selectedSlot =
    slots.find((slot) => slot.slot_id === selectedSlotId) ?? null;

  const initialLoading = lotsQuery.isPending;
  const isFetching =
    lotsQuery.isFetching ||
    availabilityQuery.isFetching ||
    statesQuery.isFetching ||
    reservationsQuery.isFetching;

  function changeLot(nextLotId: string) {
    setLotId(nextLotId);
    setSelectedSlotId(null);
  }

  function refresh() {
    void lotsQuery.refetch();
    void availabilityQuery.refetch();
    void statesQuery.refetch();
    void reservationsQuery.refetch();
  }

  function submitHold() {
    if (
      !selectedSlot ||
      !selectedSlot.available ||
      !startIso ||
      !endIso ||
      hold.isPending
    ) {
      return;
    }

    hold.mutate(
      {
        slot_id: selectedSlot.slot_id,
        starts_at: startIso,
        ends_at: endIso,
        idempotency_key: crypto.randomUUID(),
        vehicle_plate: plate.trim() || null,
      },
      {
        onSuccess: (reservation) => {
          router.push(`/parking/reservations/${reservation.id}`);
        },
      },
    );
  }

  return (
    <main className={styles.page}>
      <header className={styles.header}>
        <div>
          <p className={styles.eyebrow}>Parking operations</p>
          <h1 className={styles.title}>Reserve a slot</h1>
          <p className={styles.subtitle}>
            Availability, physical occupancy and the logical projection in one
            view. Holds are transactional; the database rejects double booking.
          </p>
        </div>
        <div className={styles.headerActions}>
          <Link className={styles.secondaryLink} href="/parking/operator">
            Operator view
          </Link>
          <Link className={styles.secondaryLink} href="/devicehub">
            DeviceHub
          </Link>
          <button
            type="button"
            className={styles.refresh}
            onClick={refresh}
            disabled={isFetching}
          >
            {isFetching ? "Refreshing…" : "Refresh"}
          </button>
        </div>
      </header>

      {initialLoading ? <ParkingLoading label="Loading parking lots…" /> : null}

      {!initialLoading && lotsQuery.error ? (
        <ParkingError
          error={lotsQuery.error}
          onRetry={() => void lotsQuery.refetch()}
        />
      ) : null}

      {!initialLoading && !lotsQuery.error && lots.length === 0 ? (
        <ParkingEmpty
          title="No parking lots"
          detail="Apply the parking migrations and seed, start the hub, then reload."
        />
      ) : null}

      {!initialLoading && !lotsQuery.error && lots.length > 0 ? (
        <>
          <div className={styles.layout}>
            <div className={styles.boardColumn}>
              {!validWindow ? (
                <ParkingEmpty
                  title="Choose a valid window"
                  detail="The end time must be after the start time."
                />
              ) : null}

              {validWindow && availabilityQuery.isPending ? (
                <ParkingLoading label="Loading slot availability…" />
              ) : null}

              {validWindow && !availabilityQuery.isPending && availabilityQuery.error ? (
                <ParkingError
                  error={availabilityQuery.error}
                  onRetry={() => void availabilityQuery.refetch()}
                />
              ) : null}

              {validWindow &&
              !availabilityQuery.isPending &&
              !availabilityQuery.error &&
              slots.length === 0 ? (
                <ParkingEmpty
                  title="No slots in this lot"
                  detail="The lot exists, but it has no slots to book."
                />
              ) : null}

              {validWindow &&
              !availabilityQuery.isPending &&
              !availabilityQuery.error &&
              slots.length > 0 ? (
                <>
                  {statesQuery.error ? (
                    <p className={styles.inlineWarning} role="status">
                      Sensor state is unavailable; booking availability still
                      comes from the reservation engine.
                    </p>
                  ) : null}
                  <AvailabilityBoard
                    slots={slots}
                    states={states}
                    selectedSlotId={selectedSlotId}
                    onSelect={setSelectedSlotId}
                  />
                </>
              ) : null}
            </div>

            <BookingPanel
              lots={lots}
              lotId={lotId}
              onLotChange={changeLot}
              selectedSlot={selectedSlot}
              startLocal={bookingWindow.startLocal}
              endLocal={bookingWindow.endLocal}
              onStartChange={bookingWindow.setStart}
              onEndChange={bookingWindow.setEnd}
              plate={plate}
              onPlateChange={setPlate}
              onSubmit={submitHold}
              isPending={hold.isPending}
              error={hold.error}
            />
          </div>

          <ReservationTable
            reservations={reservations}
            isPending={reservationsQuery.isPending}
            error={reservationsQuery.error}
            onRetry={() => void reservationsQuery.refetch()}
          />
        </>
      ) : null}
    </main>
  );
}
