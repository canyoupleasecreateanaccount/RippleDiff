"""`pydantic.BaseModel`, for the models whose fields and options are known.

The functions with an underscore are the simulation's own."""

import json

import pydantic


class ValidationInfo:
    def __init__(self, data, field_name, context):
        self.config = None
        self.context = context
        self.data = data
        self.field_name = field_name or None
        self.mode = "python"

    def __repr__(self):
        shown = [f"{name}={getattr(self, name)!r}" for name in ("config", "context", "data")]
        return f"ValidationInfo({', '.join(shown)}, field_name={self.field_name!r})"


class BaseModel:
    def __init__(self, /, **data):
        _made(self, data)

    @classmethod
    def model_validate(cls, obj, *, strict=None, from_attributes=None, context=None, **options):
        if strict or options:
            return pydantic.TypeAdapter(cls).validate_python(
                obj, strict=strict, from_attributes=from_attributes, context=context, **options
            )
        return _validated(cls, obj, from_attributes, context)

    @classmethod
    def parse_obj(cls, obj):
        return _validated(cls, obj, None, None)

    @classmethod
    def from_orm(cls, obj):
        return _validated(cls, obj, True, None)

    @classmethod
    def model_validate_json(cls, json_data, *, strict=None, context=None, **options):
        if strict or options:
            return pydantic.TypeAdapter(cls).validate_json(
                json_data, strict=strict, context=context, **options
            )
        try:
            data = json.loads(json_data)
        except json.JSONDecodeError as e:
            told = pydantic.TypeAdapter(object).validate_json(json_data)
            found = {
                "type": "json_invalid",
                "loc": (),
                "msg": f"Invalid JSON: {told}",
                "input": json_data,
                "ctx": {"error": told},
            }
            raise pydantic.ValidationError(cls.__name__, [found]) from e
        return _validated(cls, data, None, context)

    @classmethod
    def parse_raw(cls, b, **options):
        if options:
            return pydantic.BaseModel.parse_raw(cls, b, **options)
        return cls.model_validate_json(b)

    @classmethod
    def model_construct(cls, _fields_set=None, **values):
        return _built(cls, _fields_set, values)

    @classmethod
    def construct(cls, _fields_set=None, **values):
        return _built(cls, _fields_set, values)

    @classmethod
    def model_rebuild(cls, **options):
        return None

    @classmethod
    def update_forward_refs(cls, **names):
        return None

    @classmethod
    def model_json_schema(cls, *args, **options):
        return pydantic.TypeAdapter(cls).json_schema(*args, **options)

    @classmethod
    def schema(cls, *args, **options):
        return pydantic.TypeAdapter(cls).json_schema(*args, **options)

    def model_post_init(self, context, /):
        pass

    @property
    def model_fields_set(self):
        return _given(self)

    @property
    def __fields_set__(self):
        return _given(self)

    @property
    def model_extra(self):
        return _more(self)

    def model_dump(
        self,
        *,
        mode="python",
        include=None,
        exclude=None,
        context=None,
        by_alias=None,
        exclude_unset=False,
        exclude_defaults=False,
        exclude_none=False,
        round_trip=False,
        warnings=True,
        **options,
    ):
        if options or context is not None or round_trip:
            return pydantic.BaseModel.model_dump(self, mode=mode, context=context, **options)
        return _dumped(
            self,
            mode,
            include,
            exclude,
            by_alias,
            (exclude_unset, exclude_defaults, exclude_none),
        )

    def dict(
        self,
        *,
        include=None,
        exclude=None,
        by_alias=False,
        exclude_unset=False,
        exclude_defaults=False,
        exclude_none=False,
    ):
        return _dumped(
            self,
            "python",
            include,
            exclude,
            by_alias,
            (exclude_unset, exclude_defaults, exclude_none),
        )

    def model_dump_json(self, *, indent=None, ensure_ascii=False, **options):
        data = self.model_dump(mode="json", **options)
        if indent is None:
            return json.dumps(data, separators=(",", ":"), ensure_ascii=ensure_ascii)
        return json.dumps(data, indent=indent, ensure_ascii=ensure_ascii)

    def json(self, **options):
        if _either(self):
            return pydantic.BaseModel.json(self, **options)
        return self.model_dump_json(**options)

    def model_copy(self, *, update=None, deep=False):
        return _copied(self, update, deep)

    def copy(self, *, include=None, exclude=None, update=None, deep=False):
        if include is not None or exclude is not None:
            return pydantic.BaseModel.copy(
                self, include=include, exclude=exclude, update=update, deep=deep
            )
        return _copied(self, update, deep)

    def __iter__(self):
        yield from _items(self)

    def __eq__(self, other):
        if not isinstance(other, BaseModel):
            return NotImplemented
        return type(self) is type(other) and _state(self) == _state(other)

    def __repr__(self):
        shown = ", ".join([f"{name}={value!r}" for name, value in self.__repr_args__()])
        return f"{self.__repr_name__()}({shown})"

    def __str__(self):
        return " ".join([f"{name}={value!r}" for name, value in self.__repr_args__()])

    def __repr_name__(self):
        return type(self).__name__

    def __repr_args__(self):
        return _shown(self)


def _made(model, data): ...


def _validated(cls, data, from_attributes, context): ...


def _built(cls, given, values): ...


def _given(model): ...


def _more(model): ...


def _either(model): ...


def _dumped(model, mode, include, exclude, by_alias, without): ...


def _copied(model, update, deep): ...


def _items(model): ...


def _state(model): ...


def _shown(model): ...
