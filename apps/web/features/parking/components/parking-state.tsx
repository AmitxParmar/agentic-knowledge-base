/**
 * features/parking/components/parking-state.tsx
 * ---------------------------------------------
 * Purpose:    Shared loading, error and empty states for parking screens.
 * Dependencies: api/client.ts, parking-state.module.css
 * Scope:      Parking prototype UI.
 */

"use client";

import { describeParkingError } from "@/features/parking/api/client";
import styles from "./parking-state.module.css";

export function ParkingLoading({ label }: { label: string }) {
  return (
    <div className={styles.panel} role="status" aria-live="polite">
      <span className={styles.spinner} aria-hidden="true" />
      <div>
        <p className={styles.title}>{label}</p>
        <p className={styles.detail}>The hub may need a moment to wake up.</p>
      </div>
    </div>
  );
}

export function ParkingError({
  error,
  onRetry,
}: {
  error: unknown;
  onRetry?: () => void;
}) {
  const { title, detail, retryable } = describeParkingError(error);

  return (
    <div className={styles.panel} role="alert">
      <div>
        <p className={styles.title}>{title}</p>
        <p className={styles.detail}>{detail}</p>
      </div>
      {retryable && onRetry ? (
        <button type="button" className={styles.retry} onClick={onRetry}>
          Retry
        </button>
      ) : null}
    </div>
  );
}

export function ParkingEmpty({
  title,
  detail,
  children,
}: {
  title: string;
  detail: string;
  children?: React.ReactNode;
}) {
  return (
    <div className={styles.empty}>
      <p className={styles.title}>{title}</p>
      <p className={styles.detail}>{detail}</p>
      {children}
    </div>
  );
}
