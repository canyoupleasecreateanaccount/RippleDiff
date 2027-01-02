# Simulation subset

RippleDiff never imports or runs the analyzed code. Scenarios and
exploration evaluate an entry function in both versions with a bounded
evaluator that walks the syntax tree ([ADR 0002](adr/0002-simulation-runtime.md)).
What it cannot model gives `UNKNOWN` with a reason, never a guessed value.
Semantics follow CPython 3.13 and are tested against it (`tests/cli.rs`, the
`*_match_cpython` tests); where versions differ (for example how `sum`
compensates int terms in a float sum), results match 3.13.

## Values

`int` (arbitrary precision), `float`, `bool`, `None`, `str`, `bytes`, `list`,
`tuple`, `dict`, `set`, `frozenset`, `range`, Enum members, `decimal.Decimal`,
`datetime.date`, `datetime.datetime`, `datetime.timedelta`, compiled
`re` patterns and matches, functions
(closures, lambdas, bound methods, `functools.partial`) and instances of
classes from the analyzed code.

## Expressions and statements

- Arithmetic, bitwise operators, `~`, comparisons (chained), `is`, `in`,
  `not`, `and`/`or`, conditional expressions, the walrus operator.
- Assignments: `=`, augmented, annotated, tuple unpacking with a starred
  target, `x[i] = v`, attributes, `del`.
- `if`/`elif`/`else`, `for` and `while` with `break`, `continue` and
  `else` (bounded by a step budget), `return`, `raise`, `assert`,
  `try`/`except`/`else`/`finally` with the builtin exception hierarchy,
  `with` on context managers of the analyzed code, imports inside
  functions.
- List and dict comprehensions; generator expressions passed to `sum`,
  `min`, `max`, `any`, `all` (lazily), `sorted`, `list`, `tuple`,
  `str.join`.
- Indexing and slicing; f-strings, `%`-formatting, `str.format` and
  `format()` with the format spec mini-language for int, float and str.
- Caught exceptions are objects (`str(e)`, `repr(e)`, `e.args`,
  `type(e).__name__`, `isinstance(e, ...)`, `raise e`) when they were
  raised by the analyzed code or by the evaluator with CPython's exact
  wording. Otherwise a builtin exception's type is known (`type(e)`,
  `isinstance`, `raise ... from e`) and its text and `args` are unknown.
  An exception of a class from outside the analyzed code that the code
  raises is a value from outside made with its arguments (`e.detail`,
  `str(e)`), known to be of that class and not to be `None`. An exception
  raised here is no instance of a class from outside that is not among its
  bases (`isinstance(e, requests.HTTPError)` for a `ValueError`).
  `e.with_traceback(tb)` gives `e`, `e.add_note(text)` fills `e.__notes__`,
  which is missing before; `e.__traceback__` is not known.

## Builtins and methods

`len`, `abs`, `min`, `max` and `sorted` (with `key`, `reverse`,
`default`), `sum` (CPython 3.12+ compensated float summation), `any`,
`all`, `round` (half to even, any `ndigits`), `divmod`, `int` (also with a
base), `float`, `str`, `bool`, `repr`, `list`, `tuple`, `dict`, `range`,
`enumerate`, `zip`, `reversed`, `map`, `filter`, `isinstance`, `type`,
`getattr`, `hasattr`, `callable`, `slice`, `format`, `pow`, `hex`, `oct`,
`bin`, `chr`, `ord`, `typing.cast`, the `operator` module (also
`itemgetter`, `attrgetter` and its functions as values) and most of the
`math` module. Builtins can be passed as values (`key=len`,
`map(str.strip, xs)`), and so can the methods of texts, lists, dicts,
sets, tuples and bytes, with their object (`max(d, key=d.get)`,
`add = out.append`) or from the class (`dict.get`). `enumerate(start=)` and `zip(strict=True)` (with
CPython's `ValueError` when the lengths differ) take their keywords. A
method or attribute that a builtin type does not have (`text.get(...)` on
a `str`, `.key` of an `int`) raises CPython's `AttributeError`, whose
text a handler can read (`except Exception as e: str(e)` gives `'str'
object has no attribute 'get'`); one it has but the evaluator does not
model is UNKNOWN. As in Python, a call of a method that a value surely does
not have raises before its arguments are evaluated.

`id(x)` gives each object a number, in the order the run first asks for
it: the same number for the same object and different numbers for
different objects while the run lasts, so it works as an identity key
(`_registry[(id(config), id(app))]`). Two versions give the same numbers
when they ask about their objects in the same order, and the run says so
in its notes. Where `is` is not known it is UNKNOWN: for an int, a
float, a str or a tuple, which the interpreter may share, and for a value
from outside the analyzed code.

str methods: case conversion, `strip` family, `split`/`rsplit`,
`partition`, `replace`, `find`/`index`/`count`, `startswith`/`endswith`
(also with a tuple), `zfill`, `center`/`ljust`/`rjust`, `is*` checks,
`join`, `splitlines`, `removeprefix`/`removesuffix` and more. list:
`append`, `extend`, `insert`, `pop`, `remove`, `index`, `count`, `copy`,
`sort`, `reverse`, `clear`. dict: `get`, `keys`, `values`, `items`, `pop`,
`popitem`, `setdefault`, `update`, `copy`, `clear`. tuple: `count`,
`index`. Containers alias as in Python.

bytes: literals, `repr`/`str` (CPython's quoting and escapes), indexing
(ints), slicing, iteration, `in`, `+`, `*`, comparisons, hashing, `len`,
`bytes()` (from an int, ints, bytes or a str with an encoding),
`bytes.fromhex`, `isinstance(x, bytes)`, and the methods `decode`, `hex`,
`split`/`rsplit`, `strip` family, `startswith`/`endswith`, `find`/`rfind`/
`index`/`rindex`/`count`, `replace`, `partition`/`rpartition`, `join`,
`removeprefix`/`removesuffix`, `lower`/`upper`/`swapcase` and the ASCII
`is*` checks. `str.encode` and `bytes.decode` support UTF-8, ASCII and
Latin-1 (and their aliases) with the `strict`, `ignore`, `replace`,
`backslashreplace` and, for encoding, `xmlcharrefreplace` handlers;
`UnicodeEncodeError`/`UnicodeDecodeError` carry CPython's message and five
arguments. `%` on bytes and
bytearray works as in CPython, but for named values and `*`. Other codecs
and handlers and `memoryview` are unknown.

`re`: `compile`, `match`, `search`, `fullmatch`, `findall`, `finditer`,
`sub`/`subn`, `split`, `escape`, the flags and inline flags, and the
methods and attributes of `re.Pattern` and `re.Match`, run by a
backtracking matcher with CPython's semantics, over texts and over bytes
(`re.compile(rb"\d+")`), with the errors for a pattern and a text of
different kinds. What `sub` puts in place may come from a function, a
`partial`, a method or an object with `__call__`. Unicode rules of `\w`,
`\d`, `\s`, `\b` and case-insensitive matching on non-ASCII text,
conditional and atomic groups, possessive quantifiers, repeated
sub-patterns that can match the empty string and runs over the step budget
are unknown.

Non-ASCII text: whitespace (`strip`, `split`, `splitlines`, `isspace`)
follows Python's Unicode rules; case conversion (`lower`, `upper`,
`swapcase`, `title`, `capitalize`) and `islower`/`isupper`/`istitle` use
Unicode case data checked against CPython 3.13 (Unicode 15.1). Characters
whose case data differ between Unicode versions, and capital sigma for
the context-dependent operations, give UNKNOWN; so do `casefold`, the
other `is*` checks and `int()`/`float()` of non-ASCII digits. `repr()`
escapes the characters CPython escapes.

Pure standard-library functions (also as values: `map(json.dumps, xs)`,
`key=json.dumps`):

- `inspect.getmembers` of a class or an object of the analyzed code, with
  any test of the members.
- `functools.reduce`.
- `itertools`: `chain` (and `chain.from_iterable`), `islice`, `product`,
  `permutations`, `combinations`, `combinations_with_replacement`,
  `accumulate`, `groupby`, `zip_longest`, `repeat`, `count`, `cycle`,
  `pairwise`, `starmap`, `takewhile`, `dropwhile`, `filterfalse`,
  `compress`. Results are one-pass iterators; an input generator that
  raises after its items raises when the result reaches that point, and
  the groups of `groupby` share its iterator (a group is empty once the
  groupby moved past it). Infinite iterators (`count`, `cycle`, `repeat`
  without a count) and combinatoric results over 10,000 items are lazy:
  `next()`, `islice`, `zip`, `takewhile`, `compress` and a `for` loop
  that breaks take items one at a time; reading one to the end (`list()`,
  `sum()`) is unknown.
- `copy.copy` and `copy.deepcopy`, with the hooks a class has (`__copy__`,
  `__deepcopy__`, `__getstate__`, `__setstate__`, `__reduce__`,
  `__reduce_ex__`, `__getnewargs__`), one copy of an object met twice, and
  the errors for what has no copy (`cannot pickle 'generator' object`).
  UNKNOWN stay `__getnewargs_ex__`, a `__reduce__` that gives items of a
  list or a dict, and `__slots__` together with `__setstate__`.
- `json.dumps` (`indent`, `separators`, `sort_keys` for str or number
  keys, sorted before conversion as in CPython,
  `ensure_ascii`, `allow_nan`, `default=f` called for what the encoder
  cannot write, with the object's own `__str__` for `default=str`;
  members of an `Enum` with `str` or `int`; CPython's key conversion and
  errors; a text named by what it was made of when a value in it is from
  outside) and
  `json.loads` (errors are `JSONDecodeError`, a `ValueError`; UTF-8 bytes
  too; `object_hook`, `object_pairs_hook`, `parse_float`, `parse_int` and
  `parse_constant` are called as CPython calls them; of a value from
  outside the analyzed code, such as `resp.text`, it gives a value from
  outside).
- `dataclasses.replace`, `asdict`, `astuple`, `is_dataclass`, and `fields`
  of a dataclass or an object of one (`name`, `repr`, `init`, `compare`
  and `kw_only` are known; `type`, `default` and `metadata` stand for
  values from outside).
- `datetime.strptime` for a text and a format that are known, as CPython
  reads them in the C locale, with its errors; a text with a time zone is
  only refused where it does not fit, and else gives a value from outside.
  Week numbers and the directives of a locale (`%c`, `%x`, `%X`) are not
  followed. `strftime` has all directives of the C locale, and those of
  glibc that are used most (`%-d`, `%F`, `%T`, `%e`, `%P`); with a format
  from outside it gives a value from outside.
- `os.path` (`join`, `split`, `basename`, `dirname`, `splitext`,
  `normpath`, `isabs`), `os.fspath` and `os.sep`, `os.pathsep`,
  `os.linesep` and similar constants, with POSIX semantics: runs assume a
  POSIX system, the same for both snapshots. The levels of `logging`
  (`logging.INFO` is 20), the `errno` codes and the `os.O_*` flags are the
  ints CPython has on Linux x86-64. Another name of the standard library
  written as a constant (`os.O_SOMETHING`, `socket.SO_X`) is a value from
  outside, not a class; the few classes named that way (`uuid.UUID`,
  `hmac.HMAC`, `smtplib.SMTP`, `ftplib.FTP`, ...) are classes.
- `urllib.parse.urlsplit` and `urlparse` of text (with `scheme` and
  `allow_fragments`), `urlunsplit` and `urlunparse` of their parts, as
  CPython 3.13 splits: the result is a named tuple (`SplitResult`,
  `ParseResult`) whose `hostname`, `port`, `username` and `password` are
  computed from the netloc when read (`port` raises `ValueError` for text
  that is not a port, as CPython does), and `geturl()` joins the parts
  again. A url of another kind raises as in CPython (`'int' object has no
  attribute 'decode'`, `unhashable type: 'list'`) or, when false (`None`,
  `0`), gives the empty bytes result. A bracketed (IPv6) or non-ASCII host
  is outside the subset, and a url from outside the analyzed code gives a
  value from outside, as before. Explore gives a parameter passed to
  `urlsplit` or `urlparse` text only, and code that splits URLs the URLs
  its docstrings show (`qbittorrent+http://user:pw@127.0.0.1:8080`, at
  most three), else the URL the code itself holds
  (`DEFAULT = "http://localhost:5001"`), else `https://example.com/path?q=1`,
  and the host names it compares against as URLs too
  (`"api.example.com"` also as `"https://api.example.com/"`).
- An attribute of an object assigned a value the run does not know is
  unknown only where something reads it (also through `getattr`, a call
  of it, or the object's repr, field equality or the run's result);
  `hasattr` finds it. The run goes on past the assignment.
- The platform: `os.name` is `"posix"`, `sys.platform` is `"linux"`, the
  interpreter is CPython (module-level `if PYPY:`/`if WINDOWS:` blocks
  built from `hasattr(sys, "pypy_version_info")`, `sys.platform`,
  `os.name`, `platform.system()` and such checks define nothing) and not
  a frozen executable (`getattr(sys, "frozen", False)` and `getattr(sys,
  "_MEIPASS", None)` give the default),
  `sys.maxsize` is 2**63-1, and the environment starts empty:
  `os.environ` is a dict without keys (what the run stores in it is kept
  for the rest of the run) and `os.getenv(key, default)` reads it. The stub
  `"?os.environ['BUCKET'] is set": true` puts a variable there, whose text
  is a value from outside. Explore does so when every case fails without
  the variables the code asks for (`sys.exit(1)` where `BUCKET` is not
  set), and for a changed line that no case reaches without them; a note
  names them. When the code asks for one after another (thirteen of them in
  `Settings()`), all are set, first the one whose absence ended the run;
  those with a default (`os.getenv("STAGE", "test")`) stay unset while that
  is enough. A variable that is set has a text that is not empty, and
  mostly none of the words it is compared with: settings read through one
  helper (`if text in ("yes", "true"): return True`) are texts first.
  `string` constants (`ascii_letters`, `digits`, `punctuation`, ...).
- `inspect.isclass`, `isfunction`, `ismethod`, `isroutine`,
  `iscoroutinefunction`, `isgeneratorfunction`, `isasyncgenfunction`,
  `isabstract` and `getmro`;
  `functools.wraps`/`update_wrapper` copy `__name__`, `__qualname__` and
  attributes and set `__wrapped__`; `hasattr`/`getattr` on
  builtin values answer from CPython 3.13's attributes of the type, and an
  attribute the type does not have raises CPython's `AttributeError`. That
  goes for `defaultdict`, `bytes`, dates, `Decimal`, exceptions and
  functions too.
- Classes derived from `abc.ABC`, with `metaclass=ABCMeta` or from a
  `collections.abc` class raise CPython's `TypeError` when instantiated
  while abstract methods are left. An Explore input that cannot be built
  in one version (an abstract class, a constructor argument the version
  does not have) makes the case unknown: the entry never runs there. A
  keyword only the other version's constructor takes (one Explore copied
  from a call site) is left out in both versions instead, so that both
  build the same object, the other version with its default. An argument
  only one version takes and that version requires goes to that version
  alone, with the note `input "self" is built without 'x', which the
  constructor of m.C does not take in this version`. A field of a
  dataclass or a named tuple that only one version has goes to that
  version alone in the same way.
- Inherited methods, fields and abstract methods follow Python's method
  resolution order (C3) over the classes of the analyzed code. Explore
  builds `self` for a method of an abstract class from the nearest
  concrete subclass that inherits the method. A method of a base class
  that runs changed code only through what a subclass overrides
  (`self.step()`, `self.size`) gets an object of that subclass, unless
  most of them cannot be built: on an object of the base class the change
  never shows.
- Methods the code gives to all loggers (`logging.Logger.trace = trace`,
  a class given to `logging.setLoggerClass`) run when a logger is asked
  for them; when several modules set one name to different functions, which
  one runs is not known.
- No effect on values: other methods of loggers, `logging` module
  functions, `warnings.warn`/`simplefilter`/`filterwarnings`,
  `threading.Lock`/`RLock` (`with`, `acquire`, `release`),
  `warnings.catch_warnings()` and `contextlib.nullcontext(x)` in `with`.
