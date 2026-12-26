# castle-tunnel (castle-net)

Licensed GPL-3.0 (LICENSE here), because it includes Mullvad's quantum-resistant handshake
library (wgephemeralpeer, GPL-3). The rest of Castle is MIT and talks to it only over local
sockets.

Two networks in one engine, both WireGuard:

- **Private** (below): Tailscale's engine, so a Castle device reaches its Castle Host from anywhere.
- **Anonymous** (`castle-tunnel mullvad`, mullvad.go): the owner's own Mullvad account, for
  downloads that ask for it. Sign in with the account number from Castle (Links and Downloads >
  Mullvad); the Castle Host becomes one of the account's devices and keeps only its own key. The
  tunnel is userspace WireGuard on its own network stack, made quantum-resistant with
  ML-KEM-1024 and Classic McEliece through Mullvad's library before anything uses it.

```
castle-tunnel mullvad -state /var/lib/castle-net -run /run/castle-net
```

The private tunnel that lives inside the Castle Client Apps, so a device needs nothing but Castle to reach its Castle Host from outside the house. No Tailscale app, no system network adapter, nothing opened on the home router.

It runs Tailscale's own engine (`tsnet`, BSD licensed) in one small process. The app starts it, and from then on talks to a door on `127.0.0.1`; everything sent there goes to the Castle Host through the tunnel.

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
- Desktop app: with `"tunnel": { "box": "https://box.<tailnet>.ts.net" }` in box.json the app starts the helper (bundled next to it, built by `app/scripts/tunnel.js`), opens the sign-in page for a new device, and talks to the door on 127.0.0.1:8788. The window asks for the Castle Host token once and keeps a session.
- Next: a live run on a computer away from home; the Castle Host pairs a device by link or QR; Android (the engine as a library inside the app, tried on a real phone).
