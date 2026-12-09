-- Castle accounts move to Clerk (accounts/README.md). Applies on top of 0001_accounts.sql.
-- Clerk holds how a person signs in (an email address, a username, a password, a Google,
-- Apple or Facebook account); this database still holds none of that: a person here is an id,
-- the name they are shown by (their own, or the username they chose until they give one), and
-- Clerk's user id in `identities` (provider 'clerk').

-- The site's own sign-in round trip is gone with the own-OIDC code.
DROP TABLE auth_states;

-- Which ways in a person has, by kind only ("google,apple", "password"): shown to a castle's
-- owner beside a join request. Never an address itself.
ALTER TABLE people ADD COLUMN providers TEXT NOT NULL DEFAULT '';

-- Who an invite is for, in the owner's words (60 characters). Shown to the owner only.
ALTER TABLE invites ADD COLUMN label TEXT;

-- A castle's owner links their own account from the box: a member row with role 'owner',
-- pending until an admin on the box confirms it. One owner per castle, counting one that is
-- still waiting; a refused link frees the place.
ALTER TABLE members ADD COLUMN role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('member', 'owner'));
CREATE UNIQUE INDEX members_one_owner ON members(castle) WHERE role = 'owner' AND status IN ('pending', 'approved');

-- A castle's base page (c.dogs.red/<castle>), written only by its box. `doc` is the JSON the
-- box sent, checked and bounded, without the picture; `cover` is the picture's base64 and
-- `cover_type` its kind (image/webp, image/jpeg or image/png), kept apart so showing the page
-- never reads it.
CREATE TABLE pages (
  castle TEXT PRIMARY KEY REFERENCES castles(name),
  doc TEXT NOT NULL,
  cover TEXT,
  cover_type TEXT,
  updated INTEGER NOT NULL
);

-- An app or a TV asking to sign in (the device flow). Only the SHA-256 of each code is kept:
-- `hash` of the long code the device holds, `user_hash` of the short one in the link a person
-- opens. `person` is set when that person says yes; the device's next ask then trades the row
-- for an app token. Ten minutes, one use.
CREATE TABLE devices (
  hash TEXT PRIMARY KEY,
  user_hash TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  person TEXT REFERENCES people(id),
  created INTEGER NOT NULL,
  expires INTEGER NOT NULL
);

-- A signed-in app (Castle on a phone, a computer, a TV). Only the SHA-256 of its token is
-- kept. 180 days; listed and taken back on the account page by `id`.
CREATE TABLE tokens (
  id TEXT PRIMARY KEY,
  hash TEXT NOT NULL UNIQUE,
  person TEXT NOT NULL REFERENCES people(id),
  name TEXT NOT NULL,
  created INTEGER NOT NULL,
  used INTEGER NOT NULL,
  expires INTEGER NOT NULL
);
CREATE INDEX tokens_person ON tokens(person);

-- A code a box made for its owner to link the castle to their account (c.dogs.red/claim).
-- Only its SHA-256 is kept. Ten minutes, one use, one live code per castle.
CREATE TABLE links (
  hash TEXT PRIMARY KEY,
  castle TEXT NOT NULL REFERENCES castles(name),
  created INTEGER NOT NULL,
  expires INTEGER NOT NULL
);
CREATE INDEX links_castle ON links(castle);
