# Backlog

Ideas and known gaps after v0.9, the newest sections first. Each item says
why it matters; nothing here is promised. Numbers in a section are from the
run it is named after, so older sections describe older builds. What is
planned for 1.0.0 is in [TODO.md](../TODO.md); pilots that found an item
are in [PILOT.md](PILOT.md).

## From the first part of the new corpus (1.0.0)

- A submodule bound by `from .genshin import *` of a package whose
  `__init__` itself imports it with `*` (`ui.MeToo`) has no value.
- Two results whose outside calls differ are `outside_changed`, also when a
  known part differs too (`success=True` and `success=False`): that part
  should be named as a changed output.
- `vars(module)` and `module.__dict__` have no value; what they may read is
  counted (every name of the module).
- `tokenize`, `io.BytesIO(...).readline`, `.__dict__` of a class made in a
  function, `reversed()` of other objects.
- Tornado's `@gen.coroutine` and Twisted's `inlineCallbacks`.
- The static flow does not follow keywords a PyQt constructor hands on to
  the next class (Explore does).
- A constructor that refuses its inputs in only one version (a new required
  environment variable): its methods say that `self` cannot be built in that
  version. The change shows at the constructor; the methods could name it.
- Classes with their own `__getattribute__`; items of a `WeakValueDictionary`;
  `eval` of a text; `json.dumps(cls=...)`; a class made by `type(name, ...)`
  in a function.
- `abs(obj)` of an object without `__abs__` should be a `TypeError`.
- An object of a dataclass with `unsafe_hash=True` that changes while it is a
  key: Python does not find it under its new hash, Explore does.
- A package at the root that only extends its `__path__` to `src/<package>`:
  the imports of the real package stay outside.
- PyCG takes more than 10 GB and ten minutes on 3.5 MB of Python whose
  classes are made by a metaclass and mixins (pyTooling), 20 s and 0.9 GB
  with `--pycg-cap 300`. That cap for all loses callers in 8 of 110 commits.
  In a process of its own the call graph could be stopped and made again with
  the lower cap.
- A class that is only renamed (the old name gone, the same body) shows as a
  changed result wherever an object of it is returned.

## From the known regressions (1.0.0)

- pydantic: `RootModel`, generic models, `BaseSettings` (fields read from the
  environment), `SQLModel`, wrap validators, own serializers, discriminated
  unions and `model_json_schema()` stay outside. A function that only takes
  a model as a parameter is not explored when nothing but the body of the
  model changed. Rules of pydantic 1 that differ are only noted.
- `except is_error("NotFound"):` (a call as the class of an `except` clause)
  has no value (amazon.aws).
- A new parameter that is left out in every case, because only one version
  takes it: the new version could run alone with it (streamlit-pdf-viewer).
- A class made by `type(name, bases, dict)` in a function (aiida-core), and
  one that a decorator makes again from `cls.__dict__`
  (`six.add_metaclass`, astroquery).
- A class or function defined a second time in one run is UNKNOWN
  (porcupine).
- `Decimal.as_tuple()`, a class pattern `case lib.Kind():` of a class from
  outside, `datetime.time(...)`, `executor.submit(f, a_list)`.
- `raise error_type(...)` with a class that is an input.

- A changed annotation that a decorator keeps in a registry of the module
  (`RULES[f.__name__] = get_type_hints(f)["return"]`): the functions that
  read the registry are not brought into Explore.
- `inspect.getsource(module)` of the analyzed code, which pants parses to
  find its rules: such a function is UNKNOWN, as the texts differ.

## From the work on partial reports

What keeps the reports of the hard pilot commits partial, and what a
complete report still leaves out (changelog, 0.9.0):

- A function in `pkg/__init__.py` with the name of a module of the package
  (`def retry` next to `pkg/retry.py`, as in tenacity) is one symbol with it:
  the changed function counts as a module, and the calls of the module's body
  as its own.
- A function of a module's own code that writes a changed value into its
  argument (`F = lambda d, v: d.update(v=v)` at module level, given to
  other code) is not followed, and the report does not say so.
- A function name that a `def` binds first and that is then bound to a
  lambda, to what a call returns or to a `functools.partial`
  (`def show(x): ...` and later `show = lambda x: work(x)`): the callers of
  `show` are not in the report of a change in `work`. Three names in the
  10,400 files of 120 pilot repositories. A wrapper (`show = traced(show)`)
  and a second `def` are followed.
- An operator on an object whose class only code outside the repository
  passes on: with `rule = functools.partial(pick, 1)(Rule())` the method
  `__eq__` that `rule == changed` calls is not in the report (what the
  operator gives is followed). Calls by name (`rule.apply(changed)`) are
  looked up by where the object came from; operators are only what PyCG
  finds. Found by the flow fuzzer, one program in 600. The same after
  `itertools.starmap`, `functools.reduce`, `setattr` with a computed name,
  `vars(x)`, `ChainMap`, a queue, `types.SimpleNamespace(o=x).o`,
  `executor.submit(f).result()` and `operator.call`.
- What a function of other code by a name in lower case gives is a new
  object: after `box = lib.wrap(ROWS)`, a write into `box()` or
  `box.item` is not a write into `ROWS`. An object of a class of other
  code (`Box(ROWS)`) holds what it gets.
- An object of other code used as a decorator (`dump = lib.wrap(OPTS)`,
  `@dump`) after `OPTS` changed: the function it decorates is not a reader
  of `OPTS`.
- `hash(x)` and `x` as a key of a dict or an item of a set are not calls of
  `__hash__` and `__eq__` in the call graph.
- What a class of other code does with the values `super().__init__(v)`
  gives it (exceptions, `Thread`, pydantic and other models), `==`, `str()`
  and an f-string of a whole dataclass, `attrgetter(name)` with a computed
  name, an operator on what an explicit `x.__getitem__("k")` gives,
  `methodcaller("m")` when the class has `m = f` for another of its
  methods.
- An object of an analyzed class that a function returns to code outside
  the repository (`return cart` after `cart.total = predict(1)`): the
  report has the write and the callers of the changed function, not the
  `return`. With it, every function that returns an object of a changed
  class would be in the report.
