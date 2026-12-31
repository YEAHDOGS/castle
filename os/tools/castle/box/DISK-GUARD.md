# Castle disk guard

Run `sudo ./install-io-guard` from this folder. The host needs Python 3, systemd and cgroup v2 with the io controller. Install the matching castle-update and castled builds for update checks and Castle notifications. The guard has no network client. It samples kernel counters every five seconds and writes only on transitions. Its service starts independently of the Castle web server.

| Workload | Rolling write budget | Rolling read budget | Action |
| --- | --- | --- | --- |
| Money24 account, Money24 history, AMBlog, Ollama, each separately | 1 GiB/min or 16 GiB/hour | 4 GiB/min or 96 GiB/hour | Stop the named service and block its restart |
| Castle server, per device | 12 GiB/5 min or 96 GiB/hour | 48 GiB/5 min or 384 GiB/hour | Cap just the affected direction to 2 MB/s writing or 24 MB/s reading |

At half a budget the guard logs a warning. A burst alone can cross a budget. Castle never receives a stop command. Its runtime limit clears after two minutes below half the capped rate. Keep these two cap values reserved for the guard. Systemd applies the limits to the whole service, so other transfers on that disk can slow down. The guard sees kernel block I/O charged to the service, which can miss work attributed to other helpers, cached reads or very short-lived units. Reboot or guard restart resets the sample windows. Only the stop markers persist across boot.

The global log and connected Castle alerts receive disk events via the journal on the next scan, normally within a minute. Notification delivery depends on a reachable Castle and an active watcher. Inspect the independent record with `journalctl -u castle-io-guard`. Check enforcement with `cat /sys/fs/cgroup/system.slice/castle.service/io.max`. An empty file means no limit. The guard leaves SSH, networking and the system journal alone.

After fixing a stopped app, archive its specific marker from `/var/lib/castle-io-guard/<service>.trip` outside that directory and restart the guard to start fresh counters. Only then start the repaired service. Removing the marker never enables a disabled service. For a new dedicated service, register it in SYSTEM in castle-io-guard and in the installer's app list and rerun the installer. Never register shared system services or use a web-supplied unit name.
