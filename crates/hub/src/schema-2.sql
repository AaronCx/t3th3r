-- What the hub knows about the hardware of a machine, as JSON. It is still here after a start.
ALTER TABLE nodes ADD COLUMN facts TEXT;
-- Not used yet: machines that may be silent, and names for the programs that read.
ALTER TABLE nodes ADD COLUMN may_sleep INTEGER NOT NULL DEFAULT 0;
ALTER TABLE credentials ADD COLUMN name TEXT;
ALTER TABLE pair_codes ADD COLUMN name TEXT;
ALTER TABLE pair_codes ADD COLUMN may_sleep INTEGER NOT NULL DEFAULT 0;