- A decorator's wrapper is not named among the functions a value goes
  through when the decorated method is given to other code
  (`map(cart.add, rows)`); the method and the code around it are.
- Changed values in an exception (`raise Error(value)`) are a note: the
  code that catches it is not followed.
- Ways to set or read a value that are rare: `f.__defaults__`,
  `sys.modules[__name__].X = v`, `globals()["X"] = v` in one function read
  in another, a value sent into a generator (`g.send(v)`), a list changed
  by `rows *= n`, `ChainMap.maps.append`, `setattr` or `list.append` itself
  given to other code (`map(list.append, tables, rows)`), a private
  attribute read or set as `x._Item__rate` outside its class.
- Classes made or changed in rare ways: `type("Item", (), {"run": run})`,
  `__call__ = run` for a function outside the class,
  `property(lru_cache(run))` and `property(attrgetter("rate"))` written as
  calls, a setter that is a lambda or is set on the class later
  (`Item.rate = property(None, put)`).
- The body of a class made inside a function reads the function's names
  without the flow seeing it.
- Objects that go everywhere reach the limits of the search: a generic
  JSON encoder or a decorator that passes `*args` on (wandb, textual),
  the settings object of a training script (SkyThought, SMPLer-X), a
  registry of services. A search that kept the objects of different
  callers apart further than one call would end earlier.
- Files of Python 2 are not analyzed, so what they do with an object is
  a gap (matomo, USGS), as is a `--source-root` that does not fit where
  the imports do not tell the names of the packages (`RD106`).
- Calls of a library's object whose method has the name of a changed
  function (`client.send(...)`) when nothing says what `client` is
  (sendgrid, PyHive).
- `operator.methodcaller("m", 1)(C(field=v))` with a class of the repository
  that derives from `dict`, when the method reads `self["field"]`.
- A method with a decorator whose wrapper takes `*args`, held in a variable
  or read with `getattr` before the call (`run = row.run`, `run()`): what is
  read from the object by position (`self[1]`), and the object itself when
  the method gives it back, is not linked. Its attributes are.
- `rows.sort(key=mark)` where `mark` is a variable that holds a function, or
  an object with `__call__`, and the call changes the rows (`sorted`, `max`
  and a function by its own name are followed).
- `obj.missing(f(x))` where the class has a `__getattr__` that raises, and
  `math.missing(f(x))`: the arguments are evaluated first.

## From the work on UNKNOWN cases

- Read wrongly: `NAME = functools.partial(...)` in the body of an Enum
  (3.13: not a member); `ABC.missing` and `Generic.missing` give a value
  from outside, not an `AttributeError`.
- Not computed: `functools.update_wrapper` of outside code, two names
  bound by one statement at module level (`A = B = []`, a value from
  outside).
- `from tools import flag` inside a function that runs before `tools` sets
  the name again, and `package.flag` where `package/__init__.py` imported
  it before, give the new value; CPython keeps the old one. The same
  import at the top of the module is right.
- Objects of classes with a base from outside: `len()`, `x[0]`, `==`, `+`,
  `<`, unary `-`, `x[0] = v`, `str()`, `repr()`, `hash()`, `int()` and
  `{**x}` that the class does not define are UNKNOWN. They could go
  through a value from outside that stands for the object, as loops and
  inherited attributes do.
- A changed `__init_subclass__` or metaclass method is not linked to the
  classes it makes, so what it sets on them is not followed as a change of
  theirs. Not run: a metaclass that takes class keywords as `**kw`, one that
  renames the class, one made from `type(X)` of a class from outside: their
  classes are taken as ones with a base from outside. Methods of a
  metaclass that take the class (`def __contains__(cls, name)`) are not
  explored on their own, only through the code that uses the class.
