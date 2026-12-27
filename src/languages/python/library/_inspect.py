"""`inspect.Signature`, `inspect.Parameter` and `inspect.BoundArguments`."""

import inspect


class Parameter:
    POSITIONAL_ONLY = inspect._ParameterKind.POSITIONAL_ONLY
    POSITIONAL_OR_KEYWORD = inspect._ParameterKind.POSITIONAL_OR_KEYWORD
    VAR_POSITIONAL = inspect._ParameterKind.VAR_POSITIONAL
    KEYWORD_ONLY = inspect._ParameterKind.KEYWORD_ONLY
    VAR_KEYWORD = inspect._ParameterKind.VAR_KEYWORD
    empty = inspect._empty

    def __init__(self, name, kind, *, default=inspect._empty, annotation=inspect._empty):
        if default is not inspect._empty and kind in (self.VAR_POSITIONAL, self.VAR_KEYWORD):
            raise ValueError(f"{inspect.Parameter._described(kind)} parameters cannot have default values")
        if name is inspect._empty:
            raise ValueError("name is a required attribute for Parameter")
        if not isinstance(name, str):
            raise TypeError(f"name must be a str, not a {type(name).__name__}")
        if not name.isidentifier():
            raise ValueError(f"{name!r} is not a valid parameter name")
        self.name = name
        self.kind = kind
        self.default = default
        self.annotation = annotation

    def replace(
        self,
        *,
        name=inspect._void,
        kind=inspect._void,
        annotation=inspect._void,
        default=inspect._void,
    ):
        return inspect.Parameter(
            self.name if name is inspect._void else name,
            self.kind if kind is inspect._void else kind,
            default=self.default if default is inspect._void else default,
            annotation=self.annotation if annotation is inspect._void else annotation,
        )

    def __eq__(self, other):
        if self is other:
            return True
        if not isinstance(other, inspect.Parameter):
            return NotImplemented
        return (
            self.name == other.name
            and self.kind == other.kind
            and self.default == other.default
            and self.annotation == other.annotation
        )

    @staticmethod
    def _described(kind):
        return (
            "positional-only",
            "positional or keyword",
            "variadic positional",
            "keyword-only",
            "variadic keyword",
        )[kind]

    @staticmethod
    def _annotation_text(annotation):
        if getattr(annotation, "__module__", None) == "typing":
            return repr(annotation).replace("typing.", "")
        if isinstance(annotation, type):
            if annotation.__module__ == "builtins":
                return annotation.__qualname__
            return annotation.__module__ + "." + annotation.__qualname__
        return repr(annotation)

    def __hash__(self):
        return hash((self.name, self.kind, self.annotation, self.default))

    def __str__(self):
        text = self.name
        if self.annotation is not inspect._empty:
            text = f"{text}: {inspect.Parameter._annotation_text(self.annotation)}"
            if self.default is not inspect._empty:
                text = f"{text} = {self.default!r}"
        elif self.default is not inspect._empty:
            text = f"{text}={self.default!r}"
        if self.kind == inspect.Parameter.VAR_POSITIONAL:
            return "*" + text
        if self.kind == inspect.Parameter.VAR_KEYWORD:
            return "**" + text
        return text

    def __repr__(self):
        return f'<Parameter "{self}">'


class BoundArguments:
    def __init__(self, signature, arguments):
        self.arguments = arguments
        self.signature = signature

    @property
    def args(self):
        given = []
        for name, param in self.signature.parameters.items():
            if param.kind in (inspect.Parameter.VAR_KEYWORD, inspect.Parameter.KEYWORD_ONLY):
                break
            if name not in self.arguments:
                break
            if param.kind == inspect.Parameter.VAR_POSITIONAL:
                given.extend(self.arguments[name])
            else:
                given.append(self.arguments[name])
        return tuple(given)

    @property
    def kwargs(self):
        given = {}
        started = False
        for name, param in self.signature.parameters.items():
            if not started:
                if param.kind in (inspect.Parameter.VAR_KEYWORD, inspect.Parameter.KEYWORD_ONLY):
                    started = True
                elif name not in self.arguments:
                    started = True
                    continue
            if not started or name not in self.arguments:
                continue
            if param.kind == inspect.Parameter.VAR_KEYWORD:
                given.update(self.arguments[name])
            else:
                given[name] = self.arguments[name]
        return given

    def apply_defaults(self):
        filled = {}
        for name, param in self.signature.parameters.items():
            if name in self.arguments:
                filled[name] = self.arguments[name]
            elif param.default is not inspect._empty:
                filled[name] = param.default
            elif param.kind == inspect.Parameter.VAR_POSITIONAL:
                filled[name] = ()
            elif param.kind == inspect.Parameter.VAR_KEYWORD:
                filled[name] = {}
        self.arguments = filled

    def __eq__(self, other):
        if self is other:
            return True
        if not isinstance(other, inspect.BoundArguments):
            return NotImplemented
        return self.signature == other.signature and self.arguments == other.arguments

    __hash__ = None

    def __repr__(self):
        given = [f"{name}={value!r}" for name, value in self.arguments.items()]
        return f"<BoundArguments ({', '.join(given)})>"


