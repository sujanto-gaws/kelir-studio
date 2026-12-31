# Kelir Studio

Developer tooling for building [Kelir](https://github.com/sujanto-gaws/kelir) applications as code. A Kelir application becomes a git repository. Its forms, workflows, document types, lists and menus are files that you author visually or as text, validate offline, diff, review, and apply to any Kelir instance and tenant.

**Status:** Phase 1, the read path, is done ([exit demo](projects/status/01.%20Phase%201%20Exit%20Demo.md), 2026-12-17). Phase 2, the write path, is done ([exit demo](projects/status/02.%20Phase%202%20Exit%20Demo.md), 2026-12-17). `kelir plan` shows what would change and changes nothing. `kelir apply` stages forms and workflows as drafts, which users do not see. `kelir publish` makes them live, and then writes lists, document types and menus. `kelir deprecate` takes a definition out of use without deleting it. `kelir init`, `login`, `logout`, `whoami`, `pull` (including `pull --all --out`, a backup of a whole tenant) and `diff` work against Kelir 1.x. `validate` and `fmt` work offline; `validate` checks the app's layout, manifest, properties and references, and runs Kelir's own JFSS and JWSS rules on forms and workflows, from Kelir's shared `kelir-schema` crate, and the manifest against Kelir's PMS 1.1.0 schema. Document types are checked by the rules Kelir's API applies, which a test compares with a real Kelir. Phase 3, the visual studio, has passed its exit demo ([record](projects/status/03.%20Phase%203%20Exit%20Demo.md), 2026-12-19), with editors for lists, menus and document types to come when Kelir packages them: `kelir studio` serves the app's files, for reading and saving, to this machine only, and shows them in the browser: a list of definitions, a JSON editor that checks what you type against Kelir's rules, and the choice of which version to keep when a file also changed on disk. It compares a definition with an environment and shows its plan, and writes nothing to a Kelir. Forms and workflows open in Kelir's own builders, with a preview of the form drawn by Kelir's renderer and a graph of the workflow. `kelir new` adds a definition, and `kelir rename` renames one wherever the app names it. Phase 4, environments and CI, has passed its exit demo on throwaway Kelirs ([record](projects/status/04.%20Phase%204%20Exit%20Demo.md), 2026-12-20): a service account's token signs a pipeline in, `kelir package` and `kelir verify` make and check a signed package, and the [action](action/README.md) validates and plans a pull request and applies on a merge or a tag. It has not yet run on a real pull request, and no `kelir` has been released.

```text
cargo run --package kelir-cli -- --help
cargo test --workspace          # unit tests, plus the CLI against an in-process stub Kelir
scripts/parity.sh               # the same verdicts from the CLI and a real Kelir (needs docker)
scripts/round-trip.sh           # publish an app to real, empty Kelirs and pull it back (needs docker)
scripts/least-privilege.sh      # the same with a service token of 17 grants, then with each taken away (needs docker)
scripts/exit-demo.sh            # author a form and a workflow in a browser, publish them to a real Kelir (needs docker, Node)
scripts/pms.sh --check          # the manifest schema is the pinned Kelir's (after moving the pin: scripts/pms.sh, scripts/builders.sh)

# `kelir studio` with its pages (Node 24, and rustup for the browser's copy of Kelir's rules)
scripts/wasm.sh
(cd packages/studio-ui && npm ci && npm run build)
cargo build --package kelir-cli --features ui
cargo build --package kelir-stub                # the Kelir the browser tests read
(cd packages/studio-ui && npx playwright install chromium firefox && npm run e2e)
```

A first pull, in an app folder that has a `kelir.envs.json` naming the environment:

```text
kelir init --id purchase-requisition --publisher "GAWS IT"
kelir login --env dev
kelir pull --env dev --from-document-type PR
kelir diff --env dev
kelir validate
kelir fmt --check
```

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

1. **An application repository.** The main product: an app kept as files in git. An app is a PMS package ([ADR-0001](docs/architectures/adr/0001.%20A%20Studio%20App%20Is%20a%20PMS%20Package%2C%20and%20PMS%20Gains%20a%20Configuration-Only%20Shape.md)). The layout is specified by [KARF](docs/schema/Application%20Repository%20Format.md) §2; definition files are named by their Kelir key (snake_case), the app by its kebab-case `pluginId`. Manifest property names are final once Kelir's PMS amendment (plan K7) lands.

   ```text
   purchase-requisition/
   ├── plugin.json                      ← manifest: name, version, Kelir ≥ 1.0, checksums
   ├── forms/purchase_requisition.json
   ├── workflows/pr_approval.json
   ├── document-types/pr.json
   ├── lists/my_requisitions.json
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
- **A CI action:** validates on pull requests and applies to staging and prod environments. It is in [`action/`](action/README.md), with example workflows.
- **Shared with Kelir:** the `kelir-schema` crate (validators) and the `@kelir/builders` package (visual builders), so neither is implemented twice.

## Releases

A release is `kelir` for Linux (x86-64), Windows (x86-64) and macOS (Apple silicon), with the studio's pages built in and a `SHA256SUMS` file. Its notes name the Kelir versions the round trip ran against before it was published.

`kelir-schema` is pinned to a Kelir tag, and the workflow refuses a release from a commit pin, so that each release names a Kelir release whose rules it validates against ([ADR-0004](docs/architectures/adr/0004.%20Kelir%20Owns%20the%20kelir-schema%20Crate%20and%20the%20Studio%20Depends%20on%20a%20Tagged%20Release.md) §5).

To make one:

1. Set `version` under `[workspace.package]` in `Cargo.toml`, run `cargo check` so that `Cargo.lock` follows, and merge that to `main`.
2. Push the tag `v<version>` on that commit.

The [release workflow](.github/workflows/release.yml) does the rest. It refuses a tag that is not the version in `Cargo.toml` or is not a commit of `main`, and it does not replace a release that exists. Started by hand, or by a pull request that changes it, it builds and checks everything and publishes nothing.

## Documents

- Guides, of the code as built:
  - [User Guide](docs/guides/01.%20User%20Guide.md): install, the app folder, environments, authoring, the visual studio, plan, apply and publish, packages, CI, every command, exit codes and troubleshooting.
  - [Technical Documentation](docs/guides/02.%20Technical%20Documentation.md): the crates, the read and write paths, authentication, packages, the local server and pages, every error code, tests, CI and release, and where the code differs from the design documents.
  - [Form Builder User Guide](docs/guides/03.%20Form%20Builder%20User%20Guide.md): building a form in the studio without writing JSON, with screenshots: components, properties, data grids, calculations, conditional logic, rules, preview and a worked example.
  - [Workflow Builder User Guide](docs/guides/04.%20Workflow%20Builder%20User%20Guide.md): building a workflow in the studio without writing JSON, with screenshots: states, tasks, transitions, who may act, conditions and branching, the graph, problems and a worked example.
  - [Document Types, Lists and Menus Guide](docs/guides/05.%20Document%20Types%2C%20Lists%20and%20Menus%20Guide.md): the three kinds edited as JSON, how the five kinds link, numbering, columns and filters, a worked example carried through to publish, and every message with its fix.
  - [End-to-End Tutorial](docs/guides/06.%20End-to-End%20Tutorial.md): one application from an empty folder to a published release and its first change, joining the other guides.
  - [Continuous Integration Guide](docs/guides/07.%20Continuous%20Integration%20Guide.md): setting up the action's three workflows, service account tokens, secrets and GitHub environments, the plan comment, and what to do when a run fails.
- [Project Plan](projects/planning/01.%20Project%20Plan.md): scope, architecture, Kelir prerequisites, phases, acceptance criteria, risks and decisions (S-1 to S-5).
- [Concept](docs/concepts/01.%20Concept.md): the idea, the people it serves, the core concepts (application, definition, key, target, plan, apply, publish, drift), journeys and principles.
- [Architecture](docs/architectures/01.%20Kelir%20Studio%20Architecture.md): context, containers, components, run-time views, Kelir interface, security, decisions S-6 to S-12 and Kelir prerequisites K8 to K12.
- [Software Requirements Specification](docs/requirements/srs.md): numbered FR/NFR requirements by area, v1 acceptance and traceability.
- Design:
  - [System Design Document](docs/design/01.%20System%20Design%20Document.md): domain model, canonical JSON, normalisation, the Kelir route map, planner decision table, plan file, executor, auth, packages, error catalogue, tests.
  - [CLI Specification](docs/design/02.%20CLI%20Specification.md): every command, flag, exit code, JSON output and the CI action.
  - [Studio UI and Local Server](docs/design/03.%20Studio%20UI%20and%20Local%20Server.md): server security, local API, UI screens, hosting Kelir's builders.
- [Kelir Application Repository Format (KARF)](docs/schema/Application%20Repository%20Format.md): the file format standard: layout, manifest, one file per definition, canonical form, environments, packages.
- [Architecture decision records](docs/architectures/adr/):
  - ADR-0001: a studio app is a PMS package.
  - ADR-0002: the UI is a local web page the CLI serves.
  - ADR-0003: the core is written in Rust.
  - ADR-0004: Kelir owns the `kelir-schema` crate, and the studio pins a tag.
  - ADR-0005: files name definitions by key, and the CLI resolves UUIDs.
  - ADR-0006: Kelir owns the builders package, and the studio uses the same version.
  - ADR-0007: `apply` writes only drafts, and `publish` makes every live change.
  - ADR-0008: the CLI works only with Kelir 1.x.
  - ADR-0009: the UI uses Kelir's frontend stack.
  - ADR-0010: the Action installs a released CLI, and Phase 4 is built on a pinned Kelir.

## Licence

None yet. All rights reserved, matching Kelir; the two repos' licences will be decided together (plan S-1).

## Relationship to Kelir

The studio targets Kelir 1.0.0 or later over `/api/v1`. It shares Kelir's validators as a crate and its builders as a package rather than re-implementing them. The prerequisites it needs from the `kelir` repo are listed in the plan, §4.
