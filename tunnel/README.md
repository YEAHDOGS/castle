# castle-tunnel

The private tunnel that lives inside the Castle apps, so a device needs nothing but Castle to reach its box from outside the house. No Tailscale app, no system network adapter, nothing opened on the home router.

It runs Tailscale's own engine (`tsnet`, BSD licensed) in one small process. The app starts it, and from then on talks to a door on `127.0.0.1`; everything sent there goes to the box through the tunnel.

```
castle-tunnel -state <folder> -box https://box.<tailnet>.ts.net [-name castle-phone] [-listen 127.0.0.1:0]
```

It answers on stdout, one JSON object per line:

| event   | meaning |
|---------|---------|
| `login` | First run on this device: open `url` to add it to the tailnet. Shown once; the identity is kept in `-state`. |
| `ready` | The device is on the tunnel. Talk to `listen` from now on. |
| `error` | Said in plain words. After a fatal one the helper exits. |

It refuses to listen anywhere but this device.

## Build and test

```
cd tunnel
go test ./...
CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o castle-tunnel .
```

## Where it stands

- Done: the helper, its tests, and a live check that a new device gets its login link.
- Desktop app: with `"tunnel": { "box": "https://box.<tailnet>.ts.net" }` in box.json the app starts the helper (bundled next to it, built by `app/scripts/tunnel.js`), opens the sign-in page for a new device, and talks to the door on 127.0.0.1:8788. The window asks for the box token once and keeps a session.
- Next: a live run on a computer away from home; the box pairs a device by link or QR; Android (the engine as a library inside the app, tried on a real phone).
