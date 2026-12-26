# Gatehouse: presence nodes

Small radar nodes that tell the Castle Host when something is moving in a room or through a
doorway. The app draws them as a motion-tracker sweep (Security > Presence) and keeps a
list of rooms, occupied or empty, with when each was entered and left.

There is no camera. The Castle Host senses; it does not watch.

> **Status: the firmware has not been run on hardware yet.** It follows the LD2450's
> published serial protocol and is written for a stock ESP32 dev board, but nobody has
> wired one up. The Castle Host side (`castled/src/presence.rs`) and the app side are built and
> tested; the Demo shows what it will look like.

## What one node is

| Part | What it does | Roughly |
|---|---|---|
| ESP32 dev board (ESP32-WROOM-32, "DevKitC") | Reads the radar, sends to the Castle Host over Wi-Fi | $4–8 |
| Hi-Link **LD2450** 24 GHz mmWave sensor | Tracks up to three targets by position (x, y) and speed | $6–12 |
| USB power supply and cable | 5 V for both | whatever is in the drawer |

About **$10–20 a node**. An **LD2410** works too, for a node that only needs to say
"someone is here" (no positions, so no blips on the sweep); choose LD2410 when adding the
node. This firmware reads the LD2450; an LD2410 node needs its own small sketch that sends
`{"present": true}` or `false`.

## Wiring

| LD2450 | ESP32 |
|---|---|
| 5V | 5V (VIN) |
| GND | GND |
| TX | GPIO 16 (RX2) |
| RX | GPIO 17 (TX2) |

The LD2450 talks at 256000 baud; the pins are set in `include/config.h`.

Mount it about chest height, facing into the room or across the doorway. It sees roughly
6 m out and about 60° to each side.

## Pairing a node with the Castle Host

1. The Castle Host has to listen on the home network, not only on its own computer: start it with
   `castled --bind 0.0.0.0:8787` (or the address of the Castle Host on your network). A Castle Host that
   listens only on 127.0.0.1 refuses every node.
2. In the Castle Client App, as an admin: **Security > Presence > Add a node**. Give it a name
   ("Hall door") and a room ("Hall"). The app shows the **node key once**. Copy it.
3. Copy `node/include/config.example.h` to `node/include/config.h` and fill in your Wi-Fi,
   the Castle Host's address and the node key.
4. Flash it with [PlatformIO](https://platformio.org/): from `gatehouse/node`, run
   `pio run -t upload`, then `pio device monitor` to watch it join Wi-Fi.
5. The node turns **online** in the app within a few seconds. Walk past it.

A node's key can report what that node sees and **nothing else**. It cannot read files,
change settings or see other nodes, so a board on the wall never holds the Castle Host token. If a
node is lost or its key leaks, choose **New key** (the old key stops working at once) or
remove the node.

## What it sends

```
POST /api/v1/presence/report
Authorization: Node <node key>
Content-Type: application/json

{"firmware":"gatehouse-ld2450/0.1","targets":[{"x":-420,"y":1830,"speed":-12}]}
```

`x` is millimetres across (negative is to the sensor's left), `y` millimetres straight out,
`speed` centimetres a second (negative is coming closer). At most three targets. A node
without positions sends `{"present": true}`. The Castle Host answers 204, or 401 for a wrong key,
429 when reports come faster than about 12 a second, and 400 for a reading no sensor could
make. A report is at most 2 KB.

The node sends when what it sees changes (at most every 150 ms) and every 2 s when nothing
does. The Castle Host forgets a reading after 3 s and calls a node offline after 30 s of quiet.
Readings live in memory only; a restart of the Castle Host forgets where everyone was.

## Not crying wolf

A security sense that goes off for a curtain is worse than none, so the Castle Host is slow to say
someone is there and quick to show what it sees:

- **A sighting has to last.** A node's blip shows on the sweep at once, but its room counts
  as entered only after someone has been seen for **2 seconds** (gaps under 1.5 s do not
  restart the count). The entry is dated from the first sighting. A flicker that ends
  sooner is tallied on the node as a *brief blip not counted*, so a node that keeps
  flickering is easy to spot.
- **One missed reading does not empty a room.** The room stays occupied until the node has
  seen nobody for 1.5 s.
- **Reach.** *Edit* a node and give it a reach in metres: anything farther out is left out.
  Use it when the node sees through drywall into the next room (24 GHz does).
- **Areas to leave out.** With nobody in the room, press **Leave out** on a node: each blip
  it sees right then becomes an 80 cm area it ignores from then on (a ceiling fan, a
  curtain by a vent, a plant in a draught). Up to four per node; the x on an area counts it
  again. Left-out targets still show on the sweep as small grey dots, and the areas as
  dashed boxes, so you can see the tuning work.

These are applied on the Castle Host, so they work the same for any sensor that sends positions.

## Where this is going (the radar security layer)

From the owner's spec (Wordsmith, Nov 20 2026): radar is the layer that covers the rooms
where cameras are not wanted, for a family of four plus guests, and it must not raise false
alarms. What the research found, and what Castle will build toward:

- **One sensor does not track ten people.** The LD2450 tracks three moving targets and can
  lose someone sitting still past about 2 m. House-wide, ten or more is a number for the
  network of nodes, not for one sensor: a node in every room, and one high-count sensor in
  the big open room where people gather.
- **Per room:** LD2450 for movement; an LD2410 or LD2412 beside it, or the newer LD2460
  (five moving, at least three still), where people sit or sleep.
- **The big room:** a multi-target sensor. Cheapest first: bench test a Hi-Link LD6001A
  (claims ten targets, untested by anyone independent), else an Aqara FP2 (five people),
  else TI's IWR6843 board (rated for about ten people at 85%).
- **Radar proposes, a camera confirms.** An alarm needs a confirmed radar sighting *and* a
  camera agreeing. In a room with no camera, radar alone is a log entry, never an alarm.
  (Castle has no camera layer yet; this is the rule when it does.)
- **Heartbeat** is a different sensor (60 GHz, for example Seeed's MR60BHA2), one still
  person within about 1.5 m: a bedside node, not a room tracker. None is built.

Still open: reading an LD2460 or LD6001A (new firmware), still-presence nodes in bedrooms,
and alarms themselves (nothing pages anyone today; the Castle Host only keeps the room list).

## Honest limits

- **Presence is not identity.** It says something alive is there, not who. A person and a
  large dog look much the same.
- **Pets, fans, curtains and plants in a draught** show up until the sensor is tuned. Hi-Link's
  phone app (HLKRadarTool, over Bluetooth) sets the sensitivity and can mask out areas.
- **Walls.** 24 GHz passes wood, drywall and frosted glass, weaker each time; brick, concrete
  and metal mostly stop it. This is an indoor early-warning sense, not a perimeter fence.
- **Plain HTTP.** The node talks to the Castle Host over plain HTTP on the home network, like the
  rest of Castle today. Someone who can watch your network's traffic could read the
  readings and copy a node's key, and with it send false readings for that one node (and
  nothing more). Replace the key if you suspect that.
- **One sensor sees a cone, not a room.** A big room or an L-shaped one needs two nodes; put
  them in the same room in the app and the room counts as occupied when either sees someone.
