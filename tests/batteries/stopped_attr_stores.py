"""A callee that stops before finishing after receiving an object, and that
from there on only assigns attributes of that parameter (`p.attr = value`,
`p.n += 1`), leaves those attributes unknown; the caller goes on and the
other attributes stay known. Any other change to the object (a method call,
a nested store, a container store) still stops the caller. A constructor
that stops that way still builds its object."""

import os


def opaque():
    return os.urandom(2)


class State:
    def __init__(self, name):
        self.name = name
        self.token = None
        self.count = 0
        self.items = []


def refresh(state):
    if opaque():
        state.token = "a"
    else:
        state.token = "b"
    state.count += 1


def refresh_deep(state):
    if opaque():
        state.items.append(1)


def refresh_list(state):
    if opaque():
        state.items[0] = 1


def ns_deep(n):
    s = State(n)
    refresh_deep(s)
    return s.name


def ns_list(n):
    s = State(n)
    refresh_list(s)
    return s.name


def refresh_then_known(state):
    refresh(state)
    state.token = "fixed"
    state.count = 10
    return state.name, state.token, state.count


def refresh_name(state):
    refresh(state)
    return state.name.upper()


def ns_name(n):
    return refresh_name(State(n))


def ns_known(n):
    return refresh_then_known(State(n))


def ns_hasattr(n):
    s = State(n)
    refresh(s)
    return hasattr(s, "token"), len(s.items)


class Session:
    def __init__(self, user):
        self.user = user
        self.key = None

    def login(self):
        if opaque():
            self.key = 1
        self.logged = True

    def greet(self):
        self.login()
        return "hi " + self.user


def ns_method(u):
    return Session(u).greet()


class Job:
    def __init__(self, name):
        self.name = name
        self.status = "new"
        self.tries = 0

    def _mark(self, status):
        self.status = status
        self.tries += 1

    def run(self):
        if opaque():
            self._mark("ok")
        else:
            self._mark("failed")

    def describe(self):
        self.run()
        return self.name + "!"


def set_state(job, value):
    job.status = value


def run_with_helper(job):
    if opaque():
        set_state(job, "a")
    set_state(job=job, value="b")


def ns_via_method(n):
    return Job(n).describe()


def ns_via_helper(n):
    j = Job(n)
    run_with_helper(j)
    return j.name, j.tries


class Conn:
    def __init__(self, name, retries=3):
        self.name = name
        self.retries = retries
        if opaque():
            self.mode = "fast"
        else:
            self.mode = "safe"
        self.open = False

    def label(self):
        return self.name + ":" + str(self.retries)


def ns_ctor_attr(n):
    return Conn(n).name


def ns_ctor_method(n):
    c = Conn(n, retries=1)
    return c.label(), hasattr(c, "name")


CASES = [
    ("ns_name", ["ann"]),
    ("ns_known", ["bob"]),
    ("ns_hasattr", ["cy"]),
    ("ns_method", ["dee"]),
    ("ns_via_method", ["build"]),
    ("ns_via_helper", ["deploy"]),
    ("ns_ctor_attr", ["db"]),
    ("ns_ctor_method", ["db"]),
]
