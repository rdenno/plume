-- Save-only games: added by hand so Plume keeps the saves of a game installed some other way
-- (a Steam copy, say). They have no library folder and no files, and a scan never removes
-- them. A library folder that later gets the same id takes the record over (save_only = 0).
ALTER TABLE games ADD COLUMN save_only INTEGER NOT NULL DEFAULT 0;
