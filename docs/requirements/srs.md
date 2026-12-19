# Kelir Studio Software Requirements Specification

**Status:** Draft · **Last updated:** 2026-12-11

## Document Control

| Item | Value |
|---|---|
| Version | 0.1 |
| Product | Kelir Studio: the `kelir` CLI, the `kelir studio` UI and the CI action |
| Targets | Kelir ≥ 1.0.0 over `/api/v1` |
| Owner | Product owner, `sujanto-gaws/kelir-studio` |
| Source documents | [Project Plan](../../projects/planning/01.%20Project%20Plan.md), [Concept](../concepts/01.%20Concept.md), [Architecture](../architectures/01.%20Kelir%20Studio%20Architecture.md) |
| Realised by | [System Design](../design/01.%20System%20Design%20Document.md), [CLI Specification](../design/02.%20CLI%20Specification.md), [Studio UI and Local Server](../design/03.%20Studio%20UI%20and%20Local%20Server.md), [Application Repository Format](../schema/Application%20Repository%20Format.md) |

---

## 1. Introduction

### 1.1 Purpose

This document states what Kelir Studio shall do, in requirements that can each be tested. It turns the plan's goal, *a Kelir application is a git repository*, into numbered obligations.

### 1.2 Scope

v1 is plan Phases 0–4: the five definition kinds Kelir can write over HTTP (forms, workflows, document types, lists, menus); pull, validate, diff, plan, apply, publish and deprecate; a local visual editor; environments; packages; and CI. Out of scope is listed in §10.

### 1.3 Intended Audience

The studio's developers and agents, Kelir maintainers implementing prerequisites K1–K8, and reviewers checking a phase against its exit demo.

### 1.4 Definitions and Acronyms