- Classes made by running their metaclass are made again in each run; what
  they hold could be kept between runs (marshmallow, jinja: up to a third of
  Explore's time).
- An abstract method marked by a decorator of the repository that calls
  `abstractmethod(f)` is not counted by the search for classes that can be
  built (none in 331 pilot commits).
- `Box.area(box)` with a property `area` runs the getter; CPython raises
  `TypeError: 'property' object is not callable`.
- `User.full == "x"` on a `hybrid_property` read from the class is not
  linked to the getter or to its `expression`.
- 17% to 24% of the explored functions fail the same way on every input tried
  (an attribute no made-up value has, a constructor that turns its arguments
  away). The error could choose the next inputs, and the report could say
  so.
- A callee that stops at something outside the subset ends in UNKNOWN for
  its caller even when its code is the same in both versions. Its result
  could be a value from outside named by the function and its arguments:
  a fifth of the UNKNOWN cases left.
- A class derived from `dict` with its own `__setattr__` that stores items:
  a key another module stores that way at import is missing when the object
  is iterated or measured by `len`.
- `copy.copy()` of an object of a container class with its own
  `__getstate__`; the same item popped and added again
  while an `OrderedDict` is iterated, which CPython notices.
- A loop over a value from outside has at most one item, also when code of
  the repository then unpacks or indexes what it made of the items
  (`a, b = [int(x) for x in text.split(",")]`): the run ends with "not
  enough values to unpack" where the program would go on. 227 of 57,000
  cases on 16 pilot commits.
- `io.StringIO(text).readline` as a value, `exec`, `reversed()` of a value from outside,
  `list.insert` with an index from outside.

## From the first rounds on UNKNOWN cases for 0.9.0

150 pilot commits with many UNKNOWN cases went from 31,954 to 17,365 of
them (changelog, 0.9.0). No single cause is large any more: most of
what is left is by design (results that hold values from outside
computed from code that changed, versions that ask about different
outside values or call different outside functions), the rest are many
small gaps:

- An object whose class has a base from outside and an ordinary method that
  changed: the base may use every method of the class, so a result that
  holds such an object is UNKNOWN. (Models of pydantic are described since
  1.0.0.)
- Metaclasses with `__new__` and classes made by calling `type` (h11's
  `_SentinelBase`, girder, keyring); luigi's `Register` keeps the state of
  its base outside.
- A class with a constant bound twice in its body and used as a default
  (`K = 1; a: int = K; K = 2`), two classes of one name in a function,
  `Enum.__dict__`.
- `globals()` as a whole, `eval()`, `exec`, `type(name, bases, dict)`, codecs such
  as `punycode`.
- A class inside the body of a class defined in a function (cachetools,
  m2c).
- The object a method needs cannot be built: huey's `HueyStats` takes
  only a `peewee.Database` or an object that holds one, and only some of
  the made-up arguments pass; GUI classes that read widgets made
  elsewhere (Word-Formatter-Pro); gcsa's `Relative reminder needs ...`.
- A module-level generator or call that fails at import only because a
  value from outside is made up (DreamO's `IndexError`, yarl).
- Coroutine objects left in a result (telegram-mcp's `_call_for`), and
  asyncio tasks that wait for each other.
- `title` of a text and `items`, `keys` and `values` of a dict read
  without a call stay UNKNOWN: a made-up text or dict often stands for
  an object whose data has that name (`book.title`).
- What a made-up answer decides is not weighed: a finding that needs
  many of them is rated like one that needs one question.

## From the final rerun for 0.9.0

The rerun of the 3,821 commits with the code of 0.9.0 (PILOT.md, "Final
rerun for 0.9.0"): 75.0% complete, 6.6% of the explored cases UNKNOWN.
Left:

- Real changes that no case reaches (0.8.0 had findings for these 14):
  - IvyeaOps' `console_session_list`: the made-up list of sessions is
    empty in every case that returns, and the others end in
    `KeyError: 'name'` for a made-up workspace.
  - hypothesis' `from_dtype` (a dtype class), paramiko's `sign_ssh_data`
    (`algorithm="ssh-rsa-cert-v01@openssh.com"`), Bert-VITS2's
    `generate_audio` and `tts_split` (a reference audio), and
    uni-robot-agent's `_specs`: the cause was not looked for.
  - UFO's `_is_command_allowed`: `shlex.split` gives one of four made-up
    lists, none with an allowed command. `shlex.split` of a known text
    could be computed.
  - OpenDirector's `adapter_for`: every case ends in the same `KeyError`
    for a key the function it calls reads (`config['url']`).
  - LightLLM's `get_state_type`: no made-up `self` passes the assertions
    of its config class.
  - claudekit's `batch_process` (every case exits without an API key),
    http-garden's `from_h2frame`, lol-audio-unpack's
    `resolve_audio_paths`, Orbital's `build`, AlliN's `gen_ip` (three
    lists tried, none with `::`).
- The flow reaches more functions than Explore's budget in 1,158 of 3,767
  runs. More of them could be shown to run the same code, or a run with
  many of them could take a larger budget by default.
- 27,584 of 140,840 functions fail with the same error in every case.
- Size of the reports: `analysis.json` is over 100 MB in 157 of the 2,350
  runs whose report was kept (26 of 2,144 in 0.8.0) and over 500 MB in 4,
  where a browser no longer opens `report.html`. Two thirds are the edges
  and nodes of both snapshots and their matches. Compress the data in the
  page, leave out what the page does not show, and cap the callers kept by
  distance.
- Memory and time of the static phase: modelscope over 11 GB, 1Cat-vLLM
  and mlx-vlm over 13 GB with Explore, ludwig over 600 s. In 1.0.0 ids,
  labels and slots are shared texts: dagster (34 MB of Python) peaks at
  3.1 GB instead of 5.2, ouroboros (72 MB) at 10 GB instead of over 12.
  From about 72 MB of Python on a run needs more than 600 s, or more than
  12 GB: of the 443 known regressions of the corpus 5 end by time
  (airflow, sentry, xtm-one, ouroboros) and 2 by memory (xtm-one,
  azure-sdk-for-python with 591 MB).
  Of what is left, half are the nodes and links of the value flow of all
  functions, a quarter the syntax trees.

## From the full rerun for 0.9.0

The full rerun of the 3,821 commits before 0.9.0 (PILOT.md, "Full
rerun for 0.9.0"): 38.9% complete and 23.4% of the explored cases
UNKNOWN on the 3,768 runs both builds finished; 218 functions with new
output or error findings and 13 lost, all checked against the code. The
false ones that rules could tell apart were fixed before the release.
Left:

- Inputs built from classes in test code. Autovisor's `get_video_attr`
  got a `page` of the test double `_Page` (tests/test_utils.py), and the
  commit changed that double, so an unchanged function has a finding. A
  change of a class from test code is not a change of the function it is
  passed to; such inputs could be built from one version's class only,
  or the finding marked as coming from test code.
- Defaults of outside constructors are not known. DreamO's
  `DreamOPipeline.__init__` now passes `None, None` to
  `super().__init__` for `image_encoder` and `feature_extractor`, which
  are `FluxPipeline`'s own defaults, and the made-up `(init)` arguments
  differ (medium). A call that passes a parameter's default explicitly
  could be the same call.
- An outside function replaced by a local copy. Semantic-VAE's
  `read_sources` called audiotools' `util.find_audio` (a made-up,
  non-empty result) and now a word-for-word local copy, which returns
  `[]` for `ext=[]` (medium). The made-up result and the computed one
  differ only because one is made up.
- A difference of type alone is a change (`200` and `HTTPStatus.OK`,
  equal with `==`), as `1` and `1.0` are: flask-restx's `marshal_with`
  changed only the type of its default code. The text could say that
  the values are equal with `==`.
- The text of a finding on a value from outside names that value, not
  the items written into it: home-information's `expire_magic_code`
  (`request.session[k] = None` replaced by `pop`) says
  `request.session <external> vs (not set)`.
- Rated low as designed, on made-up values of the wrong kind: cashews
  (a number for `func_args`), spleeter (argparse choices), insights (a
  text stub where a dict is read), DeeZy (`enum_class=[]`),
  connectlife-ha's `async_step_configure_device`. django-extensions'
  `get_jupyterlab` and `get_notebook` (`options=0`) are gone since a
  nested function reads the names its enclosing one imports. hydrus' `ResizeNumPyImage` is rated high on text
  dimensions because only a stub's result is involved; the change is
  real for numbers too.
- Questions a round raises on the way down are not all asked:
  ui-ux-pro-max-skill's `generate_design_system` (three copies) was found
  on `query=' '` in 0.8.0 and is UNKNOWN now, at an equality of two
  fields of the same CSV rows two calls deeper.
- The minor version alone (`sys.version_info[1] < 6`) is a question
  about the environment, though Python 3.8 or later decides it: yapf's
  `FormatFiles` has 16 low error changes on a `True` answer, which makes
  the `_CheckPythonVersion()` the commit removes raise.
- A made-up dict input lacks keys every producer of it sets:
  RedditVideoMakerBot's `imagemaker` raises `KeyError: 'thread_title'`
  in the old version only (low); the change is real (the title image is
  no longer drawn), but not in what the function returns.
- Explore samples the cases of a round, so a case that shows a change
  can be left out: stocking-texture-tool's `export` reached a
  `TypeError` once when the made-up `os.path.isdir` was true, and is a
  branch change only in the 0.9.0 build's cases (the error is told by
  the type, and both versions raise `ValueError` in them).
- Arguments of a stubbed call of the analyzed code are not compared (those
  of a call of outside code are): a stub gives both versions the same value
  whatever they pass. Princess-connection-farm's `Jiaohuan.goto_menu` now
  calls `self.goto(HuodongMenu, ...)` instead of
  `self.goto(HuodongMapBase, ...)` and every case is the same.

## From the full rerun after 0.8.0

The full rerun of the 3,821 commits after this round (PILOT.md, "Full
rerun after 0.8.0"): 38.5% complete and 25.1% of the explored cases
UNKNOWN on the 3,769 runs both builds finished, the same findings but 21
new and 16 lost functions, all checked; 300 commits partial for writes
with the most places were measured by kind of place.

Done since: the kinds of writes the flow does not follow are named in
the partial reason; new containers made in a call's argument belong to
the callee; methods of the analyzed code run on made-up inputs (methods
that need an object from 14,800 first-cause cases to 5,500); analyses
shared per snapshot (0.87 times the time); gzipped `--cache-dir`
entries; directories of runs killed outright removed; `os.O_*` and
`errno` values; URL inputs for code that splits URLs; what a method
leaves in `self` compared. Then, for 0.9.0: functions a function
returns are called (`then_call`); question families, with values one
version alone compares with; import-time conditions are no branches of
the functions that read their results; definitions chosen at import by
the environment; pure `pathlib` paths of known text; literals per
parameter and from the module constants a parameter is looked up in;
readers of changed module and class values explored; writes through
objects of a known class, into the function's own containers and their
items; an early stop for rounds whose cases all end UNKNOWN for one
reason; a faster Explore and less memory on large commits;
`--explore-seconds 0` for the same results on every run. Left:

- Writes. A write into an object is now followed by asking, for each
  place the object can be named from, what else can hold it
  ([ADR 0005](adr/0005-object-references.md)); before, 21,800 places on
  the 300 commits were left. What stays partial: attribute hooks whose
  code does not show where a value goes (one that only keeps it, changes
  it or passes it on is followed), code that names attributes by a text it
  computes (`getattr(obj, name)`, `importlib.import_module(text)`), and
  searches that reach their limit on large code bases (Tautulli, pipenv,
  get-physics-done). A class or function taken by its name in a text or
  a configuration file (`hydra.utils.get_class("pkg.Model")`, Django's
  `import_string`) is not found: no note says so yet.
- One place keeps a run partial: 31 of the 199 runs partial only for
  writes have one place left, 61 at most three. A report could say how
  much of the changed flow it follows instead of only partial or not.
- Returned functions: lambdas, bound methods and objects that hold
  functions (liesel's `Var`) are still not called, nor results that
  hold an outside value on one side and a list of it on the other.
- Callees that stop at a branch on an unknown value: the long question
  chains of python-lsp-server's `m_initialize` (pluggy's results), and
  `bool(...)` of outside values (22,600 cases).
- A definition chosen at import by a class attribute computed from the
  environment (uwsm 5d216ec4's `DebugFlag.debug`) still gives two call
  targets.
- `unicodedata` has no model: 350 UNKNOWN cases in 13 runs
  (`unidata_version`, `normalize`, `category`, `bidirectional`, `name`);
  ui-ux-pro-max's `generate_design_system` found its added `lang` and
  `direction` fields with a text of one space and lost them once Explore
  tried a path-like text first, whose letters reach `unicodedata.name`.
  The values for ASCII text are fixed and could be computed.
- Inputs hold the parameters of both versions: a parameter only one
  version takes goes into the other one's `**kwargs`, so a renamed
  constructor parameter shows as a different `self.kwargs` (rlm's
  `PrimeREPL`). The difference is real for those arguments, but no
  caller passes both names.
- Memory: the heaviest runs peak at 4 to 7.7 GB (1Cat-vLLM, cinder,
  PraisonAI), so four at a time on 15 GB are killed; 8 of those 12
  reach 150 s alone. Since: 1Cat-vLLM 7.97 GB to 7.2 GB (syntax hashes
  instead of copies of every definition, both call graphs before either
  flow). Left, on 1Cat-vLLM (58 MB of Python): each snapshot's flow
  graph holds 928,000 nodes and 1.78 million links, whose ids take
  550 MB as separate strings (interned, about 0.25 GB less a snapshot);
  PyCG's peak is 3.1 GB above the parse; and the allocator keeps 1.4 GB
  more than the heap in use at the peak.
- `analysis.json` of 1Cat-vLLM is 236 MB: the new version's graph has
  31,800 nodes and 141,000 edges, and there are 265,000 node matches,
  since value impacts reach 393 functions and the call targets of their
  call sites add about 15,000 function nodes. The graph could keep the
  call targets of call sites on the impact paths only.
- Module-level values a run reads are computed again in every run
  (`import_time_value`: 28% of the instructions of a jinja run, whose
  lexer builds its tables at import). Keeping them per snapshot needs a
  copy for each run that keeps which names share an object, and values
  that threads can share.
- Explore stops a round early when all its cases end UNKNOWN for one
  reason (SIMULATION.md); a function whose cases are UNKNOWN for a few
  different reasons, or whose dimensions have many values (pairs of two
  10-value inputs alone take more than 64 cases), still runs every case.

## From the rerun after 0.7.0

3,821 runs (the 3,491 commits of the full rerun for 0.7.0 and 330 of the
pilot base), 36.2% complete and 27.3% of the explored cases UNKNOWN on
the 3,491, two reruns of 747 of them after the fixes listed next, and a
full rerun of the 3,821 with all of them: 38.5% complete and 25.7%
UNKNOWN on the 3,769 runs both finished. The numbers are in
[PILOT.md](PILOT.md).

Done since: writes into module-level dicts, lists and sets and into
names rebound through `global`; writes through a name bound to an
attribute's object (`info = self.info`); `del self.x[k]`; attributes
read through other objects up to 200 times; callees that stop after
receiving a mutable object no longer stop the caller; lists for inputs
the code iterates or unpacks; secrets in tests and documentation as
`low`, translation files and placeholders left out. Then: items of
items and entries of an attribute's container; parameter objects a
caller does not own and functions no analyzed code calls; module-level
names read through the module, other names and `nonlocal`; property
setters and reads of `self` in unrelated classes; a finer state after a
callee stops; `issubclass` and `isinstance` with outside classes;
numbers for inputs used in arithmetic; cases a stub question held up run
again first, and stub rounds that lead further are kept; fetched commits
and call graphs kept between rounds (`RD_CLONES`, `RD_CACHE`). On the 747
commits, 83 complete (11.1%) and 31.0% UNKNOWN. Then: the function a
scenario or Explore calls behind a decorator from outside runs as
written (not a generator function); a keyword only the new constructor
takes is left out of an input; an input unpacked in a `try` that
catches `TypeError` is not only given lists; a run stopped by a signal
removes its copies of the commits. Left, from the full rerun:

- Writes kept most runs partial (2,062 of the 2,317 partial ones). Done:
  see "Writes" above.
- A callee that stops after receiving a mutable object is still the
  largest cause of UNKNOWN (about 114,000 cases, 88,200 of them at an
  unknown branch in 1,267 runs). The first unknown value behind the stop
  is often a gap of the subset (`dir()`, `__module__` of an object):
  fixing those gaps helps the callers too. A summary of what each path
  of the callee may write would let the caller go on with the objects no
  path writes.
- Cases now run further and stop later: several call targets (34,500
  cases in 401 runs), methods that need an object (20,300, 404), names
  that are neither locals nor module constants (13,800, 194), unresolved
  call targets (11,300, 245) and `type.__init__` through a metaclass
  (8,100, 55).
- Explore samples other cases in each stub round, so a real case can
  leave the 64 (detect-secrets' `_perform_scan`, library-skills'
  `_scan_context`, flights, vision-agent); cases that showed a
  difference could be kept across rounds the way held-up cases are.
  Made-up inputs of the wrong kind still give part of the changed errors
  (typer's enum tutorial was given a number for its enum).
- Runs take 1.27 times as long as in the rerun after 0.7.0 for the
  median run and 1.16 in all, as cases run further; 48 reach 150 s
  (39 before).
- A `pathlib.Path` built from known text is still a value from outside,
  so Explore makes up what its parts are: PocketFlow's
  `get_mdc_description` was given `Path("core_abstraction").name ==
  "guide.md"` as true, a wrong finding in the hand check of 120.
  Computing the pure parts of a path (`name`, `stem`, `suffix`, `parts`,
  `parent`, `/`, `str()`) while file-system methods stay outside would
  remove such answers, as computing `urlsplit` did for wandb's
  `api_to_app_url`.

## From the full rerun for 0.7.0

3,491 runs, 3,111,484 explored cases, 29.5% of them UNKNOWN (about
918,000); the numbers are in [PILOT.md](PILOT.md). The first causes,
grouped by their text with names and numbers left out (cases, runs):

- A comparison rule, with both versions finished (97,000, 1,170): the
  versions call different outside functions, so generated stubs do not
  fit both (23,900); results hold outside values computed from code of
  the analyzed code (14,900) or made after different outside calls
  (13,600); the versions ask about different outside values (14,600);
  results hold functions whose behavior cannot be compared (11,500).
  Each rule could be narrowed where the other version's calls are known
  to be pure or unchanged; calls after the result, pure standard-library
  calls and calls the results do not hold no longer count, which removed
  about 2,000 of these cases on 353 commits.
- A name that is neither a local nor a module constant (24,200, 287;
  GRiD's `_core` in `RobotHandle.__init__`), and a module-level name
  that may change at import time (19,000, 186; a digest of the modules
  that change it now, which removed all 3,623 such cases on 353
  commits). Names bound by code a run
  does not cover are values from outside now; about half of the first
  kind is left (11,500 cases in 149 runs in the next full rerun:
  getwvkeys' `config`, CudaText's `APP_DIR_SETTINGS`).
- Calls with several possible targets (23,900, 350 counting callees that
  stopped on them; each target runs now and agreeing results count) and
  unresolved call targets (6,700, 143).
- A parameter default that is not a literal or a constant (12,800,
  190). Defaults of module-level functions and methods are computed in
  the module's scope now; left are defaults of nested functions that read
  their maker's names, method defaults that read a name of the class
  body, and defaults whose computation stops (`Namespace()` and other
  outside constructors give an outside value only where the evaluator
  knows the class).
- A method called on an object the run does not have ("needs an
  object", 15,600, 300).
- Unsupported classes: a custom `__setattr__` (5,700, 34), an
  unsupported base class (4,500, 33), a custom `__new__` (4,400, 37),
  `type.__init__` through a metaclass (7,200, 50), `__mro__` (3,000, 8),
  `__module__` (4,200, 6), a class decorator outside the subset (2,200,
  20), dataclass `slots=True` (2,100, 18).
- Decorators outside the subset (11,400, about 100), boundary calls
  without a stub (11,000, about 240), standard-library names that are not values
  (7,400, 80), the step budget (3,100, 169).
- Outside values used as numbers or containers: `range(v)` and other
  integer uses (6,600, 149), iteration (3,700, 102), comparisons
  (6,500, 102), dict keys and set items (3,500, 125), `**v` (2,100, 57).
- An input that cannot be built in one version because its constructor
  changed (5,200, 16).
- A number Explore gives to a field the code uses as an object: authlib
  and Blender extensions show changed errors that only say the field
  cannot be an `int`. Fields read with attributes (`self.cfg.align`)
  should get an object, as constructor parameters handed on do now.
  When both versions reject such a value, each in its own way, the case
  is UNKNOWN now instead of a changed error.
- A real change can become UNKNOWN when a result is compared with an
  input whose attribute an outside call set (Ombre-Brain's
  `_normalize_import_metadata`); the rule keeps false changes away but
  hides that one.
- Six runs reach 150 s even alone (vLLM, GPTQModel, openmed,
  graalpython, skylos, lcm-x), and eight were killed for memory with
  four runs at a time: see "From the rerun after 0.7.0" above. Parallel
  Explore (`--explore-threads`) and the PyCG cache (`--cache-dir`) are
  in; on 8 pilot commits a run took 116 s instead of 215 s.

## Usefulness on real pull requests

From an outside review on three pull requests of an ML service (FastAPI,
ONNX models, Azure, a DI framework), in order of value.

- Completeness per change set ("complete for A and B, partial for C")
  instead of one flag for the report; large pull requests with hundreds of
  unresolved calls are then partial only where they are.
- Test-only changes: a changed test now lists the checks it removed,
  added or gave another expected value, `skip`/`xfail` markers and the
  analyzed functions it calls. Left: weakened checks that keep their
  subject (`==` to `in`, `assertEqual` to `assertTrue`) are shown as a
  changed expected value, not named as weaker; fixtures that change the
  data a test sees are listed only as helpers.
- Web frameworks: resolve FastAPI `Depends(func)` to a call of `func`,
  `include_router` and route registration; `getattr(obj, name)` where
  `name` comes from a finite set of literals. Calls into Azure, database
  and HTTP clients stay unmodeled, but show them as a boundary with an
  outside library rather than as unknown.
- Functions whose results come from an ML runtime (`onnxruntime`,
  `torch`, `numpy` arrays) are 100% UNKNOWN, and that is by design (no
  outside code runs). Say so in one reason per function ("depends on
  onnxruntime.InferenceSession.run") and explore the pre- and
  post-processing helpers that do not depend on the model on their own.
- Notebooks (`.ipynb`): parse the code cells as a module. Configuration,
  infrastructure and documentation changes have nothing to analyze; say
  so in one line.

From a second outside review (64 Explore runs on the pull requests of
one service), whose main risks were outside the Python code:

- `--patch`, secrets in the added lines and the comparison of YAML and Helm
  values are in 0.8.0.
- Stub types from typeshed: Explore's stubs return the declared type for
  common standard-library calls now (`Path.read_text` is a `str`,
  `Path.is_file` a `bool`); typeshed would give the return types of the
  whole standard library and of typed packages.

## From the FastAPI and ML pilot

100 repositories (51 FastAPI, 28 ML, 21 both), two commits each; the
numbers are in [PILOT.md](PILOT.md). In order of the runs they affect.

- Readers of a changed module or class value are named in the notes.
  Done in 0.9.0: Explore runs them too, as near as the callers of a
  changed function, with those that get the value by a local import, a
  default, a decorator or an object made at import. Left: a table or a
  class attribute that the import of another module sets
  (`@register("a")` in `handlers.py`, `m.Client.retries = 5`) is one value
  from outside, as nothing tells whether a run has imported that module;
  its readers are UNKNOWN when the code that sets it changed. Where the
  reader's module imports it, directly or not, it could be run.
- Changed values written to an attribute or item: done, see "Writes"
  above.
- Names of unresolved calls (`partial` in 76 runs): the class of the
  receiver is looked up now, from what is assigned to it anywhere it can
  come from. An argument of a function that no analyzed code calls
  counts as an object of at most three classes with a method of that
  name. Left: pytest fixtures that give an object of a known class, and
  receivers that come out of a container of mixed objects.
- More explored functions (new code, framework-typed parameters,
  factory routes) use more of the Explore budget: it stopped
  exploration in 11 runs, 7 before. Give new code a share of its own.
- New code run alone raises mostly on inputs no caller gives (an object
  with numbers for attributes the code uses as strings). Rank the
  exceptions by whether a caller in the analyzed code can pass such an
  input.
- Class decorators that register the class and return it
  (`@register_dataset`, `@register_provider`) and unsupported base
  classes (11 runs) make every method unexplorable; a decorator of the
  analyzed code that returns its argument is an identity.
- Module-level names changed at import time beyond loggers (`app`,
  `settings`, `config`, `STORE`, a compiled `re` pattern): 16 runs. A
  compiled pattern or a `Path` is not changed by its method calls. An
  object an outside class makes and its own method calls change at import
  time (`app = FastAPI()` then `app.include_router(...)`, `config =
  ConfigParser()` then `config.read(path)`) could be an outside value
  named after the module name, the same in both versions while the
  statements that bind and change it are unchanged, as the names bound
  differently by the environment are. Objects of classes of the analyzed
  code changed from other modules (`settings = Settings()`, `core =
  Core()`) need those changes run in import order.
- The `repr` of a function or generator in a value (11 runs, 1,300
  cases): find where it comes from (a key built with `f"{func}"`, a
  default `repr` of an object holding a callback) and use the function's
  qualified name where Python's output does not depend on the address.
- Results that are not comparable (49 runs, 3,400 cases): mostly values
  from outside made by different calls in the two versions.
- Large monorepos: hertz-ai/HARTOS timed out twice at 150 s and was
  killed once at 3 GB.

## Root causes of UNKNOWN left in the FastAPI and ML pilot

After twenty rounds of fixes (47.3% to 25.4% UNKNOWN, see
[PILOT.md](PILOT.md)), by the runs they affect (runs, cases):

- Results that hold outside values after different outside calls (23,
  1,098), computed from objects of the analyzed code (21, 1,098) or that
  may differ (21, 768), and different outside functions in the two
  versions (22, 1,071): mostly real differences in how the versions use a
  client, which a comparison of values cannot settle; generated stub
  values cannot fit both.
- Results that hold functions (12, 1,104): decorator factories and
  builders that return nested functions whose code, or code they call,
  the change touched. Many are real differences. A call on an object the
  function captured (`backend.set`) counts every method of that name the
  call graph knows; picking it by the captured object's class would
  settle those whose class is unchanged.
- Module names changed at import time (13, 886 before the build that
  runs a module's own top-level updates, which settles resin's
  `MODEL_SPECS` and job-radar's `_PREVIEWS`, 601 of them): what is left
  is changed through functions run at import time (blombooru's
  `settings`), by calls that fetch data at module level (Multi-Agent
  Finance Assistant's `api_agent.get_market_data(...)`) or by
  decorators (`app`, `fastapi_app`). Making them outside values would
  hide changes to analyzed objects, so they stay UNKNOWN.
- Different questions, or questions about different outside values, in
  the two versions (13, 618 and 7, 84).
- A method of the analyzed code called on an object whose class is not
  known (12, 394): cashews' `ProxyBackend.get` calls
  `self._target.get(...)` on a target set elsewhere with no annotation.
  When every method of that name the call graph knows is unchanged
  between the versions, a fingerprint of their code could make the call
  one outside value, the same in both.
- Comparing an outside value as a dict key, a set item or an item of a
  container (12, 263), and the iteration order of a set (7, 340), which
  follows hashes that are not modeled for text.
- A generated stub value of the wrong kind (14, 68): an attribute looked
  up on a number or `None` a stubbed call returned. Wiretap's and
  CloakBrowser's `int / str` give the same error in both versions where a
  stub of the right kind would run on.
- Objects whose attributes are not known, in results (7, 208) or made
  into text (7, 142): `f"{job}"` of an object one of whose attributes
  came from outside.
- `dict.update()` or `dict()` given an outside mapping (4, 213 and 3,
  103; `cfg.update(yaml.safe_load(f))`): the result could be an outside
  value that keeps the keys written before.
- A class statement inside a function (3, 314): cashews'
  `Cache.__init__`, slowapi's `Limiter`. Running it as a class of the
  analyzed code scoped to the call would let the constructor finish.
- Explore with many stub dimensions (PIDSMaker's `main_from_config`):
  the 60 seconds run out before the questions are answered; a budget per
  question rather than per round would spread them.
- `pydantic_settings.BaseSettings` classes (2, 140 and 2, 104): fields
  read from the environment, so their defaults are not constants.
- Smaller groups: `json.loads()` of a value that is not text (7, 33),
  the step budget (6, 122), whether an outside value has items (5, 112),
  slice bounds from outside (5, 64), operators between two outside
  values (4, 179).

## From the rerun of the 1667-repository pilot

3,291 runs of the build after the R1-R3 fixes; the numbers are in
[PILOT.md](PILOT.md).

- Memory of the static phase on large repositories. On openmed (3,222
  files, 50 MB of Python) each commit keeps about 0.9 GB of syntax trees,
  0.7 GB of call graph and 1 GB of value flow for all 63,000 functions,
  and PyCG needs 4.5 GB more while it runs (at `--pycg-cap 100`, 8 GB at
  its default 1000); the peak is about 7 GB, and GPTQModel needs as much.
  Build value flow only for the functions a run uses (scope, bundle,
  interprocedural neighbours), keep call-graph ids interned, and run
  both PyCG analyses before the snapshots are indexed. A memory limit
  with a partial report would keep a pilot slot from being killed.
- 43 runs still time out at 150 s (vllm, astropy, jedi, timm): most of
  the time goes to PyCG.
- Large scopes: a helper with 11,000 transitive callers (GPTQModel) gives
  a 430 MB `analysis.json` even with the value-flow cap (`node_matches`
  100 MB, CALLS edges 230 MB). Cap the caller graph kept in the report by
  distance as the value flow is, and drop the edge `id`s and repeated
  call-site records (about 40% of a snapshot).
- The time budget (`--explore-seconds`) cut exploration in 37 runs (3,036
  to 2,215 functions explored), without losing a finding in this pilot;
  give the budget to functions by expected value (changed functions with
  changed outputs first), not by order.
- Unknown cases by rule, top: a function of the analyzed code inside the
  result (24,600), different outside functions (14,200). Results that
  hold functions could be compared by the source of the function.
- Doubtful findings to check: `re` replaced by the third-party `regex`
  module (arxiv, 2 findings) changes results only through placeholders;
  `isinstance` answers about one outside value that do not fit together
  (pysat); a stub `0` against `True` for the same question (frappe).
  Each needs a rule for when a stub answer may differ between versions.
- Same-error cases (both versions fail alike) are 36% of all cases: the
  inputs contradict the types (`device='ZH'`, `filename=4096.0`).
  Generate inputs from annotations and from how a parameter is used.
- Classes with `__getattr__`/`__setattr__`, metaclasses and `__new__`
  (with multiple inheritance, about 18,000 functions not explored;
  `super()` follows the method resolution order now).
- `bytes` methods and a quadratic trace (`s += "x"` 9,000 times records
  the whole value each step).
- The pilot scripts read `analysis.json` whole; a report of hundreds of
  MB needs a streaming reader.

## Robustness and security

Found by the audit after 0.6.0; what it fixed is in the changelog.

- No wall-clock limit in the command line: a file with 30,000 `elif`
  branches or 20,000 chained functions keeps one run busy for minutes (the
  browser stops a run after 3 s, Explore after 20 s). Add `--timeout` with
  a partial report.
- Code that is slow without being large: some dict shapes take time
  quadratic in their size within the step limit. Count such work as
  steps.
- A chain of about 330,000 nested values (`a = [a]` in a loop) overflows
  the stack when the evaluator frees it on an 8 MB stack; the command line
  runs on a 512 MB thread, the browser simulator restarts its worker after
  the trap. Free such values in a loop.
- The 200-level limit on source nesting also skips a valid file with one
  expression of more than 200 chained operators (generated tables); count
  operator chains by what the parser really needs.
- An int beyond 64 bits where the evaluator needs a machine int (an index,
  a `range` argument, `date(2**63, 1, 1)`) is unknown or raises a
  `TypeError` with a wording CPython does not use; `-Counter()` is not
  modeled.
- The hash-based Content-Security-Policy is checked in Chromium only, and
  the paths of the output-directory checks are not tested on Windows
  beyond the end-to-end run.
- Bidirectional and invisible Unicode characters in source and values are
  shown as they are; mark them, as code review tools do.
- The macOS arm64 wheel is cross-compiled and checked, not run (GitHub's
  arm64 runners are often unavailable); the others run `--version` in the
  release workflow, and CI analyzes a small repository on macOS and
  Windows.
- The coverage badge in the README is static; publish the figure from CI
  to a badge endpoint. CI fails below 75% line coverage.
- `src/languages/python/eval.rs` (about 12,000 lines) and `tests/cli.rs`
  (about 6,000) are hard to review; split them by topic.

## Report and UI

- Redesign of the report UI.
- Scenario editor: fields start empty with a red "number expected"; prefill
  them from defaults, annotations or the first Explore case, and pick the
  field type from the annotation (not always `float`).
- Stub list in the editor: show only calls the chosen entry really reaches,
  and say which are optional.
- Explore table: a "real call" option is shown for stubs of calls whose
  result was unknown; explain stub values as assumptions next to each case.
- Report size: tens of MB for helpers with hundreds of callers; compress
  embedded data or load parts on demand.
- Summary page for the whole pull request: what changed, what Explore found,
  what stayed unknown and why.

## Simulation (each item turns UNKNOWN into values)

Unknown cases are 43.6% on the regression suite (153 repositories, 446
pull requests; it was 63.7% at the start), 44.1% on the 110 libraries of
the fifth pilot and 48.0% on the 1,000 repositories of the sixth; the
goal is 30%. The sixth pilot ranks the first reason a run became unknown
(explored cases, repositories):

- Boundary calls without a stub (64k, 352) and names that are neither
  locals nor module constants (63k, 409; mostly `import torch` inside a
  function): since the external values of the release after 0.6.0 these
  no longer stop a run. What is left is every use that needs the real
  value. Next steps: compare the sequence of outside calls between the
  versions (an "effects changed" result), and the same treatment for
  objects of classes the simulation cannot build.
- Decorators `@X(args)` from outside the analyzed code (39k, 142).
  Running the function as if undecorated would be wrong for decorators
  that change behavior (`lru_cache` is harmless, `retry` or `validator`
  is not): this needs a decision on which decorators count as
  transparent.
  Decorators of the analyzed code that give back the function they are
  given no longer stop a run; a method that does (`@app.command()` on a
  module-level object) and a decorator with a branch that returns
  something else still do.
- Methods that need an object Explore cannot build (29k, 201).
  `super().__init__` into a base class outside the analyzed code (20k,
  108) no longer stops a run since the release after 0.6.0.
- Unresolved (26k, 260) and several possible (15k, 109) call targets.
- Unknown comparisons (17k, 203) and module-level values that may change
  at import time (15k, 128).
- A callee that stops early and may change a mutable object it received:
  the mutation analysis is conservative about objects passed to calls it
  cannot resolve.
- Iterating a set where order matters: CPython's hash order (and string
  hash randomization) would have to be modeled; order-independent set
  operations are simulated.

- Generator `send()`/`throw()`; `@contextmanager` in a `with` of several
  items or through `ExitStack` (a one-item `with`, an Explore entry and
  lazily run stateful generators are simulated).
- Methods built by factories at class level (`visit_Add = binop("+")` in
  jinja).
- Module-level caches filled at import by code that is not a constructor
  call with constant arguments.
- Exception objects for the remaining errors the evaluator raises itself
  (those whose wording is not yet checked against CPython), and attributes
  set by custom exception constructors beyond `args`.
- Aware datetimes and `tzinfo` subclasses (dateutil).
- `getattr` on str and other builtin values, `hasattr` beyond objects.
- More of the standard library: `fractions.Fraction`,
  `urllib.parse`, `pathlib.Path`, `array`; `sort_keys` with keys of mixed
  kinds (CPython's error text depends on its sort's comparison order).
- `asyncio` beyond `sleep` and the primitives of one task (`gather`,
  tasks), `async for`.
- Subclasses of builtin types (`class S(str)`), `__mro__`, classes defined
  inside functions, `setattr` on classes, `__getattr__`.
- Descriptors: `__delete__`, `property(fget)` assigned in a class body
  (read as an outside value), `obj.__dict__` beyond lookups by name,
  and a class attribute whose call gives an unknown value (an assignment
  to it is stored as if it were no descriptor).
- Class bodies: a class defined in both branches of an `if` (its attributes
  are outside values), names deleted by the body (`del i`, `except E as
  err`), the same statements in the body of an enum, and a module-level
  container that a function called by the body changes (`handler =
  note("made")` where `note` appends to `SEEN`): readers of `SEEN` are not
  found when the argument changes.
- Explore builds a str for parameters used as `pathlib.Path` or as a
  dict through an attribute (`self.cfg.get(...)` on a stub result):
  `str.get()/exists()/resolve() with these arguments` in the sixth pilot.
- `id()`, `dir()`, `vars()`, `open()` and `input()` stay unknown (the
  sixth pilot: about 5,000 cases).

## Explore

- Parameters typed with classes whose constructors take other complex
  objects (click's and flask's `Context`, httpx's `Client`): build them
  recursively. Explore can already generate bounded field-based inputs for
  some plain method receivers with unchanged initialization.
- Functions added or removed by the change: show sample outputs of the one
  version instead of skipping them.
- Add a per-run time budget in the browser. Large grids now sample pairs
  within the existing case budget.
- PyCG's call graph dominates the time on large repositories (3 of 446
  runs of the regression suite and 49 of 1,852 runs of the sixth pilot hit
  the time limit): cache it per commit or build it only for the modules a
  change reaches.
- Extend caller replay to receiver fields, local aliases, more argument
  expressions, and recursive call groups.
- Mined inputs: also mine instance-method calls whose receiver class is
  known (`Thing(...).method(1)`), fixture return values, and non-literal
  arguments built from constructors with literal arguments.

## Analysis

- Ambiguous call targets: pick by the receiver's runtime class when it is
  known.
- Other languages through adapters (the SDD's long-term goal).

## Quality

- Raise line coverage of the evaluator and exploration with more CPython
  differential cases: add modules to `tests/batteries/` (each lists
  `CASES`; the test compares every case with CPython).
- The pilots run as a regression suite by hand (`scripts/pilot/`,
  docs/PILOT.md); run a small fixed part of it in CI.
- Resource-limit tests feed the analyzer hostile files by hand-written
  shapes; fuzz the parser and evaluator entry points (`cargo fuzz`).
