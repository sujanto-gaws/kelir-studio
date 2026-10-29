# Kelir Studio

Developer tooling for building [Kelir](../kelir-main/README.md) applications as code. A Kelir application becomes a git repository. Its forms, workflows, document types, lists and menus are files that you author visually or as text, validate offline, diff, review, and apply to any Kelir instance and tenant.

**Status:** planning. Nothing is built yet.

## Deliverables

- **`kelir` CLI:** `login`, `pull`, `validate`, `diff`, `plan`, `apply`, `publish`.
- **`kelir studio`:** a local web UI built on Kelir's form, workflow and logic builders.
- **A CI action:** validates on pull requests and applies to staging and prod environments.

## Documents

- [Project Plan](projects/planning/01.%20Project%20Plan.md): scope, architecture, Kelir prerequisites, phases, acceptance criteria, risks and open decisions.

## Relationship to Kelir

The studio targets Kelir 1.0.0 or later over `/api/v1`. It shares Kelir's validators as a crate and its builders as a package rather than re-implementing them. The prerequisites it needs from the `kelir` repo are listed in the plan, §4.
