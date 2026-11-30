-- The drawn width and height of an image upload, read from its header, so clients keep the exact box before it loads.
-- NULL: not measured yet (an upload from before this, measured once at the next start, or not an image).
-- 0 and 0: measured, and the header could not be read. Clients get no size then.
ALTER TABLE uploads ADD COLUMN width INTEGER NULL;
ALTER TABLE uploads ADD COLUMN height INTEGER NULL;
