//! Values of the libraries that are never `None`: nothing to ask about them
//! in `x is None`, and no cases spent on the answer that cannot be.

use super::stdlib_classes;
use super::stdlib_names::STDLIB_MODULES;

/// Calls that always give an object, each as a question names it without
/// the numbers of the calls.
const CALLS: &[&str] = &[
    "aiohttp.ClientSession",
    "argparse.ArgumentParser().add_argument_group",
    "argparse.ArgumentParser().add_mutually_exclusive_group",
    "argparse.ArgumentParser().add_subparsers",
    "argparse.ArgumentParser().parse_args",
    "argparse.ArgumentParser().parse_known_args",
    "asyncio.get_event_loop",
    "asyncio.get_running_loop",
    "asyncio.new_event_loop",
    "boto3.client",
    "boto3.resource",
    "csv.reader",
    "csv.writer",
    "datetime.date.fromisoformat",
    "datetime.date.today",
    "datetime.datetime.fromisoformat",
    "datetime.datetime.fromtimestamp",
    "datetime.datetime.now",
    "datetime.datetime.strptime",
    "datetime.datetime.today",
    "datetime.datetime.utcnow",
    "httpx.AsyncClient",
    "httpx.Client",
    "neo4j.GraphDatabase.driver",
    "requests.Session",
    "requests.session",
    "socket.socket",
    "sqlalchemy.create_engine",
    "sqlalchemy.orm.sessionmaker",
    "sqlite3.connect",
    "ssl.create_default_context",
    "subprocess.run",
    "tarfile.open",
    "threading.current_thread",
    "threading.main_thread",
    "time.monotonic",
    "time.perf_counter",
    "time.time",
    "torch.arange",
    "torch.cat",
    "torch.device",
    "torch.empty",
    "torch.eye",
    "torch.full",
    "torch.ones",
    "torch.rand",
    "torch.randn",
    "torch.reshape",
    "torch.stack",
    "torch.tensor",
    "torch.zeros",
    "uuid.uuid1",
    "uuid.uuid4",
];

/// Whether the value a question names `label` is an object of a class of
/// the libraries, or what a call of [`CALLS`] gives.
pub fn never_none(label: &str) -> bool {
    // An annotation `None` is given as `NoneType`.
    if let Some(rest) = label.strip_prefix("typing.get_type_hints(")
        && let Some((of, name)) = rest.split_once(")['")
    {
        return !of.contains('(')
            && name
                .strip_suffix("']")
                .is_some_and(|n| n.chars().all(|c| c.is_alphanumeric() || c == '_'));
    }
    // `typing.List[str]`.
    if let Some((name, rest)) = label.split_once('[')
        && let Some(name) = name.strip_prefix("typing.")
    {
        return rest.ends_with(']') && !rest[..rest.len() - 1].contains(']') && !name.contains('(');
    }
    let Some(called) = plain(label) else {
        return false;
    };
    let class = |name: &str| name.starts_with(|c: char| c.is_ascii_uppercase());
    let layer = |rest: &str| class(rest) && !rest.contains(['.', '(']);
    CALLS.contains(&called.as_str())
        || stdlib_classes::is_class(&called)
        || class_of_library(&called)
        || called.strip_prefix("torch.nn.").is_some_and(layer)
}

/// Whether `name` reads as a class of the standard library
/// (`threading.Thread`). The functions of `winreg` are written so too.
fn class_of_library(name: &str) -> bool {
    let (Some((root, _)), Some((_, last))) = (name.split_once('.'), name.rsplit_once('.')) else {
        return false;
    };
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    last.starts_with(|c: char| c.is_ascii_uppercase())
        && name.chars().all(word)
        && root != "winreg"
        && STDLIB_MODULES.contains(&root)
}

/// What is called in the last call of `label`, without the numbers of the
/// calls (`a.B()#1.c()#2` is `a.B().c`); `None` for a value that is not
/// what a call gives.
fn plain(label: &str) -> Option<String> {
    let mut out = String::with_capacity(label.len());
    let mut rest = label;
    while let Some(at) = rest.find('#') {
        out.push_str(&rest[..at]);
        rest = rest[at + 1..].trim_start_matches(|c: char| c.is_ascii_digit());
    }
    out.push_str(rest);
    out.strip_suffix("()").map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_of_the_libraries_are_never_none() {
        for label in [
            "argparse.ArgumentParser()#1",
            "argparse.ArgumentParser()#1.parse_args()#2",
            "datetime.datetime.now()#1",
            "threading.Thread()#3",
            "torch.nn.Linear()#1",
            "queue.Queue()#1",
            "typing.List[str]",
            "typing.get_type_hints(m.go)['size']",
        ] {
            assert!(never_none(label), "{label}");
        }
        for label in [
            "args",
            "argparse.ArgumentParser()#1.parse_args()#2.path",
            "importlib.util.find_spec()#1",
            "torch.nn.functional.pad()#1",
            "winreg.CloseKey()#1",
            "typing.get_args()#1[*]",
            "gdal.Open()#1",
            "requests.get()#1",
            "typing.get_type_hints(m.go)['size'].a",
        ] {
            assert!(!never_none(label), "{label}");
        }
        assert!(CALLS.is_sorted());
    }
}
