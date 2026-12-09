/**
 * features/parking/components/approvals-panel.tsx
 * -----------------------------------------------
 * Purpose:    Human approval queue. The UI can only approve or reject; the
 *             hub re-checks the operator role and target before execution.
 * Dependencies: types.ts, status-chip, utils/time.ts, utils/status.ts
 * Scope:      Operator prototype page.
 */

"use client";

import { useState } from "react";
import type { ActionRequest } from "@/features/parking/types";
import { formatRelative } from "@/features/parking/utils/time";
import { actionTone } from "@/features/parking/utils/status";
import { ParkingEmpty, ParkingError, ParkingLoading } from "./parking-state";
import { StatusChip } from "./status-chip";
import styles from "./approvals-panel.module.css";

export function ApprovalsPanel({
  actions,
  isPending,
  error,
  onRetry,
  onDecision,
  pendingId,
}: {
  actions: ActionRequest[];
  isPending: boolean;
  error: unknown;
  onRetry: () => void;
  onDecision: (
    id: string,
    decision: "approved" | "rejected",
    note: string,
  ) => void;
  pendingId: string | null;
}) {
  const [notes, setNotes] = useState<Record<string, string>>({});

  return (
    <section className={styles.section} aria-label="Approval queue">
      <header className={styles.head}>
        <div>
          <p className={styles.eyebrow}>Human gate</p>
          <h2 className={styles.title}>Approvals</h2>
          <p className={styles.subtitle}>
            No agent can approve or execute its own request.
          </p>
        </div>
        <span className={styles.count}>{actions.length}</span>
      </header>

      {isPending ? <ParkingLoading label="Loading approvals…" /> : null}
      {!isPending && error ? (
        <ParkingError error={error} onRetry={onRetry} />
      ) : null}
      {!isPending && !error && actions.length === 0 ? (
        <ParkingEmpty
          title="No actions waiting"
          detail="When the investigator requests a corrective action, it appears here for an operator decision."
        />
      ) : null}

      {!isPending && !error && actions.length > 0 ? (
        <ul className={styles.list}>
          {actions.map((action) => {
            const busy = pendingId === action.id;

            return (
              <li key={action.id} className={styles.item}>
                <div className={styles.itemHead}>
                  <div>
                    <h3 className={styles.actionType}>{action.type}</h3>
                    <p className={styles.meta}>
                      {action.target_type}{" "}
                      <span className={styles.mono}>
                        {action.target_id.slice(0, 8)}
                      </span>{" "}
                      · {formatRelative(action.expires_at)}
                    </p>
                  </div>
                  <div className={styles.chips}>
                    <StatusChip
                      label={action.risk}
                      tone={
                        action.risk === "consequential" ? "warning" : "neutral"
                      }
                    />
                    <StatusChip
                      label={action.status}
                      tone={actionTone(action.status)}
                    />
                  </div>
                </div>

                <p className={styles.rationale}>{action.rationale}</p>

                <label className={styles.noteField}>
                  <span className={styles.label}>Decision note (optional)</span>
                  <input
                    className={styles.note}
                    value={notes[action.id] ?? ""}
                    onChange={(event) =>
                      setNotes((current) => ({
                        ...current,
                        [action.id]: event.target.value,
                      }))
                    }
                    placeholder="Why is this decision safe?"
                  />
                </label>

                <div className={styles.actions}>
                  <button
                    type="button"
                    className={styles.approve}
                    onClick={() =>
                      onDecision(action.id, "approved", notes[action.id] ?? "")
                    }
                    disabled={busy}
                  >
                    {busy ? "Working…" : "Approve and execute"}
                  </button>
                  <button
                    type="button"
                    className={styles.reject}
                    onClick={() =>
                      onDecision(action.id, "rejected", notes[action.id] ?? "")
                    }
                    disabled={busy}
                  >
                    Reject
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
      ) : null}
    </section>
  );
}
