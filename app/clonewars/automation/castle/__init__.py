"""Castle's automation library: what a compiled Castle script calls, inside the machine.

A script (automation.castle) becomes main.py, which starts with ``run = castle.start()`` and
does every step inside ``with run.step(line, said):``. The run reports to the Castle box as it
goes: which line it is on, what it says, the rows it posts, the values it tracks, pictures of
the screen, and how it ended. The box keeps all of it in its database and shows it in Clones.

Every report carries a number (``seq``) that only goes up in its run. The box takes each number
once, so a report is simply sent again when its answer was lost. Reports the box could not be
given wait in a file, in order, and go first as soon as it answers again.

Only the standard library is needed here. The browser (Playwright) is loaded by ``website``,
so a script that never opens a website runs on a bare Python.
"""

import base64
import http.client
import json
import os
import re
import sys
import time
import traceback
import urllib.error
import urllib.request
from contextlib import contextmanager

from .days import last_business_day, today
from .data import average, divide, drop, highest, keep, lowest, max, measure, median, min, multiply, number, sort, sum, unique  # noqa: F401

RUN_FILE = "castle-run.json"
REPORT_PATH = "/api/v1/clones/report"
REPORT_TIMEOUT = 10
REPORT_TRIES = 3
MAX_ROWS = 2000
MAX_LOG_LINE = 2000
SPOOL = os.path.expanduser("~/castle-results.ndjson")
# "save page as" and "open each ... and save": the most one page may be, and one run may keep.
MAX_PAGE_BYTES = 5 * 1024 * 1024
MAX_PAGES = 500
# At the end of a run, how long the machine keeps trying to hand over what still waits.
HAND_OVER_S = 600
# A run waiting for a person rings the phone at most this often.
CALL_EVERY_S = 60


def _now():
    return int(time.time() * 1000)


