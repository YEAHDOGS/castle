# Your own castle on Windows (alpha v0.0.1)

A new owner installs Castle on their own Windows PC and makes their own castle, with nobody
from DOGS at the keyboard. Part 1 to 4 are for that person. Part 5 is where this stands (2026-12-16).

## 1. Before you start

- A Windows 10 or 11 PC that stays on and plugged in. A laptop is fine, lid closed too.
- An account on that PC that can say **Yes** to Windows' permission prompt (an administrator).
- A **Castle account**. Sign-up is by invite: the person who invited you sends it to your email first.
- Optional, for the backup way in: a free Tailscale account (sign in with Google or Apple).
- Optional, for Automation Stable: Docker Desktop and PowerShell 7 (part 3).

## 2. Install and make the castle

1. Open <https://github.com/YEAHDOGS/castle/releases>. Take the newest **Castle Windows build**
   and download `castle-windows-latest.exe`.
2. Run it. Windows says "Windows protected your PC" (the installer is not signed yet):
   **More info** > **Run anyway**. It installs for you alone, with no permission prompt.
3. Castle opens. **Sign in** (your browser opens; sign in there and come back).
4. **No castles yet. Create one?** > **Use this as a Castle**. If your Castle account already
   belongs to another castle, click **+ NEW CASTLE** under your castle list, then **Use this as a
   Castle**.
5. **Storage**: pick the drive where this new castle will live. The biggest one that is not `C:`
   is offered, and Castle makes a `Castle` folder on it (existing files are not moved). **Next**.
   After setup, you can also pick a **Storage root** in **Settings > Storage > Storage root** if
   you want everyone's folders and Shared spaces in a specific folder on a drive.
6. **Access**: leave it as it is unless you know you want something else. **Next**.
7. **Checks**: press **FIX**. Windows asks once: **Yes**. Both lines turn green:
   "Runs with nobody signed in, after restarts too" and "Never sleeps on power, lid closed too".
   **Next**.
8. **Backup way in**: **Get Tailscale** (Windows asks once: **Yes**) > **Sign in to Tailscale** in
   the browser > **Turn it on**. Or skip it; it can be done later from Settings > Storage.
9. **Name**: type a name. The line under it shows the address, `castle.dogs.red/<name>`.
   **Make it**.
10. **Done** shows the address and a Health line. It should read
    `Runs 24/7 · Never sleeps · Online`, and `Backup way in` if you did step 8. `Updates by hand`
    in orange is expected for now.
11. **Restart the computer once.** Builds up to windows-123 need this before the castle answers
    at castle.dogs.red (part 5, "Fixed"). Later builds do not.

## 3. Check that it works

On another device (a phone on mobile data is the real test):

- Open `castle.dogs.red/<name>` and sign in with your Castle account. Your castle opens.
- Restart the PC and **do not sign in to Windows**. Open the address again from the phone. It
  still opens: the castle runs before anyone signs in.

On the PC, in a PowerShell window (no administrator needed). Each line only reads:

```powershell
sc.exe query CastleBox                                # STATE : 4 RUNNING
sc.exe qc CastleBox                                   # START_TYPE : 2 AUTO_START, LocalSystem
curl.exe -s http://127.0.0.1:8787/api/v1/hello        # one line of JSON with "build"
Get-Content C:\ProgramData\Castle\box.log -Tail 30    # what the castle said
```

In `box.log`, after "Make it", look for:

- good: `public door for <name> on 127.0.0.1:8788, published at https://castle.dogs.red/<name>`
- bad: `the public door could not listen on 127.0.0.1:8788`. Restart the computer (step 11).
  Builds up to windows-123 still showed "Online" in Health when this happened; newer builds show
  **Public door could not start** instead.

## 4. Automation Stable

The castle's files are online day and night. Automation Stable is different: it runs **only
while you are signed in to Windows and Castle is in the tray** (the icon by the clock). The
service never starts Docker or scripts itself. Signed out, or after **Quit Castle**, the Stable
says "Automation Stable is paused while signed out of Windows" and everything else carries on.

To make it ready:

1. Install **Docker Desktop** and start it. Wait until it says the engine is running.
2. Install **PowerShell 7**: `winget install Microsoft.PowerShell` (or from the Microsoft Store).
3. **Quit Castle** from the tray icon's menu and open Castle again. It only sees programs that
   were installed before it started.
4. Settings > Storage > **Castle setup** > Access: **Automation Stable** on. On Checks the line
   "Docker and PowerShell 7, for the Stable" is green. **Save**.
5. Open **Automation Stable**. It lists the automations instead of "paused".

To check it from PowerShell:

```powershell
docker info --format '{{.ServerVersion}}'                        # a version, not an error
pwsh -v                                                          # PowerShell 7.x
Get-Content "$env:LOCALAPPDATA\Castle\stable.json"               # {"port":N,"pid":M}: it is running
Get-Content "$env:APPDATA\net.wearedogs.castle\stable.log" -Tail 5   # Stable worker on 127.0.0.1:N
```

No `stable.json` means the Stable's program is not running: open Castle. The first automation
you start downloads its machine, which takes a while.

## If something goes wrong

