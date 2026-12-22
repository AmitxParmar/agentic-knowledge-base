/**
 * app/parking/operator/page.tsx
 * -----------------------------
 * Purpose:    Basic operator view: deterministic incidents and the human
 *             approval gate. Approvals use a server-only operator token.
 * Dependencies: use-incidents, use-resolve-incident, use-actions,
 *               use-action-decision, incidents-panel, approvals-panel
 * Scope:      Presentation only. The hub re-checks role, target and expiry.
 */

"use client";

import Link from "next/link";
import { useActionDecision } from "@/features/parking/api/use-action-decision";
import { useActions } from "@/features/parking/api/use-actions";
import { useIncidents } from "@/features/parking/api/use-incidents";
import { useResolveIncident } from "@/features/parking/api/use-resolve-incident";
import { ApprovalsPanel } from "@/features/parking/components/approvals-panel";
import { IncidentsPanel } from "@/features/parking/components/incidents-panel";
import { ParkingError } from "@/features/parking/components/parking-state";
import styles from "./operator.module.css";

export default function ParkingOperatorPage() {
  const incidentsQuery = useIncidents();
  const actionsQuery = useActions("pending_approval");
  const resolveIncident = useResolveIncident();
  const decision = useActionDecision();

  const incidents = incidentsQuery.data ?? [];
  const actions = actionsQuery.data ?? [];
  const pendingIncidentId = resolveIncident.isPending
    ? (resolveIncident.variables?.id ?? null)
    : null;
  const pendingActionId = decision.isPending
    ? (decision.variables?.id ?? null)
    : null;
  const mutationError = resolveIncident.error ?? decision.error;

  const isFetching = incidentsQuery.isFetching || actionsQuery.isFetching;

  function refresh() {
    void incidentsQuery.refetch();
    void actionsQuery.refetch();
  }

  return (
    <main className={styles.page}>
      <header className={styles.header}>
        <div>
          <p className={styles.eyebrow}>Operator console</p>
          <h1 className={styles.title}>Incidents and approvals</h1>
          <p className={styles.subtitle}>
            Rules open incidents before any model runs. Agents may propose
            actions, but only an operator can approve execution.
          </p>
        </div>
        <div className={styles.headerActions}>
          <Link className={styles.secondaryLink} href="/parking">
            ← Availability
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

      {mutationError ? <ParkingError error={mutationError} /> : null}

      <div className={styles.grid}>
        <IncidentsPanel
          incidents={incidents}
          isPending={incidentsQuery.isPending}
          error={incidentsQuery.error}
          onRetry={() => void incidentsQuery.refetch()}
          onResolve={(id, resolution) =>
            resolveIncident.mutate({ id, resolution })
          }
          pendingId={pendingIncidentId}
        />

        <ApprovalsPanel
          actions={actions}
          isPending={actionsQuery.isPending}
          error={actionsQuery.error}
          onRetry={() => void actionsQuery.refetch()}
          onDecision={(id, nextDecision, note) =>
            decision.mutate({ id, decision: nextDecision, note: note || undefined })
          }
          pendingId={pendingActionId}
        />
      </div>
    </main>
  );
}
