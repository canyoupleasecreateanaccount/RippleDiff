# Security policy

## Reporting a vulnerability

Please report security issues privately through GitHub's **private vulnerability reporting** for this repository (Security tab → "Report a vulnerability"). Do not open a public issue for a vulnerability. If private reporting is unavailable, open an issue asking for a contact without including details.

We aim to acknowledge reports within a few days. There is no bug bounty.

## Scope and threat model

RippleDiff analyzes untrusted pull requests, so these are in scope (see SDD §14):

- any way to make RippleDiff execute, import or install code from the analyzed repository;
- escaping the simulation boundaries (host access, network, filesystem) or bypassing its step, depth or time limits;
- script or markup injection through repository content into `report.html`, `summary.md` or Mermaid diagrams;
- Git handling that runs hooks or filters, fetches from a remote, follows symlinks out of the tree, or accepts unsafe refs or paths;
- leaks of local paths, credentials or data beyond what the report is documented to contain.

RippleDiff reads a repository that another user owns when `--repo` names its top-level directory (it passes that one path as `safe.directory`). The Git commands it runs (`rev-parse`, `merge-base`, `ls-tree`, `cat-file`) start no program that the repository's configuration names: hooks, the file system monitor, the pager and all transports are switched off. A way to make them start one is in scope.

Out of scope: the documented fact that reports contain source code and values from the analyzed repository (share them like the code), and denial of service by very large repositories within the documented limits.

## Supported versions

Before 1.0, fixes go into the next release: only the latest version on PyPI and the latest commit on the default branch are supported. Release files carry a build provenance attestation (`gh attestation verify FILE --repo canyoupleasecreateanaccount/RippleDiff`), from the first release after 0.6.0.
