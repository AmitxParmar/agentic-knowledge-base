/**
 * features/parking/components/booking-panel.tsx
 * ---------------------------------------------
 * Purpose:    Turn a selected slot and time window into a temporary hold.
 *             Times are shared with the availability query, so changing them
 *             refreshes the grid before the user books.
 * Dependencies: types.ts, api/client.ts, utils/time.ts
 * Scope:      Parking booking flow.
 */

"use client";

import type { LotSummary, SlotAvailability } from "@/features/parking/types";
import { describeParkingError } from "@/features/parking/api/client";
import { formatWindow, toIso } from "@/features/parking/utils/time";
import styles from "./booking-panel.module.css";

export function BookingPanel({
  lots,
  lotId,
  onLotChange,
  selectedSlot,
  startLocal,
  endLocal,
  onStartChange,
  onEndChange,
  plate,
  onPlateChange,
  onSubmit,
  isPending,
  error,
}: {
  lots: LotSummary[];
  lotId: string;
  onLotChange: (lotId: string) => void;
  selectedSlot: SlotAvailability | null;
  startLocal: string;
  endLocal: string;
  onStartChange: (value: string) => void;
  onEndChange: (value: string) => void;
  plate: string;
  onPlateChange: (value: string) => void;
  onSubmit: () => void;
  isPending: boolean;
  error: unknown;
}) {
  const startIso = toIso(startLocal);
  const endIso = toIso(endLocal);
  const failure = error ? describeParkingError(error) : null;

  return (
    <aside className={styles.panel} aria-label="Create reservation">
      <header className={styles.head}>
        <p className={styles.eyebrow}>New reservation</p>
        <h2 className={styles.title}>Hold a slot</h2>
        <p className={styles.subtitle}>
          Holds last 10 minutes. Confirm from the status page.
        </p>
      </header>

      <label className={styles.field}>
        <span className={styles.label}>Lot</span>
        <select
          className={styles.control}
          value={lotId}
          onChange={(event) => onLotChange(event.target.value)}
        >
          {lots.map((lot) => (
            <option key={lot.id} value={lot.id}>
              {lot.name} · {lot.slots} slots
            </option>
          ))}
        </select>
      </label>

      <div className={styles.window}>
        <label className={styles.field}>
          <span className={styles.label}>Starts</span>
          <input
            className={styles.control}
            type="datetime-local"
            value={startLocal}
            onChange={(event) => onStartChange(event.target.value)}
          />
        </label>
        <label className={styles.field}>
          <span className={styles.label}>Ends</span>
          <input
            className={styles.control}
            type="datetime-local"
            value={endLocal}
            onChange={(event) => onEndChange(event.target.value)}
          />
        </label>
      </div>

      <div className={styles.slotBox}>
        {selectedSlot ? (
          <>
            <div className={styles.slotHead}>
              <span className={styles.slotCode}>{selectedSlot.code}</span>
              <span className={styles.slotZone}>{selectedSlot.zone}</span>
            </div>
            <p className={styles.slotWindow}>
              {startIso && endIso
                ? formatWindow(startIso, endIso)
                : "Choose a valid window"}
            </p>
          </>
        ) : (
          <p className={styles.slotEmpty}>
            Select a slot from the availability grid.
          </p>
        )}
      </div>

      <label className={styles.field}>
        <span className={styles.label}>Vehicle plate (optional)</span>
        <input
          className={styles.control}
          value={plate}
          maxLength={32}
          placeholder="e.g. KA-01-AB-1234"
          onChange={(event) => onPlateChange(event.target.value)}
        />
      </label>

      {failure ? (
        <p className={styles.error} role="alert">
          <strong>{failure.title}.</strong> {failure.detail}
        </p>
      ) : null}

      <button
        type="button"
        className={styles.submit}
        onClick={onSubmit}
        disabled={
          isPending ||
          !selectedSlot ||
          !selectedSlot.available ||
          !startIso ||
          !endIso
        }
      >
        {isPending ? "Creating hold…" : "Hold this slot"}
      </button>
    </aside>
  );
}
