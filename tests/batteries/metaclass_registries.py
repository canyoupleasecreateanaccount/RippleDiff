"""Tables, registries and handlers that metaclasses fill."""

import collections
import inspect
from abc import ABCMeta, abstractmethod


class Column:
    def __init__(self, width=1, key=False):
        self.width = width
        self.key = key

    def __repr__(self):
        return f"Column({self.width})"


def before(event):
    def mark(f):
        f.events = getattr(f, "events", ()) + (event,)
        return f

    return mark


class Settings:
    def __init__(self, given, model):
        self.title = getattr(given, "title", model.lower())
        self.order = tuple(getattr(given, "order", ()))
        self.extra = dict(getattr(given, "extra", {}))


class TableMeta(ABCMeta):
    known = {}

    def __new__(mcs, name, bases, body):
        columns = [(k, body.pop(k)) for k in list(body) if isinstance(body[k], Column)]
        for k, v in body.items():
            if v is Column:
                raise TypeError(f"{name}.{k}: write Column()")
        table = super().__new__(mcs, name, bases, body)
        merged = {}
        for parent in reversed(table.__mro__[1:]):
            merged.update(vars(parent).get("columns", {}))
        merged.update(columns)
        table.settings = table.settings_class(table.Config, name)
        merged.update(table.settings.extra)
        table.columns = merged
        mcs.known[name] = table
        return table

    def __init__(cls, name, bases, body):
        super().__init__(name, bases, body)
        cls.handlers = cls.collect_handlers()

    def collect_handlers(cls):
        found = collections.defaultdict(list)
        for attribute in dir(cls):
            owner = next((c for c in inspect.getmro(cls) if attribute in c.__dict__), None)
            if owner is None:
                continue
            for event in getattr(owner.__dict__[attribute], "events", ()):
                found[event].append(attribute)
        return dict(found)

    def keys(cls):
        return [k for k, c in cls.columns.items() if c.key]


class Table(metaclass=TableMeta):
    settings_class = Settings

    class Config:
        pass

    def __init__(self, **row):
        self.row = {k: row.get(k) for k in self.columns}

    def widths(self):
        return sum(c.width for c in self.columns.values())

    @before("save")
    def check(self):
        return [k for k in type(self).keys() if self.row[k] is None]


class Person(Table):
    id = Column(8, key=True)
    name = Column(40)

    class Config:
        title = "people"
        order = ["name"]

    @before("load")
    @before("save")
    def trim(self):
        self.row["name"] = (self.row["name"] or "").strip()
        return self.row


class Worker(Person):
    name = Column(20)
    boss = Column(8, key=True)

    class Config(Person.Config):
        extra = {"team": Column(3)}

    @before("load")
    def nothing(self):
        return None


class Shape(metaclass=TableMeta):
    settings_class = Settings
    Config = None

    @abstractmethod
    def area(self): ...

    @property
    @abstractmethod
    def name(self): ...


class Square(Shape):
    side = Column(2)
    name = "square"

    def area(self):
        return self.side


def columns_of(name):
    return repr(TableMeta.known[name].columns)


def settings_of(name):
    s = TableMeta.known[name].settings
    return s.title, s.order, sorted(s.extra)


def handlers_of(name):
    return TableMeta.known[name].handlers


def keys_of(name):
    return TableMeta.known[name].keys()


def known():
    return list(TableMeta.known)


def on_the_class(name, attribute):
    table = TableMeta.known[name]
    return hasattr(table, attribute), attribute in vars(table), attribute in dir(table)


def row(name, value):
    table = TableMeta.known[name]
    made = table(name=value, id=1)
    return made.row, made.widths(), made.check()


def trimmed(value):
    return Worker(name=value).trim()


def read(name, attribute):
    try:
        return getattr(TableMeta.known[name], attribute)
    except AttributeError as e:
        return str(e)


def made(name):
    try:
        shape = TableMeta.known[name]()
    except TypeError as e:
        return str(e)
    return type(shape).__name__, shape.name


def area():
    try:
        return Square().area()
    except AttributeError as e:
        return str(e)


def abstract(name):
    table = TableMeta.known[name]
    return sorted(table.__abstractmethods__), inspect.isabstract(table)


CASES = [
    ("columns_of", ['Table']),
    ("columns_of", ['Person']),
    ("columns_of", ['Worker']),
    ("columns_of", ['Square']),
    ("settings_of", ['Table']),
    ("settings_of", ['Person']),
    ("settings_of", ['Worker']),
    ("settings_of", ['Shape']),
    ("handlers_of", ['Table']),
    ("handlers_of", ['Person']),
    ("handlers_of", ['Worker']),
    ("handlers_of", ['Shape']),
    ("keys_of", ['Person']),
    ("keys_of", ['Worker']),
    ("known", []),
    ("on_the_class", ['Person', 'id']),
    ("on_the_class", ['Person', 'trim']),
    ("on_the_class", ['Worker', 'trim']),
    ("on_the_class", ['Worker', 'columns']),
    ("on_the_class", ['Square', 'side']),
    ("on_the_class", ['Square', 'name']),
    ("row", ['Table', 'x']),
    ("row", ['Person', ' a ']),
    ("row", ['Worker', None]),
    ("trimmed", [' b ']),
    ("trimmed", [None]),
    ("trimmed", [5]),
    ("read", ['Person', 'name']),
    ("read", ['Square', 'name']),
    ("read", ['Square', 'side']),
    ("read", ['Worker', 'known']),
    ("made", ['Shape']),
    ("made", ['Square']),
    ("area", []),
    ("abstract", ['Shape']),
    ("abstract", ['Square']),
    ("abstract", ['Table']),
]
