//! Packages installed in the repository (a virtual environment committed by
//! accident, `node_modules`): files nobody wrote there, thousands of them,
//! which the code of the project imports as it does any other package.

use std::collections::{BTreeMap, BTreeSet};

/// Directories that only hold what a package manager put there.
const BY_NAME: [&str; 4] = [
    "__pypackages__",
    "dist-packages",
    "node_modules",
    "site-packages",
];

/// The directories of installed packages of one tree.
#[derive(Debug, Clone, Default)]
pub struct Installed {
    /// Virtual environments: they have a `pyvenv.cfg`.
    environments: BTreeSet<String>,
    /// The source root: a directory that holds it is analyzed.
    root: String,
}

/// What was left out of the snapshot: by directory, the `.py` files and
/// their objects.
pub type LeftOut = BTreeMap<String, BTreeMap<String, String>>;

impl Installed {
    pub fn of<'p>(paths: impl Iterator<Item = &'p str>, root: &str) -> Self {
        let environments = paths.filter_map(|p| p.strip_suffix("/pyvenv.cfg"));
        Installed {
            environments: environments.map(str::to_owned).collect(),
            root: root.trim_matches('/').to_owned(),
        }
    }

    /// The directory of installed packages that has the file.
    pub fn dir_of<'p>(&self, path: &'p str) -> Option<&'p str> {
        let holds_root = |dir: &str| {
            self.root == dir
                || self
                    .root
                    .strip_prefix(dir)
                    .is_some_and(|r| r.starts_with('/'))
        };
        let mut from = 0;
        while let Some(at) = path[from..].find('/') {
            let end = from + at;
            let dir = &path[..end];
            let by_name = BY_NAME.contains(&&path[from..end]);
            if (by_name || self.environments.contains(dir)) && !holds_root(dir) {
                return Some(dir);
            }
            from = end + 1;
        }
        None
    }
}

/// The files that both versions have with another content.
pub fn changed(before: &LeftOut, after: &LeftOut) -> usize {
    let all = |v: &LeftOut| -> BTreeMap<String, String> {
        v.values()
            .flatten()
            .map(|(p, o)| (p.clone(), o.clone()))
            .collect()
    };
    let (b, a) = (all(before), all(after));
    b.iter()
        .filter(|(p, o)| a.get(*p).is_some_and(|x| x != *o))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories_of_installed_packages() {
        let paths = ["env/pyvenv.cfg", "app/m.py", "pyvenv.cfg"];
        let of = |root: &str| Installed::of(paths.into_iter(), root);
        let all = of(".");
        assert_eq!(all.dir_of("env/bin/run.py"), Some("env"));
        assert_eq!(
            all.dir_of("env/lib/python3.13/site-packages/a/b.py"),
            Some("env")
        );
        assert_eq!(
            all.dir_of("lib/python3.13/site-packages/a.py"),
            Some("lib/python3.13/site-packages")
        );
        assert_eq!(
            all.dir_of("web/node_modules/x/gyp/y.py"),
            Some("web/node_modules")
        );
        assert_eq!(all.dir_of("app/m.py"), None);
        assert_eq!(all.dir_of("site-packages.py"), None);
        assert_eq!(all.dir_of("environment/m.py"), None);
        // Named as the source root: that is what is to be analyzed.
        let named = of("deploy/site-packages/own");
        assert_eq!(named.dir_of("deploy/site-packages/own/m.py"), None);
        assert_eq!(named.dir_of("env/m.py"), Some("env"));
    }
}
