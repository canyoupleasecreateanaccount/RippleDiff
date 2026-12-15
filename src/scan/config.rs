//! What a change does to deployment configuration in YAML: Kubernetes
//! manifests, Helm values and templates, Compose files. Reported by kind:
//! resources (CPU, memory), replicas and autoscaling, probes and health
//! checks, timeouts and retries, environment variables, images.
//!
//! The YAML is read as parser events into a tree; aliases are not
//! expanded (a value written as `*name` is shown as that), so a file of
//! nested aliases cannot grow in memory. Helm template expressions
//! (`{{ .Values.x }}`) are kept as text and lines that are only template
//! directives are dropped, so most templates read as YAML.

use std::collections::BTreeMap;

use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::Marker;

use crate::git::ChangedFile;
use crate::model::{ConfigCategory, ConfigChange};

/// At most this many changes are listed per run.
pub const MAX_CHANGES: usize = 300;

/// Deeper YAML is not read (its values are left out).
const MAX_DEPTH: usize = 64;

/// At most this many leaf values are read per document.
const MAX_LEAVES: usize = 50_000;

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Scalar(String),
    Seq(Vec<Node>),
    Map(Vec<(String, Node)>),
    /// `*name`: not expanded.
    Alias,
    /// Past `MAX_DEPTH`.
    Deep,
}

/// Builds documents from parser events.
#[derive(Default)]
struct Builder {
    docs: Vec<Node>,
    /// Open collections, with the key a map waits a value for.
    stack: Vec<(Node, Option<String>)>,
    /// Depth of collections past `MAX_DEPTH`.
    skipped: usize,
}

impl Builder {
    fn push(&mut self, node: Node) {
        match self.stack.last_mut() {
            None => self.docs.push(node),
            Some((Node::Seq(items), _)) => items.push(node),
            Some((Node::Map(entries), key)) => match key.take() {
                None => {
                    // A key: scalars name it; others are written `?`.
                    let k = match node {
                        Node::Scalar(s) => s,
                        _ => "?".to_owned(),
                    };
                    *key = Some(k);
                }
                Some(k) => entries.push((k, node)),
            },
            Some(_) => {}
        }
    }
}

impl MarkedEventReceiver for Builder {
    fn on_event(&mut self, ev: Event, _mark: Marker) {
        if self.skipped > 0 {
            match ev {
                Event::SequenceStart(..) | Event::MappingStart(..) => self.skipped += 1,
                Event::SequenceEnd | Event::MappingEnd => {
                    self.skipped -= 1;
                    if self.skipped == 0 {
                        self.push(Node::Deep);
                    }
                }
                _ => {}
            }
            return;
        }
        match ev {
            Event::Scalar(s, ..) => self.push(Node::Scalar(s)),
            Event::Alias(_) => self.push(Node::Alias),
            Event::SequenceStart(..) | Event::MappingStart(..) if self.stack.len() >= MAX_DEPTH => {
                self.skipped = 1;
            }
            Event::SequenceStart(..) => self.stack.push((Node::Seq(Vec::new()), None)),
            Event::MappingStart(..) => self.stack.push((Node::Map(Vec::new()), None)),
            Event::SequenceEnd | Event::MappingEnd => {
                if let Some((node, _)) = self.stack.pop() {
                    self.push(node);
                }
            }
            _ => {}
        }
    }
}

/// Template expressions become text: `{{ .Values.x }}` reads `«.Values.x»`.
const OPEN: char = '«';
const CLOSE: char = '»';

/// A Helm template as YAML: lines that are only directives are dropped,
/// expressions in others become plain text.
fn untemplate(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("{{") && t.ends_with("}}") && t.matches("{{").count() == 1 {
            continue;
        }
        let mut rest = line;
        while let Some(at) = rest.find("{{") {
            out.push_str(&rest[..at]);
            let Some(end) = rest[at..].find("}}") else {
                break;
            };
            let expr = rest[at + 2..at + end].trim_matches('-').trim();
            out.push(OPEN);
            out.push_str(&expr.replace(['#', ':'], " "));
            out.push(CLOSE);
            rest = &rest[at + end + 2..];
        }
        out.push_str(rest);
        out.push('\n');
    }
    out
}

/// `«.Values.x»` back to `{{ .Values.x }}`.
fn retemplate(v: &str) -> String {
    v.replace(OPEN, "{{ ").replace(CLOSE, " }}")
}

