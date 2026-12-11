-- How long a trial was blocked on a file lock held by another process
-- (ADR 0040 section 2): its wall_ms and its time limit leave it out, and the
-- comparison says so, also when it is read again later.
ALTER TABLE trials ADD COLUMN lock_waited_ms INTEGER NOT NULL DEFAULT 0;
