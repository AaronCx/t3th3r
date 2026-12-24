-- What the hub knows about the hardware of a machine, as JSON. It is still here after a start.
ALTER TABLE nodes ADD COLUMN facts TEXT;
-- The names are those of browsers. A machine that may sleep makes no alert while it is silent.
ALTER TABLE nodes ADD COLUMN may_sleep INTEGER NOT NULL DEFAULT 0;
ALTER TABLE credentials ADD COLUMN name TEXT;
ALTER TABLE pair_codes ADD COLUMN name TEXT;
ALTER TABLE pair_codes ADD COLUMN may_sleep INTEGER NOT NULL DEFAULT 0;