def _clean(value):
    """A value as JSON can carry it: numbers stay numbers, the rest becomes text."""
    if value is None or isinstance(value, (bool, int, str)):
        return value
    if isinstance(value, float):
        return value if value == value and abs(value) != float("inf") else None
    if isinstance(value, dict):
        return {str(k): _clean(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [_clean(v) for v in value]
    return str(value)


def show(value):
    """A value as text in a sentence: 6.391 -> 6.39, 40.0 -> 40, a row -> its first fields."""
    if value is None:
        return "nothing"
    if isinstance(value, bool):
        return "yes" if value else "no"
    if isinstance(value, float):
        return str(int(value)) if value.is_integer() else f"{value:,.2f}"
    if isinstance(value, int):
        return f"{value:,}"
    if isinstance(value, dict):
        return ", ".join(f"{k} {show(v)}" for k, v in list(value.items())[:3])
    if isinstance(value, list):
        return f"{len(value)} rows"
    return str(value)


class StepFailed(Exception):
    """A step that cannot go on, with a message for the person reading the results."""


class Run:
    """One run of an automation: its values, its browser, and its line to the box."""

    def __init__(self, info):
        self.info = info
        # Values every script has from the start (BUILT_IN_VALUES in castled/src/script.rs).
        box_day = info.get("today")
        self.values = {"today": today(box_day), "last business day": last_business_day(box_day=box_day)}
        self.web = None
        self.line = 0
        self.said = ""
        self.finished = False
        self.base = None
        self.token = info.get("token", "")
        self.shots = 0
        self.pages = 0
        self.last_said = ""
        self.last_call = 0.0
        self.seq = 0
        # Whether reports may be waiting in SPOOL: an earlier run on this machine can leave some.
        self.waits = os.path.exists(SPOOL)

    # ---- talking to the box ----

    def _next(self):
        """The next report's number. It follows the clock, so a second process of the same run
        (setup_failed) goes on above the first one's."""
        now = _now()
        self.seq = now if now > self.seq else self.seq + 1
        return self.seq

    def _send(self, body):
        """Sends one report. When the box cannot be reached it is kept in a file, so nothing
        the run found is lost, and the run goes on. True when the box took it."""
        body = dict(body, at=_now(), seq=self._next())
        data = json.dumps(_clean(body))
        urls = self.info.get("urls", [])
        # What waits goes first: the box reads a run's reports in the order they happened.
        if self.waits and not self._replay():
            self._keep(data, urls)
            return False
        taken = self._post(data, self.token, urls, REPORT_TRIES)
        if taken is None:
            self._keep(data, urls)
        return bool(taken)

    def _post(self, data, token, urls, tries):
        """Hands one report to the box. True: taken (now or before). False: refused, and sending
        it again would change nothing. None: the box did not answer."""
        for base in ([self.base] if self.base else urls):
            for attempt in range(tries):
                req = urllib.request.Request(base + REPORT_PATH, data=data.encode("utf-8"), method="POST", headers={
                    "Content-Type": "application/json",
                    "Authorization": "Run " + token,
                })
                try:
                    with urllib.request.urlopen(req, timeout=REPORT_TIMEOUT) as res:
                        res.read()
                    self.base = base
                    return True
                except urllib.error.HTTPError as err:
                    # 408 and 429 say "not now", like a 5xx; any other 4xx says "never".
                    if err.code < 500 and err.code not in (408, 429):
                        print(f"[castle] the box refused a report ({err.code}): {err.read()[:200].decode('utf-8', 'replace')}", flush=True)
                        return False
                except (OSError, http.client.HTTPException):  # URLError is an OSError
                    if self.base is None:
                        break  # try the next address
                if attempt + 1 < tries:
                    time.sleep(1 + attempt)
        return None

    def _keep(self, data, urls):
        try:
            with open(SPOOL, "a", encoding="utf-8") as f:
                f.write(json.dumps({"run": self.info.get("run", ""), "token": self.token, "urls": urls, "report": data}) + "\n")
            os.chmod(SPOOL, 0o600)  # the run's secret is in it
            self.waits = True
        except OSError:
            pass

    def _replay(self):
        """Sends what waits in SPOOL, oldest first, each with its own run's secret. False when
        the box still does not answer. A line that is not one of these is left as it is."""
        left = SPOOL + ".left"
        away, sent = False, 0
        try:
            with open(SPOOL, encoding="utf-8") as kept, open(left, "w", encoding="utf-8") as rest:
                os.chmod(left, 0o600)
                for line in kept:
                    if not away:
                        try:
                            waiting = json.loads(line)
                            data, token, urls = waiting["report"], waiting["token"], waiting["urls"]
                        except (ValueError, KeyError, TypeError):
                            rest.write(line)
                            continue
                        if self._post(data, token, urls, 1) is not None:
                            sent += 1
                            continue
                        away = True
                        if sent == 0:
                            break
                    rest.write(line)
            if sent:
                os.replace(left, SPOOL)
                print(f"[castle] the box answers again: sent {sent} report(s) that waited", flush=True)
            else:
                os.remove(left)
        except OSError:
            # The file is gone, or cannot be read: nothing waits that could be sent.
            self.waits = False
            return True
        self.waits = away
        return not away

    def _hand_over(self):
        """The run is over. The machine may be stopped or thrown away next, so what still waits
        is tried for a while before the script ends."""
        until, pause = time.time() + HAND_OVER_S, 2
        while self.waits and self.info.get("urls") and not self._replay() and time.time() + pause < until:
            time.sleep(pause)
            pause = 30 if pause >= 15 else pause * 2

    def say(self, text):
        text = str(text)[:MAX_LOG_LINE]
        self.last_said = text
        print(f"[castle] {text}", flush=True)
        self._send({"kind": "log", "line": self.line, "text": text})

    def waiting(self, message):
        """The run waits for a person: Clones shows it on the run's line."""
        print(f"[castle] waiting for you: {message}", flush=True)
        self._send({"kind": "step", "line": self.line, "said": f"waiting for you: {message}"[:400]})
        self._send({"kind": "log", "line": self.line, "text": f"waiting for you: {message}"[:MAX_LOG_LINE]})
        # The box tells the owner's phone: someone has to answer what the page asks. Once a
        # minute at most, so a check shown on page after page rings once, not each time.
        if time.time() - self.last_call >= CALL_EVERY_S:
            self.last_call = time.time()
            self._send({"kind": "waiting", "line": self.line, "message": str(message)[:400]})

    # ---- steps ----

    @contextmanager
    def step(self, line, said):
        """One line of the script. A failure in it ends the run with that line named."""
        self.line, self.said = line, said
        print(f"[castle] line {line}: {said}", flush=True)
        self._send({"kind": "step", "line": line, "said": said})
        try:
            if self.web is not None:
                self.web.check_guards()
            yield
        except SystemExit:
            raise
        except BaseException as err:  # noqa: BLE001 - every failure is reported, then the run ends
            message = str(err) if isinstance(err, StepFailed) else _explain(err)
            print(f"[castle] line {line} failed: {message}", flush=True)
            traceback.print_exc()
            self._fail_picture()
            self._send({"kind": "fail", "line": line, "said": said, "message": message})
            self.finished = True
            self._close()
            self._hand_over()
            raise SystemExit(1)

    def _fail_picture(self):
        if self.web is not None:
            try:
                self.screenshot(f"line {self.line} failed")
            except Exception:  # noqa: BLE001 - the failure itself matters more than its picture
                pass

    def text(self, template):
        """Fills in {name}: a value of the script, or a sign-in field ({API_KEY})."""
        def fill(m):
            key = " ".join(m.group(1).split()).lower()
            if key in self.values:
                value = self.values[key]
                if isinstance(value, (int, float)) and not isinstance(value, bool) and re.search(r"price|cost", key):
                    return f"${value:,.2f}"
                return show(value)
            raw = m.group(1).strip()
            if raw in os.environ:
                return os.environ[raw]
            raise StepFailed(f"{{{raw}}} has no value: give the bot a {raw} in its sign-in fields")
        return re.sub(r"\{([^{}]+)\}", fill, template)

    def website(self, url):
        from .web import Browser  # Playwright is loaded only by scripts that use a website
        self.web = Browser(self)
        self.web.go(url)

    def wait(self, seconds):
        time.sleep(float(seconds))

    def post(self, dataset, value):
        if isinstance(value, list):
            rows = [r if isinstance(r, dict) else {"value": r} for r in value]
        elif isinstance(value, dict):
            rows = [value]
        else:
            rows = [{"value": value}]
        if len(rows) > MAX_ROWS:
            self.say(f"{dataset}: posting the first {MAX_ROWS} of {len(rows)} rows")
            rows = rows[:MAX_ROWS]
        self._send({"kind": "rows", "dataset": dataset, "rows": rows})
        print(f"[castle] posted {len(rows)} row(s) to {dataset}", flush=True)

    def track(self, name, value, better=""):
        n = number(value)
        if n is None:
            self.say(f"{name} has no number to track this time")
            return
        self._send({"kind": "metric", "name": name, "value": n, "better": better})

    def screenshot(self, label="", png=None):
        if png is None:
            if self.web is None:
                raise StepFailed("there is no browser to take a picture of yet")
            png = self.web.screenshot()
        self.shots += 1
        self._send({"kind": "shot", "label": label or f"picture {self.shots}", "png": base64.b64encode(png).decode("ascii")})

    def save_page(self, name, html=None):
        """Keeps a page (the browser's page as it is now, unless given) with the run's results."""
        if html is None:
            if self.web is None:
                raise StepFailed("there is no browser page to save yet")
            html = self.web.page_html()
        data = html.encode("utf-8")
        if len(data) > MAX_PAGE_BYTES:
            self.say(f"{name}: the page is over {MAX_PAGE_BYTES // (1024 * 1024)} MB, so only its start is kept")
            data = data[:MAX_PAGE_BYTES]
        if self.pages >= MAX_PAGES:
            self.say(f"{name}: not kept, this run already kept {MAX_PAGES} pages")
            return
        self.pages += 1
        self._send({"kind": "page", "name": str(name)[:120], "html": base64.b64encode(data).decode("ascii")})
        print(f"[castle] saved the page {name}", flush=True)

    def open_each(self, rows, field, label_field=""):
        """Opens every row's link in a tab of its own and keeps each page, at a person's pace.
        The list's own page stays where it is, so nothing has to be searched again."""
        if self.web is None:
            raise StepFailed("there is no browser to open links in yet")
        links = [r for r in (rows or []) if isinstance(r, dict) and r.get(field)]
        if not links:
            self.say(f"no {field} to open")
            return
        strays = []
        for i, row in enumerate(links, 1):
            name = str(row.get(label_field) or row.get(field))
            html, png, landed = self.web.open_in_tab(row[field])
            if _same_page(landed, row[field]):
                self.save_page(name, html)
                self.screenshot(name, png)
                self.say(f"saved {name} ({i} of {len(links)})")
            else:
                # The site sent the link somewhere else (an error page, its sign-in): that is
                # not this row's page, so it is not kept under its name.
                strays.append(name)
                self.say(f"{name}: the link went to {landed[:160]} instead ({i} of {len(links)})")
        if strays:
            self.say(f"{len(strays)} of {len(links)} links did not open their own page: {', '.join(strays[:10])}")

    def fail_if_empty(self, value, message):
        if value is None or value == "" or (isinstance(value, (list, dict)) and not value):
            raise StepFailed(message)

    def _close(self):
        if self.web is not None:
            try:
                self.web.close()
            except Exception:  # noqa: BLE001
                pass
            self.web = None

    def finish(self):
        """The script reached its end: the box is told, and stops the machine unless the
        automation runs again and again."""
        if self.finished:
            return
        self.finished = True
        self._close()
        self._send({"kind": "finish", "said": self.last_said})
        self._hand_over()
        print("[castle] finished", flush=True)


def _same_page(landed, link):
    """True when the tab ended on the link's own page: the same address, or the same path and
    query once the site's letter case and a trailing slash are set aside."""
    from urllib.parse import urlsplit
    a, b = urlsplit(landed or ""), urlsplit(link or "")
    return (a.netloc.lower(), a.path.lower().rstrip("/"), a.query) == (b.netloc.lower(), b.path.lower().rstrip("/"), b.query)


def _explain(err):
    """A failure in words: the browser's long messages are cut to their first line."""
    text = str(err).strip().splitlines()[0] if str(err).strip() else type(err).__name__
    if "Timeout" in type(err).__name__ or "Timeout" in text:
        return "the page did not show it in time: " + text
    return text[:500]


def start(run_file=RUN_FILE):
    """The run this machine was started for, from the file Castle put next to main.py."""
    here = os.path.dirname(os.path.abspath(sys.argv[0] if sys.argv and sys.argv[0] else __file__))
    path = run_file if os.path.isabs(run_file) else os.path.join(here, run_file)
    try:
        with open(path, encoding="utf-8") as f:
            info = json.load(f)
    except (OSError, ValueError):
        print(f"[castle] {run_file} is missing: this script is meant to be started by Castle. Running without reporting.", flush=True)
        info = {"urls": [], "token": ""}
    run = Run(info)
    run._send({"kind": "hello"})
    return run


def setup_failed(message, run_file=RUN_FILE):
    """For run.sh: the machine could not get ready, so the script never started."""
    run = start(run_file)
    run.finished = True
    run._send({"kind": "fail", "line": 0, "said": "getting the machine ready", "message": message})
