-- Real occupancy wiring: which IR channels may drive a slot, and the raw
-- reading below which the slot counts occupied.
--
-- Additive and nullable: a channel without `occupied_below` is ignored by the
-- worker, so unmeasured hardware cannot move slot state. The threshold value
-- and direction (`[HW-TBD]`) must be measured on the bench; raw IR is 0..1023.

alter table parking.slot_sensor
    add column if not exists occupied_below integer
        check (occupied_below is null or occupied_below between 0 and 1023);