/// The documents of a YAML text, or `None` when it is not YAML.
fn parse(text: &str) -> Option<Vec<Node>> {
    let templated = text.contains("{{");
    let source = if templated {
        untemplate(text)
    } else {
        text.to_owned()
    };
    let mut b = Builder::default();
    Parser::new_from_str(&source).load(&mut b, true).ok()?;
    Some(b.docs)
}

fn get<'a>(node: &'a Node, key: &str) -> Option<&'a Node> {
    match node {
        Node::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn scalar<'a>(node: &'a Node, key: &str) -> Option<&'a str> {
    match get(node, key)? {
        Node::Scalar(s) => Some(s.as_str()),
        _ => None,
    }
}

/// `Deployment/api` for a manifest; `None` for other documents.
fn resource(doc: &Node) -> Option<String> {
    let kind = scalar(doc, "kind")?;
    let name = get(doc, "metadata")
        .and_then(|m| scalar(m, "name"))
        .unwrap_or("?");
    Some(format!("{kind}/{}", retemplate(name)))
}

/// Keys that name list items: `containers[app]`, `env[LOG_LEVEL]`.
const ITEM_NAMES: [&str; 3] = ["name", "key", "mountPath"];

/// Leaf values of a document by path.
fn flatten(node: &Node, path: &mut Vec<String>, out: &mut BTreeMap<String, String>) {
    if out.len() >= MAX_LEAVES {
        return;
    }
    match node {
        Node::Scalar(s) => {
            out.entry(path.join(".")).or_insert_with(|| retemplate(s));
        }
        Node::Alias => {
            out.entry(path.join("."))
                .or_insert_with(|| "*alias".to_owned());
        }
        Node::Deep => {}
        Node::Map(entries) => {
            for (k, v) in entries {
                path.push(k.replace('.', "\\."));
                flatten(v, path, out);
                path.pop();
            }
        }
        Node::Seq(items) => {
            let parent = path.pop().unwrap_or_default();
            for (i, item) in items.iter().enumerate() {
                // `- name: X` items are named by their name, `- KEY=VALUE`
                // items (Compose `environment`) by their key.
                let named = ITEM_NAMES
                    .iter()
                    .find_map(|k| scalar(item, k))
                    .map(|n| (retemplate(n), item));
                match (named, item) {
                    (Some((n, item)), _) => {
                        path.push(format!("{parent}[{n}]"));
                        flatten(item, path, out);
                    }
                    (None, Node::Scalar(s)) if env_key(&parent) && s.contains('=') => {
                        let (k, v) = s.split_once('=').expect("checked");
                        path.push(format!("{parent}[{k}]"));
                        out.entry(path.join(".")).or_insert_with(|| retemplate(v));
                    }
                    _ => {
                        path.push(format!("{parent}[{i}]"));
                        flatten(item, path, out);
                    }
                }
                path.pop();
            }
            path.push(parent);
        }
    }
}

fn env_key(segment: &str) -> bool {
    let s = segment.to_ascii_lowercase();
    let s = s.split('[').next().unwrap_or(&s);
    matches!(
        s,
        "env"
            | "environment"
            | "envfrom"
            | "envvars"
            | "env_vars"
            | "extraenv"
            | "extraenvvars"
            | "extra_env"
    ) || s.ends_with("_env")
        || s.ends_with("-env")
}

/// The segments of a path, lowercased, without item names.
fn segments(path: &str) -> Vec<String> {
    path.split('.')
        .map(|s| s.split('[').next().unwrap_or(s).to_ascii_lowercase())
        .collect()
}

/// What a value at `path` configures, if it is one of the kinds reported.
fn category(path: &str) -> Option<ConfigCategory> {
    let segs = segments(path);
    let leaf = segs.last().map(String::as_str).unwrap_or("");
    let any = |f: &dyn Fn(&str) -> bool| segs.iter().any(|s| f(s));
    if any(&|s| s.ends_with("probe") || s == "healthcheck") {
        return Some(ConfigCategory::Probes);
    }
    if any(&|s| s == "resources")
        || matches!(
            leaf,
            "mem_limit" | "mem_reservation" | "memswap_limit" | "cpus" | "cpu_shares" | "shm_size"
        )
        || (any(&|s| s == "limits" || s == "requests")
            && matches!(
                leaf,
                "cpu" | "memory" | "ephemeral-storage" | "nvidia\\.com/gpu"
            ))
    {
        return Some(ConfigCategory::Resources);
    }
    if matches!(
        leaf,
        "replicas"
            | "replicacount"
            | "minreplicas"
            | "maxreplicas"
            | "parallelism"
            | "completions"
            | "minavailable"
            | "maxunavailable"
            | "maxsurge"
            | "targetcpuutilizationpercentage"
            | "targetmemoryutilizationpercentage"
            | "averageutilization"
            | "workers"
            | "concurrency"
    ) || any(&|s| s == "autoscaling" || s == "hpa")
    {
        return Some(ConfigCategory::Replicas);
    }
    if [
        "timeout",
        "deadline",
        "grace",
        "ttl",
        "retries",
        "retry",
        "backoff",
        "interval",
        "keepalive",
    ]
    .iter()
    .any(|w| leaf.contains(w))
    {
        return Some(ConfigCategory::Timeouts);
    }
    if segs[..segs.len().saturating_sub(1)]
        .iter()
        .any(|s| env_key(s))
        || env_key(leaf)
    {
        return Some(ConfigCategory::Env);
    }
    if leaf == "image"
        || (leaf == "tag" && any(&|s| s == "image"))
        || (leaf == "repository" && any(&|s| s == "image"))
    {
        return Some(ConfigCategory::Image);
    }
    None
}

