"""`pydantic.ValidationError`."""

import json

import pydantic


class ValidationError(ValueError):
    def __init__(self, title, errors):
        super().__init__()
        self.title = title
        self._errors = errors

    def error_count(self):
        return len(self._errors)

    def errors(self, *, include_url=True, include_context=True, include_input=True):
        found = []
        for e in self._errors:
            e = dict(e)
            if include_url:
                e["url"] = _url(e["type"])
            if not include_context:
                e.pop("ctx", None)
            if not include_input:
                e.pop("input", None)
            found.append(e)
        return found

    def json(self, *, indent=None, **options):
        found = self.errors(**options)
        if any(isinstance(e.get("ctx", {}).get("error"), Exception) for e in found):
            return pydantic.ValidationError.json(self, indent=indent, **options)
        if indent is None:
            return json.dumps(found, separators=(",", ":"), ensure_ascii=False)
        return json.dumps(found, indent=indent, ensure_ascii=False)

    def __str__(self):
        n = len(self._errors)
        lines = [f"{n} validation error{'' if n == 1 else 's'} for {self.title}"]
        for e in self._errors:
            if e["loc"]:
                lines.append(".".join([str(x) for x in e["loc"]]))
            value = e["input"]
            shown = repr(value)
            if len(shown) > 50:
                shown = shown[:25] + "..." + shown[-24:]
            kind = type(value).__name__
            lines.append(
                f"  {e['msg']} [type={e['type']}, input_value={shown}, input_type={kind}]"
            )
            lines.append(f"    For further information visit {_url(e['type'])}")
        return "\n".join(lines)

    def __repr__(self):
        return str(self)


def _url(kind):
    return f"https://errors.pydantic.dev/{pydantic.version.VERSION}/v/{kind}"
