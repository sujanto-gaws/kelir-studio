# Kelir Application Repository Format (KARF)

**Version:** 1.0.0-draft · **Status:** Draft Standard · **Target Stack:** Kelir ≥ 1.0.0, Kelir Studio v1 · **Last updated:** 2026-10-30

**Related:** [Concept](../concepts/01.%20Concept.md) §4 · [Architecture](../architectures/01.%20Kelir%20Studio%20Architecture.md) §7 · [ADR-0001](../architectures/adr/0001.%20A%20Studio%20App%20Is%20a%20PMS%20Package%2C%20and%20PMS%20Gains%20a%20Configuration-Only%20Shape.md) · Kelir JFSS 2.0.1, JWSS 1.0.0, DTDS 1.0.0, PMS 1.0.0

This standard defines how a Kelir application is stored as files: the folder layout, the manifest, one file per definition, the environments file, the single canonical byte form, and the package built from them. Every studio command reads and writes exactly this format, and nothing else.

The key words **MUST**, **MUST NOT**, **SHOULD** and **MAY** are used as in RFC 2119. Rules are numbered **R-n** so violations and tests can cite them.

---

## 1. Principles

1. **A definition file is Kelir's create request, keyed.** Each file holds the body Kelir's API takes to create that definition, with every UUID reference to another definition replaced by that definition's key, and nothing Kelir owns (ids, revisions, statuses of versioned kinds, timestamps, authorship).
2. **One definition, one file, one canonical byte form.**
3. **Portable.** Nothing in the repository is specific to one tenant except `kelir.envs.json`, which names tenants but holds no secrets.

## 2. Layout

```text
<app-root>/
├── plugin.json                         ← manifest (§3), REQUIRED; marks the app root
├── forms/<formKey>.json                ← §5.1
├── workflows/<workflowKey>.json        ← §5.2
├── document-types/<typeCode>.json      ← §5.3
├── lists/<listKey>.json                ← §5.4
├── menus/<menuKey>.json                ← §5.5
├── kelir.envs.json                     ← environments (§6), OPTIONAL
├── .gitattributes                      ← `* text=auto eol=lf`
├── .gitignore                          ← `/dist/`, `*.kelir`, `.kelir/`
└── README.md                           ← OPTIONAL, ignored by the studio
```

- **R-1** The app root is the directory containing `plugin.json`.
- **R-2** Definition files live only in the five folders above, one level deep. Any other `.json` file under them is an error (`KS-WSP-003`).
- **R-3** A definition file's name is its key, lower-cased, followed by `.json`. Kelir keys of all five kinds are case-sensitive strings of at most 64 characters; KARF restricts them to `^[a-z0-9][a-z0-9_.-]{0,63}$` once lower-cased so that names are safe on every file system. A key Kelir accepts but KARF cannot name is refused at `pull` with `KS-PULL-004`.
- **R-4** Two keys of one kind that differ only by case cannot coexist in one app (`KS-WSP-005`). This is a KARF rule, not Kelir's: Kelir stores every key exactly as sent (trimmed), and DTDS's upper-casing of `typeCode` is not implemented. A file name is the key lower-cased; the file content keeps the key's case exactly.
- **R-5** The folder `.kelir/` is reserved for local, uncommitted tool data (caches). It MUST NOT hold anything a command needs to be correct.

A repository MAY hold several apps (FR-WSP-008), each in its own folder with its own `plugin.json`, and one shared `kelir.envs.json` at the repository root.

## 3. The Manifest (`plugin.json`)

