/**
 * features/parking/components/incidents-panel.tsx
 * -----------------------------------------------
 * Purpose:    Operator incident queue with explicit resolution actions.
 * Dependencies: types.ts, status-chip, utils/time.ts, utils/status.ts
 * Scope:      Operator prototype page.
 */

"use client";

import type { Incident, IncidentResolution } from "@/features/parking/types";
import { formatRelative } from "@/features/parking/utils/time";
import {
  incidentTone,
  isActiveIncident,
  severityTone,
} from "@/features/parking/utils/status";
import { ParkingEmpty, ParkingError, ParkingLoading } from "./parking-state";
import { StatusChip } from "./status-chip";
import styles from "./incidents-panel.module.css";

function shortSubject(incident: Incident): string {
  return `${incident.subject_type} ${incident.subject_id.slice(0, 8)}`;
}

export function IncidentsPanel({
  incidents,
  isPending,
  error,
  onRetry,
  onResolve,
  pendingId,
}: {
  incidents: Incident[];
  isPending: boolean;
  error: unknown;
  onRetry: () => void;
  onResolve: (id: string, resolution: IncidentResolution) => void;
  pendingId: string | null;
}) {
  const active = incidents.filter((incident) =>
    isActiveIncident(incident.status),
  ).length;

  return (
    <section className={styles.section} aria-label="Incidents">
      <header className={styles.head}>
        <div>
          <p className={styles.eyebrow}>Deterministic rules</p>
          <h2 className={styles.title}>Incidents</h2>
          <p className={styles.subtitle}>
            {active} active · {incidents.length} shown
          </p>
        </div>
      </header>

      {isPending ? <ParkingLoading label="Loading incidents…" /> : null}
      {!isPending && error ? (
        <ParkingError error={error} onRetry={onRetry} />
      ) : null}
      {!isPending && !error && incidents.length === 0 ? (
        <ParkingEmpty
          title="No incidents"
          detail="The simulator or a sensor disagreement will open one here."
        />
      ) : null}

      {!isPending && !error && incidents.length > 0 ? (
        <ul className={styles.list}>
          {incidents.map((incident) => {
            const activeIncident = isActiveIncident(incident.status);
            const busy = pendingId === incident.id;

            return (
              <li key={incident.id} className={styles.item}>
                <div className={styles.itemHead}>
                  <div className={styles.titleWrap}>
                    <h3 className={styles.itemTitle}>{incident.title}</h3>
                    <p className={styles.meta}>
                      {incident.rule_id} · {shortSubject(incident)} · opened{" "}
                      {formatRelative(incident.opened_at)}
                    </p>
                  </div>
                  <div className={styles.chips}>
                    <StatusChip
                      label={incident.severity}
                      tone={severityTone(incident.severity)}
                    />
                    <StatusChip
                      label={incident.status}
                      tone={incidentTone(incident.status)}
                    />
                  </div>
                </div>

                <p className={styles.occurrences}>
                  {incident.occurrence_count} occurrence
                  {incident.occurrence_count === 1 ? "" : "s"}
                  {incident.resolution ? ` · ${incident.resolution}` : ""}
                </p>

                {activeIncident ? (
                  <div className={styles.actions}>
                    <button
                      type="button"
                      className={styles.resolve}
                      onClick={() => onResolve(incident.id, "fixed")}
                      disabled={busy}
                    >
                      {busy ? "Resolving…" : "Resolve fixed"}
                    </button>
                    <button
                      type="button"
                      className={styles.secondary}
                      onClick={() =>
                        onResolve(incident.id, "false_positive")
                      }
                      disabled={busy}
                    >
                      False positive
                    </button>
                  </div>
                ) : null}
              </li>
            );
          })}
        </ul>
      ) : null}
    </section>
  );
}
