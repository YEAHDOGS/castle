-- Which of the app's tutorials an account has had, so each shows once ever, on any device,
-- browser or way in. Applies on top of 0001..0004.
--
-- '' none yet, 'all' none ever again (skipped one, or took the full Tour), else the ids of the
-- sections whose tutorial was shown, with one space between ("home storage").
ALTER TABLE people ADD COLUMN tutorials TEXT NOT NULL DEFAULT '';

-- Everyone who already has an account has seen them, many times over.
UPDATE people SET tutorials = 'all';
