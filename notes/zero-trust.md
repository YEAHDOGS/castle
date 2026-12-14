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
- The apps follow the door address the account API gives, as given, after checking that its
  host and path are this castle's. A saved `castle.dogs.red/<castle>` address is answered 401
  there, and the app goes back in with its account. Old browser links redirect. Tailscale and
  local connections stay independent.

See [Per-castle origins](self-host.md#per-castle-origins) for rollout and same-site risks.