The manifest is a PMS manifest in the configuration-only shape of [PMS 1.1.0](https://github.com/sujanto-gaws/kelir/blob/main/docs/schema/Plugin%20Manifest%20Schema.md) (ADR-0001), which Kelir published on 2026-12-19 (K7). The property names marked † were this standard's proposal, and PMS took them as proposed. `kelir validate` checks the manifest against PMS's own meta-schema, copied from Kelir's specification at the pinned commit (`KS-VAL-110`), after the narrower rules below.

**What PMS 1.1.0 settled differently from the proposal** *(2026-12-19)*: an external's `kind` is `documentType`, not `document-type` (§3.4); `version` has three numbers and no pre-release part; `category` is one of PMS's fourteen; a property PMS does not name is an error, `$schema` among them; and the checksum covers the manifest (§7, changed with Phase 4).

### 3.1 Properties

| Property | Type | Rule |
|---|---|---|
| `$schema` | string | OPTIONAL. Editor hint; ignored by the studio |
| `manifestVersion` | string | REQUIRED. `"1.1.0"` |
| `pluginId` | string | REQUIRED. PMS: `^[a-z][a-z0-9-]*$`, ≤ 60. The app's name |
| `name` | string | REQUIRED. Human title |
| `version` | string | REQUIRED. Three numbers, `1.2.0`, with no pre-release or build part (PMS). Bumped for every release (§7) |
| `publisher` | string | REQUIRED |
| `description` | string | OPTIONAL |
| `category` | string | REQUIRED. A PMS category; an app built around a document type uses `DOCUMENT_TYPE`, otherwise `FEATURE` |
| `kelirVersion` | string | REQUIRED. SemVer range (§3.2) the app is tested on, e.g. `">=1.0.0 <2.0.0"` |
| `definitions` † | object | REQUIRED in the configuration-only shape. Lists the app's definitions by kind (§3.3) |
| `externals` † | array | OPTIONAL. Definitions the app references but does not own (§3.4) |
| `dependencies` | array | OPTIONAL. PMS `{pluginId, version}`: other apps this app's externals come from |
| `entrypoints` | object | MUST be absent in v1 (no code) |
| `checksum` | string | MUST be absent in a working tree; REQUIRED in a package (§7) |
| `signature` | string | MUST be absent in a working tree; OPTIONAL in a package (§7) |
| `permissions`, `extensionPoints`, `hooks`, `events`, `settingsSchema`, `migrations` | — | MUST be absent or empty in v1 |
| `assets` | — | MUST be absent *(2026-12-20, PMS S6: a package of definitions has no file for one)* |

K7 is asked to make `checksum` required only in a built package, because a checksum stored in the working tree changes on every edit and would make every commit conflict.

### 3.2 Version ranges

PMS types `kelirVersion` and dependency versions as a "semver range" without a grammar. KARF uses the **npm/node-semver range grammar** restricted to comparator sets: comparators `<`, `<=`, `>`, `>=`, `=`, separated by spaces (AND) and `||` (OR). Caret, tilde, hyphen and `x` ranges are refused (`KS-WSP-011`) so the meaning is the same in Rust (`semver` crate) and TypeScript. Pre-release versions match only comparators that name the same `major.minor.patch`.

### 3.3 `definitions` †

```json
"definitions": {
  "forms":         ["purchase_requisition"],
  "workflows":     ["pr_approval"],
  "documentTypes": ["PR"],
  "lists":         ["my_requisitions"],
  "menus":         ["procurement", "procurement_my_requisitions"]
}
```

- **R-6** Each array lists keys exactly as Kelir spells them, sorted by byte order, without duplicates.
- **R-7** The manifest lists exactly the definition files present: a file not listed, or a key listed without a file, is an error (`KS-WSP-007`). `kelir new`, `kelir pull` and the studio UI keep it in step.

### 3.4 `externals` †

```json
"externals": [
  { "kind": "list", "key": "all_documents" },
  { "kind": "menu", "key": "procurement_root", "pluginId": "procurement-core" }
]
```

`kind` is one of `form`, `workflow`, `documentType`, `list` and `menu`, as PMS 1.1.0 §3.2 spells them. No two entries name the same kind and key, and none names a definition the app owns (PMS S14). *(2026-12-20)* S14 compares keys in ASCII lower case, so `Home` and `home` are one; the key is otherwise kept and sent exactly as written, because Kelir's keys are case-sensitive (PMS S15).

An external is a definition the app references but must not create, change or deprecate: it already exists in the target (built in the browser, or owned by another app). With `pluginId`, it MUST be owned by a dependency. `plan` checks that every external exists in the target and blocks otherwise.

### 3.5 Example

```json
{
  "category": "DOCUMENT_TYPE",
  "definitions": {
    "documentTypes": ["PR"],
    "forms": ["purchase_requisition"],
    "lists": ["my_requisitions"],
    "menus": ["procurement", "procurement_my_requisitions"],
    "workflows": ["pr_approval"]
  },
  "description": "Raise, approve and track purchase requisitions.",
  "kelirVersion": ">=1.0.0 <2.0.0",
  "manifestVersion": "1.1.0",
  "name": "Purchase Requisition",
  "pluginId": "purchase-requisition",
  "publisher": "GAWS IT",
  "version": "1.3.0"
}
```

## 4. Canonical Form

Every definition file, the manifest and the environments file are stored in canonical form. `kelir fmt` produces it; `kelir fmt --check` verifies it.

| # | Rule |
|---|---|
| **R-8** | UTF-8 without BOM; LF line endings; a single trailing LF |
| **R-9** | JSON (RFC 8259), indented with two spaces, one member or element per line; an empty object is `{}` and an empty array is `[]` on one line; `": "` between name and value |
| **R-10** | Object members are sorted by name, by Unicode code point, at every depth — **except** inside a JFSS `definition` or JWSS `definition`, whose member order is preserved exactly as authored (§4.1) |
| **R-11** | Array element order is always preserved. Arrays are ordered data in every Kelir standard (components, states, transitions, columns, filters, bindings) |
| **R-12** | Strings use the shortest escape: `\"`, `\\`, `\n`, `\r`, `\t`, `\b`, `\f`, `\u00XX` for other controls; every other character literally (no `\u` for non-ASCII, no escaped `/`) |
| **R-13** | Numbers are written as Kelir returns them: integers without a fraction or exponent; other numbers in the shortest form that round-trips an IEEE-754 double (ECMAScript `Number.prototype.toString`) |
| **R-14** | An optional field whose value is absent or `null` is omitted, **unless** Kelir gives `null` a meaning distinct from absence in that field (§5 marks those with ⁿ); such a field is written only when non-null |
| **R-15** | Every field Kelir returns with a value is written, including values equal to Kelir's default (e.g. `pageSize: 20`), so a file never depends on a default that may change |

### 4.1 Why JFSS and JWSS bodies keep their order

Builders and people write JFSS and JWSS with a member order that reads well (`key`, `type`, `label` first), and sorting them would lose it. Outside those two bodies, member order has no such use, and sorting keeps diffs minimal.

The order is the file's alone. Kelir stores both bodies as `jsonb`, which keeps no member order and returns its own. So `pull` lays a definition out in the order of the file it replaces, `diff` compares in that order, and a definition pulled for the first time has Kelir's. *(2026-12-17: this section said Kelir stores the body as given. It does not, and an unchanged form was planned as a revision.)*

### 4.2 Digest

The **digest** of a definition is `sha256:` followed by the lowercase hex SHA-256 of its canonical bytes **with the members of every object sorted, also inside a JFSS or JWSS `definition`** (§4.1), so it depends on content and not on layout. The digest of a *remote* definition is computed after normalisation (System Design §5), so equal content has an equal digest on both sides.

## 5. Definition Files

Each table lists every property a file may hold. "Kelir field" is the create-request field it maps to; **bold** marks a key reference that replaces a UUID. Any property not listed is an error (`KS-WSP-009`), matching Kelir's own `deny_unknown_fields`. Every file MAY also hold `$schema`, which the studio strips before sending.

### 5.1 Form — `forms/<formKey>.json`

| Property | Type | Kelir field | Rule |
|---|---|---|---|
| `formKey` | string ≤ 64 | `formKey` | REQUIRED; immutable; equals the file name (R-3) |
| `title` | string | `title` | REQUIRED |
| `definition` | object | `definition` | REQUIRED. A JFSS 2.0.1 document; ≤ 1 MiB canonical (stricter than Kelir, which measures compact JSON) |

- **R-16** `definition.formId` MUST equal `formKey` (`KS-VAL-101`). Kelir does not check this yet (K12); KARF does, so the JFSS `formId` and the Kelir key never diverge.
- **R-17** `entityId` is not a KARF property. A remote form with a non-null `entityId` cannot be pulled in v1 (`KS-PULL-009`, Kelir K11).

```json
{
  "definition": {
    "formId": "purchase_requisition",
    "version": "2.0.1",
    "title": "Purchase Requisition",
    "components": [
      { "key": "description", "type": "textarea", "label": "What do you need?", "rules": [{ "name": "required" }] },
      { "key": "items", "type": "datagrid", "label": "Items", "components": [
        { "key": "qty", "type": "number", "label": "Qty" },
        { "key": "unitPrice", "type": "currency", "label": "Unit price" },
        { "key": "lineTotal", "type": "currency", "label": "Total", "calculate": { "*": [{ "var": "qty" }, { "var": "unitPrice" }] } }
      ] }
    ]
  },
  "formKey": "purchase_requisition",
  "title": "Purchase Requisition"
}
```

(Shown compactly for reading; on disk R-9 puts one member per line. The JFSS body is illustrative — JFSS 2.0.1 governs its exact component vocabulary.)

### 5.2 Workflow — `workflows/<workflowKey>.json`

| Property | Type | Kelir field | Rule |
|---|---|---|---|
| `workflowKey` | string ≤ 64 | `workflowKey` | REQUIRED; immutable; JWSS pattern `^[a-z][a-z0-9_]*$` |
| `name` | string | `name` | REQUIRED |
| `description` | string | `description` | OPTIONAL. Kelir cannot clear it with `null` (its update treats `null` as absent) and a new revision inherits it. Removing it from the file is therefore blocked by `plan` (`KS-PLAN-225`); write `""` to empty it. *(2026-12-17: this said the removal is sent as `""`. The tenant would then hold `""` where the file holds nothing, and no later plan would be empty.)* |
| `definition` | object | `definition` | REQUIRED. A JWSS 1.0.0 document; ≤ 1 MiB canonical |

- **R-18** `definition.workflowKey` MUST equal `workflowKey` (`KS-VAL-102`).
- **R-19** Role references stay as JWSS writes them (`roleCode`, or the `ROLE:<code>` shorthand); they are tenant data, checked by `plan` (`ROLE_NOT_LIVE` is Kelir's own publish check).
- **R-20** `userId` assignments are tenant-specific. `validate` warns on each (`KS-VAL-120`); `plan` blocks one whose user does not exist on the target (`GET /identity/users/{id}`, needs `identity:user:read`; without that grant the check is skipped with a warning).

### 5.3 Document type — `document-types/<typeCode>.json`

The file follows Kelir's document-type API body, not the DTDS aggregate (Architecture S-11). It also carries the numbering rule, which Kelir stores as a sub-resource.

| Property | Type | Kelir field | Rule |
|---|---|---|---|
| `typeCode` | string ≤ 60 | `typeCode` | REQUIRED; immutable; case exactly as sent to Kelir. A letter, then letters, digits and `_`, judged in capitals |
| `name` | string ≤ 200 | `name` | REQUIRED |
| `description` ⁿ | string | `description` | OPTIONAL |
| `category` ⁿ | string ≤ 64 | `category` | OPTIONAL. `^[A-Z][A-Z0-9_]*$` |
| **`formKey`** ⁿ | string | `formId` | OPTIONAL. Resolved at publish to the latest `PUBLISHED` revision of that form |
| **`listKey`** ⁿ | string | `listId` | OPTIONAL. Kelir checks only that the list exists, not its status |
| `defaultSecurityLevel` | enum | `defaultSecurityLevel` | OPTIONAL. `PUBLIC`, `INTERNAL`, `CONFIDENTIAL`, `RESTRICTED` |
| `targetEntityType` ⁿ | enum | `targetEntityType` | OPTIONAL. `PARTY` or `FACILITY`; Kelir refuses anything else (`ENTITY_NOT_GOVERNABLE`) |
| `status` | enum | `status` | OPTIONAL. `DRAFT`, `ACTIVE`, `DEPRECATED`; Kelir's default is `ACTIVE`, and R-15 writes it |
| `workflows` | array | `workflows` | REQUIRED (may be `[]`). Order preserved |
| `workflows[].`**`workflowKey`** | string | `workflowDefinitionId` | REQUIRED. Resolved at publish to the latest `ACTIVE` revision |
| `workflows[].conditionExpression` | string | `conditionExpression` | OPTIONAL. Absent means an unconditional binding. See R-23: current Kelir stores but never evaluates it |
| `workflows[].priority` | integer | `priority` | REQUIRED (Kelir default 1) |
| `workflows[].validFrom`, `validTo` | date | same | OPTIONAL. `YYYY-MM-DD` |
| `numberingRule` | object | `PUT …/numbering-rule` | OPTIONAL; absent means no rule (a remote rule is deleted at publish; Kelir answers 404 for a type with none) |
| `numberingRule.ruleTemplate` | string | `ruleTemplate` | REQUIRED in the object |
| `numberingRule.sequenceScope` | enum | `sequenceScope` | REQUIRED. DTDS §3 values |
| `numberingRule.sequencePadding` | integer 1–20 | `sequencePadding` | REQUIRED by R-15 (Kelir returns it; default 6) |
| `numberingRule.gapPolicy` | enum | `gapPolicy` | REQUIRED by R-15. `GAPLESS` or `ALLOW_GAPS` |

**Kelir's own rules** *(2026-12-19)*. Beside this table, `validate` applies what Kelir checks when it creates a type and sets its numbering rule: the lengths and grammar above, a binding's window that closes before it opens, two bindings at one priority, and a template without `{sequence}`, with a placeholder Kelir does not know, or by department without `{department}`. Each is `KS-VAL-100` with Kelir's code in `kelirCode`. Kelir holds these rules in its backend, not in `kelir-schema`, so the studio writes them again, and the parity test compares the two on a real Kelir. DTDS's meta-schema is not applied: a file here is the API's body, not DTDS's aggregate.

- **R-21** `retentionPolicyId` is not a KARF property; a remote document type that sets it cannot be pulled in v1 (`KS-PULL-009`, K11).
- **R-22** `numberingRule.nextSequence` MUST NOT appear: it is the tenant's running counter, not configuration, and it differs per tenant (`KS-WSP-009`). Kelir keeps counters in a separate table, so omitting it resets nothing; the server-owned `id`, `documentTypeId`, `sequenceKey` and `isActive` are likewise never written.
- **R-23** Exactly one binding MUST have no `conditionExpression`, and it MUST have the lowest `priority` number of all bindings (`KS-VAL-130`). Current Kelir does not evaluate conditions: at submit it takes the single highest-priority active binding, and if that binding has a condition it starts no workflow and only logs a warning. `validate` therefore also warns on every `conditionExpression` (`KS-VAL-131`) until Kelir routes by condition; DTDS's condition-based selection is not yet implemented.
- **R-35** `typeCode` SHOULD have no lower-case ASCII letter (`KS-VAL-132`, warning). Kelir after `v1.0.0` stores a new type's code in capitals, so a file that spells it otherwise does not find its type again.

```json
{
  "category": "PROCUREMENT",
  "defaultSecurityLevel": "INTERNAL",
  "formKey": "purchase_requisition",
  "listKey": "my_requisitions",
  "name": "Purchase Requisition",
  "numberingRule": {
    "gapPolicy": "GAPLESS",
    "ruleTemplate": "PR-{year}-{sequence}",
    "sequencePadding": 4,
    "sequenceScope": "YEAR"
  },
  "status": "ACTIVE",
  "typeCode": "PR",
  "workflows": [
    { "priority": 1, "workflowKey": "pr_approval" }
  ]
}
```

### 5.4 List — `lists/<listKey>.json`

| Property | Type | Kelir field | Rule |
|---|---|---|---|
| `listKey` | string ≤ 64 | `listKey` | REQUIRED; immutable |
| `title` | string | `title` | REQUIRED |
| `defaultSort` ⁿ | array | `defaultSort` | OPTIONAL. `[{ "key", "dir": "asc" \| "desc" }]` |
| `pageSize` | integer 1–100 | `pageSize` | REQUIRED by R-15 (Kelir default 20) |
| `status` | enum | `status` | REQUIRED by R-15. `DRAFT`, `ACTIVE`, `DEPRECATED` |
| `columns` | array | `columns` | REQUIRED. Each `{columnKey, label, dataType?, format?, isSortable, width?}`; order is display order |
| `filters` | array | `filters` | REQUIRED. Each `{filterKey, label, filterType, optionsJson?, isDefault}`; `filterType` ∈ `TEXT`, `ENUM`, `LOOKUP`, `DATE_RANGE`, `NUMBER_RANGE`, `BOOLEAN` |

- **R-24** `entityId` is not a KARF property (as R-17).
- **R-25** `validate` warns (`KS-VAL-140`) on a column key that is neither a document summary field Kelir's renderer accepts nor `form_data.<key>` naming a data key of a form bound to this list, and on a filter key outside `search`, `status`, `priority`, `entityType`, `entityId`. Kelir itself checks these only at render time. *(2026-12-31, as built: the document fields are Kelir's `SummaryField`, in either spelling, `documentNumber` or `document_number`. A data key is the first part of the path after `form_data.`, and it is judged only where a document type of the workspace names the list and each form so bound is in the workspace.)*

### 5.5 Menu — `menus/<menuKey>.json`

| Property | Type | Kelir field | Rule |
|---|---|---|---|
| `menuKey` | string ≤ 64 | `menuKey` | REQUIRED; immutable |
| `label` | string ≤ 200 | `label` | REQUIRED |
| `icon` ⁿ | string ≤ 64 | `icon` | OPTIONAL. A Lucide icon name |
| **`parentMenuKey`** ⁿ | string | `parentMenuId` | OPTIONAL. Absent means top level |
| `routePath` ⁿ | string ≤ 2048 | `routePath` | OPTIONAL. Starts with a single `/`; absent means a heading |
| `requiredPermission` ⁿ | string ≤ 64 | `requiredPermission` | OPTIONAL. Hides the entry only |
| `sortOrder` | integer | `sortOrder` | REQUIRED by R-15 (default 0) |
| `isEnabled` | boolean | `isEnabled` | REQUIRED by R-15 (default `true`) |

- **R-26** Parent references MUST NOT form a cycle, and a menu MUST NOT have more than 32 ancestors (`KS-VAL-150`). Kelir refuses a cycle, and re-parenting past 32 ancestors (`MENU_TREE_TOO_DEEP`), only on update; KARF applies both always.
- **R-27** A `routePath` of the form `/lists/<listKey>` SHOULD name a workspace list or an external list (`KS-VAL-151`, warning).

## 6. Environments (`kelir.envs.json`)

```json
{
  "environments": {
    "dev":     { "baseUrl": "https://kelir-dev.example.com", "tenant": "ACME" },
    "staging": { "account": "ci-kelir-studio", "baseUrl": "https://kelir-staging.example.com", "tenant": "ACME" },
    "prod":    { "account": "ci-kelir-studio", "baseUrl": "https://kelir.example.com", "protected": true,
                 "requireSignature": true, "signingKeys": ["RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3"],
                 "tenant": "ACME" }
  },
  "version": 1
}
```

| Property | Type | Rule |
|---|---|---|
| `version` | integer | REQUIRED. `1` |
| `environments` | object | REQUIRED. Names match `^[a-z][a-z0-9-]{0,31}$` |
| `….baseUrl` | URL | REQUIRED. `https://`, or `http://` for `localhost`/`127.0.0.1` only. No path beyond `/`; the studio appends `/api/v1` |
| `….tenant` | string | REQUIRED for a multi-tenant instance; sent as `tenantCode` at login |
| `….account` | string | OPTIONAL. The username the studio is expected to act as; used by the drift heuristic before K8 and checked by `whoami` |
| `….protected` | boolean | OPTIONAL. Requires confirmation for `apply`, `publish`, `deprecate` |
| `….requireSignature` | boolean | OPTIONAL. `apply --package` refuses an unsigned package or one not signed by `signingKeys`. With it set, `signingKeys` must list a key (`KS-ENV-008`) |
| `….signingKeys` | string[] | OPTIONAL. minisign public keys, each the last line of a `.pub` file. *(2026-12-19)* Where they are listed, a signature that is present must hold by one of them, required or not; where none is, a signature is reported as not checked |
| `….caCertificate` | path | OPTIONAL. Extra CA bundle, relative to the file |

- **R-28** No property may hold a password, token or private key. A key whose name matches `/(pass|password|secret|token|key)$/i` other than `signingKeys` is refused (`KS-ENV-002`). *(2026-12-13: `password` added; the pattern missed the property this rule's first sentence names first.)*

## 7. Packages

A package is an app at one version, bundled so it can be verified and installed elsewhere.

- **R-29** File name `<pluginId>-<version>.kelir`. Format: ZIP (deflate), entries in byte order of their path, every entry timestamp `1980-01-01T00:00:00`, no extra fields, Unix permissions `0644`. The same app content always yields the same bytes. *(2026-12-19, as built: deflate at level 6 by one compressor written in Rust, so the bytes do not depend on the system. A test holds the test app's package to one SHA-256 on Linux and Windows. A later release that changes the compressor may write other bytes for the same content; the checksum of R-31 is of the content and does not change, and `kelir verify` never compares compressed bytes.)*
- **R-30** Contents: `plugin.json` with `checksum` (and optionally `signature`) set, and every definition file listed in `definitions`, at the same relative paths, in canonical form. Nothing else.
- **R-31** **Checksum**, as [PMS 1.1.0 §2.1](https://github.com/sujanto-gaws/kelir/blob/main/docs/schema/Plugin%20Manifest%20Schema.md) computes it *(changed 2026-12-19, ADR-0010: the manifest is now in it)*. Build the *listing*: for each file of the package, `plugin.json` included, one line `<lowercase hex sha256><two spaces><path>\n`, paths relative to the app root with `/` separators, lines sorted by path in byte order. A definition file's digest is of its bytes. **`plugin.json`'s digest is of the manifest, not of its bytes**: the SHA-256 of what RFC 8785 (JCS) yields for the manifest with its two top-level members `checksum` and `signature` removed, and nothing else removed or added. Then `checksum = "sha256:" + hex(sha256(listing))`. (This is the `sha256sum` format, so standard tools check every line but the manifest's.) ~~For each file except `plugin.json`~~: a package whose name, version or `kelirVersion` was changed after it was built now fails verification.
- **R-32** **Signature.** A minisign (Ed25519) signature over the UTF-8 bytes of the `checksum` string, stored as the base64 of the minisign signature file, trusted comment `pluginId=<id> version=<v>`. *(2026-12-20, as PMS 1.1.0 §2.1 rules it, R-1.)* The signature is prehashed (`ED`), and **a legacy (`Ed`) one is refused** (`KS-PKG-611`); until that day the studio verified either. The base64 is RFC 4648 §4, the standard alphabet with padding, and the string holds no white space and no line break. A verifier checks, in this order: that the signature decodes and is prehashed (`KS-PKG-611`), that its key id is one of the trusted keys (`KS-PKG-612`), that the signature and the signature over its trusted comment hold (`KS-PKG-613`), and that the trusted comment is exactly this package's (`KS-PKG-614`). The checksum does not cover `signature`, so signing changes no other byte of the manifest. minisign 2 has a second kind of key, SLH-DSA: R-32 names Ed25519, so a key or signature of the other kind is refused.
- **R-33** Verification recomputes R-31 from the package entries and compares; then, if required or present, verifies R-32 against the environment's `signingKeys`. *(2026-12-19)* Before either, it refuses a file that two readers could unpack differently (`KS-PKG-605`): an entry that is not the manifest or a file it lists, a listed file that is missing, a directory or a link, a name that is there twice, an entry whose name in the ZIP's directory differs from the one before its data, a ZIP64 archive, and an entry that unpacks to more than 32 MiB. *(2026-12-20)* Also: a listed key that is not a portable file name (R-3), so that no path leaves the package; and a file that does not end with its end record, with no comment, on one disk, its directory ending where that record begins, so that every reader finds the same directory. Also, of the manifest (`KS-PKG-602`, PMS S5 and S6): a number PMS refuses (§7.1), `assets`, and an `events` that holds an entry. `kelir package` builds none of these.
- **R-34** A `version` once packaged is immutable (PMS "Immutable per Version"): a different listing under the same `pluginId@version` is refused by `kelir package` when the git tag `<pluginId>@<version>` already exists. *(2026-12-19, as built with FR-PKG-005)* A package is of a commit, so the tree must be clean unless `--allow-dirty` (`KS-PKG-607`). Where the tag `<pluginId>@<version>` exists, only its own commit, clean, builds that version again; anywhere else, a version at or below the highest tagged one is refused (`KS-PKG-604`).

R-31 and R-32 were proposed into PMS 1.1.0 with K7. PMS 1.1.0 took R-32 as written, and R-31 with the manifest added.

### 7.1 What PMS 1.1.0 left open, and how Kelir ruled

PMS 1.1.0 §2.1 listed points that neither it nor Kelir's ADR-0055 settled. KARF answered them for the packages the studio builds *(2026-12-19, ADR-0010)* and proposed the answers to Kelir ([kelir#1182](https://github.com/sujanto-gaws/kelir/issues/1182)). **The product owner ruled on all of them on 2026-12-20** (PMS revisions R-1 and R-2; the version stays 1.1.0), and this standard follows each ruling. A configuration-only package may now be signed for real. Two answers were corrected, and two points were added that KARF had not asked.

| Point | Ruling, which KARF follows | Against KARF's answer |
|---|---|---|
| Which files count as in the package | R-30: the manifest and the definition files it lists, and nothing else. `kelir verify` refuses a package that holds any other entry | As proposed |
| Whether a path is Unicode-normalised | No. A path is the kind's folder and a key in ASCII lower case (R-3), so it is ASCII | As proposed |
| A path holding a newline or a backslash | Cannot occur in a configuration-only package: the key grammar allows neither | As proposed |
| A stored manifest with a duplicate key or a byte-order mark | Refused before canonicalising (`KS-PKG-602`) | As proposed |
| minisign's legacy or prehashed mode | Prehashed (`ED`, BLAKE2b-512 then Ed25519) **only**. A legacy (`Ed`) signature is refused (`KS-PKG-611`) | **Corrected**: `verify` accepted a legacy one |
| Which base64 R-32 means | RFC 4648 §4, the standard alphabet with padding, over the whole minisign signature file. No white space and no line break | As proposed; the last sentence is added |
| The trusted comment | Exactly `pluginId=<id> version=<v>`, read only after the signature that covers it holds | As proposed |
| Whether S14 and S15 fold case | **S14 folds case (ASCII), as S13 does; S15 compares the key exactly** | **Corrected**: KARF said both fold. As built, the studio compared exactly in both, so S14 is what changed in the code |
| Whether S13 to S16 apply to a 1.0 manifest | They do not; S5's methods do. Not the studio's question: it writes `manifestVersion` 1.1.0 only | — |
| `signature` with no `checksum` | Refused, in a working tree too. Both are absent in a working tree (§3.1), and `verify` requires `checksum` | As proposed |
| A configuration-only manifest that declares `events` | Refused when it holds an entry. Absent or `[]` is valid (§3.1; `KS-PKG-602` in a package) | As proposed |
| A configuration-only manifest that declares `assets` | Refused, whatever it holds (§3.1, `KS-WSP-014`; `KS-PKG-602` in a package). **The studio never writes `assets`** | Not asked; until this ruling `validate` let it pass |
| A key naming a file Windows reserves, or ending in a dot | Refused: `con`, `prn`, `aux`, `nul`, `com1`–`com9`, `lpt1`–`lpt9`, and a key ending in `.` (R-3, `KS-WSP-004`) | As proposed; PMS S13 takes this list |
| A manifest number RFC 8785 cannot write the same for every reader | Refused, judged on the file's own text: a negative zero; a whole number above 2^53 − 1; a number whose RFC 8785 form does not denote exactly the value written (`KS-WSP-014`; `KS-PKG-602` in a package) | Not asked. R-13 writes a number in a round-tripping form, which rules out the third kind only |

What PMS still leaves open is about a code plugin's package, which the studio does not build.

## 8. Conformance and Versioning

- A workspace **conforms** when `kelir fmt --check` and `kelir validate` both pass.
- This standard is versioned with SemVer. A file valid under KARF `1.x` is valid under every later `1.y`. Breaking changes ship with `kelir migrate`, which rewrites a workspace and its manifest in one commit.
- The studio records no KARF version in each file; the manifest's `manifestVersion` and the CLI's supported range decide compatibility.

## 9. Error Codes Defined Here

| Code | Rule | Meaning |
|---|---|---|
| `KS-WSP-003` | R-2 | Unknown file in a definition folder |
| `KS-WSP-005` | R-4 | Keys collide when lower-cased |
| `KS-WSP-007` | R-7 | Manifest and files disagree |
| `KS-WSP-009` | §5, R-22 | Property not allowed in this kind |
| `KS-WSP-011` | §3.2 | Version range uses unsupported syntax |
| `KS-ENV-002` | R-28 | Secret-like property in the environments file |
| `KS-PULL-004` | R-3 | Remote key cannot be a portable file name |
| `KS-PULL-009` | R-17, R-21, R-24 | Remote definition sets a reference with no portable key |
| `KS-VAL-110` | §3.1 | PMS 1.1.0's meta-schema refuses the manifest; `kelirCode` is `S1` |
| `KS-VAL-111` | §3.1 | The app lists no definition yet, which PMS refuses in a package (warning) |
| `KS-VAL-100` | §5 | Kelir's own rules refuse the definition; `kelirCode` names the rule |
| `KS-VAL-101` / `102` | R-16 / R-18 | Body key differs from the definition key |
| `KS-VAL-120` | R-20 | Tenant-specific user assignment |
| `KS-VAL-130` | R-23 | Not exactly one unconditional binding, or it is not the lowest priority number |
| `KS-VAL-131` | R-23 | A binding condition that current Kelir will not evaluate (warning) |
| `KS-VAL-132` | R-35 | A type code not in capitals (warning) |
| `KS-VAL-140` | R-25 | List column or filter the renderer will not accept |
| `KS-VAL-150` / `151` | R-26 / R-27 | Menu cycle or depth; menu route names an unknown list |
| `KS-PKG-601` | R-30 | A file to package is not in canonical form |
| `KS-PKG-602` | §7.1 | A package's manifest has a byte-order mark, a member twice, a number PMS refuses, `assets` or an `events` entry, or no `pluginId`, `version` or `checksum` |
| `KS-PKG-603` | R-33 | The checksum does not hold |
| `KS-PKG-604` | R-34 | The version is already tagged, or lower than a tagged one |
| `KS-PKG-605` | R-30, R-33 | Not a package: an entry too many or too few, or one two readers could take differently |
| `KS-PKG-606` | §3.1 | The app lists no definition, and PMS takes no empty package |
| `KS-PKG-607` | R-34 | The tree differs from the last commit, or is in no repository |
| `KS-PKG-610` | R-33 | The package is not signed, and a signature is required |
| `KS-PKG-611` | R-32 | The signature cannot be read, is not Ed25519, or is a legacy (`Ed`) one |
| `KS-PKG-612` | R-33 | Signed by a key that is not trusted here |
| `KS-PKG-613` | R-33 | The signature does not hold |
| `KS-PKG-614` | R-32 | The signature is of another plugin or version |
| `KS-PKG-615` / `616` | R-32 | The secret key, or a public key, cannot be used |
| `KS-ENV-008` | §6 | `requireSignature` with no `signingKeys` |

The full catalogue is in [System Design §14](../design/01.%20System%20Design%20Document.md).
