#!/usr/bin/env bash
# Back up the local Postgres database and prove the dump restores.
#
#   ./deploy/backup-restore.sh
#
# Writes a custom-format dump under backups/, restores it into a throwaway
# database, compares row counts and migration heads, then drops the scratch
# database. The dump is kept (set KEEP_DUMP=0 to remove it on success).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
COMPOSE=(docker compose -f deploy/compose.dev.yaml)

DB="${POSTGRES_DB:-research_workspace}"
OWNER="${POSTGRES_USER:-postgres}"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
BACKUP_DIR="${BACKUP_DIR:-backups}"
DUMP="${BACKUP_DIR}/${DB}-${STAMP}.dump"
SCRATCH="restore_check_${STAMP//[^a-zA-Z0-9]/_}"
SCRATCH="$(printf '%s' "$SCRATCH" | tr '[:upper:]' '[:lower:]')"

mkdir -p "$BACKUP_DIR"

cleanup() {
  "${COMPOSE[@]}" exec -T postgres dropdb -U "$OWNER" --if-exists "$SCRATCH" \
    >/dev/null 2>&1 || true
}
trap cleanup EXIT

echo "==> dump ${DB} -> ${DUMP}"
"${COMPOSE[@]}" exec -T postgres pg_dump -U "$OWNER" -d "$DB" -Fc >"$DUMP"
echo "    size: $(du -h "$DUMP" | cut -f1)"

echo "==> restore into ${SCRATCH}"
"${COMPOSE[@]}" exec -T postgres createdb -U "$OWNER" "$SCRATCH"
"${COMPOSE[@]}" exec -T postgres pg_restore -U "$OWNER" -d "$SCRATCH" \
  --no-owner --no-acl --exit-on-error <"$DUMP"

COUNTS_SQL="
  select 'core.device', count(*) from core.device
  union all select 'core.telemetry_event', count(*) from core.telemetry_event
  union all select 'core.outbox', count(*) from core.outbox
  union all select 'parking.slot', count(*) from parking.slot
  union all select 'parking.slot_event', count(*) from parking.slot_event
  order by 1;"

MIGRATIONS_SQL="
  select 'sqlx_head', coalesce(max(version)::text, 'none')
    from _sqlx_migrations where success
  union all
  select 'alembic_head', coalesce(max(version_num), 'none')
    from alembic_version;"

counts() {
  "${COMPOSE[@]}" exec -T postgres psql -U "$OWNER" -d "$1" -tA -c "$COUNTS_SQL"
}
migrations() {
  "${COMPOSE[@]}" exec -T postgres psql -U "$OWNER" -d "$1" -tA -c "$MIGRATIONS_SQL"
}

echo "==> compare source and restore"
if ! diff -u <(counts "$DB") <(counts "$SCRATCH"); then
  echo "row counts differ after restore" >&2
  exit 1
fi
if ! diff -u <(migrations "$DB") <(migrations "$SCRATCH"); then
  echo "migration heads differ after restore" >&2
  exit 1
fi
echo "    $(counts "$DB" | tr '\n' ' ')"
echo "    $(migrations "$DB" | tr '\n' ' ')"

if [ "${KEEP_DUMP:-1}" = "0" ]; then
  rm -f "$DUMP"
  echo "==> removed ${DUMP} (KEEP_DUMP=0)"
else
  echo "==> kept ${DUMP}"
fi
echo "backup/restore drill passed"
