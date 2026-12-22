-- P1 reservation prototype core.
--
-- Additive to 0003. The existing booking state machine and exclusion
-- constraint stay unchanged; this adds the prototype read/update fields.

alter table parking.reservation
    add column vehicle_plate text,
    add column updated_at timestamptz not null default now();

alter table parking.reservation
    add constraint reservation_vehicle_plate_len
    check (vehicle_plate is null or char_length(vehicle_plate) between 1 and 32);

create index reservation_user_time_idx
    on parking.reservation (tenant_id, user_id, starts_at desc)
    where user_id is not null;