- `inspect.signature`/`getfullargspec` of functions, methods and classes
  of the analyzed code: names, kinds and literal or constant defaults;
  `inspect.signature` also gives the annotations (their text with
  `from __future__ import annotations`), and takes lambdas, partials,
  bound methods, objects with `__call__` and functions with `__wrapped__`
  or `__signature__`. Signatures and parameters have `bind`,
  `bind_partial`, `apply_defaults`, `replace`, their text and `==`; those
  of a function from outside are external values. `sys.exc_info()` inside an
  `except` block of the running function, and `(None, None, None)` at the
  entry. `__name__` is the module's name and `__file__` its path under
  `/checkout`, the same in both versions; `__package__` is its package
  (itself for a package's `__init__`, "" at the top level), and `__doc__`
  the module's docstring.
- The `six` package as on Python 3: `ensure_binary`, `ensure_str`,
  `ensure_text`, `b`, `u`, `iteritems`/`iterkeys`/`itervalues` and the
  `PY2`/`PY3`/type constants.
- Version checks are decided for Python 3.8 or later: `sys.version_info`
  against a tuple or its major version (`[0]`, `.major`), also through a
  module name bound to it (`py = sys.version_info`, `from sys import
  version_info`), with the version on either side or in a chain
  (`(2, 6) <= sys.version_info < (3,)`), and module constants bound to
  such a check (`py3k = py.major > 2`). Only the branch Python 3 takes
  binds names at module level. A check of a later minor version
  (`>= (3, 11)`) is a question about the environment.
- In-memory streams: `io.StringIO` and `io.BytesIO` (`write`,
  `writelines`, `getvalue`, `read`, `readline`, `readlines`, `seek`,
  `tell`, `truncate`, `close`, `with`), with CPython's errors.
  A stream given to code outside the analyzed one (`Console(file=out)`,
  `image.save(out)`, `ZipFile(out, "w")`, `csv.writer(out)`) may be written
  into from then on, so what it holds is a value from outside.
- `print` into a stream: given as `file=`, set as `sys.stdout`, or set by
  `with redirect_stdout(out)` and `redirect_stderr(out)`, also an object of
  the analyzed code with a `write`.
- asyncio primitives of a single task: `asyncio.Lock`, `Semaphore`,
  `BoundedSemaphore` (`async with`, `await acquire()`, `release`,
  `locked`) and `Event` (`set`, `clear`, `is_set`, `await wait()`). A
  task that awaits an event nobody has set is taken to be woken by another
  task: the run goes on with the event set, with the await as a call
  outside and a note. Waiting for a held lock is unknown. `async with` on an `@asynccontextmanager` function of the
  analyzed code runs it up to its `yield`, as `with` runs a
  `@contextmanager`, also when the function is defined inside another one; on
  an object with `__aenter__` and `__aexit__` it
  awaits both, and a true result of `__aexit__` swallows the exception. On
  a manager from outside the analyzed code
  (`async with httpx.AsyncClient() as client`), and on an object that
  inherits the two methods from a class outside it, the `as` target is a
  value from outside, and on an unknown manager it is unknown; these are
  assumed not to suppress exceptions.
- `match` statements: literal, singleton, capture, wildcard and `|`
  patterns, sequence patterns with `*rest` (lists, tuples, NamedTuples;
  str and bytes are no sequences), mapping patterns with `**rest`, class
  patterns for builtin types and for dataclasses, NamedTuples and classes
  with a literal `__match_args__`, keyword sub-patterns on instance
  attributes, and guards. An attribute that comes from the class (a
  property, a method) is unknown.
- `X | Y` on types is a `types.UnionType` (`isinstance(x, int | None)`,
  `str(int | str)`); keyword arguments of `str.split`/`rsplit`,
  `splitlines`, `expandtabs` and `replace`.
- `@contextmanager` and `@asynccontextmanager` functions explored on their
  own run as `with entry(...) as value: pass` and give `value`. A value Explore makes
  up for an external call used in `with` is an unknown manager: its `as`
  target is unknown and exceptions pass through.
- `os.path.abspath` of an absolute path is normalized; of a relative path
  it reads the working directory, which Explore varies with `os.getcwd`.
- `collections`: `defaultdict` (missing keys call the factory),
  `Counter` (missing keys count 0; `most_common`, `elements`, `total`,
  `update`/`subtract`, `+ - | &` of Counters, `+= -= |= &=` with any
  mapping, in place, Counter equality),
  `ChainMap` (reads search the maps in order, writes go to the first),
  `OrderedDict` (`move_to_end`, `popitem(last=...)`, order-sensitive
  equality between OrderedDicts) and `deque` (`appendleft`, `popleft`,
  `extendleft`, `rotate`, `maxlen`, no slicing), with CPython's reprs,
  `type()` and `isinstance`. `|` and `|=` with other dicts follow the
  class that answers (`OrderedDict | dict` is an OrderedDict, `Counter |
  dict` a dict); other operators raise CPython's `TypeError`.

`repr()` and `str()` of functions, generators and coroutines (also inside
containers) are unknown: CPython prints their address.

A `for` loop over a list follows the list as the body changes it (items
appended are visited, removed ones are skipped); a dict or set whose size
changes during its loop raises `RuntimeError` as in Python.

## Calls and classes

Functions of the snapshot with positional, keyword, `*args`, `**kwargs`,
keyword-only and default arguments (defaults of nested functions are
evaluated when the `def` runs; a method's default may name a constant of
its class body, `prefix=default_prefix`, a default may compute with
constants, `referer=BASE + "/"`, be `frozenset()` or `tuple()`, name
something imported from outside the analyzed code,
`auth=USE_CLIENT_DEFAULT`, the outside value the body would read, or
call a class of the analyzed code with literal arguments,
`highlighter=ReprHighlighter()`, one object per run that every call using
the default shares, as the object the `def` made is, or name a function or
a class, `key=len`, `factory=dict`, `lock=threading.Lock`; any other
default of a function or method defined at module level, `seen=[]`,
`cfg={}`, `size=1 << 18`, is computed in the module's scope the first time
a call uses it, and the calls of the run share it, so a list one call
appends to is longer for the next; a method's default that reads a name of
its class body is not computed);
call-site unpacking; decorators defined in
the analyzed code and identity decorators (`functools.wraps`,
`lru_cache`, ..., also applied by a call: `functools.lru_cache()(f)`). An entry's inputs go to its decorators' wrapper as
a caller passes them, positional parameters by position (`def
_func(*args, **kwargs)` reads the receiver as `args[0]`), and the
coroutine a wrapper awaits for the undecorated `async def` runs that
function, not the decorated one again. An entry's `**kwargs` takes the scenario input of its
name, or else the inputs no named parameter takes; Explore keeps a
parameter with a default that only one version has at its default. When
a parameter with no default is taken by one version only (a renamed
parameter, or a table the old version built itself and the new one is
given), no input reaches both versions alike: Explore skips the function
and explores its callers instead, as for a function the change adds or
removes.

A decorator of the analyzed code that gives back the function it is given
whatever else it does (its last statement and every other `return` is
`return f`, and nothing binds `f` again), or a call that returns such a
function (`@register("name")`), does not stop a run when the rest of its
body cannot be followed (a registry at module level, an outside call):
the decorated name is that same function. The attributes of the function
(`f.__name__`, `hasattr(f, "flag")`) are then UNKNOWN, since the part
that was not followed may have set them, and the run notes what it did
not follow. A decorator that may return something else stops the run as
before.

A decorator may also be a method: of an object the module or another one
makes (`@app.command("x")` with `app = App()`), or a class or static method
(`@Base.register("x")`, `@Base.twice`), also an inherited one, which gets
the class it is read from. A decorator of the analyzed code that a run
cannot apply makes calls of the name UNKNOWN; it is never left out.

Framework decorators that register the function and give it back are
followed the same way: FastAPI and Starlette routes and handlers
(`get`, `post`, `put`, `delete`, `patch`, `options`, `head`, `trace`,
`api_route`, `websocket`, `on_event`, `middleware`, `exception_handler`)
and Flask routes and hooks (`route`, the HTTP-method shortcuts,
`before_request`, `after_request`, `teardown_request`, `errorhandler`,
`context_processor`, `before_app_request`, `app_errorhandler`), Typer
commands and MCP tools, resources and prompts (`FastMCP` of the MCP SDK
and of the `fastmcp` package from 3.x, the SDK's `MCPServer`), when the
receiver is a module-level `name = FastAPI(...)`, `APIRouter(...)`,
`Flask(...)`, `Blueprint(...)`, `Typer(...)`, `FastMCP(...)` or
`MCPServer(...)`. `torch.no_grad`, `torch.inference_mode`,
`torch.enable_grad`, `numba.njit` and `numba.jit` count as identity
decorators (they change how the body runs, not what it computes). A click
command is not: click replaces the function with a command object.
Arguments of a decorator (`@restrict_access([UserType.ADMIN])`) are
computed in the module, as the import does.
The function a scenario or Explore calls, behind a decorator from outside
the analyzed code that the run cannot apply (a click command,
`@frappe.whitelist()`), runs as written in both versions, without
what the decorator adds around it; the run says so in its diagnostics. A
call of such a function from the analyzed code runs it as written too,
except behind a decorator that chooses among functions (`dispatch` in its
name). `@asyncio.coroutine` and `@types.coroutine` make a coroutine
function of a generator function, as in the Python versions that have
them. Any other generator function behind such a decorator
(`@pytest.hookimpl(hookwrapper=True)`, `@defer.inlineCallbacks`) runs as
written when Explore calls it, and what is sent into its `yield` is a
value from outside, `<external @defer.inlineCallbacks sends into
yield()#1>`; `returnValue(x)` of Twisted is its `return x`. A call of it
from other code stays unknown: what the decorator gives its callers is not
the generator.

`raise helper(...)`, where `helper` is a function of the analyzed code,
calls it and raises the exception it returns; an exception it cannot name
makes the run UNKNOWN. So do `raise ERRORS[code](text)` and a function or
a class held in a variable, an attribute or an input; `raise error` takes
the exception from wherever it was made, `raise KeyError` makes one, and a
value that is no exception gives CPython's `TypeError`. Exception objects
are values: `ValueError("bad", n)` has its `args`, `str()`, `repr()` and
type, and so do the classes of the standard library that add nothing to
`Exception` (`zipfile.BadZipFile`, `queue.Empty`). Of the others,
`CalledProcessError`, `TimeoutExpired` and `JSONDecodeError` give what
they keep of their arguments (`e.returncode`). A message the run cannot
know is shown as the code writes it: an f-string with values from outside
keeps its text, with its plain local names filled in and the other fields
as in the source (`ValueError: bad id -1 from {resp.url}`), and another
expression is written in braces. `HTTPException(status_code, detail)`
(FastAPI, Starlette) reads `404: detail` as its `str()` does, with the
standard phrase when there is no detail (`403: Forbidden`) and the code
read from `status.HTTP_404_NOT_FOUND`. Such a message is shown, not known:
a handler that reads it gets no text.

A class decorator other than those listed below may replace the methods
of its class (`for k, v in vars(cls).items(): setattr(cls, k, wrap(v))`),
so a method of such a class is UNKNOWN rather than run undecorated. A
class decorator of the analyzed code that only gives the class back
(reading its attributes, storing it in a registry or appending it to a
list), or a call that returns such a decorator, leaves the methods
alone, also when it is the Python 3 branch of a compatibility module
(`if PY3: def unicode_compatible(cls): return cls`); so do
`python_2_unicode_compatible` of `six`, `django.utils.encoding`,
`django.utils.six` and `future.utils`, which give the class back under
Python 3, and so does one that only sets `__module__` or `__doc__`. When
the run cannot follow a decorator that sets attributes whose names it
writes out and gives the class back (`cls.key = key`, `setattr(cls,
"__needs__", needs)`, storing the class in a registry and in the parent of
that registry), only these attributes are not known; the methods and the
objects of the class are. A
class attribute is looked up along the method resolution
order: the nearest class that binds the name decides, whether it binds a
literal (`CLICK_OPTION = None` in a base) or another value
(`CLICK_OPTION = ClickOption(...)` in the subclass).

A `match` class pattern (`case Point():`) on a value from outside the
analyzed code asks whether it is an instance of the class; without an
answer the case is UNKNOWN rather than not matching. A handler written as
Python 2 code does (`except ValueError, e:`, which binds the exception in
Python 2 and is an error in Python 3) makes the run UNKNOWN when it is
checked, rather than raising `NameError` for `e`. A function's `*args`
and `**kwargs` are not compared after the call as arguments it leaves
different: each call makes them afresh.

Classes: `super()` along the method resolution order (C3) of the
object's class, so a mixin's `super()` reaches the next class of the
object (`class Store(Mixin, Base)`: from `Mixin` to `Base`). With a class
outside the analyzed code before other bases in that order, where it goes
depends on that class: a question (`?super().save of lib.Base goes on to
app.Next`) asks whether it is the next class of the analyzed code. The constructors of PyQt5 and PyQt6
hand on the keywords the next class takes. Explicit
`Base.method(self, ...)`, `metaclass=ABCMeta`, exception classes (`class
ParseError(ValueError)`, matched by `except` through their bases), `@dataclass` (generated `__init__`, `__eq__`, `__repr__`,
`frozen`, `order`, defaults including tuples of literals and a
`field(default_factory=f)` with `f` of the analyzed code, a
standard-library function (`time.time`) or a lambda without parameters
(run in its module), called once per object, `__post_init__`,
`InitVar` parameters, which `__post_init__` gets in their order; a field
defined again in a subclass keeps its place, and one without a value
(`field(init=False)`) is an `AttributeError` until it is set; a
dataclass that defines `__init__` is built by that `__init__`, without
`__post_init__`, as in CPython, and a class derived from a dataclass or an
`attrs` class may write its own, which calls the generated one with
`super().__init__(...)` or `Base.__init__(self, ...)`; a field such a
constructor leaves out is read as the default the class holds, while the
text and the comparison of all fields of the object are then UNKNOWN;
`unsafe_hash=True`), `attrs` classes
(`@define`, `@frozen`, `@mutable`, `@attr.s` with `attr.ib()` or
`auto_attribs`: defaults, `factory=`/`Factory(...)`, also with
`takes_self=True`, `@x.default` methods, `__attrs_post_init__`,
`__init__` parameters without the leading underscore or named by `alias`,
slots, `kw_only`, `init=False`, `repr=False`, `eq=False`, `order=False`,
converters and validators with those of the library, `@x.validator`
methods, `on_setattr`, `evolve`, `asdict`, `astuple` and `has`; a value from
outside passes a validator, with a note; `@define` and `@frozen` keep an
`__init__` the class writes; one in a class of `@attr.s`, and a hand-written
`__repr__` or comparison, keep instances unknown), `NamedTuple`, plain
classes whose `__init__` runs in the evaluator, properties and setters,
static and class methods, class constants, inheritance,
`isinstance`, a base written as `namedtuple("Point", "x y")`,
`__new__` with `super().__new__(cls)`, `__setattr__` and `__delattr__`
with their `object` counterparts, `__slots__`, `__init_subclass__` of a
base outside, attributes assigned to a class while the run goes on
(`cls._instance = self`), options of `@dataclass` (`kw_only`, `slots`,
`repr=False`, `init=False` fields, `field(repr=False, compare=False)`,
computed defaults, also of constants of the class body), and custom `__eq__`, `__lt__`, `__str__`, `__repr__`,
`__bool__`, `__len__`, `__getitem__` (a slice `obj[a:b]` passes a `slice`
object), `__contains__`, arithmetic dunders
(with reflection and `NotImplemented`), `total_ordering`. A class that
defines `__getattr__` (a proxy, a router that answers any method name)
calls it for an attribute or method the usual lookup does not find, as
Python does; `hasattr`, `getattr` with a default and `except
AttributeError` catch what it raises, and the dunders the evaluator
calls itself (`__bool__`, `__len__`, ...) are looked up on the class
only. With a base class outside the analyzed code such a name is
UNKNOWN, since the base may have it.

Objects of a class in which every class has `__slots__` have no `__dict__`:
storing another attribute raises the `AttributeError` of Python, and so do
`obj.__dict__` and `vars(obj)`. Where one of the classes has none,
`obj.__dict__` holds what is not in a slot.

A metaclass of the analyzed code runs too: its `__call__` in place of the
usual making of an object (singletons that keep `cls._instances`, or
`return cls.__create__(*args)` with `__create__ =
classmethod(type.__call__)` in a class), its
methods and attributes read from the class (`Kid.reset()`), `super()` in
them, and its special methods when the class itself is used as a value
(`for x in Port`, `len(Port)`, `"ssh" in Port`, `Port[1]`, `str(Port)`,
`bool(Port)`). A class whose metaclass looks at the names of the class body, adds
some or takes some away (`__new__(mcs, name, bases, namespace)`,
`__init__`) is made by running it: with the dict CPython 3.13 gives it, for
each class once per run, and with what it stores elsewhere (a registry of
handlers, `cls._fields`). Before the first case Explore tries this for each such class; one whose
metaclass cannot be run to its end (it is made with `type(...)` of outside
classes, it takes class keywords as `**kwargs`) is taken as one with a base
class from outside, but for the `__call__` of the metaclass, which still says
what calling the class does; and so is a class whose metaclass is from outside: its
methods and constructor run as they are written, an attribute that the
analyzed code does not give it is a value from outside, so are the items
and the length of the class itself, and a registry its metaclass would fill
is UNKNOWN. While a class is made, a value
from outside that was made without anything of the analyzed code is taken
for no object of its classes (`isinstance(ns["schema"], Field)` with
`schema = lib.load()` is False). `__abstractmethods__` is the set CPython
would compute, also when a metaclass sets it. `super()` and `super(Class, cls)` may be kept in a variable or
passed on; `Class.__dict__`, `vars(Class)` and `dir(Class)` list what the
class body binds, and `Class.__doc__` is its docstring. Of two functions
or methods with one name in the same body the last `def` that ran is the
one called, and `@overload` stubs do not count.

Descriptors of the analyzed code follow Python's protocol. A class
attribute that holds an object whose class defines `__get__`
(`size = Header("size")`) is read through it, on an object and on the
class; `__set__` takes an assignment and is then read before the
object's own attributes; `__set_name__` runs when the attribute is
first used. A method that a class decorates (`@lazy def filename(self)`)
is such an attribute: reading it calls `__get__`, the decorating object
keeps its state for the whole run, and a run whose entry is that method
gives what the read gives (when the read gives a callable, whether it
is then called is not known, and the run is UNKNOWN).
`obj.__dict__[name]`, `obj.__dict__.get(name)` and `name in
obj.__dict__` read the object's own attribute past the descriptors, and
`obj.__dict__[name] = value` and `obj.__dict__.update(...)` store it.
`obj.__dict__` and `vars(obj)` are the live dict of the object's
attributes, also when kept in a variable or given to a function: a change
of one shows in the other, and `self.__dict__ = state` replaces it.
With a mapping from outside in place of `state`, or given to `update()`,
or whose items a loop stores (`for k, v in conf.items(): setattr(self, k,
v)`), reading `self.rate` asks whether the mapping has it (`?'rate' in
conf`) and gives that item. A
`property` or `cached_property` read from its class (`Box.area`) is that
object, with `fget`, `func`, `__doc__` and the rest; `property(...)` and
`functools.cached_property(...)` may be called by name. `functools.update_wrapper(self, func)` gives such an object the
function's `__name__`, `__qualname__`, `__doc__` and `__wrapped__`. `__delete__` is
not modeled.

Methods of numbers, texts and containers are values as well (`add =
out.append`, `fmt = "x{}".format`, `(4.0).is_integer`), and the dunder
methods of these types can be called by name (`rows.__len__()`).

Module constants (a top-level name assigned once to literals or
expressions of earlier constants) are read directly or through imports,
including `from module import *` (the module's `__all__` or public
names) and imports inside a function (`from .timing import STRONG`).
Builtin types and exceptions are values (`kinds = (bytes,
bytearray)`), as are module-level aliases such as `text_type = str`.
`print()` returns None; its output is compared only where the code keeps it
in a stream.

Each run starts from a freshly imported module: a name that functions
rebind with `global` starts at its module-level value and keeps what the
run assigns to it; a module-level object built by a constructor call with
constant arguments (`MISSING = object()`, `RAISE = Sentinel("RAISE")`) is
built once per run, so `x is MISSING` and defaults such as
`default=MISSING` keep its identity. `object()` inside a function is a
fresh object too (`missing = object()`; `d.get(key, missing) is missing`).
Any other module name assigned once and never changed in place
(`TABLE = build_table()`, `FLAGS = {True: ON, False: OFF}`, `DEBUG =
os.getenv(...) == "1"`) is computed from its expression the first time a
run reads it, as the import would have, and kept for the rest of the run.
Changes made while functions run are kept for the rest of the run
(`_cache[k] = v`, `_registry.add(x)`). Class attributes assigned once
from an expression that reads no name of the class body (`_parse =
re.compile(...)`) and mutable literals (`registry = []`) are computed and
kept the same way, one object shared through the class, its subclasses and
instances. For the other names of a class body (`first = second = {}`,
`LEVEL += 1`, a name set in an `if`, a `for` or a `try`, a method defined
in one, a container a loop or a decorator fills: `@register(_handlers,
"add") def add`) the body runs once, statement by statement, when a run
first reads one of them. A statement that cannot be run leaves the names it
binds, and the containers it reads, unknown; the others keep their values.

What the import of the modules does to such a value before any function is
called belongs to it (`src/languages/python/enums/effects.rs` finds it,
`eval/classes.rs` runs it): `REGISTRY` filled by `@register("csv")` from
other modules, by `setup()` called at module level or by
`Base.__init_subclass__`; a class changed by its decorator or by
`Shape.area = compute`; a name rebound by a function that runs then. The
changes are found through every name the code gives the object: an import,
a local variable, an argument, what a function returns, a loop. A run
computes the value and runs the top-level statements that change it, in
the order of the import. When one cannot be run, or their order cannot be
told, the value is one from outside named by a digest of the code it
depends on: the same in both versions when that code is the same, and else
possibly different, with the reason. The digest covers the code that runs
for the name: the statements that bind it, the functions they call with the
functions these call, and of a class made there its constructor and what
that calls. A method nothing calls at import does not count, so a changed
`Settings.dump` leaves `SETTINGS = Settings()` the same, while a returned
object of that class still counts as changed by its method. Attributes and
items that other modules store on the object at import
(`conf.LIMIT = load()`) are part of it, each with the code that stores it. Modules of tests, examples and docs
do not count as importers, unless the explored function is in one.

An `if` met while such code runs whose condition cannot be computed is
settled when its branches allow it: a branch that ends in `raise` was not
taken, since the import succeeded, and one that only logs or sets local
names is skipped, with those names unknown. An unknown `assert` held.

An
object that only gets
attributes stored on it at import time (`settings = Settings()`, then
`settings.KEY = token_hex(32)` under an `if`) is built; only those
attributes are unknown (`module-level 'settings.KEY' is assigned at import
time`), and the object counts as changed at import time when two
versions' functions that read it are compared. A change belongs to the
name the changing module means: its own module-level name, or the one it
imports (also through a package that re-exports it), not every name
spelled the same. A method that only reads a dict, list or set built by
a literal or comprehension (`TASKS.items()`), any method of an immutable
value (a compiled pattern, a `pathlib` path, text, numbers, a tuple) and
the body of `if __name__ == "__main__":` change nothing at import time.
`try: name` / `except NameError: name = {}` binds the name in the handler
when nothing in the module binds it before (or through `global`,
`globals()` or `exec`), and a standard-library module imported under a
version check in `try: ... except ImportError:` (`if sys.version_info >=
(3, 11): import tomllib`) is a value from outside, since which import runs
depends on the Python version. A name assigned in the branches of an `if`
or a `try` at module level (`if sys.platform == "win32": FOLDER = "C:"` /
`else: FOLDER = "/"`, `run = _fast`) has the value of the branch that runs
on Linux, when the conditions can be computed. The same holds for
functions, classes and imports bound in the branches, also read from
another module (`compat.loads(text)`), and in the class body.
Building an object of a class of the analyzed code at import time
(`pool = Pool()`) runs `__new__`, `__init__`, `__post_init__` and the
methods they use on `self`, so only what those change counts. When the
import calls a method of the object (`app.add("x", f)`, `@app.command`,
also through its module), the attributes that method and what it calls
may change are as the import leaves them, and are asked about when they
cannot be computed; the others keep what the constructor gave them. Every
attribute counts as changed when the object is used at import in another
way (`register(pool)`, `with pool:`), or when one of those methods passes
`self` on. So does a class attribute that a method of the class sets on
the way (`cls.only = super().__new__(cls)`, `cls.only.start()`).

An import that raises on the way (`sys.exit(1)` in the constructor of a
module-level object, for want of a variable of the environment) leaves
nothing it stored on classes: a read of such an attribute is unknown, with
the name of what could not be computed, and no `AttributeError`.
`globals().update({"LIMIT": 3})` binds names of the module, and an
`update()` with a mapping from outside may bind any name nothing else
binds: it is a value from outside.
The report
bundle carries the modules those expressions need.

A class defined inside a function is a class of the analyzed code with
the variables of that call: its methods read them as closures do, its
bases and `super()`, dataclass options and class attributes work as at
module level. One defined a second time in the run while objects of the
first are around, or with a body of other statements than methods and
plain assignments, is UNKNOWN.

Where conditions at import decide what a name is (`try: from fast import
mask` / `except ImportError: def mask(...)`, `if DEBUG: def log(...)`),
the run follows the statements of the module as the import does and asks
about the conditions it cannot compute (`?import fast works`). Where the
answer is no, none of the names of that `try:` is bound, and the same
import inside a function raises `ModuleNotFoundError`. A name that
only functions bind through `global` raises `NameError` until one of them
runs.

The name of a function that the import binds more than once stands for the
last thing bound to it: `show = traced(show)` for what `traced` returned, a
second `def show` for the second function, `show = lambda x: ...` for the
lambda. A `def` in a branch counts when the branch runs. Recursive calls
inside the first `show` reach the last one, as in Python.

`functools.singledispatch` and `singledispatchmethod` choose the function
registered for the class of the argument: `@show.register(int)`, a type
taken from the annotation (also a union), `show.register(int, handler)`,
several registrations on one function, `show.dispatch(cls)` and
`show.registry`. What any module of the analyzed code registers when it is
imported counts as registered; the case says so when that is another module
than the dispatcher's.

Functions have attributes: `f.calls = 0` set by the module, by a decorator
or by the function itself, `f.__name__`, `__qualname__`, `__module__`,
`__doc__`, `__defaults__`, `__dict__`, `__wrapped__` and, of `f.__code__`,
`co_varnames`, `co_argcount`, `co_flags` and `co_name`; `co_firstlineno`
and `co_filename` are values from outside, and the code of a function is
equal to itself. `f.__defaults__ = (limit,)`, `f.__kwdefaults__ = {...}` and
`f.__code__ = f.__code__.replace(co_name="other")` change what the next call
does; a call of a function that was given the code of another one is
UNKNOWN. Reading one that
nothing sets is an `AttributeError`; that is only said when the analyzed
code sets no attribute of that name on a function the run cannot follow.

`f.__annotations__` is a dict in the order Python has it, with the texts of
annotations written as texts and of all annotations under
`from __future__ import annotations`. `typing.get_type_hints(f)` and
`get_type_hints(Class)` give the values these texts name, `NoneType` for
`None`, the classes of a hierarchy together, and `Annotated` without its
metadata unless `include_extras=True`. A name imported only under
`if TYPE_CHECKING:` raises `NameError`, as in Python. `localns`, and
annotations that other code writes while modules are imported, are not
followed.

Modules of the analyzed code are values (`token_module = block_token`,
`token_module.add_token(t)`, `mod.__name__`, `mod.__file__`); assigning a module
attribute (`token._root_node = self`) sets that module's global for the
rest of the run. A module's repr includes its file path in CPython and is
not compared.

What a function leaves behind in module-level names, class attributes,
attributes of functions and `os.environ` is compared as its result is
(the case says `the function leaves 'm.LEVEL' different`): `def set_level(n): global LEVEL; LEVEL = n` returns
`None` in both versions and differs. The value a name has when the module
is imported does not count: a changed constant is a difference of the
functions that read it, not of every function that runs.

## Functions Explore runs

The changed functions come first, then the others by how many steps they
are away from the change: callers, and what reads a value the change sets
at import, which is as near as a direct caller: a module
constant or class attribute (`conf.LIMIT`, `from conf import LIMIT as L`,
an import inside the function, `getattr(conf, "LIMIT")`,
`globals()["LIMIT"]`, `self.size` in the class, its subclasses and its
bases; also by a name the code computes, `getattr(conf, f"MAX_{kind}")`,
which every name that fits may be), an object, table or call result made
at import from one, a decorator, a default value, an attribute a changed
constructor sets another way. Functions that hold what a call of a changed
function gave at import, and those a changed value reaches only through an
object or a container, count as two steps farther. What changed functions
call comes last. On 57 pilot commits, 10% of the changed functions gave
another result, 8% of those one step away, 4% and 2% at two and three
steps, and 1% farther away. All of them belong to the change set of
the symbol that leads to them, so the summary and the pages of the report
show their results.

## Inputs Explore builds

A parameter whose default value changed is left out of up to a quarter of
the cases, the first ones, as the usual call does; a note says so. No value
given for it can show the change. The same goes for the constructor's
parameters when Explore builds `self`.

For a parameter used through its attributes (`config.verbose`,
`getattr(config, "limit")`) without a modeled type, Explore builds objects
with exactly those attributes (also the ones read by helpers the parameter
is passed to), each attribute varied like a parameter; `=None` parameters
also get None. Any other attribute of such an object, and the result of
calling it or one of its methods, is an external value (see below), and
`isinstance()` on it is a question; no answer is invented. A parameter
without a type that the code calls, or whose attributes no builtin type
has, gets such an object even when no attribute can be given a value.
A parameter, an attribute of one or what a constructor stores that the code
compares with members of an `Enum` class (`if mode is Mode.FAST`, `match`,
`{Mode.FAST: 1}[mode]`) gets the members, also when nothing annotates it. Of
a class with more members than are tried, those the code names come first,
and of these the ones only one version names; one it does not name is kept.
Parameters that Python itself passes and nothing annotates get what
Python passes: the object a descriptor is read on (or None) for
`__get__`, None or an exception for the three of `__exit__`, names for
`__getattr__` and `__setattr__`.
`__init__` itself runs on an object without attributes, as a call of the
class gives it. The object of an instance method is built with its
class's constructor, each constructor parameter varied the same way. When the constructor
turns most of those values away (`raise TypeError("Expected a Database,
got 0")`), or when both versions fail on the kind of these values in most
cases (`json.loads(1)`), the parameters nothing tells the type of get
objects from outside instead, and the round runs again. When most objects
cannot be built and a constructor was called without a parameter that is
`None` then (`Store(url=None)`), the round runs again with a value for it.
Values that no object was built with, while objects with others were, get
no more cases in a last round, and the cases in which neither version
builds the object are left out, with a note. When the constructor still
fails on every value made up for it (`self.rows = load(path)` that needs a
real file format), the object is what the rest of the constructor makes:
a statement that raises or cannot be run is passed over, and an attribute
it would have set is a value from outside (`self.rows`), the same one in
both versions. A note says so. The same is done when it fails only once
the questions it asks about outside values are answered. And it is done
when the constructors of the two versions need different arguments
(`Handler(name, enable_worker)` before the change, `Handler(name, config)`
after it), so that no single call makes both objects: each is made without
what only its version takes, and `self.enable_worker`, which both set from
that, is the same value from outside in both. What the class's
own `__new__` sets counts as set by the constructor. A dataclass whose
`__post_init__` refuses the values keeps them in its fields. A change shown
only on such an object is of medium confidence at most, since nothing says
that the object can be there. An attribute left without a value in only
one of the versions makes the case UNKNOWN. This is not done for a
constructor that turns its arguments away before its body runs, for one
that always raises (`raise NotImplementedError` at its top level), nor for
abstract classes and exceptions. A parameter that
`__init__` hands on unchanged to `super().__init__` or to another class
of the analyzed code, also in `*args` or `**kwargs`, is typed by how that
constructor uses it, and one whose items become attributes
(`vars(self).update(conf)`) gets a mapping from outside; one
whose default calls something (`options=Options()`) keeps that default
when nothing else tells its type.

A method may need what other code does first: an attribute the constructor
leaves as `None` or does not set (`self.model = build(data)` in `fit()`),
or a module name a function binds (`global manager`). Called alone it
fails on every input (`'NoneType' object has no attribute 'predict'`).
When most cases fail this way in both versions, Explore runs them again
with a value in such a place: what the analyzed code stores there, an
object of the class it makes or the annotation names, a literal, or an
outside value when neither tells. A class with a base from outside, whose
framework calls the method that sets the attributes (`setup(path)`), counts
too. An attribute that is only ever set to
`None` gets `None`, and the attributes one method sets (`init(request)`
that callers run after the constructor) get values together. That is kept
when more cases come to an end, or as many with more of the changed lines;
a note says which places got a value. In a scenario a stub named like the attribute or the name does
the same (`"m.Window.panel": {"new": "m.Panel", "args": {...}}`,
`"m.manager": ...`). An attribute that only code outside the class sets is
found when it is annotated; `mod.NAME = value` in another module is not.
A class attribute counts as set by other code when a method sets
attributes by a name it is given (`setattr(self, name.lower(), value)`,
`self.__dict__.update(options)`), or a class derived from it gives it
another value; a flag (`row_security = False`) gets the other one.

`isinstance()` of a builtin value against a standard-library class outside
its hierarchy (`io.TextIOBase`, `pathlib.Path`) is False, and against the
`numbers` ABCs it follows the numeric tower; such classes are values, so
type tuples kept in module constants work. Against the `collections.abc`
and `typing` ABCs (`Mapping`, `Sequence`, `Iterable`, `Hashable`,
`Callable`, `Awaitable`, `Coroutine` and the like) a builtin value, a
generator, a function or a coroutine object gives CPython's answer.
Enum classes (`Enum`, `IntEnum`, `StrEnum`, `Flag`, `IntFlag`, mixins, and
the choices classes of Django) are read without running them where their
members are plain, and else their body runs: `auto()`, `_missing_`,
`_ignore_`, `_generate_next_value_`, `__new__` and `__init__` of members,
aliases. A member of an `IntEnum` is an integer wherever Python takes one,
and so is an object with `__index__`: in `bytes([Command.BIND])`, `range`,
an index or a slice, `"-" * member`, `hex`, `1 << member`, the widths of a
format (`"%*d"`), and the arguments of `math`, `itertools`, `timedelta`,
`date` and the methods of texts that want a number. A method an Enum class defines is that method, also on a member
of a `str` Enum. Members of two versions are the same when their class,
name and value are.

A decorator from outside that makes an attribute of a method
(`functools.cached_property`, Django's and werkzeug's, `hybrid_property`,
`reify`, `computed_field`, `cache_readonly`, any name that ends in
`property`) does so here: reading the attribute runs the method, its
callers are found, and a stored value is kept where the original keeps it.
Any other name with that ending is taken to work the same way.
A mark over other decorators (`@final`, `@override`, `@typing.final` over
`@contextmanager` or `@property`) leaves them as they are, also when the
module takes the mark from a branch on the Python version.

The body of a class runs as a function's does when it holds more than
methods and assignments (`if`, `for`, `with`, imports, `f = deco(f)`).
`C.__dict__`, `vars(C)`, `dir(C)`, `C.__mro__` and `C.__subclasses__()`
give what the class has. The classes several modules derive from one
come in the order in which the module that asks would import theirs; that
the program imported them all is taken for granted, and a note says so.
`issubclass`, `isinstance` and `except` go by its
line of bases, the classes registered with an ABC and `__subclasshook__`.

Annotations give the kinds of values: `Annotated[T, ...]` is `T`, the
`numbers` ABCs are numbers (`Integral` integers, `Number`, `Real` and the
others floats), a module-level alias (`String = Union[str, bytes]`,
`Alias: TypeAlias = "float | str"`) is what it names, and so is one bound
only for type checkers (`if TYPE_CHECKING: Word = Annotated[str, ...]`,
with a class of that name at run time). `type[Shape]` gives the class
`Shape` and the classes that derive from it, `Any` an object from outside
next to the usual values, and a class from outside (also as the parameter
of a constructor, or beside other types: `Member | int`) an object of it.

Objects are built as a program builds them. A dataclass runs its
`__post_init__`, and an argument of a constructor may be an object built the
same way. When the change reaches the constructor of a class, inputs of that
class are built by it in each version, never by setting attributes, so what
the constructor does differently is seen.

A method that a class with a changed constructor returns (`return
self._load`) is explored with the object it belongs to.

Values the repository itself passes come first: literal arguments of calls
to the explored function anywhere in the after snapshot (tests and scripts
included, through imports and re-exports) and the rows of
`@pytest.mark.parametrize` tests that pass their parameters on to it, up to
six per parameter. These files are parsed, never run; instance methods are
not mined, since a call site does not say the receiver's class. A
parameter looked up in a container (`HANDLERS[kind]`,
`self.codes.get(code)`, `name in NAMES`, a dict of the function itself) gets
keys of it, read from the code that fills the container in the module, the
class body or the constructor. First come the keys of entries the change
touches: added, removed, written differently, or naming a function or class
whose code changed.

A parameter or a field used as a dict or a list gets values shaped as the
code reads them (`p["age"]`, `p.get("name")`, `"k" in p`, `for row in
p["rows"]`, `for k, v in p.items()`), at every depth: for
`event["issue"]["labels"]` a dict with a dict that has a list. Explore
follows the value through names, loops, comprehensions, `x or {}`,
`{**a, **b}` and into the functions of the analyzed code it is handed to.
What the code does with a value tells its kind: a comparison, a text
method, arithmetic, the default of `get`, and last its name (`url`,
`max_items`, `is_open`). The first value has every key; others follow
with other values (a literal the code compares a key with, and its
neighbour, first), an empty one, one without each key that is asked for
with `get` or `in`, some without a needed one, empty lists, and a key
only one version reads left out before the others. A function with one or
two parameters gets more of them, each with one key changed alone. A
parameter annotated with `set[...]`, `frozenset[...]` or `AbstractSet[...]` (a
frozenset) gets sets with no item, one and two, and a bare `list`,
`tuple` or `set` containers with items of any kind. The report carries
the mined values, so exploring in the browser gives the same cases.

A bound that moved (`size > 3` to `size > 4`), a text a change adds to a
dispatch or a constant it compares with is tried for every input of its
kind: parameters, attributes of `self` and of other objects, constructor
arguments, also in the callers of the changed function.

A text is tried for a parameter the code joins with a text (`a + " " +
b`), gives to `getattr`, `os.getenv` or `import_module`; a number for one
of `min(n, LIMIT)`. When the runs show that a parameter, or text made of
it, was looked up in a container without success, the round runs again
with keys that container has. The same holds for names of attributes and of
`globals()`: with `getattr(self, f"{kind}_rows")` the inputs `kind` can
have are read off the attributes that end with `_rows`. A parameter without an annotation that is
handed on to a function of the analyzed code gets the type declared there,
also through several calls. Where the declared class is a base class
without the attributes the code reads (`node.op` of a `Node`), objects of
the derived classes that have them are tried. A text the code gives to
`json.loads` is a JSON text with the keys the code reads from it, `{}`,
`[]`, or a text from outside. So is the text of a file the code parses
(`json.loads(path.read_text())`, `json.load(f)`, each line of a file of JSON
lines), one of bytes, and one a function of the analyzed code parses. A text
the code reads as a date
(`date.fromisoformat(text)`, `datetime.strptime(text, "%d.%m.%Y")`) is one
in that format, for a leap day and for the last second of a year, or one
that does not fit; so is an attribute of an input (`file.start_date`) the
code reads that way. An input whose methods and attributes are those of
dates (`day.replace(day=1).isoformat()`) is a date.

When most cases fail for want of an attribute that other code sets first
(`self.client` assigned in `connect()`), the round runs again with a value
for it, of the kind that code stores. The same holds for an attribute that
no class of the analyzed code has when the class is made to be combined
with another: a mixin (`class PicturesMixin`), or a base of a class that
has a base outside the analyzed code too (`class Page(Titled,
models.Model)`). It is a value from outside then, and the exploration says
which attributes were given one. Cases that fail later with these values, for
another reason, take the place of those that stop at the attribute. A model
whose constructor hands its `**kwargs` on to pydantic is made with values for
its fields, as one without a constructor.

`Decimal` follows the default context (28 digits, `ROUND_HALF_EVEN`), with
`NaN` and `Infinity`, the methods of the type, and all format specs but
those with `#`.
Dates have no time zone: an aware one (`datetime(..., tzinfo=zone)`,
`when.replace(tzinfo=zone)`) is a value from outside, named by the date
without the zone and by the zone. Its fields from `year` to `microsecond` and
its `tzinfo` are known, and a date that does not exist fails as in CPython.
`date.fromisoformat` and `datetime.fromisoformat` read the texts CPython 3.13
does (`20240102T0304`, `2024-W05-3`), with its errors; a text with an offset
gives an aware time, thus a value from outside. `fromordinal` gives a date.
The clock (`date.today()`, `datetime.now()`) is never
read: it is a stub. So are calls that query the machine: Explore tries
values for `os.path.exists`/`isfile`/`isdir`/`islink`/`lexists`,
`os.access`, `os.isatty` (False, True), `os.getcwd`, `os.getpid`,
`os.getuid`, `os.cpu_count` and `time.time`/`monotonic`/`perf_counter`/
`process_time` (and their `_ns` forms); one value stands for every call of
that name in a case. `sys.argv` is a stub too (`["prog"]`, `["prog", "input.txt"]`),
one list for the run, or it is left a value from outside. Plain int and bytes constants of `os`, `io`,
`subprocess`, `select` and `codecs` have their Linux values;
`contextlib.suppress` swallows the exceptions it lists, and
`threading.local()` is an attribute bag.

A case whose made-up stub value has the wrong kind (a number for a call
whose result the code uses as an object, so the run raises
`AttributeError` or `TypeError` about it, also when a generator the run
returns raises it after its items) runs again with an object
placeholder for that stub; only if it still fails that way is it UNKNOWN.
Iterating, indexing or calling such a number or None, or using it as an
index (`TypeError: 'int' object is not iterable`, `slice indices must be
integers`), counts the same way, and so do unpacking or measuring one, or
unpacking a stub tuple of another size (`cannot unpack non-iterable int
object`, `object of type 'NoneType' has no len()`, `not enough values to
unpack`). When a stub the case used still has, or
holds, a value of the type the error names (a made-up text, a clock
reading, a stubbed helper's dict of numbers), the case runs once more
without those stubs (their calls are outside values, or the real call of
a function of the analyzed code): an error that stays came from the
inputs. Cases that are UNKNOWN only because both versions turn such a value
away are left out, with their number in a note, when other cases of the
function were settled, and so are cases with an object that the constructor of
one version does not make. A slice bound from outside the analyzed
code (`text[:m.end()]`) gives a value from outside.

A parameter annotated with a class of the analyzed code whose body
declares its attributes (`email: str`, as in a pydantic model, or the
fields of a dataclass or NamedTuple Explore cannot build whole) gets
values of the declared kinds for them (`status: Status` gets the `Enum`
members); a declared kind Explore cannot generate (`list[Wallet]`) gets
no made-up value: the attribute is an outside value. So it is for the
fields of a dataclass Explore builds, for the items of a container
(`set[Token]`, `dict[Path, bool]`, `tuple[Entry, list[Token]]`) and for the
arguments of a constructor: what cannot be made is a value from outside
that has the name of its class. Such an input runs
the methods of the class it is annotated with (`game.is_complete()` for
`game: Game`), on the attributes it has; where several classes of the
analyzed code have that name, only a method they all share. That goes for
the special methods too: `a == b`, `a < b`, `len(a)`, `a[k]`, `x in a`,
`str(a)` and the like run `__eq__`, `__lt__` and so on of the class.
`isinstance(a, Game)` is true. Two inputs of one class have different
names (`<Game>`, `<Game@2>`), so results made of one are not taken for
results made of the other. `a.__dict__` and `vars(a)` of such an input are
a dict from outside, with what the code set. A method
that ends UNKNOWN on it is still a call Explore may stub in a later
round. A method of the analyzed code that the call graph gives as the
only target of a call on another value from outside (`cpu.mb.setitem(a,
v)` with `cpu` an input without an annotation) runs on that value the
same way, reading its attributes from outside. In a function that is the
same in both versions, a call the graph gives a target in one of them has
it in both, and one with other targets in each is a call outside.
A case left UNKNOWN although both runs ended (results not comparable, a
replaced outside dependency, questions that do not fit together, a stub
of the wrong kind) says which rule applied in `unknown_reason`. Two
result objects of one class where the new one only has more attributes,
the shared ones equal, are the same result (the change added a field);
a missing or different attribute is a change.

An input or a field the code uses in arithmetic with a number (`p ** 2`,
`p - 1`, `range(p)`, `p > 0`), in the function or in one it passes the
field to (`single_scale(net, dl, cfg.n_cats)`), gets ints and floats; one
it iterates gets a list whose items are of the kind the code uses them as
(`for c in p: x, y = c`, `zip(ids, p)`, `enumerate(p)`). One it unpacks
(`a, b = p`) in the body of a `try` that catches `TypeError` keeps the
other kinds too: the code expects values that do not unpack. `issubclass()`
with a made-up value where a class is needed counts as a stub of the
wrong kind. A class of the analyzed code is a subclass of a class from
outside when built from it and is not when built from classes of the
analyzed code alone, unless that outside class is an ABC; an outside
class (`field.annotation`) against another is a question.

When a stub round gives a stub its answers, the cases of the round before
that stopped at its question run first with each answer, their other
values unchanged, and only then new samples: a question asked deep in the
code no longer takes the place of the cases that reach it.

A function may leave its result in what it was given, as a route or a
hook no analyzed code calls does in its `payload`: each dict, list, set
or object of the analyzed code given as an argument is compared after
the call too, and a difference makes the case a changed output with the
assumption `the function leaves its argument 'payload' different: before
... vs after ...`. For an object it names the attributes that differ
(`self.n 2 vs 3`, at most three); an attribute only the new version sets
does not count, since the old code cannot read it. That includes `self`:
what `__init__` sets and what a method leaves in the object it runs on.
When the two versions' constructors built `self` differently, a method
is judged only on the attributes that were the same before it ran. The
branches those constructors took are not branches of the method either: a
condition that changed in `__init__` is shown there, not in every method
of the class.
Objects compare by what was assigned to them: an attribute only read
from an object Explore made up for an input (`dep.page`) is no
difference, and an object that keeps the one it belongs to
(`AddHashes(self)`) differs only in what else it holds.

Explore hands out the work of about `--explore-seconds` (default 60) of
one core, counted in evaluation steps and not in time, so that two runs
on the same commits give the same results on a fast and on a busy
machine, however many threads Explore runs on. Each function that will
be run gets twice its share of what is left for its group (the functions
that pass inputs to each other; what quick ones leave goes to the next
of the group), a changed function and its direct callers a larger least
share than those farther away, and starts no new stub round once it is
used up, so that one slow function leaves work for the others. The first
cases of a round run however long they take; when all functions together
took twice what was handed out, the rest are listed as skipped. The
round that answers the open questions (see "Values from outside the
analyzed code") keeps a part of the share: no stub round starts that
would leave none for it, and once the share is used up it leaves out the
cases it has not answered, at least 8 later (4 when they take much more
than the share), with a note that says how many. It also ends when the
first cases it answers all run out of steps, as in a loop that only
something outside would end. When no case came to a changed line, the
search for inputs that do has a share of its own. The last thing it tries
are separate answers: calls of the same outside code at different places
are asked about together (`a = get("a")` and `b = get("b")`: is either
`shown`?), so a line behind `if a.shown: ... elif b.shown:` is not
reached. In these cases the first three calls at each place have answers
of their own, and a note says how many cases that added.
One limit depends on the machine: after twice `--explore-seconds` no new
function or stub round starts, and the functions left are listed as
skipped with that reason. `--explore-seconds 0` lifts both limits; only
those on steps and cases are left (expect a slower run on large changes).

A round of cases stops early when at least 8 cases ran, every value of
every dimension and every pair of values of two dimensions was in one of
them, and every case ended UNKNOWN for the same reason (the same rule, or
the same reason one version stopped, such as a `self` the new version
cannot build from any value). The other combinations would almost surely
end the same way; the exploration's notes say where it stopped. Cases
held up by a returned function do not stop a round, since those
functions are called after the rounds.

A stub round is a trial first: when its first 8 cases all stop on
questions or calls that a next round can answer, the round ends there and
the next one answers them too. Up to 8 trials do not count towards the
number of stub rounds.

A parameter annotated with a class Explore cannot build (a class from
outside the analyzed code such as `Request` or `FastAPI`, or `Optional`
of one) that no other rule gives values gets a value from outside the
analyzed code, plus `None` when it is optional or defaults to `None`:
a function that only passes it on runs, and what it reads from it is a
question or stays UNKNOWN as for any outside value.

When the parameter is annotated with a class of the analyzed code whose
constructor Explore cannot run, the made-up object keeps what that class
defines: a property or a class constant the code reads from it
(`settings.limit`) is computed by the class, not made up, so a change of
it shows.

A function near the change whose run executes the same code in both
versions is not run: no input can tell the versions apart. That is the
case for a caller of a function whose docstring, comments or annotations
changed, or for one Explore would include because of a call PyCG could
not narrow down. The code compared is that of the function and of all it
reaches: the functions and methods it may call, the classes it uses with
their bases, decorators and class bodies, the constants it reads, and what
importing the modules does to them. Docstrings and annotations count only
when some of that code reads them (`f.__doc__`, `get_type_hints(f)`,
`inspect`), and annotations below a decorator that may read them: those of
Python that do not (`property`, `staticmethod`, `functools.wraps`,
`contextmanager`, ...) leave them out. Such an exploration is `skipped` with `same_code: true`, and a
changed symbol that differs only in this way is marked `same_code` too.
When the code reads an attribute a changed class defines from an object
nothing tells the class of, the reason names it: "unless it is given an
object with the changed `close` of m.Client".

When a stub gives the result of a call of a function the change reaches,
the run does not show what the change does there. The cases still count,
since the rest of the function ran, and a note of the exploration says in
how many of the cases without a difference this happened, with the names
of the functions.

A function defined inside a module-level function that never calls it (a
route of `def create_app(): app = FastAPI(); @app.get("/") def
index(): ...`) runs with the enclosing function's variables: Explore runs
the enclosing function up to the `def`, with literal defaults, an object
of a parameter's annotated class of the analyzed code built with no
arguments (when that works), or placeholders for its parameters, and
calls the nested function with the cells it captured. When the nested
function, or one beside it that it calls, reads a name that is only bound
further down (`server = Server(handler)`), the enclosing function runs on
until it is; a name it does not come to is not known. Any other nested
function, and a method of a class defined in a function, is explored through
the function around it. When the enclosing function stops before the `def`
(it needs an outside value it cannot get), the nested function is UNKNOWN
with that reason.

A function the change adds has no old version. Explore runs the new
version alone on the inputs it would generate and marks the exploration
`new_code`: its cases have the same result on both sides by
construction, and its `notes` count the cases that return, raise or are
UNKNOWN and give an example input for each exception type. This is no
difference, only what the new code does on generated inputs, for the
reader to judge (a `KeyError` on a missing key may be the contract).

A changed class or module body (class attributes, module-level code) is
not explored itself, since Explore runs functions: it is listed as
skipped, with the functions defined in it that were explored, if any.
Its `notes` list each changed name (an assignment at module level or in
the class body, a pydantic or dataclass field, an `Enum` member) with its
old and new value as written, and the functions that read it: a name
chain in their body that resolves to it, or `self.name` in a method of
the class. The readers of a name are explored too when the condition of an
`if` around it changed, or a loop that sets it. Other statements added or removed (a module-level call, a
class header) are listed as they are. A changed test is skipped as well;
its `notes` list the checks (`assert`, `assert*` calls, `pytest.raises`)
it removed or added, those that kept their subject but changed the
expected value, new or removed `skip` and `xfail` markers, changed
`parametrize` lists, and the analyzed functions it calls, marked when
the change touches them.

## Closures and generators

Nested functions and lambdas share the variables they read with the
enclosing call (closure cells): they see later assignments, `nonlocal`
rebinds them, and lambdas made in a loop see the loop variable's last
value, as in Python. A generator function runs when it is called and its
generator replays what it yielded (`for`, `list`, `next`, `yield from`,
an exception raised after the items). Python runs it lazily, interleaving
its steps with the consumer's code, so until the generator is exhausted
the run checks that the two orders agree: containers and objects carry a
serial number, and the state that existed before the generator started
is logged as it reads and changes it. A change by other code to state it
read makes its remaining items unknown; attributes of earlier objects it
assigned (`self.pos += 1` in a tokenizer) read as unknown until it is
exhausted, and stay unknown if it never is; changing an earlier list,
dict or set, changing an item after yielding it, or rebinding a global
makes the generator unknown. A generator sharing closure cells with other
code runs this way only when it changes neither its arguments nor module
state. Its call read whole right away (`list(gen())`, `tuple`, `set`,
`sorted`, `sum`, `min`, `max`, `dict`, `"sep".join(gen())`) needs no
check, since no other code runs in between; the same goes for an object
whose `__iter__` is a generator function (`list(rows)`). A generator that
does not finish within a step allowance is unknown. A generator that
raises `StopIteration` (also from `next()` on an exhausted iterator)
raises `RuntimeError: generator raised StopIteration` instead (PEP 479).
What a generator returns is the value of `yield from` and of the
`StopIteration` at its end. It belongs to the result of a function that
gives a generator (`<generator object f> yielding 1, then returning 2`),
and two generators that return different values differ. `send(x)` is `next()` for a generator that does
not use what it is sent; `send()` to one that does (`x = yield`), `throw()`,
and `send()` to a coroutine end the run as UNKNOWN. Generator expressions
held as values are evaluated the same way; `iter()` and `next()` work on
them and on containers. `map`, `zip`, `enumerate`, `filter`, `reversed`
and the iterators of `itertools` are iterators read once: `next()` and a
`for` take items from the same place, a second pass gives nothing, two
readers of one iterator share it (`zip(it, it)`), and one whose items
come from code that changes state is checked against Python's order like a
generator. `next(x for x in items if ...)`, with or without
a default, runs the generator expression only to its first item, as
Python does. A generator expression passed to another consumer (a call
of the analyzed code, `any()` with a key) is read ahead in full; if that
raises, the case is UNKNOWN, since the consumer may have stopped before
the item that raised.

A `with` on a call of a generator function decorated with
`contextlib.contextmanager` (a function or a method) runs the generator up
to its `yield`, binds the yielded value, runs the body there, and goes on
with the generator: an exception from the body is raised at the `yield`,
so the generator's `try`/`except`/`finally` handle it, a generator that
finishes after it suppresses it, `return` in the body runs the code after
the `yield` first, and a generator that does not yield raises
`RuntimeError`. A `with` of several items runs as nested `with`
statements, as Python does (`with self.lock(), self._conn() as conn:`):
each item's manager is entered in order and left in reverse. Calling such
a function outside a `with` gives the manager (`placement = bind(...)`,
or a helper that returns `locks.hold(key)`); a later `with` on it runs the
generator then, and entering it a second time raises CPython's
`AttributeError`. As a decorator (`@timed("load")`) it runs a new
generator around every call of the function, `async def` ones too.

Python compares functions by identity, so a result holding a function (a
decorator's wrapper, a closure, a bound method, `functools.partial`) is
never equal across versions. Such results compare as the same when the
functions behave the same: the same function (or lambda) with the same
source in both versions, everything it can call and every module name it
reads unchanged (functions and their callees, records and classes with
their methods, Enums, sentinels, loggers, type aliases, builtin aliases,
and values computed once at import time from unchanged names and never
changed in place), and equal captured values for the names it reads
(arguments of a `partial`, its bound object and attributes included). A
closure cell counts only when the enclosing function binds the name once,
or only before the `def` that makes the closure among its top-level
statements, and nothing declares it `nonlocal`. Anything else, including a
function that reads `locals()` or `eval`, keeps the result unknown; plain
data that differs next to such functions is a change, and so is a function,
class, module or generator where the other version has plain data or an
object of the analyzed code, and a list, tuple or dict of another length;
text the run made from external values (`str(x)`, `sep.join(parts)`) is a
str, never equal to data of another kind. An object of a class with
`__call__` where the other version has a function keeps the result
unknown: a closure made a callable class is called the same way.

When both versions return a `def` of the analyzed code whose code changed
(a factory and the function it makes, a decorator and its wrapper),
Explore calls what each version returned with the same inputs: it explores
that function as an entry, each of its cases first running one of the
unknown cases of the function that returns it (in turn, as a dimension of
its own) and then calling the returned function with the generated
inputs, and the cases that settle replace the unknown ones (at most three
returned functions per exploration). Such a case lists those inputs in
`then_call`; its `before` and `after` are what the last call gave, and a
scenario runs it with the same `then_call` list. A decorator factory gives
a decorator, which gives the wrapper: two calls, two levels. The nested
functions themselves are then explored through the function that returns
them, not on their own. A returned lambda, bound method or callable object
keeps the result unknown.
An external value made from an input Explore made up (`np.asarray(w)` for
`w: np.ndarray`) is the same when the input has the same attributes in
both runs; one standing for a module-level object the run could not build
also needs the same source in both versions.

## Async functions and callable objects

Calling an `async def` function makes a coroutine; `await` runs it (a
second `await` raises `RuntimeError`, as in Python), so a forgotten
`await` shows as a different value. An `async def` entry runs as an event
loop would run it. `await asyncio.sleep(...)` gives None at once (noted).
`await asyncio.wait_for(c, timeout)` and `await asyncio.shield(c)` give
what awaiting `c` gives (time is not modeled, so nothing times out), and
`asyncio.run(c)` and `loop.run_until_complete(c)` give what `c` returns, and
`await asyncio.gather(c1, c2)` the list of their results, awaited one
after another (noted: the coroutines do not interleave, so one that
waits on another's progress is not modeled).
`await` of an object runs the `__await__` of its class: as a coroutine when
it is a generator, or the coroutine it hands on (`return
self._run().__await__()`). What a `yield` in it hands to the code that runs
the coroutine is compared as the arguments of an outside call are
(`m.Get.__await__().send(...)`), and what it gives is a value from outside; a
bare `yield` gives `None`.
`async for` reads an async generator (an `async def` with `yield`), an
object with `__aiter__` and `__anext__`, or a value from outside, also in
comprehensions; `async for` over a list raises `TypeError`.
Objects whose class defines `__call__` can be called, also when they are
held in attributes (`self.step(x)`), and `callable()` reports them.

## Sets

CPython iterates a set in the order of its items' hashes, and string
hashes change between processes. The evaluator keeps a set's items but
not that order: operations whose result does not depend on it are exact
(`in`, `len`, `|`, `&`, `-`, `^`, subset comparisons, the set methods,
`sorted`, `min`, `max`, `any`, `all`, `sum` of ints, `set(...)`, set
comprehensions). A case that iterates a set of such items where order
matters (`for`, `list(s)`, `s.pop()`) runs in three orders, the same ones
for both versions: it is unchanged when the versions agree in each of
them, and else shows a difference one of them gives, with a note. A set
in a result is shown with its items sorted.

## Values from outside the analyzed code

A call into a package the repository does not contain
(`requests.get(url)`), a name imported from one (`peewee`, `redis.Redis`),
a standard-library name or call without a model (`sys.stdout`), a file
(`open(path)`, `open(path, "w")`), `input()` (an outside text) and a
call of a name nothing defines
give an *external value*: a placeholder that
says where the value came from, never a made-up result. It is shown as
`<external requests.get('https://example.org')#1>`: the call, its
arguments (a digest when they are long) and how many times that name was
called in the run so far. A method of a standard-library class
(`Path.home()`, `Path.cwd()`) is such a call too. The functions of `heapq` and
`bisect` are computed, by Python code that comes with RippleDiff. Another
standard-library call given a list, dict or object of the analyzed code
needs a stub, since the
library often changes what it is given (`struct.pack_into`), except calls
known to only read it or keep a reference to it (`subprocess.run(cmd)`,
`random.choice(items)`, `json.dump(data, f)`, `pickle`, `os.replace`
and the other file-system calls of `os` and `shutil`, `os.path`,
`urllib.parse`, `shlex`, `hashlib`, `csv` readers and writers, `logging`
handlers). A standard-library module named as a
value (`if fcntl is None:` after a guarded import) is the module, as on
Linux. An object of a class of the libraries (`argparse.ArgumentParser()`,
`tkinter.Tk()`, `typing.List[str]`, `parser.parse_args()`) is never `None`:
`is None` is answered without a question. The text of an input Explore made up for a class outside the
analyzed code (`str(task_id)` for `task_id: UUID`) is an outside text,
and `datetime.fromisoformat()` of an outside text an outside value, as
is `dt.astimezone()`, which depends on the machine's time zone. A class
method that a class of the analyzed code inherits from a base outside it
(`Out.model_dump_json(row)` of a pydantic model) is a call outside, named
`Out.model_dump_json`, when the class is not one of the models described
in the next paragraphs.

Classes derived from `pydantic.BaseModel` do what pydantic 2 does when their
body holds only what is known here: fields with a type and a default,
`Field(...)`, `Annotated[...]`, `PrivateAttr`, `ConfigDict` or `class
Config`, `@field_validator`, `@model_validator`, `@validator` and
`@root_validator` (`before` and `after`), `@computed_field`, methods and
other classes. `Model(...)`, `Model.model_validate(d)`,
`model_validate_json(text)` and `parse_obj(d)` then
- give each value the type of its field, or a `ValidationError` with the
  errors, places and texts of pydantic: `"3"` is `3` for `int`, `3` is an
  error for `str`; numbers, texts, `bytes`, `None`, `Any`, `Literal`,
  `Enum` classes, `Decimal`, `Optional` and unions, lists, tuples, sets,
  dicts, other models, objects of the analyzed classes, type aliases and
  `NewType`, at any depth. An object of `datetime`, `date`, `timedelta` or
  `Path` is kept; one made from a text is a value from outside;
- check `gt`, `ge`, `lt`, `le`, `multiple_of`, `min_length`, `max_length`,
  `pattern` and `strict`, run the validators in pydantic's order, and use
  the names of `alias` and `validation_alias`;
- follow the options `extra`, `frozen`, `strict`, `validate_assignment`,
  `validate_default`, `populate_by_name`, `str_strip_whitespace`,
  `str_to_lower`, `use_enum_values`, `from_attributes` and
  `coerce_numbers_to_str`.

`model_dump`, `model_dump_json`, `model_copy`, `model_construct`, `dict()`,
`json()`, `copy()`, `model_fields_set`, `==`, `repr` and `hash` of such an
object are known too, and `Model.field` raises `AttributeError`, since
pydantic takes the fields out of the class. Every rule is compared with
pydantic 2 by two batteries of cases (`tests/batteries/third_party`).

A value from outside given to a field is taken as one of the field's type,
which the run notes; a bound it would be checked against is a call outside
(`pydantic.Field(..., le=5)`), so that a changed bound shows as a changed
use of outside code. A type that is not known here is one too
(`pydantic.TypeAdapter(T).validate_python(v)`). When nothing in the code
says that it needs pydantic 2 (`@validator`, `parse_obj`, `from
pydantic.v1` and none of the newer names), what the two versions convert
differently (a number given to `str`) and the texts of the errors are values
from outside.

Any other model (`mode="wrap"` validators, `BaseSettings`, `RootModel`,
generic models, `SQLModel`, hooks such as `__get_pydantic_core_schema__`,
decorators or bases that are not known) is made outside the code: its
fields are values from outside, and its own methods run on them. What pydantic calls of it (validators) and
the text of its fields and options are compared between the versions, and a
difference shows as a changed use of outside code.

Explore makes models for inputs from values their fields take (a default that
a call makes is one of them: the model is made without the field), tries values
at the bounds only one version has, and runs what makes an object of a model
when the body of the model changes: a bound, a type, a default, an option, a
validator, also those of a base or of a model in a field. A field that only
the new version has is no difference by itself; it is one where the code
reads all fields (`model_dump()`, `asdict(...)`).

`__import__(name)`, `importlib.import_module(name)` and
`sys.modules[name]` give a module of the analyzed code or of the standard
library by its name; for another name whether the import works is a
question, and under a name from outside it is a value from outside. A
call of a standard-library function that the call graph gave no target
follows the import. A name the module imports in `try:` and again in `except
ImportError:` (`from urllib.parse import urlparse` / `from urlparse import
urlparse`), for which the call graph gives both targets, calls the one the
import that runs binds.
`asyncio.to_thread(f, *args)`, `anyio.to_thread.run_sync(f, *args)`,
`run_in_threadpool(f, ...)` (Starlette, FastAPI) and
`loop.run_in_executor(None, f, *args)` of the event loop give an
awaitable that calls `f` when awaited, in the run's single thread. A value
one outside call made from plain data (`diskcache.Cache()`) is not an
object of the analyzed code: a method the call graph guessed for it in
the analyzed code is not what runs, and the call goes outside.

A module of the analyzed code can give on what it imports from outside
(`from outside.errors import NoError` in `errors.py`, a compiled
`from ._native import column_index` in `__init__.py`): read through that
module, the name is the same outside value. An import inside a function of
a name the module surely does not have raises `ImportError`; the text of
that error is not known.

An attribute whose name comes from outside (`setattr(self, section, {})`,
`getattr(conf, section)` in a loop over a parser's sections) is the one
stored under the same name in this run, and else a value from outside;
`hasattr` with such a name is a question. A complex number (`1j`) is a
value from outside named by the number.

A run can carry an external value (assign it, pass it, store it, return
it) and can

- read an attribute, an item under a literal key or a plain slice
  (`resp.status`, `info["role"]`, `argv[1:]`): another external value named
  after its parent, the same one each time until the code assigns it;
- call it or one of its methods, `await` it, or enter it in `with`:
  another external value;
- delete an item (`del conns[key]`, `conns.pop(key)`, `seen.discard(x)`):
  the key is not in it afterwards, until it is written again or the value
  is given to other code; an item the run wrote is in it. What the object
  gives as a whole (`conns.items()`) depends on the keys taken out;
- write an item under such a key or slice (`profile["tags"] = [...]`,
  `a[1:3] = 0`): the item is kept on the value, as an assigned attribute
  is. Reading it back gives what was written for a plain dict, which
  `dict(v)`, `json.loads()` and `json.load()` give; for any other outside
  object it is UNKNOWN (a `pandas.DataFrame` or a `numpy` array converts
  what is written). What is computed from the value later (`d.get(k)`,
  `len(d)`, `frame.sum()`) carries what was written, and so does what an
  object other than a plain dict gives for a read afterwards (`a[:, 0]`,
  `a.T`: other items may share what was written), so two versions'
  results are the same only when they wrote the same; an item written
  into an outside dict that the versions wrote differently is a known
  difference of the result, and an outside object that was written into,
  also through a value it gave (`session.headers["X"] = v`), differs
  where they wrote differently.

An input the run made up for a parameter whose class the analyzed code
does not show (`adj: np.ndarray`) gives its items the same way, except
one that stands for a module-level object the run could not build.

Its text (`str(v)`, `repr(v)`, an f-string field, `"x" + str(v)`) is an
external value too, an *outside text* named after how it was made
(`<external str(<external requests.get('u')#1.status_code>, ' u')>`): the
same text when made of the same pieces, however the code joins them
(`"a " + str(x)`, `f"a {x}"`, `"a %s" % x`, `"a {}".format(x)`), a `str` for
`isinstance()`, and different from a text made another way, also from the
same one with more text around it. Being a
`str`, it is never `None` and never equal to a number, a bool or a
tuple, an attribute a `str` lacks raises `AttributeError`, and the `str`
methods that make text of it and their arguments (`.strip()`,
`.lower()`, `.replace(a, b)`, `.zfill(n)`) give an outside text again.
`dict(v)` of an external value is an external value named the same way,
and the constants of `fastapi.status` and `starlette.status`
(`HTTP_404_NOT_FOUND`) are the numbers their names start with. An operator
on it and plain values, tuples or sets of them, or other external values
(`Path(p) / "data"`, `n + 1`, `"%s" % v`, `{"a", "b"} & d.keys()`), and `int()`, `float()`, `len()`, `abs()`,
`round()` (also `round(v, 1)`), `ord()`, `type()` or `hash()` of it, give an external value named the same way
(`<external (<external len(<external requests.get('u')#1>)> + 1)>`);
so do `sep.join()` of such values and text (an outside text),
`os.path` functions, `os.fspath()` and `re.escape()` of them, a plain
slice of an outside text (another outside text), what functions of the
standard library that give a text give for them (`json.dumps`,
`time.strftime`, `platform.system`, `html.escape`), and the
`re` functions and pattern methods that match them (`re.match`,
`search`, `fullmatch`, `findall`, `finditer`, `split`, `sub`, `subn`
with a str replacement).
A dict, list or set filled from a loop over an outside value
(`dict(zip(columns, row))`, `{d.name: v for d, v in zip(cur.description,
row)}`) stands for all the items there are: each key the code reads is asked
about on its own (`"?'plan' in <the dict>": true`) and has a value of its
own (`row[*]['plan']`), whatever the name of the one item the loop saw.
A function or method the run computes that fails only because an argument
from outside has no known kind (`math.ceil(v)`, `"a".startswith(v)`,
`range(v)`) gives an external value named by the call. A mapping from
outside spread into a dict or a call (`{**conf}`, `d.update(conf)`,
`f(**conf)`) has no pair or one that stands for all of them; `f(**conf)`
passes every parameter without a default, and a question decides each of
the others; what no parameter takes goes on in the callee's `**kwargs`,
next to the keywords given by name. Unpacked into a display or a call (`[*v]`, `f(*v)`),
added to a list (`xs += v`, `xs.extend(v)`) or made one (`list(v)`), a
value from outside has no item or one, as in a loop; `zip(*v)` is an
external value. An item under a function or an object of the analyzed code
(`kernel[grid](x)`) is an external value too, and it depends on that key.
A loop over a sequence of the analyzed code (a class with
`__getitem__`, or whose `__iter__` counts up) that takes its items from
outside ends after no item or one too. Text
methods, slices and `%` that get a value from outside where a number or
a text goes give one. What needs the characters of a text is UNKNOWN.

`eval(text)` and `ast.literal_eval(text)` of a known text that is a
literal are computed, and of a text from outside they give a value from
outside; it is taken for granted that such code changes nothing in the
analyzed modules. A module with `exec` or names it computes may bind any
name; the builtin names (`len`, `print`) are taken to stay what they are
there. An exception the evaluator itself
would raise about the placeholder's type (`'...' object is not
iterable`) is not raised and never reaches an `except`: that use is
UNKNOWN.

A module name bound more than once at import time, each time to a
literal, a module constant bound once to a literal or a value from
outside, and at least once in an `if`, `try` or `with` or from outside
(`client = None` then `if URL: client = create_client(URL)`; `HAS_REDIS
= True` in a `try` that imports `redis` and `False` in its `except
ImportError`; `_FLAVOR = "2"` there and `_FLAVOR = _VERSION_1` in the
`except`), depends on the environment the
module is imported in. Read in a function, it is an external value named
after it (`<external m.HAS_REDIS>`), the same in both versions while the
top-level statements that bind it, and those that bind the names they
read (`URL`, the imports), are unchanged.

Any other module name a function reads that is bound by code the run does
not cover is an external value named after it too: one rebound by a
function's `global`, bound more than once at import time in other ways
(`LEVEL = 1` then `LEVEL = 2`, a loop), by a tuple target (`QAS, DOCS =
read_squad(path)`) or in the `if __name__ == "__main__":` block (`args =
parser.parse_args()`). Its digest covers the top-level statements that
bind it (a function that assigns it through `global` is one) and,
following the names they read, the top-level statements of the analyzed
modules those names lead to, up to 400; a name whose binding code reaches
more stays UNKNOWN. A name that only functions set (`global tracer`;
`tracer = _quiet`) is no error either, as one of them may have run.

A call of such a name (`tracer(event)`, `Backend(url)`) runs what the name
holds when that is known. When it depends on which function ran before,
the case asks which of the functions and classes assigned to the name it is
(`m.tracer is m._quiet`), for up to four of them. When the entry runs the
function that sets it, the new value is used. A module that took the name
at import (`from tools import tracer`) keeps the value of that time, also
after a function of `tools` sets it again; `tools.tracer` shows the new one.
A name the module binds nowhere, with an `import *`
of one module outside the analyzed code (`from colorama import *`, then
`Fore.RED`), is that module's name (`<external colorama.Fore>`), or its
constant for a standard-library module; read through the module
(`helper.Fore`) or a second `import *` it is the same name. A module that
puts another object in its place (`sys.modules[__name__] = ...`, or a call
that gets `__name__`) has the names it imports under `if TYPE_CHECKING:`,
when other modules import them from it. A name that only a branch of the
import binds which does not run under the answers given is a `NameError`,
and answers that lead the import to its own `raise` make no case. Each
condition with other arguments (`which("a")`, `which("b")`) is a question
of its own.

A decision about an external value is a *question*: its truth
(`if resp.ok`), `is None`, `==`, `<` or `in` against a literal,
`isinstance()`, and whether a loop over it has items. In a scenario a stub
named after the question answers it (`"?bool(requests.get()#1.ok)": true`;
the question names the value without its arguments); unanswered, the
branch is UNKNOWN and the reason names the question. A comparison (`==`,
`<`, ...) whose result the function goes on to use as an object
(`mask = scores > 0.5`, then `mask.any()` or `mask[0]`, also through `&`,
`|` and `~`) is no question but a further external value, `(scores > 0.5)`,
as arrays give one. Explore answers each
question both ways (a stub dimension with two values), for up to six
rounds, since an answer often leads to the next question. Each round takes
up to four questions and calls, those that held up the most cases first.
A round is kept when it settles more of its own cases than the one before,
or, while something not seen before holds them up (the answers led
further), a share of them at most 2 in 64 smaller: rounds sample other
cases, so one case more or less says little. The round that settled the
most cases stays aside and is used when no later round settles as many; a
case that names how the versions use outside code differently counts half.
A round held up by questions its own
answers raised (`"verified" in cols` answered true skips a call, so the
next `execute()` has another number) gets one more round with those
answered too. Otherwise it is left behind and the next
names get their turn in the following round. A later call at the same
place (`get()#2` after `get()#1`, up to the eighth) gets the answer given
for the earlier one, as if the outside call gave the same each time; a
loop that asks on each pass still ends. The search stops after two
rounds in a row are left behind, or after one once a quarter of the steps
are spent, and a function's rounds get twice its share of the time left
for Explore, so that one function leaves time for the others. The cases of
the earlier rounds, replaced or left behind, that showed a difference are
added to the result,
since the kept round's sample of combinations may not hold them (one that
shows the same difference on the same inputs as a kept case is not
repeated). A loop over an
external value runs with no item or with one. Two external values
compared with each other (`a < b`, `a == b`) are a question about the
pair; of `a < b`, `a == b` and `a > b` one is true, and `b > a` is the
same question as `a < b`. A comparison of an input
Explore made up for a class outside the analyzed code with a plain value
(`adj > 0`, `adj == [1, 2]` for `adj: np.ndarray`) is a question too;
`adj is None` is not, the input being an object. `x in (200, 204)` (a tuple,
list or set) asks `x == 200`, then `x == 204`, as Python compares, so it
asks the same questions as `x == 200` in the other version; so does
`"a" in columns` with a set or list that holds external values, one
question per such item. Lists, tuples and sets that hold external values
compare item by item as Python does: `==`, `<`, `sorted()`, `min()`,
`max()`, `list.remove(x)`, `x in xs` and the items of a set ask about each
pair the answer needs, always with the plain value on the right
(`v > 3` for `3 < v`), and answers about one pair fit together. A dict of
the analyzed code looked up with an
external value (`{"premarket": "A", "intraday": "B"}[snap.phase]`,
`.get(v)`, `.pop(v)`, `.setdefault(v)`, `v in d`) asks `v == key` for
each key in order, as the dict compares keys once their hashes match (a
value equal to a text or a number hashes as it does); when no key is
equal, `d[v]` raises `KeyError`. Storing under such a key (`d[v] = x`,
`d[v] += 1`, a dict display or comprehension), or a plain key into a dict
that holds one, finds the slot by the same questions. So does a key that
holds such values: a tuple, a dataclass or a named tuple with the
generated `==`, compared field by field. `min`, `max` and `sorted` with a
key function that gives them ask about up to 8 items. An item of an
external value under a key from outside (`data[name]`) is an external
value named by the key, until the code writes an item into that value.
Where `"k" in v` was answered no, `v["k"]` raises `KeyError` and
`v.get("k", d)` gives `d`, unless the item was written or code from outside
may have put it there since.
`hasattr(v, "x")` asks `?hasattr(v, 'x')`; so does `hasattr()` of an
object whose class has a base from outside, for a name the analyzed
classes do not define; `issubclass()` with a class from outside, `callable(v)` and
`inspect.isfunction(v)` and the like are questions too; `getattr(v, "x")` and
`getattr(v, "x", default)` read the attribute as `v.x` does, which takes
it to be there. An attribute named by a value from outside, of an external
value or a standard-library module (`getattr(logging, level, 10)`), is an
external value. `min(v, 8)`
and `max(0, v)` ask the question `<` or `>` would (`?8 < v`, `?v > 0`).
A question names the plain value it compares with: a text longer than 40
characters by its start and a hash of all of it, a small list, set or
dict written out, and, for `is` and `is not`, an object of the analyzed
code by its class (`?ctx.original is <fastapi.routing.APIRoute object>`:
a framework may hand back in its scope an object it was given). An item
of an external value under such a key, a float or a tuple of plain
values, and numpy-style indexes (`a[:, 0]`, `a[..., None, 1:3]`) are
external values named by the index.

Questions that differ only in a plain value make a family: `'K' in cfg`
for each key a loop checks belongs to `?* in cfg`, and `x == 'a'`,
`x == 'b'` to `?x == *`. Once two questions of a family come up, the
family is a question too, and its answer settles every question of it
that has no answer of its own: for `* in v`, true means every key is
there and false none is; for `x == *`, true means equal to the first
value compared, false equal to none, and a plain value means `x` is that
value, so each question compares with it. Explore answers a `x == *`
family with true, false and up to two texts that the code it runs
compares with in one version only, so a value a change adds to a
dispatch (`section in (..., "indexers")`) is tried.

Explore answers each question on its own, so two questions about one
value can get answers that do not fit together (`x == ""` and `bool(x)`
both true). Plain questions (`x == <literal>`, `x is None`, `bool(x)`,
`x < <number or text>` and the other three orders)
say what the value is: within a run, once `x == 200` is answered yes,
`x == 204` is no, `x > 100` is yes and `bool(x)` is yes whatever the
stubs say, and an
answer that cannot fit the earlier ones (`bool(x)` no, then `x == "dev"`;
`x > 9` yes, then `x > 5`)
follows from them. Where the answers both versions used fit one value,
the versions may ask different plain questions about it (the order of
the checks changed, `x == 200` became `x in (200, 204)`, `x >= 400`
became `x > 400`): both runs hold
for that value, so a moved bound is a changed output for the values
between the bounds and for no other. A value that was put in order with
numbers is taken to be a number, one put in order with texts a text;
`len(x)` is a whole number from 0 up. A false value that is not a false
literal it was compared
with (`not x`, but `x != ""`) would need another type (`0`, `None`) that
the outside code may never return, so such answers do not count as
fitting, and neither do those that only a fraction between two whole
numbers fits (`x > 399`, not `x >= 400`). Answers no value fits in both
versions (`x == "dev"`
true in one, `x == "prod"` true in the other) are no input, and Explore
drops such a combination. A case lists the answers the runs used, not the
stubs' (with `x == 'auto'` true, `x == 'multinomial'` is listed false),
leaves out questions no run asked, and a combination that is then the
same as a case already run is counted once. Otherwise, when the two versions ask different
questions about the same value, or about a value read from it (`v` and
`v.strip().lower()`), the case is UNKNOWN: a difference there may come
from such a pair. So is a
case where each version relies on an answer the other never asks for: one
outside dependency took the place of another (`pattern.search(key)`
before, `other.finditer(key)` after), and how their answers relate is not
known. Other attributes of the same object (`r.ok` and `r.status_code`)
count as separate values, and a question only one version asks (a check
it adds or drops) still counts, so such a change shows. A question names
outside calls without their arguments (`headers.get()#1`, numbered in the
order of the calls), so one question can stand for different calls in
the two versions (`get("pid")` before; `get("url")` after, which now comes
first): its one answer would then be about two values, and such a case
is UNKNOWN too. Answers given in a scenario are deliberate assumptions and
are not compared this way.

For a function of the analyzed code that Explore stubs (it cannot be
simulated, and the change left it alone), the values are the literals it
returns, then values for its return annotation. Without an annotation,
the kinds its `return` statements give decide: `int(...)`, `len(...)`
and integer literals give integers, comparisons and `isinstance()`
booleans, f-strings and `str(...)` strings, displays and `list(...)`
containers, a missing `return` `None`. Where one `return` is not that
plain (a name, an outside call, `a or b`) or the function is a generator,
any value may come back and the choice stays as before. How the code uses
the result shapes the values: a result unpacked into names (`a, b =
load_pair(name)`, also through a name it is assigned to) gets tuples of
that size, with items of the kinds the function's own `return left,
len(name)` gives and, where it says nothing, objects that stand for
values from outside (`<load_pair()[0]>`: attributes, calls and operators
on them give outside values, so no made-up number raises an error the code
never raises); a function that returns tuples gets tuples of that size,
not `()`. With nothing else to go on, a result the code measures or loops
over gets lists (`[]`, `[<f()[0]>]`) and one it reads attributes of an
object that stands for an outside value.

Explore makes up no value for a call of code outside the repository
(`requests.get(url).json()`): what it gives is a value from outside, which
stands for any value, and the code's questions about it are answered both
ways. A made-up number there gave mostly the same error in both versions.
Only some standard-library calls are stubbed. Such a call
gets values of the type it returns,
as typeshed gives it (`Path.read_text` text, `Path.is_file` a bool,
`shutil.which` text or `None`, `glob.glob` a list of text, `tempfile.mkstemp`
an `(int, str)` pair; about 100 functions of `pathlib`, `shutil`,
`subprocess`, `socket`, `platform`, `random`, `secrets`, `base64`,
`urllib.parse`, `shlex`, `glob`, `fnmatch`, `tempfile`, `mimetypes` and a
few more). An exception class from outside the analyzed code
(`fastapi.HTTPException`) is not stubbed: `raise` names it by its class.

A parameter without an annotation passed to `Path()` or `open()` gets
text, and one the code checks with `isinstance()` gets values of each type
checked (`isinstance(x, str)` and `isinstance(x, (list, tuple))` give text
and lists), so every branch runs.

A stub value Explore makes up may still be of the wrong kind for the call (a
number where the code goes on to call a method of the result). A run that
then raises `AttributeError` for a method a number or `None` does not
have makes its case UNKNOWN: the error comes from the made-up value, not
from the code. That holds only when a stub the case used has, or holds,
a value of the type the error names: `'int' object has no attribute
'begin'` with only the clock stubbed with a float comes from an input,
and is what the code does for it. Before giving up on such a case, Explore
runs it again without the stubs that hold that type (see above).

What this assumes, and each run's diagnostics say so when it applies:

- a call outside the analyzed code does not raise;
- a third-party call does not change the objects passed to it (a
  standard-library call without a model that receives a list, dict, set
  or object stays UNKNOWN: such calls often do);
- the same call with the same arguments, made the same number of times,
  stands for the same value in both versions. A few functions that only
  read what they are given (`ast.walk`, `json.loads`) give the same value
  every time they are called with the same, as long as nothing else was
  done with it. A call with other arguments,
  or with an argument the run does not know, is another value. An argument
  that is a function, a bound method or an object of the analyzed code
  (`pool.submit(job, n)`, `session.add(User(n))`) is the same only when
  its code is unchanged in the way results holding functions are compared
  (same source, unchanged callees, equal captured values and fields);
  otherwise the results are not comparable. For a bound method
  (`run_in_executor(None, self._set, key)`) that means its own code and
  what its object holds, not the object's other methods; a call on an
  attribute of the object that holds an outside value
  (`self._cache.set(...)`) goes outside, whatever the call graph guessed
  for it. A coroutine object of the analyzed code not yet awaited is the
  same when its function is unchanged and its arguments are;
- a method called on an object whose class the run does not know (an
  external value, or an input Explore built for an untyped parameter) is
  outside the analyzed code. Where the call graph resolves such a call
  into one class of the analyzed code, that method runs on the value.
  Where it finds the method in several classes, the run asks which of
  them the object is an instance of (`?isinstance(shape, app.Circle)`),
  the most derived first; when it is of none of them, or there are more
  than five, the call goes outside. These answers hold for both versions:
  where the call graph of one version resolves the call into one class
  only, and an answer says that the object is of another one, the method
  of that class runs there too. An object that is not a `Shape` is no
  `Circle` either, whatever is answered for `Circle`. An external value
  read from an attribute that a class of the analyzed code declares as one
  class of the analyzed code (`origin: Station | None` on the class of an
  input `req: Request`) is taken to be of that class:
  `req.origin.id_for(n)` runs `Station.id_for` with the external value as
  `self`.

A class can derive from `dict`, `list`, `set`, `collections.OrderedDict` or
`collections.defaultdict`. Its objects keep the items in a plain container
of their own, and the methods the class does not define are written in
Python (`src/languages/python/library/_builtins.py`) as CPython's behave:
they read the storage and do not call the methods a subclass overrides
(`d.get(k)` does not call `d.__getitem__`), `d[k]` calls `__missing__`,
operators and copies give the types CPython gives, and `json`, `sorted`,
`dict(d)`, `{**d}` and `f(**d)` read them the way CPython does.
`self.__dict__ = self` makes the items the attributes. Not computed: copies
of a class with its own `append` or `__setitem__`, and classes derived from
`str`, `int`, `tuple` and the other builtin types.

Dict views (`d.keys()`) show later changes of the dict, and iterators read
their container as they go: a list that grows during its loop gives the new
items, a dict that gets a key raises `RuntimeError: dictionary changed size
during iteration`. Compared with keys from outside (`data.keys() -
response.keys()`), a view of keys is the set it stands for.

The type parameters of a function or a class (`def first[T](items: list[T])`,
`class Box[T]`) are names of its body that stand for a type from outside.

A class of the analyzed code can have a base class outside it
(`class Panel(flask_admin.BaseView)`), also one a call outside gives
(`declarative_base()`). A class decorator from outside
(`@as_declarative()`, `@register_pytree_node_class`,
`@flax.struct.dataclass`, `@strawberry.type`) counts as such a
base: it may add to the class what a base does, a constructor too. Its objects are built and their
own methods and attributes are simulated as usual. The base's
constructor (`super().__init__(name)`, or the whole construction when the
analyzed classes define no `__init__`) is a call outside: it does not
stop the run, and its arguments are kept on the object, so
`Panel("a")` and `Panel("b")` are different objects. An attribute or
method that the analyzed classes do not define is inherited from the
base: it is an external value (`<external m.Panel object.endpoint>`), the
same one on every read, and it is the same in both versions only when
the object's class is unchanged and its data is equal (the base may call
back into methods the class overrides). A loop over such an object goes
through the `__iter__` it inherits, so its items are values from outside.
So are `panel["title"]`, `"title" in panel`, `len(panel)` and items set and
deleted, when the analyzed classes have no method for them. A call of an
inherited method (`self.run_server(port=8000)`, `super().run(...)`, a name
that holds the method) is a call outside, and so are the constructor's
arguments: with other arguments in one version the case is
`outside_changed`. Another operation the analyzed classes do not define
(`panel + 1`) may come from the base too: it is UNKNOWN, not a `TypeError`.
An
attribute read on the class itself (`Model._meta`) is an external value
that depends on the class. For the same reason `getattr()` with a default
of a name the analyzed classes do not define,
`callable()`, `==` with another object, hashing (a dict key, a set item)
and `isinstance()` against another class outside the analyzed code are
UNKNOWN. `isinstance(panel, list)` and the other builtin classes ask about
the base (`?issubclass(widgets.Panel, list)`), and the truth of
such an object (`if panel:`) is a question unless the analyzed classes
define `__bool__` or `__len__`. Assigning an attribute of such an object
is assumed to store the value: a `__setattr__` or a descriptor of the
base is not modeled.

A class attribute can hold a value from outside the analyzed code
(`ident = Column(int)`), and that value may be a descriptor: what an
object reads there depends on the object. So `row.ident` is an external
value of its own (`<external m.Row object.ident>`) that carries the
object, like an inherited attribute. Read on the class (`Row.ident`), it
is the outside value itself. Assigning it (`row.ident = 5`) is assumed
to store the value, and the run says so in its notes.

An object outside the analyzed code has state the run cannot see: what
`q.get()` gives depends on the `q.put(...)` calls before it. So a result
that holds an external value is the same in both versions only when both
runs made the same outside calls with the same arguments in the same
order. Reading an attribute or an item of an outside value does not count
(it is assumed not to change what later calls give), nor does a call of a
standard-library function that only computes (`pathlib.Path(p)`,
`hashlib.sha256(b)`, `base64`, `binascii`, `json.dumps`/`loads`,
`re.compile`, `urllib.parse`, `uuid.UUID`, `shlex.quote`,
`html.escape`): what such a read or call gives is compared where it is
used. A known result (`return n + 1` after `q.put(x)`) is compared as
usual.

When the results are the same but the versions used outside code
differently, the case is `outside_changed` too: another call
(`requests.post(url, json=...)` with other arguments, a new
`subprocess.run(...)`, other text given to `file.write()`), a call fewer
or more, or the same calls in another order. This also holds for calls
whose result nothing uses, and for calls a stub answers: both versions
get the same made-up value whatever they pass, and the arguments are
compared. Not compared are calls that only log (`logging`, `loguru`,
`structlog`, `logbook`), reads of the clock, the environment and the
command line, and arguments whose value is not known: then only the
function called counts. `difference` names the first such call
(`uses requests.post('u', timeout=2) only after the change`).

Two values made of the same outside value and different constants differ
whatever the outside code gives: `x + 1` and `x + 2`, `x * 1.1` and `x *
1.2` (but for a zero), `f"{x} s"` and `f"{x} sec"`. The case is a changed
output, of medium confidence. This also holds inside lists, tuples, sets
and dicts, for their keys too. It does not hold for the attributes of an
object that may not have been made (a pydantic model given a value out of
the bounds of its field).

When one version gives a value from outside and the other a plain one
(`return resp.text` and `return None`), whether they are the same is a
question about the outside value (`?requests.get()#1.text is None`), and
Explore answers it both ways. The same is asked inside objects and
containers, and about what a function leaves in its arguments, `self` and
module names.

When the versions return two outside values made in different ways that
name no other call or argument (`mod.a` and `mod.b`, a file and
`f.read()`), the case is `outside_changed`. `x` against `x + 1` or `[x]`
is a changed output whatever `x` is. Returned modules are the same when they are
the same module. Two generators that end with an error are the same when
the types of the errors are, as for a function.

When the names of the two values say in another way that the versions
made them differently (another call, other arguments, `client.get(url)` and
`client.get(url, timeout=5)`), the case is `outside_changed`: how the
versions use code outside the repository changed, and what that does to
the result only that code can tell. `difference` shows where the two
part. Such a case is not UNKNOWN, and not a finding: `--strict` does not
count it. It is UNKNOWN as before when a name says that an argument is not
known.

A function, a method or a class of the repository given to code outside it
(`Thread(target=self.run)`, `app.add_handler(on_text)`) may be called
there. When its code changed, or the code of what it calls, the case is
`outside_changed` also when nothing else differs and when a stub answers
the call: `gives threading.Thread(...) code that changed: m.Job.run`. An
object given that way does not count, as any change of its class would.
Only code that surely changed counts: a name that may hold something else
does not. The same rule names the values two results hold: attributes set
to a changed function on an object from outside are `sets ... to code that
changed`.

A loop over an outside value runs for no items or for one, `rows[*]`,
which stands for every item. A list made of them (`list(rows)`,
`[r.name for r in rows]`) has that one item too, so another order, another
end or another key would not show in the results. What orders such an item
or picks it by its place is therefore kept and compared: `sorted()` and
`.sort()` with their `key` and `reverse`, `min()` and `max()`,
`reversed()`, and an index (`rows[0]` and `rows[-1]`). A difference is
`outside_changed` (`orders items by ...`).

What decorators from outside made of a function (`@shared_task`,
`@tasks.loop(...)`, `@click.command()`) is an outside value named as the
function, for what is read from it: `send.delay(n)` and `poll.start()` are
calls outside. A call of the function itself runs it as written (see
"Calls and classes").

When one version ends with an error and the other does not, or with
another one, the case is a changed error also after different outside
calls, as long as the error is of the analyzed code: a `raise` it runs
itself, or an error of what it computed (a missing key, a wrong call, an
index or a name that is not there). An error that comes from an outside
value of unknown kind is not one: then the case is UNKNOWN or
`outside_changed`.

Two versions that raise the same type of exception are the same error only
as far as the exception and what happened before it are. When a `raise` of
the analyzed code makes it in both, its numbers, booleans and enum members
are compared (`HTTPException(404)` against `403`, `sys.exit(2)` against
`1`, attributes the class of the exception sets): another one is a changed
error. For a class outside the analyzed code these are the arguments it is
made with, by position and by name (`ProgrammingError(msg="x", errno=1)`).
Its text is not compared, since a reworded message is no change of
behavior. Classes outside the analyzed code are told by their full names:
`errors.Failed` and `Failed` imported from the same place are one class,
as are `requests.Timeout` and `requests.exceptions.Timeout`, while
`Timeout` of `requests` and of `httpx` are two. Another state left in an argument before the `raise` is a
changed output, another call outside before it is `outside_changed`. For
an error the code does not raise itself (`KeyError` of a missing key) only
the type counts.

An outside value compared with an object by its fields (`node in
store.nodes()` with a dataclass `Node`) is asked about with the fields
written out (`?m.Node(name='42', args=()) in store.nodes()#1`), so another
value of a field is another question.

Two results that hold external values are the same when their known parts
are equal and their external parts came from the same calls with the same
arguments; they differ when a known part differs; when only the external
parts differ they are not comparable (`outside_changed` or UNKNOWN, see
above), since the two values cannot be told apart or alike.

An outside value compared with an object that a class or a module holds
(`mode is Mode.FAST`, `x == _MISSING` when the class of `_MISSING` has no
`__eq__`) asks whether it is that object. Once it is one of them, it is
none of the others.

An external value computed from code or
objects of the analyzed code, or from what the code wrote into an outside
object, is the same only when those are (as above), as they were at the
time of the call: an object changed after `json.dumps(obj, default=str)`
is not what the text was made of. The reason of such a
case says so, apart from the reason for results that hold functions, and
names what stands in the way: the function or class that changed
(`Model.total changed`), a name read that may differ, a value the
versions wrote differently. Objects, lists and dicts that contain
themselves are compared once per pair, and coroutines and generators are
the same when what is left of them is. A returned function of the
analyzed code is compared with what the variables of its enclosing
function hold when the run ends.

What a value was computed from can be code that surely changed: a function
or class given to the outside call, a module-level constant that code
reads, a statement of the import that gives an outside value its value.
Then the case is `outside_changed`, and `difference` names that code
(`uses conf.SETTINGS.url: code that gives conf.SETTINGS its value at import
changed (conf.load)`). It is UNKNOWN when no such code is found.

The same holds for a result that is or holds a function, a coroutine not
yet awaited or a module of the repository: `returns code that changed:
m.step` when its code or the code it calls changed, and `returns code that
uses other values: the variable label, which m.f.inner reads, differs`
when it captured or was given another known value. A constant that moved
to another module and kept its value is the same one, for the code that
reads it and for what the import computes from it; a name that now comes
from another module and stands for something else is a change. Names of
parameters, comprehensions and lambdas are not taken for names of the
module or of the enclosing function. A name that the `__getattr__` of a
module gives is the same when that function is.

An object of a class of the analyzed code that is the result, or data in
it, is compared by its attributes, and a class by its name: a method that
changed is explored itself. The code of its class counts when other code
gets the object: an argument of an outside call without a stub, a value
that a returned function or an outside object keeps.

Every Explore case whose outcome relies on this carries `external: true`
(a call outside the code was made, a question was answered, or the result
holds an external value), and `counts.external` counts such cases among
the known ones. They are known only under the assumptions above: count
them with the known or with the unknown cases as your use requires.

The questions still open after the last round are answered once more, by
the run itself: a last round runs the cases they held up to the end, and
the others stay as they are. It has a quarter of the function's steps for
itself. Each case makes up the answers no stub gave, both versions the
same ones
(mostly the answer that leads further: a value is there, has items, is
none of the literals it is compared with), up to 200 per run. The answers are listed among
the case's stubs. The round counts when it leaves no larger a share of
the cases UNKNOWN.

### Exceptions of outside calls

A call outside the analyzed code gives a value; what it raises is not
known, so the `except` clauses around it are not reached on their own. A
stub makes it raise: `"?requests.get()#1 raises requests.Timeout": true`,
with the call named as in the questions above and the exception by its
full name (`FileNotFoundError` for a builtin one). The same goes for an
item or an attribute of an outside value (`"?os.environ['X'] raises
KeyError"`). What the exception holds comes from outside: `str(e)`,
`e.args`, `e.errno` are values from outside, and so is an exception of a
third-party class as a whole.

Explore gives such stubs itself when no case comes to a changed line in an
`except` clause. It takes its cases that ran the `try`, lets one of the
calls in it raise what the changed clause catches (one call for each
exception first, at most 4 in all; those known to raise it, such as
`reply.json()` for `ValueError` or `open()` for `OSError`, before others),
and adds up to 2 cases for each line this brings it to. Both versions get
the same exception, so an exception only one of them catches shows as a
changed error.

A function of the analyzed code called in the `try` can be made to raise
too: `"?shop.load() raises shop.Missing": true` (for a method
`"?shop.Store.load() raises ..."`) makes every call of it raise before it
does anything. Explore uses this where no case comes to the clause because
the function raises only behind conditions no input meets, or stops at code
that cannot be run. It asks only for exceptions the function, or what it
calls, has a `raise` for; one that calls too much to tell comes after those.

The body of a `with` belongs to its caller, so a context manager run on its
own gets an empty one. `"?with app.db.session() raises ValueError": true`
makes that body raise instead: Explore gives it for a changed `except`
around the `yield`, and for exceptions of the analyzed code too.

## Confidence of a finding

Explore makes up what the code does not give it: inputs, results of calls
outside the analyzed code and answers to questions about them. A case whose
output or error changed is real only as far as those made-up values could
occur. Every such case that is not unknown carries `confidence` (`high`,
`medium` or `low`) and `confidence_reason`, the first rule that applies:

| Confidence | Rule |
|---|---|
| low | Either version raises an error of a value of the wrong kind (`'int' object has no attribute 'x'`, `string indices must be integers`), which a made-up input or stub value can cause. |
| medium | A call, or the body of a `with`, is made to raise an exception in this case (above, "Exceptions of outside calls"); whether it can is not known. |
| high, medium | A `raise` of each version makes the same type of exception with another number, boolean or enum member in it (a status, an exit code): high, or medium when the case relies on code outside the repository. |
| low | Only the error changed (not the output), and the case relies on code outside the repository (`external`). |
| high | The function takes no input, so nothing is made up. |
| high | The returned value changed and the case does not rely on code outside the repository: no question about an outside value decided it and the result holds none. Results of calls outside the repository may be made up (a stub), but the code asks nothing about them. |
| medium | The change relies on made-up values for code outside the repository. |
| medium | The error changed for made-up inputs, which real callers may not pass. |

A case that is not low by these rules becomes low when one version makes a
call outside the repository more often than the other (`print(find())`
before `return find()`), and the case answers a question about the results
of the two calls differently. Only when other cases answer both alike: a
loop that asks until the answer changes comes to its second call with no
such case.

The rules come from 120 findings of the full rerun after 0.7.0, picked at
random and checked by hand against the source (PILOT.md, "Precision of
findings"): of those rated high, 33 of 33 were real; medium 45 of 56 (80%);
low 12 of 31 (39%). A changed case whose returned values print the same
also has `difference`, which says where they differ: in what the function
left in an argument (`self` after `__init__` or a method), only in the
order of a dict's keys, or in what the values hold.

The CLI line `Explore:` counts the changed cases by confidence and lists
up to five functions with a finding above low; `summary.md` and the
verification prompt list functions by their best confidence, and the HTML
report shows it per case, highest first.

## Likely errors in the new version

Most exceptions a case ends with depend on its made-up input. A few do not:
Python raises them each time the line runs. `likely_errors` names those of
the new version, once each, with the line, the number of cases and the
functions they ran. The reports show them first.

An exception is listed when the old version was run on the same input and did
not end with such an error itself (or the function is new), Python raised it
(no `raise` of the code), nothing caught it, and the line shows the cause:

- `TypeError` of a call that does not fit: the function or the constructor
  called by that name does not take the arguments written there. A call with
  `*args` or `**kwargs`, or of a function with a decorator that is not known
  to keep it as it is, is left out.
- `NameError`: the name is read in that statement and neither the function,
  the module nor the builtins have it.
- `AttributeError`: no class of the family (the class, its bases, those
  derived from it) has the attribute, and no code sets it, by `x.name = `, by
  `setattr` with that name or with a computed one on an object that may be of
  this class. Families with a base outside the repository, `__getattr__` or
  a metaclass are left out. So is an object that was only made up for a
  parameter without an annotation that names the class.
- An attribute that a module of the repository does not have, and a name
  that cannot be imported from it. A module that hands itself to code from
  outside (`native.fill("app", __name__)`) may get any name from there.

Test modules are left out. An empty list does not say that there are none:
the line must have run in a case.

## Changed lines the cases ran

"The same" in every case says nothing about a change no case came to. Each
explored function with changed statements therefore has `changed_lines`:
how many statements differ (`statements`, in both versions together), how
many of them at least one case ran (`ran`), and the lines of the others
(`not_run`, at most 20 places).

- The two bodies are compared statement by statement as a call executes
  them: docstrings, comments, formatting and annotations of local variables
  do not count. A compound statement counts by its first line and by the
  statements in its blocks; an `elif`, `except` or `case` clause by its own
  line, which runs when it is looked at. Code put into a new block, or
  taken out of one, is matched with where it was.
- A function that did not change itself but calls changed ones counts
  their changed statements. The field is absent when the change is not in a
  statement of a function (a constant, a default, a decorator).
- Of a new function every statement counts.
- Only cases with a known outcome count: one that stopped as UNKNOWN does
  not show what the change does, even if it came to it.
- When no case ran any of them and none of the cases differ, the function
  has a note: `no case ran a changed line (line 5 of the new version), so
  the cases do not show what the change does`. The CLI counts such
  functions; `summary.md`, the verification prompt and the HTML report
  show the note, and the lines when only some of them ran.

When no case with a known outcome comes to one of the changed statements,
Explore runs the function once more on inputs that stand for any value.
Made-up inputs mostly stop short of the change because of their shape: a
dict without a key the code reads, a number where it reads an attribute. A
value from outside the analyzed code has whatever is read from it, and
where the code depends on what it is, the question is answered both ways,
as for the result of an outside call. Parameters that are bools, enums or
objects of the analyzed code keep their values. Of the cases that came to a
statement no other case ran, at most 24 are added (6 for each statement,
those that show a difference first), and the function has a note: `no
made-up input came to a changed line; 6 case(s) with inputs that stand for
any value did`. The confidence of their findings is at most medium, as they
rest on values the run does not have. A function that did not change itself
gets this round only when its cases ran none of the changed statements of
what it calls, which is explored on its own. The round also runs when every
case that came to a changed statement failed there alike, for a value of the
wrong kind (`TypeError`, `AttributeError`, `KeyError`, `IndexError`,
`ValueError`): such cases do not show what the statement does.

What is still not reached then is looked for in these ways, each with a note
that says what was given and how many cases it added:

- **The way to the line.** A line behind a dozen conditions on values from
  outside (`if not reply.ok: raise`, `if kind == "port":`, `if row is None:
  return`) needs one combination of answers out of thousands. Explore follows
  how far a run comes on its way to the line: the statements before it and
  around it. What the run asked since the last of them turned it away, so the
  next run gives another answer there, and goes on from the run that came
  furthest. For a function behind decorators of the analyzed code
  (`@needs_login`), the way starts in what they put around it. When no answer
  helps, it tries other values of the inputs, then
  what other code sets (see below), then values that stand for any in place
  of objects of the analyzed code. At most 60 runs look for one case, and the
  search has a budget of work of its own. Cases in which both versions fail
  alike at the line are added only when there are no others.
- **Objects of derived classes.** A method that calls a hook its class
  leaves empty (`def parse(self): raise NotImplementedError`) runs on an
  object of a class derived from it that has one.
- **What other code sets.** A constructor leaves `self._session = None`, a
  module `_pool = None` or `HANDLERS = {}`, and other code fills them later.
  Explore gives such attributes and names a value that stands for any. The
  case has it among its stubs under the name of the place, and a scenario
  can do the same: `"app.db.Pool._session (set before)"`,
  `"app.db.HANDLERS (set before)"`. The same goes for objects that a
  constructor makes, takes from a module or is given (`self.session =
  Session()`, whose `cookie` other code sets), for those a function is given,
  and for an attribute that is `None` in the
  constructor and set nowhere else in the class. Constants, names no code sets
  again and containers nothing fills keep what they have.
- **A second item.** A loop over a value from outside runs once, for an item
  that stands for any. Where a later item meets what an earlier one left
  (`if previous: ...`), `"?db.rows()#1 has a second item": true` gives the
  loop two; the second one is named `db.rows()#1[*2]`.

### Code that moved into a new function

A change often moves lines into a function of their own and changes some of
them on the way. The function that had them then only has the new call as its
changed line, which every case runs. So the lines of functions the change
added and this one calls, on its own or through others of them, count as
changed lines of it too, except those the old version has word for word; the
same the other way round for functions the change took away. The way to such a
line goes over the calls that lead there. The counts of changed statements in
the report are still those of each function.

### Functions whose every case fails alike

Often no made-up input gets through a function at all: the constructor of the
class it takes checks its arguments, a list it reads is filled by another
method, a tensor library gets a number. When no case comes to an end and at
least half of them end with the same exception in both versions, Explore runs
the function on inputs that stand for any value instead, with objects of the
analyzed code as they are, then also with what other code sets, and then with
values that stand for any in place of these objects. The first of these rounds
in which a case comes to an end takes the place of the made-up inputs; cases
among those that showed a difference stay. A note says so: `all 64 case(s)
with made-up inputs ended with the same exception in both versions; run here
on inputs that stand for any value`. Functions that only raise
`NotImplementedError`, or have no body, are left as they are.

Three more things bring cases to code they did not come to, in every round:

- **`*args` read by position.** For `args[0]`, `first, second = args` and
  `len(args) > 2` the parameter gets as many values as the code reads there
  (the three largest numbers of them, when there are several), and none. They
  are of the type the annotation names (`*names: str`), or stand for any
  value.
- **`None`.** A parameter, a constructor's argument or a field gets `None`
  among its values when the code compares it with `None` (`if limit is
  None`, `self.pool is not None`, `x in (None, "")`, `case None`), whatever
  its annotation says.
- **What a decorator gives.** A decorator of the repository may hand on an
  argument that callers leave out (`return func(connect(), *args, **kwargs)`
  under `@with_db`). When both versions fail because an input comes twice
  (`got multiple values for argument 'db'`), Explore runs the function again
  without that input.

### Loops that only something outside stops

`while True:` around `time.sleep(5)` and `while self.running:` go on until
the program is interrupted or another thread sets the attribute. A run would
go round until its steps are used up, and the case would be UNKNOWN. Explore
interrupts such a loop in its third pass, as Ctrl+C or a cancelled task does:
the next call of outside code raises `KeyboardInterrupt`, in an `async def`
`asyncio.CancelledError`. `except` and `finally` clauses run as they would.
What the versions did until then is compared: their calls of outside code and
what they left in their arguments. A `while` loop with a `break` or `return`
of its own is interrupted only when it goes on for 60 passes. Loops that set
what they test, and those in generators, are not interrupted.

The case has `"?while in app.monitor is interrupted": true` among its stubs,
and a scenario can say the same. Its result reads `KeyboardInterrupt` in both
versions; when only one of them has it, the other one ends by itself.

Exploration in the browser does not compute `changed_lines` and does not
make the extra rounds for changed lines.

## When state becomes unknown

A value that depends on an unknown value is unknown. A container changed
with an unknown value (`out.append(x)` with `x` unknown), a statement call
with an unknown result, and a function that stops early after receiving a
mutable object leave state that may be stale, and it is never read as a
known value.

Where that state can be told apart, it is marked as unknown instead of
stopping the run: the objects a callee that stopped may have changed (the
arguments the analysis below names, and all they hold), and the receiver
of `out.append(x)` when it is a local or an attribute an object holds
itself. Such marks stay where no value from outside stands for the state
(below). The caller goes on; reading such an object through any name,
returning it or passing it to a stub makes the case UNKNOWN with the
callee's reason (`m.fill stopped before finishing (...) after receiving a
mutable object, so that object's state is unknown`), and a caller that
does not read it (`fill(d); return n + 1`) gets its value. A callee that
may also change module state still stops the run there.

When the callee is a changed one, or calls one, its result in the two
versions may differ. A caller that does not use the result, or gives it to
outside code only (`log.info("total %s", total(order))`), is then not
called the same: the case stays UNKNOWN with the callee's reason, unless
another part of the result surely differs.

A callee that stops early is checked first: an analysis of its code (and
of the code it calls) says what it may still change of the objects it can
reach: which attributes of an argument, the objects those attributes hold,
module constants, and containers and objects a class holds. Only that
becomes unknown, and the caller goes on; when it can change nothing, only
the call's result is unknown. The analysis follows an object through
names, attributes, containers, loops, `with`, `match`, results of calls
and methods that return `self` or a part of it, uses the classes of the
arguments the run gave (an overridden method, a builtin container), and
takes whatever it cannot follow as a change. Only the code from the point
where the callee stopped on is checked: changes made before the stop
already happened in the simulated run. A stop inside a loop, `try` or
`with` checks the whole statement, since its body may run again. A later
assignment makes an attribute known again.

A callee that is the same in both versions (its code, the code it calls
and the names they read, as for functions that run the same code above)
and that stops gives the same result in both for the same arguments. Its
result is then a value from outside named after the call
(`<external m.render(3)#1>`), and what it may still change becomes such
values too (`(m.Box.n after m.Box.fill(...)#1)`), so the caller goes on,
as it does after a call of outside code, and the cases ask the same kinds
of questions about these values. Two of them are the same when the
function, its arguments and what the function reads are; a call with
another argument is `outside_changed`. This holds only when both versions
run and only where a stub for the function could not do better: a callee
that stopped at a question that a stub can answer stops the case, and the
next round answers it.

A value from outside that `isinstance` or a class pattern found to be an
object of a class of the analyzed code (`if isinstance(x, Box): return
x.size`) uses the members of that class that the change reaches: the
property or method runs with the value as `self`. Members that are the
same in both versions stay values from outside.

The reason of an UNKNOWN result names where the run stopped and, when
that came from an earlier unknown value (a callee that stopped, a
module-level value that could not be computed), the first one:
`m.helper stopped before finishing (...) (first unknown value: name
'client' is not a local of m.helper or a module constant)`.

A run that computed an unknown value its result does not depend on (an
assignment to a variable read nowhere after) still ends with a value or
an exception; the run's diagnostics then say that an exception Python
might raise at that point is not modeled.

Names follow Python's scoping: reading a local before it is assigned
raises `UnboundLocalError` (also the name of an `except ... as e` after
its handler), and a name that neither the function, its module nor the
builtins define raises `NameError`, in modules that bind no names
dynamically (`import *`, `globals()`, `exec`).

What a run leaves behind (its arguments, attributes, module-level names) is
compared part by part. A part whose value is not known makes the case
UNKNOWN (`the function leaves 'self.cache' with a value that is not known
(...)`), unless another part surely differs. A value from outside that a
stopped function only gives to outside code is taken not to change by that,
as is a parameter annotated `str`, `int`, `float`, `bool` or `bytes`.

## Limits

A run is bounded in time and memory whatever the code does. Going over a
limit ends the run as `UNKNOWN` with the limit as its reason; it never
changes a result that fits.

- Steps: 100,000 per run by default (`max_steps` in a scenario, at most
  1,000,000).
- Sizes: a str or bytes value holds at most 10,000 bytes, a container
  10,000 items, an int 20,000 digits. Sizes that follow from an argument
  (a `%` width or precision, `ljust`, `expandtabs`, `replace`, `join`, a
  `json.dumps` indent, a seek before a write) are checked before anything
  is built.
- Nesting: comparing, hashing, copying, printing or returning a value
  nested more than 250 containers deep is unknown. Building and passing
  such a value around is not.
- Shared structure: `a = [a, a]` in a loop builds a small value that is
  huge when written out. Copying, comparing and printing count the items
  they visit (a comparison counts one for every 8 items it compares), and
  a run that visits more than 2,000,000 stops. A result with more than
  100,000 nested items is unknown.
- Lookups: a set item or a dict key is found by comparing it with each
  item in turn, where CPython hashes, so a step can be as much work as
  the set is large (`len(set(xs))` in a loop that grows `xs`). A run that
  compares more than 20,000,000 items in such lookups stops.
- Source: a file whose expressions or blocks nest deeper than 200 levels
  is not analyzed at all (diagnostic `RD103`, counted with the files that
  do not parse); CPython itself refuses 200 nested brackets and 100
  indentation levels. An operator chain counts one level per operator, so
  a single expression with more than 200 chained `+` is skipped although
  Python would run it. A string that is read as an expression (a string
  annotation) is ignored past the same limit.
- Trace: a scenario records a copy of each assigned value. A value with
  more than 20,000 nested items, or one that would take the run's trace
  past 100,000, is shown as not recorded; the run itself goes on and its
  result is not affected. Explore records only which cells ran and their
  scalar values.

A value that holds itself (`a.append(a)`) is fine: `repr` shows `[...]`
like Python, `copy.deepcopy` keeps the cycle, and `json.dumps` raises
`ValueError: Circular reference detected`.

A fault in the evaluator itself (a panic) also ends only that run: its
result is `UNKNOWN` with "the evaluator hit an internal error" and the
first line of the message.

## Outside the subset

`asyncio` beyond `sleep`, `gather`, `wait_for`, `shield`, `run` and its locks and events, `__enter__()` and `__aenter__()` of an `@contextmanager` or `@asynccontextmanager` object called by name, pydantic validation beyond the values a field keeps, generators that change containers the code reading them looks at in between,
what a metaclass with `__prepare__`, with `__getattr__` or with class keywords given as `**kwargs` does to its classes, classes with `__getattribute__`, classes with `int`, `float`, `str`, `bytes` or `tuple` as base,
`fold=` of datetimes, what aware datetimes compute, I/O, network and the standard library beyond what is
listed. Calls to them can be given a stub value in a scenario; exploration
stubs calls into project code whose result is unknown, including an
unchanged helper that stopped on an outside value it was given (`int(seg)`
of a version string read from a reply) even when it may have changed what
it received: a stub returns a value and changes nothing. For a call into a
third-party package Explore tries numbers and strings only where the code
uses the result as a plain value; where it reads attributes of the result,
calls it, loops over it or indexes it, the result stays an external value.

## Scenario values

A str is a JSON string, a list a JSON array, a dict a JSON object (or
`{"dict": [[key, value], ...]}` for non-str keys), a tuple
`{"tuple": [...]}`, an Enum member `{"enum": "pkg.module.Class.MEMBER"}`,
a class itself `{"class": "pkg.models.Order"}` (also one from outside,
`{"class": "decimal.Decimal"}`),
an instance `{"object": "pkg.models.Order", "fields": {...}}` (attributes
set directly) or `{"new": "pkg.models.Order", "args": {...}}` (built by
its constructor; with `"unfinished": true` also when a statement of the
constructor raises or cannot be run: the rest of it runs, and an attribute
left without a value is one from outside), `{"decimal": "1.10"}`, `{"date": "2024-01-31"}`,
`{"datetime": "2024-01-31T10:00:00"}`, `{"timedelta": {"days": 1}}`,
`{"set": [...]}`, `{"frozenset": [...]}`, `{"bytes": "GIF89a\u00ff"}` (one
character per byte, U+0000..U+00FF),
`{"int": "123456789012345678901234567890"}`. Integers bind as `int`,
numbers with a decimal point as `float`. See
[`schema/scenario.schema.json`](schema/scenario.schema.json).

`"then_call": [{"inputs": {...}}, ...]` calls what the entry returns with
those inputs, then what that returns with the next ones; the scenario's
result is what the last call gives (`make_filter(x)(y)`). Inputs bind by
parameter name: parameters that can only be passed by position, and all
of them when `*args` gets a list, go by position; `**kwargs` gets a dict
spread into keywords; the rest go by keyword, so a missing or unexpected
input raises the `TypeError` the call would.