| What you see | What to do |
| --- | --- |
| FIX says "Windows asked for permission, and it was not given." | Press FIX again and say Yes. A standard account needs an administrator's password there. |
| FIX says "Castle could not set up the service: ..." | Send that line to whoever invited you, and `%APPDATA%\net.wearedogs.castle\service-report.txt`. The castle cannot be made on Windows without the service. |
| "The Castle service did not start." | Send whoever invited you the last 30 lines of `C:\ProgramData\Castle\box.log`. |
| Health says **Stopped** | Press its FIX. No prompt is needed to start it. |
| Health says **Updates by hand** | Expected for now (part 5). |
| The address does not open from the phone | Check `box.log` as in part 3. Restart the computer once. |
| The Stable says Docker or PowerShell 7 is not installed, and it is | Quit Castle from the tray and open it again. |
| Installing a newer Castle by hand says it cannot write `castled.exe` | Quit Castle from the tray first, then run the installer again. |

To update by hand: Quit Castle from the tray, run the newer `castle-windows-latest.exe`, open
Castle. The castle itself keeps running through it.

To stop hosting: Settings > Storage > **STOP HOSTING** (Windows asks once). The service goes;
your files stay where they are. Uninstalling Castle asks the same question.

## 5. Where this stands (2026-12-16)

### Fixed (in the working tree, not committed, not in a build yet)

**A new Windows castle was shut to castle.dogs.red until the first restart.** The Stable
worker asked for port 8788. That is the public door's port, and the door takes no other
(`castled/src/door.rs`, `DEFAULT_BIND`). The app starts the worker as soon as the service is
installed, which is before "Make it" pairs the castle. When the Castle Host started again as a paired
castle its door could not listen, and what castle.dogs.red sent went to the worker instead,
which has none of the castle's pages. Health said "Online" all the while (the link to
castle.dogs.red was up). A restart hid it: the service starts before sign-in and takes 8788
first.

- `app/src-tauri/src/stable_worker.rs`: the worker is asked for port 0, any free port. It
  already writes the port to `stable.json` and the service already reads it there.
- `castled/src/stable_proxy.rs`: the same when no `--port` is given.

windows-123 and earlier still have it, which is why step 11 is there. Remove step 11 once a
build with this change is out.

### Checked

- `castled`: `cargo test`: 818 pass, 2 ignored (41 of them the service, the Stable and what the
  service may run: `cargo test -- stable_proxy winservice service_paths`).
- `app/src-tauri`: `cargo test`: 42 pass, 2 ignored (one writes the real registry, one asks
  the real Tailscale; both are run by hand only).
- A pretend host in a scratch folder, 45 checks, all pass. No service installed, no
  administrator, nothing written outside the folder:
  - `castled service install --dry-run` prints the right plan for this computer; `remove
    --dry-run` names only `Program Files\Castle Box` and `ProgramData\Castle`, never the
    vault; `rollback --dry-run` and `service run` by hand refuse. None of them changed a file.
  - castled started the way the service starts it (`CASTLE_SERVICE`, the owner's profile by
    name, a PATH of System32) on a new vault: answers `/api/v1/hello`, serves the web app from
    its own folder, keeps the token where the app looks, answers Phoenix with "Not on a
    hosted Windows castle yet.", and the Stable with 503 "paused" while there is no worker.
  - the worker started the way the app starts it: took a free port (61477, not 8788), wrote
    `stable.json` and a secret only its owner and SYSTEM can read, refused the Castle Host token and
    any call but the Stable's; the castle then passed `/clones`, `/clones/machines` and
    `/clones/host` to it, and said "PowerShell 7 is not installed." where that was true.
  - the worker stopped when asked as the app asks, removed its two files, the Stable paused
    and the rest went on; started again it had a new secret and the castle found it.

### Not checked, and what could still stop a new owner

1. **The service has not been installed for real in this pass**: the permission prompt,
   `sc create`, the service starting under Windows, a restart with nobody signed in. On Windows
   the wizard cannot finish without it (`UseThisCastle.svelte`, `make` calls `host_here` first),
   so there is no way round a failed FIX. It needs one run on a throwaway Windows PC or VM
   before anyone tries.
2. **No release key yet** (`castled/src/release-key.pub` is empty; windows-123 has no
   `SHA256SUMS.sig`). A computer that hosts a castle installs only signed, promoted builds, so
   A hosting PC will not update itself, in the app or at night. Its owner updates by hand until the key
   is made (`notes/self-host.md`, "Signed releases").
3. **Pairing and sign-in were not run**: they need castle.dogs.red, which is production. So
   "Make it", the invite and the first sign-in from a phone are untested here.
4. **No automation was started**: that needs Docker and downloads a machine. Listing, checks
   and the pass-through were tested; a real run was not.
5. **The installer was not built or run.** `nsis/hooks.nsh` was read, not exercised.
6. A newer installer run by hand while Castle is open leaves the worker (or the app's own Castle Host)
   holding `castled.exe`: Tauri's installer closes only `castle.exe`. Quit from the tray first.
   The app's own update already stops both.
7. A new owner needs an invite to make an account. Whether Clerk is set to send one was not looked at.

`notes/self-host.md` still says the Stable is off under the service. It is the worker's now.
