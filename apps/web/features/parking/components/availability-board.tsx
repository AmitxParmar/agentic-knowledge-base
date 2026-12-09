/**
 * features/parking/components/availability-board.tsx
 * --------------------------------------------------
 * Purpose:    Selectable slot grid showing booking availability, physical
 *             occupancy and the logical projection side by side.
 * Dependencies: types.ts, status-chip, utils/status.ts
 * Scope:      Parking availability page.
 */

"use client";

import type { SlotAvailability, SlotState } from "@/features/parking/types";
import {
  logicalTone,
  physicalTone,
} from "@/features/parking/utils/status";
import { StatusChip } from "./status-chip";
import styles from "./availability-board.module.css";

export function AvailabilityBoard({
  slots,
  states,
  selectedSlotId,
  onSelect,
}: {
  slots: SlotAvailability[];
  states: SlotState[];
  selectedSlotId: string | null;
  onSelect: (slotId: string) => void;
}) {
  const stateBySlot = new Map(states.map((state) => [state.slot_id, state]));
  const available = slots.filter((slot) => slot.available).length;

  return (
    <section className={styles.board} aria-label="Slot availability">
      <header className={styles.head}>
        <div>
          <h2 className={styles.title}>Slots</h2>
          <p className={styles.subtitle}>
            Physical and logical state are shown separately.
          </p>
        </div>
        <span className={styles.summary}>
          {available} of {slots.length} available
        </span>
      </header>

      <ul className={styles.grid}>
        {slots.map((slot) => {
          const state = stateBySlot.get(slot.slot_id);
          const selected = slot.slot_id === selectedSlotId;

          return (
            <li key={slot.slot_id}>
              <button
                type="button"
                className={`${styles.card} ${selected ? styles.selected : ""} ${
                  slot.available ? "" : styles.unavailable
                }`}
                onClick={() => onSelect(slot.slot_id)}
                aria-pressed={selected}
              >
                <span className={styles.cardHead}>
                  <span className={styles.code}>{slot.code}</span>
                  <StatusChip
                    label={slot.available ? "bookable" : "blocked"}
                    tone={slot.available ? "positive" : "danger"}
                  />
                </span>

                <span className={styles.zone}>
                  {slot.zone} · {slot.kind}
                </span>

                <span className={styles.metrics}>
                  <span className={styles.metric}>
                    <span className={styles.label}>Physical</span>
                    <StatusChip
                      label={state?.physical ?? "UNKNOWN"}
                      tone={physicalTone(state?.physical ?? "UNKNOWN")}
                    />
                  </span>
                  <span className={styles.metric}>
                    <span className={styles.label}>Logical</span>
                    <StatusChip
                      label={state?.logical ?? "AVAILABLE"}
                      tone={logicalTone(state?.logical ?? "AVAILABLE")}
                    />
                  </span>
                </span>

                <span className={styles.footer}>
                  {selected ? "selected for booking" : "select slot"}
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
