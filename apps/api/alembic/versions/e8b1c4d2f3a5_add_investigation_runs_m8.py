"""add investigation_runs for M8 durable investigator

Revision ID: e8b1c4d2f3a5
Revises: d7e2f9a4b1c3
Create Date: 2026-11-28 00:00:00.000000
"""

from __future__ import annotations

import sqlalchemy as sa
from sqlalchemy.dialects import postgresql

from alembic import op

revision = "e8b1c4d2f3a5"
down_revision = "d7e2f9a4b1c3"
branch_labels = None
depends_on = None


def upgrade() -> None:
    op.create_table(
        "investigation_runs",
        sa.Column("id", postgresql.UUID(as_uuid=True), primary_key=True, nullable=False),
        sa.Column("incident_id", postgresql.UUID(as_uuid=True), nullable=False),
        sa.Column("status", sa.String(length=32), nullable=False),
        sa.Column("dedupe_key", sa.Text(), nullable=False),
        sa.Column("action_id", postgresql.UUID(as_uuid=True), nullable=True),
        sa.Column("lease_owner", sa.Text(), nullable=True),
        sa.Column("lease_until", sa.DateTime(timezone=True), nullable=True),
        sa.Column("attempts", sa.Integer(), nullable=False, server_default="0"),
        sa.Column("report", postgresql.JSONB(astext_type=sa.Text()), nullable=True),
        sa.Column("error", sa.Text(), nullable=True),
        sa.Column(
            "created_at", sa.DateTime(timezone=True), server_default=sa.func.now(), nullable=False
        ),
        sa.Column(
            "updated_at", sa.DateTime(timezone=True), server_default=sa.func.now(), nullable=False
        ),
        sa.CheckConstraint(
            "status in ('queued','running','waiting_approval','completed','failed','cancelled')",
            name="ck_investigation_runs_status",
        ),
        sa.UniqueConstraint(
            "incident_id", "dedupe_key", name="uq_investigation_run_incident_dedupe"
        ),
    )
    op.create_index("ix_investigation_runs_incident_id", "investigation_runs", ["incident_id"])
    op.create_index(
        "ix_investigation_runs_status_lease_until", "investigation_runs", ["status", "lease_until"]
    )


def downgrade() -> None:
    op.drop_index("ix_investigation_runs_status_lease_until", table_name="investigation_runs")
    op.drop_index("ix_investigation_runs_incident_id", table_name="investigation_runs")
    op.drop_table("investigation_runs")
