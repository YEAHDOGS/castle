-- Castle accounts at c.dogs.red: people, the castles they belong to, invites and sign-in state.
-- No email, no password: a person is the provider account they signed in with (its subject id)
-- and the name it gave. Real names of people, castles and the reserved list live only here,
-- in the database, never in the repository.

-- A person. `name` is what the provider called them, shown to a castle's owner when they ask to join.
CREATE TABLE people (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  created INTEGER NOT NULL
);

-- How a person signs in: one row per provider account (google, apple, facebook).
CREATE TABLE identities (
  provider TEXT NOT NULL,
  subject TEXT NOT NULL,
  person TEXT NOT NULL REFERENCES people(id),
  created INTEGER NOT NULL,
  PRIMARY KEY (provider, subject)
);
CREATE INDEX identities_person ON identities(person);

-- A castle: its address name, the name it is shown by, and its box's public door
-- (https://<box>.ts.net:8443). People and castles share one namespace.
CREATE TABLE castles (
  name TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  door TEXT NOT NULL,
  created INTEGER NOT NULL
);

-- Names no castle or person may take (filled from outside the repository).
CREATE TABLE reserved (
  name TEXT PRIMARY KEY
);

-- An invite link to one castle. Only the SHA-256 of its key is kept. `expires` NULL: never.
-- `max_uses` NULL: no cap. `uses` is counted by one conditional UPDATE, so it is atomic.
CREATE TABLE invites (
  id TEXT PRIMARY KEY,
  castle TEXT NOT NULL REFERENCES castles(name),
  key_hash TEXT NOT NULL UNIQUE,
  created INTEGER NOT NULL,
  expires INTEGER,
  max_uses INTEGER,
  uses INTEGER NOT NULL DEFAULT 0,
  revoked INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX invites_castle ON invites(castle);

-- Who belongs to which castle. An accepted invite makes a pending row; only the castle's
-- owner, from the box, turns it approved or denied.
CREATE TABLE members (
  castle TEXT NOT NULL REFERENCES castles(name),
  person TEXT NOT NULL REFERENCES people(id),
  status TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'denied')),
  invite TEXT,
  asked INTEGER NOT NULL,
  decided INTEGER,
  PRIMARY KEY (castle, person)
);
CREATE INDEX members_person ON members(person);

-- A signed-in browser at c.dogs.red. Only the SHA-256 of the cookie is kept.
CREATE TABLE sessions (
  hash TEXT PRIMARY KEY,
  person TEXT NOT NULL REFERENCES people(id),
  created INTEGER NOT NULL,
  expires INTEGER NOT NULL
);
CREATE INDEX sessions_person ON sessions(person);

-- A sign-in on its way to a provider and back: ten minutes at most, used once.
CREATE TABLE auth_states (
  hash TEXT PRIMARY KEY,
  provider TEXT NOT NULL,
  verifier TEXT NOT NULL,
  nonce TEXT NOT NULL,
  castle TEXT,
  invite TEXT,
  expires INTEGER NOT NULL
);

-- What happened: invites used, requests, approvals, denials, refused tickets. No personal data
-- beyond the person's id.
CREATE TABLE events (
  at INTEGER NOT NULL,
  castle TEXT,
  person TEXT,
  what TEXT NOT NULL,
  detail TEXT
);
CREATE INDEX events_castle ON events(castle, at);

-- Rate limits: one counter per address (hashed), kind and window.
CREATE TABLE hits (
  bucket TEXT PRIMARY KEY,
  count INTEGER NOT NULL,
  until INTEGER NOT NULL
);
