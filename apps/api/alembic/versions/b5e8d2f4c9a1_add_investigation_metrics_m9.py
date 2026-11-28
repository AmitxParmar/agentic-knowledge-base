"""add investigation metrics for M9 observability

Revision ID: b5e8d2f4c9a1
Revises: e8b1c4d2f3a5
Create Date: 2026-11-28 00:00:00.000000
"""

from __future__ import annotations

import sqlalchemy as sa
from sqlalchemy.dialects import postgresql

from alembic import op

revision = "b5e8d2f4c9a1"
down_revision = "e8b1c4d2f3a5"
branch_labels = None
depends_on = None


def upgrade() -> None:
    op.add_column(
        "investigation_runs", sa.Column("started_at", sa.DateTime(timezone=True), nullable=True)
    )
    op.add_column(
        "investigation_runs", sa.Column("finished_at", sa.DateTime(timezone=True), nullable=True)
    )
    op.add_column(
        "investigation_runs",
        sa.Column("metrics", postgresql.JSONB(astext_type=sa.Text()), nullable=True),
    )


def downgrade() -> None:
    op.drop_column("investigation_runs", "metrics")
    op.drop_column("investigation_runs", "finished_at")
    op.drop_column("investigation_runs", "started_at")
