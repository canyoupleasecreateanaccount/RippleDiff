"""`urllib.parse.urlsplit`, `urlparse`, `urlunsplit` and `urlunparse` of str
values, with the netloc attributes and `geturl()` of the results."""

import urllib.parse
from urllib.parse import urlparse, urlsplit, urlunparse, urlunsplit


def split(u):
    s = urlsplit(u)
    return (s, s.scheme, s.netloc, s.path, s.query, s.fragment, s.geturl())


def parse(u):
    p = urlparse(u)
    return (p, p.params, p.geturl(), p[2], len(p), tuple(p))


def netloc_parts(u):
    s = urlsplit(u)
    return (s.hostname, s.username, s.password, s.port)


def port_of(u):
    return urlparse(u).port


def module_call(u):
    return urllib.parse.urlsplit(u, scheme="ftp", allow_fragments=False)


def positional(u):
    return (urlsplit(u, "https"), urlparse(u, "", False))


def replaced(u):
    p = urlparse(u)
    q = p._replace(query="a=1", fragment="")
    return (q, q.geturl(), urlunparse(q), q.hostname)


def unsplit_parts(scheme, netloc, path):
    return (
        urlunsplit((scheme, netloc, path, "q", "f")),
        urlunsplit([scheme, netloc, path, "", ""]),
        urlunparse((scheme, netloc, path, "p", "", "")),
    )


def as_tuple(u):
    s = urlsplit(u)
    scheme, netloc, path, query, fragment = s
    return (s == (scheme, netloc, path, query, fragment), s[1], s[-1], type(s).__name__, isinstance(s, tuple), s._asdict())


def host_check(api_url):
    parsed = urlsplit(api_url)
    if parsed.hostname == "api.example.com":
        return "https://example.com"
    if parsed.netloc.startswith("api."):
        return parsed.scheme + "://" + parsed.netloc[4:]
    return api_url


def wrong_kind(u):
    return urlsplit(u)


def empty_kind(u):
    s = urlsplit(u)
    p = urlparse(u)
    return (s, p, s.hostname, p.port, s.geturl(), p.geturl(), type(s).__name__)


def mixed(u):
    return urlsplit(u, "https")


CASES = [
    ("split", ["http://user:pw@Host.COM:080/a;b/c;d?q=1#frag"]),
    ("split", ["localhost:8080"]),
    ("split", ["//host/path"]),
    ("split", ["mailto:a@b.c"]),
    ("split", ["1http://x"]),
    ("split", [" \thttp://x\n/y"]),
    ("split", ["HTTP://X/"]),
    ("split", [""]),
    ("split", ["http://h?x#y?z"]),
    ("split", ["file:///etc/hosts"]),
    ("split", ["http://[::1"]),
    ("split", ["svn+ssh://h/r"]),
    ("parse", ["http://h/p;a/b;c?q#f"]),
    ("parse", ["path;p"]),
    ("parse", ["mailto:x;y"]),
    ("parse", ["https://h/a;b"]),
    ("netloc_parts", ["http://u:p@Host.Example:8080/x"]),
    ("netloc_parts", ["http://@h"]),
    ("netloc_parts", ["http://a@b@c:1/"]),
    ("netloc_parts", ["http://h:"]),
    ("netloc_parts", ["relative/path"]),
    ("netloc_parts", ["http://user@h"]),
    ("port_of", ["http://h:abc"]),
    ("port_of", ["http://h:99999"]),
    ("port_of", ["http://h:65535"]),
    ("port_of", ["http://h:000000080"]),
    ("port_of", ["http://h:-1"]),
    ("module_call", ["http://h/p#f"]),
    ("module_call", ["p#f"]),
    ("positional", ["h/p#f"]),
    ("replaced", ["https://Example.org/x?y#z"]),
    ("unsplit_parts", ["http", "h", "p"]),
    ("unsplit_parts", ["http", "", "p"]),
    ("unsplit_parts", ["file", "", "/p"]),
    ("unsplit_parts", ["", "", "//p"]),
    ("unsplit_parts", ["x", "", ""]),
    ("as_tuple", ["https://h/p?q#f"]),
    ("host_check", ["https://API.example.com/v1"]),
    ("host_check", ["https://api.other.io"]),
    ("host_check", ["api.example.com"]),
    ("wrong_kind", [1]),
    ("wrong_kind", [[1]]),
    ("wrong_kind", [{"a": 1}]),
    ("wrong_kind", [True]),
    ("empty_kind", [None]),
    ("empty_kind", [0]),
    ("empty_kind", [False]),
    ("mixed", [None]),
    ("mixed", [2]),
]