/// Environment variables whose values are not shown.
fn secret_name(path: &str) -> bool {
    let p = path.to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "PRIVATE",
        "DSN",
    ]
    .iter()
    .any(|w| p.contains(w))
        && !p.ends_with("SECRETKEYREF.NAME")
        && !p.ends_with("SECRETKEYREF.KEY")
}

/// A quantity (`500m`, `1Gi`, `30s`, `3`) as a number, to tell whether a
/// value went up or down. `m` is a thousandth for resources and a minute
/// for times.
fn quantity(v: &str, category: ConfigCategory) -> Option<f64> {
    let v = v.trim().trim_matches(['"', '\'']);
    let split = v
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+'))
        .unwrap_or(v.len());
    let (num, unit) = v.split_at(split);
    let n: f64 = num.parse().ok()?;
    let scale = match (unit, category) {
        ("", _) => 1.0,
        ("m", ConfigCategory::Resources) => 1e-3,
        ("k" | "K", _) => 1e3,
        ("M", _) => 1e6,
        ("G", _) => 1e9,
        ("T", _) => 1e12,
        ("Ki", _) => 1024.0,
        ("Mi", _) => 1024f64.powi(2),
        ("Gi", _) => 1024f64.powi(3),
        ("Ti", _) => 1024f64.powi(4),
        ("ms", _) => 1e-3,
        ("s", _) => 1.0,
        ("m", _) => 60.0,
        ("h", _) => 3600.0,
        ("d", _) => 86400.0,
        _ => return None,
    };
    Some(n * scale)
}

/// Configuration changes between the YAML files of `files`, the files that
/// could not be read (path, why), and how many changes were left out past
/// `MAX_CHANGES`.
pub fn scan(files: &[ChangedFile]) -> (Vec<ConfigChange>, Vec<(String, String)>, usize) {
    let mut changes = Vec::new();
    let mut notes = Vec::new();
    let mut more = 0usize;
    for f in files {
        let lower = f.path.to_ascii_lowercase();
        if !(lower.ends_with(".yaml") || lower.ends_with(".yml")) {
            continue;
        }
        let read = |t: &Option<String>| -> Option<Vec<Node>> {
            match t {
                Some(t) => parse(t),
                None => Some(Vec::new()),
            }
        };
        let (Some(before), Some(after)) = (read(&f.before), read(&f.after)) else {
            notes.push((f.path.clone(), "could not be read as YAML".to_owned()));
            continue;
        };
        for (resource, old, new) in pair(&f.path, &before, &after) {
            let leaves = |doc: Option<&Node>| {
                let mut out = BTreeMap::new();
                if let Some(doc) = doc {
                    flatten(doc, &mut Vec::new(), &mut out);
                }
                out
            };
            let (old, new) = (leaves(old), leaves(new));
            let keys: std::collections::BTreeSet<&String> = old.keys().chain(new.keys()).collect();
            for key in keys {
                let (b, a) = (old.get(key), new.get(key));
                if b == a {
                    continue;
                }
                let Some(cat) = category(key) else { continue };
                if changes.len() >= MAX_CHANGES {
                    more += 1;
                    continue;
                }
                let change = match (b, a) {
                    (None, _) => "added",
                    (_, None) => "removed",
                    (Some(b), Some(a)) => match (quantity(b, cat), quantity(a, cat)) {
                        (Some(x), Some(y)) if y > x => "increased",
                        (Some(x), Some(y)) if y < x => "decreased",
                        _ => "changed",
                    },
                };
                let hide = cat == ConfigCategory::Env && secret_name(key);
                let show =
                    |v: Option<&String>| v.map(|v| if hide { "***".to_owned() } else { v.clone() });
                changes.push(ConfigChange {
                    path: f.path.clone(),
                    resource: resource.clone(),
                    category: cat,
                    key: key.replace("\\.", "."),
                    before: show(b),
                    after: show(a),
                    change: change.to_owned(),
                });
            }
        }
    }
    changes.sort();
    (changes, notes, more)
}

