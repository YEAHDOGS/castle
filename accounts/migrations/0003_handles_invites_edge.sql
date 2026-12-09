-- Castle accounts move to castle.dogs.red, user hubs (/u/<username>), rich invites,
-- and Durable Object sessions. Applies on top of 0001_accounts.sql and 0002_clerk_accounts.sql.
--
-- Live browser sessions, app tokens, device codes and claim nonces now live in the
-- SessionStore Durable Object on castle-edge (accounts/edge/worker.js). D1 keeps people,
-- handles, castles, memberships, invites, base pages, events and rate-limit counters.

-- Each person's chosen handle (from their Clerk username, lowercase). Never an email address.
-- Castle names (/<castle>) and user handles (/u/<handle>) are separate namespaces.
ALTER TABLE people ADD COLUMN handle TEXT;
CREATE UNIQUE INDEX people_handle ON people(handle) WHERE handle IS NOT NULL;

-- Old handles 301-redirect to the person's current handle for 30 days, then free up.
-- Shown only to the signed-in owner (zero enumeration for anyone else).
CREATE TABLE handle_redirects (
  old_handle TEXT PRIMARY KEY,
  person TEXT NOT NULL REFERENCES people(id),
  expires INTEGER NOT NULL
);
CREATE INDEX handle_redirects_person ON handle_redirects(person);
CREATE INDEX handle_redirects_expires ON handle_redirects(expires);

-- Rich invites: one-person binding (default on), short invitee note (plain text, max 280 chars),
-- and plain-word grant summary (JSON array of strings) shown escaped on the invite page.
ALTER TABLE invites ADD COLUMN one_person INTEGER NOT NULL DEFAULT 1;
ALTER TABLE invites ADD COLUMN bound_person TEXT REFERENCES people(id);
ALTER TABLE invites ADD COLUMN note TEXT;
ALTER TABLE invites ADD COLUMN summary TEXT;