class Signature:
    empty = inspect._empty

    def __init__(self, parameters=None, *, return_annotation=inspect._empty):
        named = {}
        last = inspect.Parameter.POSITIONAL_ONLY
        defaults = False
        for param in parameters or ():
            if param.kind < last:
                raise ValueError(
                    f"wrong parameter order: {inspect.Parameter._described(last)} parameter before "
                    f"{inspect.Parameter._described(param.kind)} parameter"
                )
            if param.kind > last:
                last = param.kind
            if param.kind in (inspect.Parameter.POSITIONAL_ONLY, inspect.Parameter.POSITIONAL_OR_KEYWORD):
                if param.default is not inspect._empty:
                    defaults = True
                elif defaults:
                    raise ValueError("non-default argument follows default argument")
            if param.name in named:
                raise ValueError(f"duplicate parameter name: {param.name!r}")
            named[param.name] = param
        self.parameters = named
        self.return_annotation = return_annotation

    def replace(self, *, parameters=inspect._void, return_annotation=inspect._void):
        return inspect.Signature(
            self.parameters.values() if parameters is inspect._void else parameters,
            return_annotation=(
                self.return_annotation if return_annotation is inspect._void else return_annotation
            ),
        )

    def __eq__(self, other):
        if self is other:
            return True
        if not isinstance(other, inspect.Signature):
            return NotImplemented
        if self.return_annotation != other.return_annotation:
            return False
        mine, theirs = self.parameters, other.parameters
        by_name = inspect.Parameter.KEYWORD_ONLY
        return [p for p in mine.values() if p.kind != by_name] == [
            p for p in theirs.values() if p.kind != by_name
        ] and {n: p for n, p in mine.items() if p.kind == by_name} == {
            n: p for n, p in theirs.items() if p.kind == by_name
        }

    def __str__(self):
        shown = []
        only_by_position = False
        star = True
        for param in self.parameters.values():
            if param.kind == inspect.Parameter.POSITIONAL_ONLY:
                only_by_position = True
            elif only_by_position:
                shown.append("/")
                only_by_position = False
            if param.kind == inspect.Parameter.VAR_POSITIONAL:
                star = False
            elif param.kind == inspect.Parameter.KEYWORD_ONLY and star:
                shown.append("*")
                star = False
            shown.append(str(param))
        if only_by_position:
            shown.append("/")
        text = f"({', '.join(shown)})"
        if self.return_annotation is not inspect._empty:
            text += f" -> {inspect.Parameter._annotation_text(self.return_annotation)}"
        return text

    def __repr__(self):
        return f"<Signature {self}>"

    def bind(self, /, *args, **kwargs):
        return self._given(args, kwargs, False)

    def bind_partial(self, /, *args, **kwargs):
        return self._given(args, kwargs, True)

    def _given(self, args, kwargs, partial):
        found = {}
        params = list(self.parameters.values())
        only_by_position = []
        at = 0
        for i, value in enumerate(args):
            param = params[at] if at < len(params) else None
            if param is None or param.kind in (inspect.Parameter.VAR_KEYWORD, inspect.Parameter.KEYWORD_ONLY):
                raise TypeError("too many positional arguments")
            at += 1
            if param.kind == inspect.Parameter.VAR_POSITIONAL:
                found[param.name] = tuple(args[i:])
                break
            if param.name in kwargs and param.kind != inspect.Parameter.POSITIONAL_ONLY:
                raise TypeError(f"multiple values for argument {param.name!r}")
            found[param.name] = value
        else:
            while at < len(params):
                param = params[at]
                if param.kind == inspect.Parameter.VAR_POSITIONAL:
                    at += 1
                    break
                if param.name in kwargs:
                    if param.kind != inspect.Parameter.POSITIONAL_ONLY:
                        break
                    if param.default is inspect._empty:
                        raise TypeError(
                            f"missing a required positional-only argument: {param.name!r}"
                        )
                    only_by_position.append(param.name)
                    at += 1
                    continue
                if param.kind == inspect.Parameter.VAR_KEYWORD or param.default is not inspect._empty:
                    break
                if partial:
                    break
                if param.kind == inspect.Parameter.KEYWORD_ONLY:
                    raise TypeError(f"missing a required keyword-only argument: {param.name!r}")
                raise TypeError(f"missing a required argument: {param.name!r}")
        rest = None
        for param in params[at:]:
            if param.kind == inspect.Parameter.VAR_KEYWORD:
                rest = param
            elif param.kind == inspect.Parameter.VAR_POSITIONAL:
                continue
            elif param.name in kwargs:
                found[param.name] = kwargs.pop(param.name)
            elif not partial and param.default is inspect._empty:
                raise TypeError(f"missing a required argument: {param.name!r}")
        if kwargs:
            if rest is not None:
                found[rest.name] = kwargs
            elif only_by_position:
                raise TypeError(
                    "got some positional-only arguments passed as keyword arguments: "
                    f"{', '.join(only_by_position)!r}"
                )
            else:
                raise TypeError(f"got an unexpected keyword argument {next(iter(kwargs))!r}")
        return inspect.BoundArguments(self, found)
