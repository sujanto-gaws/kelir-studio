# Kelir Studio

Developer tooling for building [Kelir](https://github.com/sujanto-gaws/kelir) applications as code. A Kelir application becomes a git repository. Its forms, workflows, document types, lists and menus are files that you author visually or as text, validate offline, diff, review, and apply to any Kelir instance and tenant.

**Status:** planning. Nothing is built yet.

## What you build with it

The studio builds **Kelir applications**: business apps such as a purchase requisition, employee onboarding or supplier registration. In v1 it builds the five definition kinds Kelir can already accept over its API:

| Item | Standard | What it defines |
|---|---|---|
| **Form** | JFSS 2.0.1 | Fields, layout, validation rules and calculations: the data-entry screen |
| **Workflow** | JWSS 1.0.0 | States, transitions, approvers and conditions: how a document moves |
| **Document type** | DTDS 1.0.0 | Ties a form and a workflow together and sets the numbering rule (e.g. `PR-2026-0001`) |
| **List** | — | The searchable table of documents: columns, filters, sorting |
| **Menu** | — | Where the app appears in Kelir's navigation |

**Later, once Kelir gives them write APIs or a runtime:** lifecycle hooks, reports and dashboards, notification templates, and code plugins in Rust, WASM or Vue. They are out of v1 because the studio would have nowhere to send them.

## What it produces

1. **An application repository.** The main product: an app kept as files in git. The layout below is illustrative; the exact format waits on the [plan](projects/planning/01.%20Project%20Plan.md)'s open decision 2, the package format.

   ```text
   purchase-requisition/
   ├── plugin.json                      ← manifest: name, version, Kelir ≥ 1.0, checksums
   ├── forms/purchase-requisition.json
   ├── workflows/pr-approval.json
   ├── document-types/purchase-requisition.json
   ├── lists/my-requisitions.json
   └── menus/procurement.json
   ```

2. **A package for distribution.** The same app bundled with checksums and a signature, so one app can be installed on many Kelir instances or tenants.
3. **Validation reports and plans.** These are working outputs, not stored products:
   - `kelir validate` lists the rule violations without needing a server.
   - `kelir diff` and `kelir plan` show exactly what an apply would create, update or publish on a tenant, and are what a reviewer reads in a pull request.
4. **A live app in a tenant.** After `kelir apply` and `kelir publish`, the definitions run in Kelir and end users fill the form, which moves through the workflow.
5. **A history and a backup.** Every change is a commit, so you get the history, review trail and rollback that Kelir's own database does not keep. `kelir pull` also backs up apps that already exist in a tenant.

## Deliverables

The tools that make the outputs above:

- **`kelir` CLI:** `login`, `pull`, `validate`, `diff`, `plan`, `apply`, `publish`.
- **`kelir studio`:** a local web UI built on Kelir's form, workflow and logic builders.
- **A CI action:** validates on pull requests and applies to staging and prod environments.
- **Shared with Kelir:** the `kelir-schema` crate (validators) and the `@kelir/builders` package (visual builders), so neither is implemented twice.

## Documents

- [Project Plan](projects/planning/01.%20Project%20Plan.md): scope, architecture, Kelir prerequisites, phases, acceptance criteria, risks and open decisions.

## Relationship to Kelir

The studio targets Kelir 1.0.0 or later over `/api/v1`. It shares Kelir's validators as a crate and its builders as a package rather than re-implementing them. The prerequisites it needs from the `kelir` repo are listed in the plan, §4.
