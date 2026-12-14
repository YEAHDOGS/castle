-- Self-hosted castles (notes/self-host.md). Applies on top of 0001..0003.
--
-- A box set up with the installer pairs itself: it makes its own 256-bit secret, shows a short
-- code, and the person who approves that code at castle.dogs.red/pair names the castle and
-- becomes its owner. Nothing about it is typed into Cloudflare by hand, so the box's secret is
-- kept here (the owner's first box still has its secret in the DOOR_BOX_KEYS secret, which is
-- read first).

-- One row per secret a castle's box holds, newest first by `created`. `key` is 64 hex.
CREATE TABLE box_keys (
  castle TEXT NOT NULL REFERENCES castles(name),
  key TEXT NOT NULL CHECK (length(key) = 64),
  created INTEGER NOT NULL,
  PRIMARY KEY (castle, key)
);

-- How castle-edge reaches the castle's box:
--   'vpc'    the Workers VPC binding DOOR (a cloudflared tunnel on the owner's account)
--   'uplink' the box keeps one WebSocket open to castle-edge's BoxUplink Durable Object
ALTER TABLE castles ADD COLUMN reach TEXT NOT NULL DEFAULT 'vpc' CHECK (reach IN ('vpc', 'uplink'));