/// Documents of the two versions of a file, paired by resource when they
/// name one, else by position.
fn pair<'a>(
    path: &str,
    before: &'a [Node],
    after: &'a [Node],
) -> Vec<(String, Option<&'a Node>, Option<&'a Node>)> {
    let named = |docs: &'a [Node]| -> Option<BTreeMap<String, &'a Node>> {
        let mut out = BTreeMap::new();
        for d in docs {
            if out.insert(resource(d)?, d).is_some() {
                return None;
            }
        }
        Some(out)
    };
    if let (Some(b), Some(a)) = (named(before), named(after))
        && !(b.is_empty() && a.is_empty())
    {
        let keys: std::collections::BTreeSet<&String> = b.keys().chain(a.keys()).collect();
        return keys
            .into_iter()
            .map(|k| (k.clone(), b.get(k).copied(), a.get(k).copied()))
            .collect();
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    let n = before.len().max(after.len());
    (0..n)
        .map(|i| {
            let (b, a) = (before.get(i), after.get(i));
            let label = a.or(b).and_then(resource).unwrap_or_else(|| {
                if n == 1 {
                    name.to_owned()
                } else {
                    format!("{name} #{}", i + 1)
                }
            });
            (label, b, a)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, before: &str, after: &str) -> ChangedFile {
        ChangedFile {
            path: path.to_owned(),
            before: Some(before.to_owned()),
            after: Some(after.to_owned()),
        }
    }

    const DEPLOY: &str = "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: api\nspec:\n  replicas: 3\n  template:\n    spec:\n      terminationGracePeriodSeconds: 30\n      containers:\n        - name: app\n          image: app:1.2\n          env:\n            - name: LOG_LEVEL\n              value: info\n            - name: API_TOKEN\n              value: abc\n          resources:\n            limits:\n              memory: 512Mi\n              cpu: 500m\n          readinessProbe:\n            periodSeconds: 10\n---\nkind: Service\nmetadata:\n  name: api\nspec:\n  port: 80\n";

    #[test]
    fn manifest_changes_are_reported_by_kind() {
        let after = DEPLOY
            .replace("replicas: 3", "replicas: 1")
            .replace("memory: 512Mi", "memory: 1Gi")
            .replace("cpu: 500m", "cpu: 250m")
            .replace("periodSeconds: 10", "periodSeconds: 5")
            .replace("Seconds: 30", "Seconds: 60")
            .replace("value: info", "value: debug")
            .replace("value: abc", "value: xyz")
            .replace("app:1.2", "app:1.3")
            .replace("port: 80", "port: 81");
        let (changes, notes, more) = scan(&[file("k8s/api.yaml", DEPLOY, &after)]);
        assert!(notes.is_empty() && more == 0);
        type Row<'a> = (
            String,
            ConfigCategory,
            &'a str,
            Option<&'a str>,
            Option<&'a str>,
        );
        let got: Vec<Row> = changes
            .iter()
            .map(|c| {
                (
                    c.key.clone(),
                    c.category,
                    c.change.as_str(),
                    c.before.as_deref(),
                    c.after.as_deref(),
                )
            })
            .collect();
        let c = "spec.template.spec.containers[app]";
        assert_eq!(
            got,
            [
                (
                    "spec.replicas".to_owned(),
                    ConfigCategory::Replicas,
                    "decreased",
                    Some("3"),
                    Some("1")
                ),
                (
                    format!("{c}.env[API_TOKEN].value"),
                    ConfigCategory::Env,
                    "changed",
                    Some("***"),
                    Some("***")
                ),
                (
                    format!("{c}.env[LOG_LEVEL].value"),
                    ConfigCategory::Env,
                    "changed",
                    Some("info"),
                    Some("debug")
                ),
                (
                    format!("{c}.image"),
                    ConfigCategory::Image,
                    "changed",
                    Some("app:1.2"),
                    Some("app:1.3")
                ),
                (
                    format!("{c}.readinessProbe.periodSeconds"),
                    ConfigCategory::Probes,
                    "decreased",
                    Some("10"),
                    Some("5")
                ),
                (
                    format!("{c}.resources.limits.cpu"),
                    ConfigCategory::Resources,
                    "decreased",
                    Some("500m"),
                    Some("250m")
                ),
                (
                    format!("{c}.resources.limits.memory"),
                    ConfigCategory::Resources,
                    "increased",
                    Some("512Mi"),
                    Some("1Gi")
                ),
                (
                    "spec.template.spec.terminationGracePeriodSeconds".to_owned(),
                    ConfigCategory::Timeouts,
                    "increased",
                    Some("30"),
                    Some("60")
                ),
            ]
        );
        assert!(changes.iter().all(|c| c.resource == "Deployment/api"));
    }

    #[test]
    fn helm_templates_and_values_read() {
        let before = "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: {{ include \"x.fullname\" . }}\n  labels:\n    {{- include \"x.labels\" . | nindent 4 }}\nspec:\n  replicas: {{ .Values.replicaCount }}\n  template:\n    spec:\n      containers:\n        - name: app\n          {{- if .Values.probe }}\n          livenessProbe:\n            timeoutSeconds: 1\n          {{- end }}\n";
        let after = before
            .replace("{{ .Values.replicaCount }}", "2")
            .replace("timeoutSeconds: 1", "timeoutSeconds: 3");
        let (changes, notes, _) = scan(&[file("chart/templates/deploy.yaml", before, &after)]);
        assert!(notes.is_empty(), "{notes:?}");
        let got: Vec<(&str, Option<&str>, Option<&str>)> = changes
            .iter()
            .map(|c| (c.key.as_str(), c.before.as_deref(), c.after.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "spec.replicas",
                    Some("{{ .Values.replicaCount }}"),
                    Some("2")
                ),
                (
                    "spec.template.spec.containers[app].livenessProbe.timeoutSeconds",
                    Some("1"),
                    Some("3")
                ),
            ]
        );
        assert_eq!(
            changes[0].resource,
            "Deployment/{{ include \"x.fullname\" . }}"
        );
        let values = "replicaCount: 1\nresources:\n  limits:\n    memory: 256Mi\nenv:\n  DB_PASSWORD: a\n  MODE: x\n";
        let after = values
            .replace("256Mi", "128Mi")
            .replace("MODE: x", "MODE: y")
            .replace("a\n", "b\n")
            .replace("replicaCount: 1", "replicaCount: 4");
        let (changes, _, _) = scan(&[file("chart/values.yaml", values, &after)]);
        let got: Vec<(&str, ConfigCategory, Option<&str>)> = changes
            .iter()
            .map(|c| (c.key.as_str(), c.category, c.after.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("env.DB_PASSWORD", ConfigCategory::Env, Some("***")),
                ("env.MODE", ConfigCategory::Env, Some("y")),
                ("replicaCount", ConfigCategory::Replicas, Some("4")),
                (
                    "resources.limits.memory",
                    ConfigCategory::Resources,
                    Some("128Mi")
                ),
            ]
        );
        assert!(changes.iter().all(|c| c.resource == "values.yaml"));
    }

    #[test]
    fn compose_and_aliases() {
        let before = "services:\n  web:\n    environment:\n      - MODE=prod\n    healthcheck:\n      timeout: 5s\n    deploy:\n      replicas: 2\n";
        let after = before.replace("MODE=prod", "MODE=dev").replace("5s", "10s");
        let (changes, _, _) = scan(&[file("docker-compose.yml", before, &after)]);
        let got: Vec<(&str, &str)> = changes
            .iter()
            .map(|c| (c.key.as_str(), c.change.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("services.web.environment[MODE]", "changed"),
                ("services.web.healthcheck.timeout", "increased")
            ]
        );
        // Nested aliases are not expanded.
        let mut bomb = String::from("a: &a [x, x, x, x, x, x, x, x, x, x]\n");
        for i in 1..30 {
            bomb.push_str(&format!("a{i}: &a{i} [*a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}]\n", p = if i == 1 { String::new() } else { (i - 1).to_string() }));
        }
        let (changes, notes, _) = scan(&[file("bomb.yaml", "x: 1\n", &bomb)]);
        assert!(changes.is_empty() && notes.is_empty());
        let (_, notes, _) = scan(&[file("bad.yaml", "a: [", "a: 1\n")]);
        assert_eq!(
            notes,
            [(
                "bad.yaml".to_owned(),
                "could not be read as YAML".to_owned()
            )]
        );
    }
}
