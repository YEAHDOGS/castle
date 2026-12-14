# Per-castle client URLs

- Sign in at `https://castle.dogs.red/<castle>`. Invites, account management, pairing and
  `/api/door/*` remain there. The account session never goes to a box.
- Web entry redirects to `https://<castle>.box.dogs.red/<castle>/enter?t=<one-time-ticket>`.
  A browser uses its own castle's `__Host-castle` cookie. Leaving goes back to the account
  site. Signing out also asks for confirmation there before ending the account session.
- Desktop and Android send the account bearer only to the account API. Its `POST /api/door/enter`
  returns `door = https://<castle>.box.dogs.red/<castle>` and an app ticket. Exchange the
  ticket at `POST <door>/api/v1/enter` with credentials omitted. Use the resulting box
  bearer only at that door. Keep the castle prefix exactly once on app, file and media URLs.
- Shared connection helpers upgrade saved legacy door URLs locally and check that host and
  path match the selected castle. Old browser links redirect. Cross-origin redirects cannot
  carry a saved Authorization header. Tailscale and local connections stay independent.

See [Per-castle origins](self-host.md#per-castle-origins) for rollout and same-site risks.
