"""Dates a script can use from the start: {today} and {last business day}.

Both are written as a court or a form writes them, MM/DD/YYYY. A business day is a weekday
that is not a US federal holiday (as observed: one on a Saturday is kept the Friday before,
one on a Sunday the Monday after) or the day after Thanksgiving, which Texas counties and
most courts also close for. Today is the box's date, which Castle writes into the run's ticket
(a container's own clock is on UTC, a day ahead in the evening). CASTLE_TODAY=YYYY-MM-DD
pretends today is another day, for trying a script against a day that has passed.
"""

import datetime
import os

FORMAT = "%m/%d/%Y"


def _today(box_day=None):
    for given in (os.environ.get("CASTLE_TODAY", ""), box_day or ""):
        try:
            return datetime.date.fromisoformat(given.strip())
        except ValueError:
            pass
    return datetime.date.today()


def _nth(year, month, weekday, n):
    """The nth weekday (Monday 0) of a month; n = -1 for the last one."""
    if n > 0:
        first = datetime.date(year, month, 1)
        return first + datetime.timedelta(days=(weekday - first.weekday()) % 7 + 7 * (n - 1))
    nxt = datetime.date(year + month // 12, month % 12 + 1, 1)
    last = nxt - datetime.timedelta(days=1)
    return last - datetime.timedelta(days=(last.weekday() - weekday) % 7)


def _observed(day):
    if day.weekday() == 5:
        return day - datetime.timedelta(days=1)
    if day.weekday() == 6:
        return day + datetime.timedelta(days=1)
    return day


def holidays(year):
    """The days courts close for in a year, as observed."""
    fixed = [(1, 1), (6, 19), (7, 4), (11, 11), (12, 25)]
    days = {_observed(datetime.date(year, m, d)) for m, d in fixed}
    # New Year's Day of next year, kept on a Friday, falls in this year.
    days.add(_observed(datetime.date(year + 1, 1, 1)))
    thanksgiving = _nth(year, 11, 3, 4)
    days.update({
        _nth(year, 1, 0, 3),   # Martin Luther King Jr. Day
        _nth(year, 2, 0, 3),   # Presidents' Day
        _nth(year, 5, 0, -1),  # Memorial Day
        _nth(year, 9, 0, 1),   # Labor Day
        _nth(year, 10, 0, 2),  # Columbus Day
        thanksgiving,
        thanksgiving + datetime.timedelta(days=1),
    })
    return {d for d in days if d.year == year}


def is_business_day(day):
    return day.weekday() < 5 and day not in holidays(day.year)


def last_business_day(of=None, box_day=None):
    """The business day before today (or before `of`)."""
    day = (of or _today(box_day)) - datetime.timedelta(days=1)
    while not is_business_day(day):
        day -= datetime.timedelta(days=1)
    return day.strftime(FORMAT)


def today(box_day=None):
    return _today(box_day).strftime(FORMAT)
