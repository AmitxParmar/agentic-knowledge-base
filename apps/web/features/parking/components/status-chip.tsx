/**
 * features/parking/components/status-chip.tsx
 * -------------------------------------------
 * Purpose:    Small label used by reservations, incidents and approvals.
 * Dependencies: utils/status.ts, status-chip.module.css
 * Scope:      Parking prototype UI.
 */

import type { Tone } from "@/features/parking/utils/status";
import styles from "./status-chip.module.css";

export function StatusChip({
  label,
  tone = "neutral",
  title,
}: {
  label: string;
  tone?: Tone;
  title?: string;
}) {
  return (
    <span className={`${styles.chip} ${styles[tone]}`} title={title}>
      <span className={styles.dot} aria-hidden="true" />
      {label}
    </span>
  );
}
