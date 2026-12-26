# Play on the castle

The castle computer runs a game and shows it in the Castle Client App, wherever the app is: a phone, a
laptop, a browser. Arcade > a game > **Play on the castle**. The other way of playing, Play on
this computer, takes the game to a Windows PC instead (`app/src/lib/arcade-here.js`).

## How it goes

```text
app                              castled                       castle-arcade@.service (castled arcade)
CastlePlayer, WebCodecs  <----   GET  /arcade/stream/out  <--  labwc + RetroArch on the graphics card,
CastlePad, keys, pad     ---->   POST /arcade/stream/in   -->  H.264 by ffmpeg (VA-API), sound as Opus
```

One long answer the app reads, and small posts back, like the castle's terminal and screen. So it
works over the home network, Tailscale and castle.dogs.red alike, with no port to open.

- **The job** (`castled/src/arcade_stream/stage.rs`) starts when castled connects to
  `/run/castle/arcade.sock`, one per game. It runs as its own account with no network, sees only
  the games folder, and writes only the folders saves live in.
- **One game at a time.** Only the device that started it watches and plays it; its owner on
  another device, or an admin, may stop it. With nobody watching, the game pauses at once and ends
  after a minute. It also ends when its device signs out, and after an hour with nothing pressed.
- **Saves** are the games drive's own files. A game goes on from the newest save of any core that
  keeps it in the same form (`cores.rs`), and what it writes is recorded like any other save.
- **The picture follows the line**: 8, 5, 3, 1.5 or 0.7 Mbit/s (`wire.rs` LEVELS, `pace.rs`). An
  hour takes about 1.4 GB at the level a game starts with from away, up to 3.6 GB on a good line.

## Setting it up (root, once)

In the update window, or any time (it opens the window for its own packages and shuts it again):

```sh
cd os/tools/castle/box/arcade
sudo bash castle-arcade-install   # packages, account, units, graphics card rule; the file says each
```

castled itself has to be this version first. Run it again after moving the games folder. Its
first lines say how to take it out again.

Until then, and for each console with no core, the game's card says what is missing.

### PlayStation 2

No package has the good core, so the file is put in place by hand:

1. `pcsx2_libretro.so` in `/opt/castle/arcade/cores/`, owned by root, mode 644. libretro builds it:
   `https://buildbot.libretro.com/nightly/linux/x86_64/latest/pcsx2_libretro.so.zip`.
   It publishes no checksum, and the file runs as a program: fetch it once, keep it, and do not
   replace it by itself every night.
2. The console's own BIOS (1 MB or more) in `Apps/PCSX2/bios` on the games drive.

Memory cards are PCSX2's own, `Mcd001.ps2` and `Mcd002.ps2` in `Apps/PCSX2/memcards`, so what a
game saves on its card is shared with PCSX2 on a PC. PCSX2's save states are not.
`libretro-play` (a package) plays some PlayStation 2 games with no BIOS, but keeps other cards.

PlayStation games run with `libretro-beetle-psx-hw`. `swanstation`, `prosystem` (Atari 7800) and
`virtualjaguar` have no package either and go in the same folder.

## The graphics card must not sleep

With no monitor, an AMD card goes to sleep after five idle seconds. If a program has its video
encoder open then (a paused game did, in testing), the driver fails:

```text
amdgpu: suspend of IP block <vce_v3_0> failed -22
```

and the card answers no program again until the computer is restarted. So the job closes its
encoder two seconds after the last picture, and `70-castle-arcade.rules` keeps the card awake. If
it happens anyway, the app says to restart the castle computer.

## Limits

- A browser decodes the picture only on a secure address (https), or in the Castle Client App. On a plain
  `http://` home address the app says so.
- From away, each press is one request to castle.dogs.red, at most 16 a second while a stick moves.
  Cloudflare's free plan counts 100,000 a day for everything: about two hours of a stick that never
  rests, far more of ordinary play. A castle on the shared door also has that door's own daily
  limits. Over Tailscale there are none.
- PSP games on a Windows PC run in PPSSPP itself, which keeps its saves elsewhere: not shared.
- Changing discs during a game is not there; start with the disc you want.
- DS: the right stick moves the stylus and TOUCH presses it.
- Local AI models on the same card share its memory with the game.

## Checking a castle

`testcore.c` next to the units is a test card in the shape of a core: it shows every button, both
sticks and a frame counter, and needs no game. The file says how to build it.
