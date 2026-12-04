# Security gate: the 20 public attacks

Every DOGS app must survive these before it ships. An item passes when it has a test, or a
reasoned check written here with the code it rests on. "Not here yet" means Castle has no such
surface today; the item comes back the day one is added. A failure becomes its own ticket.

Last checked: 2026-12-01, against master dd05321 (items 2, 12, 19, 20 again, now that people
sign in by name); item 14 against a781c9f. The tests column says what still needs a test.

| # | Attack | Castle today | Rests on | Test |
|---|--------|--------------|----------|------|
| 1 | HTTP/2 rapid reset | Pass for castled: it has no HTTP/2 in its build (no h2 crate) and listens on 127.0.0.1 only; an HTTP/2 opening with a reset gets the connection closed, nothing served. Phones reach it through `tailscale serve`, the tunnel's door or ssh, which stand in front of it; those are Go servers with the rapid reset fix. Not done: flooding the tailnet address, which would only load the box. | `Cargo.lock`, box setup | tested: `an_http2_opening_is_refused_as_plain_http1` |
| 2 | Over-long names and secrets | Pass: a name is 40 letters at most; a password, a name typed at sign-in and a recovery key are refused past 256 characters before anything is hashed. Session secrets are rejected by length before anything else. | `people.rs` `too_long`, `sessions.rs` `check` | tested: `over_long_names_and_passwords_are_refused_before_hashing` |
| 3 | SAML bypass | Not here yet: no SAML or single sign-on. | | |
| 4 | Unverified email takes an account | Not here yet: no social or email sign-in. | | |
| 5 | GraphQL alias brute force | Not here yet: no GraphQL. | | |
| 6 | 2FA code replay | Not here yet: no one-time codes. | | |
| 7 | Regex that hangs (ReDoS) | Pass: castled uses no regex crate. The app's regexes are all checked by a test that finds every regex literal in `app/src` and runs it on 20,000-character runs of the characters that make backtracking blow up. It found one: the code-span rule of the guide's Markdown reader took seconds on a long line of backticks (only Castle's own guide pages go through it); it is now a linear scanner, and the guide renders the same. | `app/src/lib/markdown.js` `codeSpans` | tested: `app/src/lib/redos.test.js` |
| 8 | JWT algorithm confusion | Not here yet: no JWTs. Sessions are random secrets kept as SHA-256 on the box. | `sessions.rs` | |
| 9 | Request smuggling | Pass: in front of castled sits either the tunnel's door or `tailscale serve`, both Go reverse proxies that read each request in full and write a fresh one to the box, so the box sees exactly the requests the door saw. Framing the door cannot read for sure (two different lengths, an unknown or misplaced transfer coding, a signed length, a bare line feed in a header) is refused there. Not probed: `tailscale serve` itself, which is the same Go code. | `tunnel/proxy.go` | tested: `TestHiddenRequestsNeverReachTheBox` |
| 10 | Cache poisoning | Pass: every box answer that does not set its own `private, max-age` (pictures, media) is sent `no-store`, refusals included, so no cache in between keeps one. castled never reads X-Forwarded-Host, and the Host header is only checked, never written into an answer. The Steam cache fetches only from Valve's own hosts, whatever Host a client sends. castle.dogs.red is a static site with no per-request pages. | `main.rs` `api_private`, `harden`; `steam.rs` `allowed_upstream` | tested: `box_answers_are_kept_by_no_cache_unless_they_say_private`, `allowed_upstream` test |
| 11 | Spoofed IP header | Pass: no decision rests on X-Forwarded-For or X-Real-IP. The one use of an address for counting (Steam cache) is the socket's own peer. The Access log writes the last X-Forwarded-For hop only when the call came from this computer (where `tailscale serve` hands it on), and only as a record. | `steam.rs` `serve`, `access.rs` `origin` | tested: `a_forged_address_header_is_not_believed`, `the_proxy_is_believed_only_from_this_computer` |
| 12 | Views that skip per-person rules | Pass: a member may call only the routes on an allow list; every file path goes through `may_open`/`may_see`, so a private space opens for its person alone, an admin included. Since 2026-12-03 the rest of the vault, the computer's drives, the bucket and the vault's place open for nobody, the Owner included, until Master is on for that device: the Owner's own or the Owner's grant, plus the person's password, both checked on every request (`master.rs`). | `main.rs` `member_may_call`, `is_master_call`, `may_open`, `may_see` | tested: `a_private_space_opens_for_its_person_alone_an_admin_included`, `master_tests.rs` (off for everyone by every call, on for one device, grant and take back, another account on the device, the Owner's cannot be taken) |
| 13 | Predictable tokens | Pass: box token, sessions, download and play tickets, presence keys, machine keys, AI keys all come from the operating system's random source (`getrandom`). `Math.random` in the app only shuffles music and makes item ids, never a secret. | `main.rs`, `sessions.rs`, `download.rs`, `theater.rs`, `presence.rs`, `watch.rs` `random_hex` | |
| 14 | Timing attacks | Pass: the box token, presence keys and machine keys are compared in constant time (`subtle`). A session or share link is found by the SHA-256 of what was sent, so its time says nothing about the secret; download and play tickets are looked up in a map with a random hash seed, the same. A wrong sign-in runs Argon2 whoever the name is (a person, a person with no password yet, nobody), so its time does not say who is on the box: the no-password case answered in microseconds until 2026-12-01. Recovery keys fail in the AEAD tag check, which is constant-time. The TV door compares HMACs of both strings. | `main.rs` `is_box_token`, `people.rs` `sign_in`, `presence.rs`, `watch.rs` `machine_of`, `sessions.rs`, `spaces.rs`, `functions/d.js` `same` | tested: `a_nearly_right_token_takes_as_long_to_refuse_as_a_wrong_one`, `a_wrong_sign_in_takes_as_long_whoever_the_name_is` |
| 15 | Padding oracle | The vault lock uses AES-256-CBC with HMAC-SHA256 over the ciphertext and checks the HMAC before decrypting, so a tampered file gets one error and no oracle. Moving to AES-GCM is optional. | `os/tools/castle/vault/vault_lock.py` | tested: `test_vault_lock.py` (every byte of the last two blocks, cut or grown files, wrong key: one error, nothing decrypted) |
| 16 | Prototype pollution | Pass: the app has no deep merge and no merge library. Its 11 `JSON.parse` calls read its own storage, a copy of a contact, a node list kept in a Map, or a music catalog that is rebuilt field by field. Spreads and `Object.assign` copy one level, so a `__proto__` key can only reach the one object it lands in. castled parses JSON in Rust (serde): no prototypes. | `catalog.js` `parseCatalog` | tested: `app/src/lib/prototype.test.js` |
| 17 | Template injection | Not here yet: no template engine on the box. The app renders text through Svelte, which escapes it. | | |
| 18 | XML external entities | Pass: quick-xml never fetches external entities or expands custom ones. The bucket listing drops them; the SMS backup import keeps them as plain text. | `bucket.rs`, `comms.rs` | tested: `*_with_its_own_entities_reads_no_file_and_does_not_grow` |
| 19 | WebSocket hijack | Not here yet: castled has no WebSocket. The box's terminal and screen (Home > Specs) travel as one long answer plus short posts, each behind the same token or session as every other call, which a foreign page cannot send. The tunnel passes upgrades and forwards Origin, so the box can refuse a foreign page when one is added. | `relay.rs`, `tunnel/proxy.go` | needed with the first WebSocket |
| 20 | Unicode look-alike accounts | Pass: a person's id is plain letters, digits and dashes, and their name may use only the letters that id is made from (plus the accents it folds), so a Cyrillic "о", a full-width letter, a combining mark, a zero-width space or a right-to-left mark is refused when adding or renaming. | `people.rs` `slug`, `plain_name` | tested: `look_alike_and_invisible_letters_are_refused_in_names` |

## Found while checking

- The vault's HMAC covers the ciphertext but not its header. A changed IV is still refused (the
  tarball hash catches it after decrypting), and cannot work as a padding oracle, since the IV only
  touches the first block. Covering the header too would need a new file format: worth doing with
  the move to AES-GCM, not alone.

- A wrong sign-in for a person with no password yet (the owner, at first) skipped the password
  hash and answered at once, so the clock told an outsider that name was on the box. Fixed with
  item 14.

- Every wrong sign-in name was remembered for its wait, and nothing forgot them, so a flood of
  made-up names grew the list until the box restarted. Now a name is forgotten after a day with no
  wrong try, and at 10,000 names the oldest made-up one goes first, never a real person's count.

- `os/tools/castle/vault/__pycache__/` holds compiled Python files in git. Harmless, but they should not be there.