Terms are defined in the [Concept glossary](../concepts/01.%20Concept.md#8-glossary). In addition:

| Term | Meaning |
|---|---|
| **Shall / should / may** | Must / Should / Could priority respectively |
| **In-scope definitions** | The definitions an app's manifest lists, or that a command's selectors match |
| **Canonical form** | The single byte representation of a definition defined in the Application Repository Format §4 |
| **Server-owned field** | A field Kelir sets and a file never holds: ids, tenant id, revision, status, timestamps, authorship |
| **Versioned kind** | Form or workflow: Kelir keeps revisions, a revision is `DRAFT` until it goes live, a live revision is immutable |
| **In-place kind** | Document type, list or menu: one row per key, edited directly, live on save |
| **Go live** | Publish (forms → `PUBLISHED`), publication (workflows → `ACTIVE`), or writing an in-place kind |
| **Pin** | What a plan recorded about a remote definition: id and revision for versioned kinds; id, `updatedAt` and body digest for in-place kinds |

## 2. Overall Description

### 2.1 Product Perspective

The studio is a client of Kelir. It owns no runtime data and no server. It reads and writes files in a git working tree and calls Kelir's REST API. It reuses Kelir's validators (`kelir-schema`, K1) and builders (`@kelir/builders`, K4).

### 2.2 User Classes

From Kelir SRS §2.2, the studio serves **Developer** and **Plugin Developer**. The Concept §3 personas refine them: app developer, reviewer, release owner, solution provider, operator, and the CI bot.

### 2.3 Operating Environment

| Item | Requirement |
|---|---|
| OS | Windows 10+, macOS 13+, Linux (glibc 2.31+ or static musl) |
| Architectures | x86-64 and arm64 |
| Browser for the studio UI | Current Chromium, Firefox or Safari (last two major versions) |
| Kelir | ≥ 1.0.0, reachable over HTTPS (HTTP allowed for `localhost` only) |
| CI | GitHub Actions for the action; any CI for the plain binary |

### 2.4 Assumptions

1. Kelir prerequisites K1–K7 are delivered in the ~~first sprint after Kelir `v1.0.0`~~ *(2026-12-11: after Kelir's Sprint 27 bug campaign, by Kelir's D-161 D; [plan §4.3](../../projects/planning/01.%20Project%20Plan.md#43-sequencing-in-kelir).)* (Kelir D-123).
2. Every definition kind in scope has a stable, immutable, tenant-unique key: `formKey`, `workflowKey`, `typeCode`, `listKey`, `menuKey` (confirmed in Kelir 0.9).
3. The account the studio uses has the RAD, workflow-definition and document-type grants on its tenant.

### 2.5 Constraints

1. No second implementation of a Kelir validator, renderer or builder (plan A2, A6).
2. No Kelir write without a prior read of the definition's current revision.
3. No secret in the workspace, in command-line arguments, or in logs.

## 3. Stakeholders

| Stakeholder | Interest |
|---|---|
| Product owner | Scope, priorities, the S-n decisions |
| Kelir maintainers | Prerequisites K1–K8; shared crate and package stay single-sourced |
| App developers | Fast authoring, readable diffs, safe deploys |
| Tenant administrators | Their in-app edits are never silently overwritten |
| Customers of solution providers | Installed apps are exactly what was released |

## 4. Functional Requirements

Each table has the phase that delivers the requirement (plan §5).

### 4.1 Workspace (WSP)

| ID | Requirement | Priority | Phase |
|---|---|---|---|
| FR-WSP-001 | `kelir init` shall create an app skeleton: `plugin.json`, one folder per kind, `kelir.envs.json`, `.gitattributes` (LF), `.gitignore`. | Must | 1 |
| FR-WSP-002 | Every command shall locate the app root by searching upward from the current directory for `plugin.json`, or use `--root`. | Must | 1 |
| FR-WSP-003 | The studio shall read and write definitions only in the layout of the Application Repository Format; a file outside it is reported, not loaded. | Must | 1 |
| FR-WSP-004 | Every write the studio makes to a definition file shall be in canonical form and atomic (temp file, then rename). | Must | 1 |
| FR-WSP-005 | `kelir fmt` shall rewrite every definition in canonical form; `kelir fmt --check` shall exit non-zero if any file would change. | Must | 1 |
| FR-WSP-006 | `kelir new <kind> <key>` shall create a minimal valid definition of that kind and add it to the manifest. | Should | 3 |
| FR-WSP-007 | `kelir rename <kind> <old> <new>` shall rename a key and every reference to it across the workspace. | Could | 3 |
| FR-WSP-008 | A workspace may contain several apps (a monorepo); commands shall then take `--app <pluginId>` or act on the app containing the current directory. | Could | 4 |

### 4.2 Authentication and Environments (ENV)

| ID | Requirement | Priority | Phase |
|---|---|---|---|
| FR-ENV-001 | Environments shall be declared in `kelir.envs.json` with a name, Kelir base URL, tenant, and optional protection and signing settings. No credential shall be accepted in that file. | Must | 1 |
| FR-ENV-002 | `kelir login --env <name>` shall authenticate interactively through Kelir's login, prompting for the password without echo, and store only the refresh token in the OS keychain. | Must | 1 |
| FR-ENV-003 | The access token shall be held in memory only and refreshed transparently on expiry, rotating the stored refresh token as Kelir rotates it. | Must | 1 |
| FR-ENV-004 | `kelir logout --env <name>` shall revoke the session at Kelir where Kelir supports it and delete the keychain entry. | Must | 1 |
| FR-ENV-005 | Non-interactive use shall take a token from `KELIR_TOKEN_<ENV>` (upper-cased, `-` → `_`), else `KELIR_TOKEN`, else `--token-stdin` (requires K2). Until K2, it shall log in with `KELIR_USERNAME` and `KELIR_PASSWORD` once per process. No secret shall ever be accepted as a flag value. *(2026-12-19: K2 merged in Kelir on 2026-12-18 as a service account's API token, `kelir_sat_…`, which always expires. No Kelir release has it yet, so a released Kelir still takes the username and password; ADR-0010. As built, `--token-stdin` comes first: it is asked for on the command line, and a variable may be left over from another job.)* | Must | 4 |
| FR-ENV-009 | Token refresh shall be serialised per tenant and host across processes with an OS file lock, re-reading the stored refresh token after taking the lock, because Kelir revokes every session of a user whose rotated refresh token is replayed. | Must | 1 |
| FR-ENV-010 | Login shall send the environment's tenant as `tenantCode` when `GET /deployment` reports a multi-tenant instance. | Must | 1 |
| FR-ENV-006 | Before any other call to a target, the studio shall read Kelir's version and refuse versions below 1.0.0, at or above 2.0.0, or outside the manifest's `kelirVersion` range, with exit code 7. | Must | 1 |
| FR-ENV-007 | `kelir whoami --env <name>` shall print the user, tenant, Kelir version and the grants relevant to the studio. | Should | 1 |
| FR-ENV-008 | An environment marked `protected: true` shall require interactive confirmation (typing its name) for `apply`, `publish` and `deprecate`, unless `--auto-approve` is given. | Must | 2 |

### 4.3 Pull (PULL)

| ID | Requirement | Priority | Phase |
|---|---|---|---|
| FR-PULL-001 | `kelir pull --env <name>` shall fetch every in-scope definition and write it in canonical form. | Must | 1 |
| FR-PULL-002 | Pull shall replace every reference to another definition by that definition's key, and fail with a named error if a referenced definition cannot be found. | Must | 1 |
| FR-PULL-003 | Pull shall remove every server-owned field, using a per-kind allow-list of file fields. | Must | 1 |
| FR-PULL-004 | Pull shall write only files whose canonical bytes differ, so a pull with no remote change leaves the working tree unchanged. | Must | 1 |
| FR-PULL-005 | For versioned kinds, pull shall take the latest live revision by default, and the latest revision of any status with `--include-drafts`. | Must | 1 |
| FR-PULL-009 | Pull shall refuse, naming the definition and field, any definition that sets a reference with no portable key in v1 (`entityId` on forms and lists, `retentionPolicyId` on document types). | Must | 1 |
| FR-PULL-010 | Pull shall never write a document type's numbering `nextSequence`, which is a run-time counter. | Must | 1 |
| FR-PULL-006 | `kelir pull --app <pluginId> --from-document-type <key>` shall adopt an app that has no manifest yet: the document type, its form, its workflows, its lists and the menus that open them. | Must | 1 |
| FR-PULL-007 | Pull shall not delete a local file whose definition is absent remotely unless `--prune` is given; it shall list such files. | Must | 1 |
| FR-PULL-008 | `kelir pull --all --env <name> --out <dir>` shall back up every definition of the five kinds in the tenant, one folder per document type. | Should | 1 |

### 4.4 Validate (VAL)

| ID | Requirement | Priority | Phase |
|---|---|---|---|
| FR-VAL-001 | `kelir validate` shall run without network access and without credentials. | Must | 1 |
| FR-VAL-002 | It shall validate forms with the JFSS meta-schema and semantic checks from `kelir-schema`, workflows with the JWSS meta-schema and S-rules, document types with DTDS, and the manifest with PMS 1.1.0. | Must | 1 |
| FR-VAL-003 | It shall check workspace rules: keys unique per kind; JFSS `formId` equals `formKey` and JWSS `workflowKey` equals the file's `workflowKey`; every reference resolves to a workspace definition or is declared external; no menu parent cycle; the manifest lists exactly the definition files present. | Must | 1 |
| FR-VAL-008 | It shall check list columns of the form `form_data.<key>` against the data keys of the forms bound (through document types) to that list, and menu `routePath`s of the form `/lists/<listKey>` against workspace list keys, as warnings. | Should | 1 |
| FR-VAL-004 | It shall check document-type workflow bindings: exactly one unconditional binding with the lowest priority number, and a warning on every `conditionExpression`, because current Kelir stores binding conditions but never evaluates them (KARF R-23). When Kelir routes by condition, it shall also check that every `{"var"}` in a condition names a data key of the bound form. | Must | 1 |
| FR-VAL-005 | Every violation shall carry a code, a severity (error, warning), a file path and a JSON Pointer, and Kelir's own rule code where it came from `kelir-schema`. | Must | 1 |
| FR-VAL-006 | Warnings shall not fail validation unless `--strict` is given. | Must | 1 |
| FR-VAL-007 | A definition `kelir validate` accepts shall be accepted by Kelir on save, and a definition Kelir refuses on save shall be refused by `kelir validate`, for every case in the shared parity corpus. Checks that need tenant data are excluded and listed. | Must | 1 |

### 4.5 Diff (DIFF)

| ID | Requirement | Priority | Phase |
|---|---|---|---|
| FR-DIFF-001 | `kelir diff --env <name>` shall compare each in-scope definition's canonical file with the normalised remote and print the differences per definition. | Must | 1 |
| FR-DIFF-002 | Differences shall be shown both as JSON-Pointer changes and, with `--unified`, as a unified diff of canonical bytes. | Must | 1 |
| FR-DIFF-003 | `--exit-code` shall make diff exit 10 when any difference exists and 0 when none does. | Must | 1 |
| FR-DIFF-004 | Diff shall flag a remote definition with a draft newer than its live revision. | Should | 1 |

### 4.6 Plan (PLAN)

| ID | Requirement | Priority | Phase |
|---|---|---|---|
| FR-PLAN-001 | `kelir plan --env <name>` shall validate the workspace first and stop on any error. | Must | 2 |
| FR-PLAN-002 | Plan shall compute, for every in-scope definition in dependency order, its actions in two phases — apply: `create`, `revise`, `update-draft`; publish: `go-live`, `create`, `update`, `rebind`, `numbering`, `deprecate` (only when asked) — or `no-op`, or `blocked` with a reason (System Design §8). | Must | 2 |
| FR-PLAN-003 | Plan shall record, for every action, a pin of what it read: id, revision and status for versioned kinds; id, `updatedAt` and body digest (plus the stored workflow bindings for document types) for in-place kinds. | Must | 2 |
| FR-PLAN-004 | Plan shall check tenant facts offline validation cannot: workflow `roleCode`s are live roles; referenced chooser lists, lookup sources and plugin handlers exist; the account holds the grants each apply action needs (a missing publish grant is a warning). A failed check yields `blocked`. | Must | 2 |
| FR-PLAN-005 | Plan shall report a remote definition with the same key that this app does not own as `blocked: key in use`, unless `--adopt` is given. | Must | 2 |
| FR-PLAN-006 | Plan shall report drift as `blocked: drifted`, unless `--replace-drifted` is given: with K8, any remote whose annotated digest differs from its body; before K8, a live form or workflow revision whose `publishedBy` is not the environment's account, checked when the environment names one and a warning otherwise. | Must | 2 |
| FR-PLAN-011 | Plan shall report a form or workflow whose latest revision is a draft the studio did not write as `blocked: foreign draft`, unless the draft already equals the desired body or `--replace-drafts` is given. | Must | 2 |
| FR-PLAN-007 | `--out <file>` shall save the plan as JSON in the plan format (System Design §8). | Must | 2 |
| FR-PLAN-008 | `--format markdown` shall render the plan for a PR comment; `--format json` shall emit the plan format. | Must | 4 |
| FR-PLAN-009 | `--detailed-exitcode` shall exit 10 when the plan has any action other than `no-op`. | Must | 2 |
| FR-PLAN-010 | When Kelir offers a validate-only write (K5), `--verify` shall send every `create` and `revise` body to it and turn refusals into `blocked`. | Should | 2 |

### 4.7 Apply, Go-Live and Deprecate (APPLY)

| ID | Requirement | Priority | Phase |
|---|---|---|---|
| FR-APPLY-001 | `kelir apply --env <name>` shall compute a plan, show it, ask for confirmation, and execute it; `kelir apply <plan.json>` shall execute a saved plan without recomputing it. | Must | 2 |
| FR-APPLY-002 | Before each write, apply and publish shall re-read the definition and stop with exit 3 (stale plan) if it no longer matches its pin; document-type binding writes shall also send `expectedWorkflows`. | Must | 2 |
| FR-APPLY-003 | Apply shall write only draft revisions of forms and workflows: create (revision 1), new revision from the latest live one, or update of the app's own existing draft. It shall write nothing to document types, lists or menus. | Must | 2 |
| FR-APPLY-004 | Apply shall resolve keys to UUIDs at the moment of each write, including UUIDs created earlier in the same run. | Must | 2 |
| FR-APPLY-005 | Apply shall stop at the first failed write and report: actions done, the failing action with Kelir's error mapped to file and JSON Pointer, and actions not started. | Must | 2 |
| FR-APPLY-006 | Running apply again after a successful apply shall make zero writes. | Must | 2 |
| FR-APPLY-007 | `kelir publish --env <name>` (or `apply --publish`) shall go live in this order: publish forms; activate workflows; write lists; write document types, binding the latest live form and workflow revisions in one update guarded by `expectedWorkflows`, then their numbering rules; write menus, parents before children. | Must | 2 |
| FR-APPLY-008 | Publish shall never take live a draft this app did not write in the current or a previous apply (identified by K8 annotation, or by matching the file's canonical body). | Must | 2 |
| FR-APPLY-009 | `kelir deprecate <kind> <key> --env <name>` shall deprecate one definition (workflows through Kelir's deprecation route; document types and lists by status `DEPRECATED`; menus by `isEnabled: false`; forms once K3 lands); `publish --deprecate-removed` shall deprecate definitions the manifest no longer lists. Deprecation shall never be implicit. | Must | 2 |
| FR-APPLY-010 | Where K8 is available, every revision the studio writes shall carry a `source` annotation: app `pluginId`, app version, git commit, and the canonical digest of the file. | Should | 2 |
| FR-APPLY-011 | `kelir apply --package <file>` shall verify the package's checksums (and signature when the environment requires one) before planning. | Must | 4 |

### 4.8 Packages (PKG)

| ID | Requirement | Priority | Phase |
|---|---|---|---|
| FR-PKG-001 | `kelir package` shall produce `<pluginId>-<version>.kelir`, a zip of the manifest and definition files with stable entry order and timestamps, so the same commit always yields the same bytes. | Must | 4 |
| FR-PKG-002 | It shall set the manifest `checksum` per the Application Repository Format §7 (SHA-256 over the sorted file listing, ~~manifest excluded~~ the manifest included as PMS 1.1.0 §2.1 hashes it; *changed 2026-12-19, ADR-0010*). | Must | 4 |
| FR-PKG-003 | `kelir package --sign <key>` shall add a minisign (Ed25519) signature over the checksum. | Should | 4 |
| FR-PKG-004 | `kelir verify <file>` shall check checksums and, given a public key, the signature. | Must | 4 |
| FR-PKG-005 | Packaging shall refuse a manifest `version` equal to or lower than one already tagged in git for the app. | Should | 4 |

### 4.9 Studio UI (UI)

| ID | Requirement | Priority | Phase |
|---|---|---|---|
| FR-UI-001 | `kelir studio` shall start the local server and open the default browser at the studio, unless `--no-open`. | Must | 3 |
| FR-UI-002 | The UI shall list the app's definitions by kind, showing unsaved and uncommitted changes. | Must | 3 |
| FR-UI-003 | Forms shall be edited in Kelir's form builder from `@kelir/builders`, with a live preview rendered by Kelir's JFSS renderer. | Must | 3 |
| FR-UI-004 | Workflows shall be edited in Kelir's workflow builder (graph and properties) from `@kelir/builders`. | Must | 3 |
| FR-UI-005 | Document types, lists and menus shall be edited with Kelir's editors for them, choosing referenced definitions by workspace key. | Must | 3 |
| FR-UI-006 | Conditions and calculations shall be edited with Kelir's logic builder. | Must | 3 |
| FR-UI-007 | The UI shall validate the open definition with `kelir-schema` compiled to WASM on every change and show violations linked to the builder element at their JSON Pointer. | Must | 3 |
| FR-UI-008 | Save shall write the canonical file through the local server even when the definition has validation errors, and show the server's validation result. | Must | 3 |
| FR-UI-009 | An external edit to an open file shall reload it in the UI; if the UI also has unsaved changes, it shall ask which to keep. | Must | 3 |
| FR-UI-010 | The UI shall show the diff of any definition against a chosen environment (read-only remote access). | Should | 3 |
| FR-UI-011 | The UI shall offer role and chooser-list pickers fed read-only from a chosen environment, falling back to free text when none is selected. | Should | 3 |
| FR-UI-012 | The UI shall not apply, publish or deprecate. It may show the CLI command that would. | Must | 3 |
| FR-UI-013 | A raw JSON editor shall be available for every definition, validated the same way. | Should | 3 |

### 4.10 CI (CI)

| ID | Requirement | Priority | Phase |
|---|---|---|---|
| FR-CI-001 | The action shall install a pinned CLI version, verifying its checksum. *(2026-12-19: from a release of this repository, built when a `v*` tag is pushed; ADR-0010.)* | Must | 4 |
| FR-CI-002 | Mode `validate` shall run `kelir fmt --check` and `kelir validate` with no secrets. | Must | 4 |
| FR-CI-003 | Mode `plan` shall run `kelir plan`, upload the JSON plan as an artefact, and post or update one PR comment with the markdown plan. | Must | 4 |
| FR-CI-004 | Mode `apply` shall apply a plan artefact produced from the same commit when one is given, else plan and apply; optionally publish. | Must | 4 |
| FR-CI-005 | The action shall fail closed: an unknown mode, a missing token or an incompatible Kelir version fails the job. | Must | 4 |
| FR-CI-006 | Example workflows shall show: validate and plan on PR, apply to staging on merge to `main`, apply to prod on tag `v*`. | Must | 4 |

## 5. Non-Functional Requirements

### 5.1 Correctness

| ID | Requirement |
|---|---|
| NFR-COR-001 | Round trip: for every kind, `pull` → `apply` to an empty tenant → `publish` → `pull` produces a byte-identical tree (plan acceptance 1). |
| NFR-COR-002 | Parity: the studio and Kelir agree on validity for 100 % of the shared corpus (plan acceptance 2). |
| NFR-COR-003 | Idempotence: a second apply writes nothing (plan acceptance 3). |
| NFR-COR-004 | Determinism: plan output, package bytes and canonical files depend only on their inputs, not on time, locale or OS. |

### 5.2 Safety and Security

| ID | Requirement |
|---|---|
| NFR-SEC-001 | An interrupted apply leaves no live definition changed (plan acceptance 4). An interrupted publish leaves every document type bound to live revisions that existed together at some point, and a re-run converges. |
| NFR-SEC-002 | The local server binds loopback only, requires a per-launch session token, and refuses foreign `Host` and `Origin` headers (ADR-0002 §5). |
| NFR-SEC-003 | No secret is written to the workspace, to logs at any level, to plan files, or to the process command line. |
| NFR-SEC-004 | TLS certificates are verified; `--insecure` exists only for `localhost` targets. |
| NFR-SEC-005 | A CI token needs only the RAD, workflow-definition and document-type grants of one tenant (plan acceptance 6). |
| NFR-SEC-006 | File access from the local server is confined to the workspace root after canonicalisation. |

### 5.3 Performance

| ID | Requirement |
|---|---|
| NFR-PERF-001 | `kelir validate` on an app of 50 definitions completes in under 2 s on a 2020-class laptop. |
| NFR-PERF-002 | `kelir plan` makes O(n) requests for n in-scope definitions, at most 8 in parallel, and completes for 50 definitions in under 15 s against a same-region instance. |
| NFR-PERF-003 | `kelir studio` serves a usable navigator within 2 s of launch; the WASM validator loads after first paint. |
| NFR-PERF-004 | In-browser validation of a 200-field form returns in under 150 ms. |

### 5.4 Compatibility

| ID | Requirement |
|---|---|
| NFR-CMP-001 | Each CLI release states the Kelir versions it was tested against; the round-trip suite runs against each. |
| NFR-CMP-002 | `--format json` outputs and the plan format carry a schema id and version; a breaking change bumps the major version. |
| NFR-CMP-003 | Files written by a CLI version are readable by every later CLI version of the same major. |

### 5.5 Usability

| ID | Requirement |
|---|---|
| NFR-USE-001 | Every error names what failed, where (file and JSON Pointer, or environment and key), and what to do next. |
| NFR-USE-002 | `--help` for every command includes at least one example. |
| NFR-USE-003 | Text output uses colour only on a TTY and honours `NO_COLOR`. |

### 5.6 Maintainability

| ID | Requirement |
|---|---|
| NFR-MNT-001 | No studio crate re-implements a rule that exists in `kelir-schema`; a test fails if a JFSS/JWSS/DTDS rule code appears in studio source outside the error mapper. |
| NFR-MNT-002 | The Kelir route map is generated from or tested against Kelir's OpenAPI document. |
| NFR-MNT-003 | Line coverage ≥ 85 % for `studio-core`. |

### 5.7 Portability

| ID | Requirement |
|---|---|
| NFR-POR-001 | One self-contained binary per OS/arch; no runtime dependency beyond the OS keychain service. |
| NFR-POR-002 | File names are lowercase and contain only `[a-z0-9_.-]`; repository content uses LF and `/` regardless of OS. |

## 6. External Interface Requirements

### 6.1 Command Line

Specified in the [CLI Specification](../design/02.%20CLI%20Specification.md): commands, flags, environment variables, exit codes, output formats.

### 6.2 Kelir API

Specified in [System Design §6](../design/01.%20System%20Design%20Document.md): routes per kind, payload mapping, error mapping.

### 6.3 Local Server API

Specified in [Studio UI and Local Server §4](../design/03.%20Studio%20UI%20and%20Local%20Server.md).

### 6.4 Files

Specified in the [Application Repository Format](../schema/Application%20Repository%20Format.md): layout, manifest, definition files, environments file, canonical form, checksums.

## 7. Data Requirements

| Data | Where | Retention |
|---|---|---|
| Definitions, manifest, environments | Workspace (git) | As long as the repository |
| Refresh tokens | OS keychain, per environment | Until `logout` or Kelir revokes them |
| Plans | `--out` file; CI artefact | Caller's choice; CI default 30 days |
| Packages | `--out` file; release assets | Caller's choice |
| Logs | stderr only | Not persisted by the studio |

## 8. Security Requirements Summary

Least-privilege tokens per environment; no secrets in files, flags or logs; protected environments need confirmation; plan/apply split with pinned revisions; drafts before go-live; local server on loopback with session token, `Host` and `Origin` checks and path confinement; packages carry checksums and optionally signatures. Details: Architecture §9.

## 9. Acceptance Criteria for v1

v1 is accepted when every **Must** in §4 and §5 is met and these demonstrations pass:

1. **Phase 1:** pull a real tenant's purchase-requisition app into an empty repository; edit a file to break a JFSS rule; `validate` reports it offline with the same rule code Kelir uses; `diff` shows the edit.
2. **Phase 2:** apply that repository to an empty tenant, publish, and pull it back with no diff; apply again and observe zero writes; kill an apply after its second write and observe that no live definition changed and that `plan` names the leftover drafts.
3. **Phase 3:** author a new form and workflow in `kelir studio`; the files change on disk and `git diff` reads cleanly; an external edit reloads in the open builder.
4. **Phase 4:** a PR runs `validate` and `plan` and shows the plan as a comment; merging applies to staging; tagging applies to prod; the token used holds no grant beyond plan acceptance 6.
5. **Drift:** change a workflow in the tenant through Kelir's builder; `plan` reports it as drifted and `apply` refuses to overwrite it without `--replace-drifted`.

## 10. Out of Scope for v1

- Hooks, reports, dashboards and notification templates (no Kelir write API).
- Code plugins: Rust, WASM or Vue packages (no Kelir plugin runtime, Kelir D-94).
- Installing through a Kelir plugin installer (none exists).
- A marketplace, package discovery or licensing.
- Moving documents, master data, users, roles or tenants.
- A hosted (multi-user, server-side) studio.
- A desktop shell (ADR-0002 §6).

## 11. Traceability

| Plan acceptance | Requirements |
|---|---|
| 1 Round trip | FR-PULL-002/003/004, FR-APPLY-004/007, NFR-COR-001 |
| 2 No second validator | FR-VAL-002/007, NFR-COR-002, NFR-MNT-001 |
| 3 Idempotent apply | FR-APPLY-006, NFR-COR-003 |
| 4 Safe failure | FR-APPLY-002/003/005, NFR-SEC-001 |
| 5 No fork | FR-UI-003..006 |
| 6 Least privilege | FR-ENV-005, NFR-SEC-005 |

| Kelir prerequisite | Requirements that depend on it |
|---|---|
| K1 `kelir-schema` | FR-VAL-002, FR-VAL-007, FR-UI-007 |
| K2 service tokens | FR-ENV-005, FR-CI-* |
| K3 deprecate a form | FR-APPLY-009 (forms) |
| K4 `@kelir/builders` | FR-UI-003..006 |
| K5 validate-only write | FR-PLAN-010 |
| K6 API stability policy | NFR-CMP-001 |
| K7 PMS 1.1.0 | FR-VAL-002 (manifest), FR-PKG-* |
| K8 `source` annotation (new) | FR-PLAN-006, FR-APPLY-008, FR-APPLY-010 |
| K9 bind by key (new) | FR-APPLY-007 simplifies to one write when Kelir accepts keys |
| K10 `If-Match` on writes (new) | FR-APPLY-002 becomes atomic instead of read-then-write |
| K11 entities and retention policies by code (new) | Lifts FR-PULL-009 |
| K12 key/body consistency on save (new) | Moves FR-VAL-003's key check into Kelir as well |
