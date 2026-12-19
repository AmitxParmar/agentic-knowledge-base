-- Ingest hot path: remember the last accepted sensor timestamp on the state
-- row so a frame can be rejected as stale without scanning `slot_event`.
--
-- Additive and idempotent: the column is nullable, and the backfill only fills
-- rows that do not have it yet.

alter table parking.slot_state
    add column if not exists last_sensor_event_at timestamptz;

update parking.slot_state st
set last_sensor_event_at = e.last_at
from (
    select slot_id, max(occurred_at) as last_at
    from parking.slot_event
    where source in ('sensor', 'simulator')
    group by slot_id
) e
where e.slot_id = st.slot_id
  and st.last_sensor_event_at is null;
