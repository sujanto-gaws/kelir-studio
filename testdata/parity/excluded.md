# Parity: what is left out

`kelir validate` and Kelir must agree on every rule that needs no tenant (plan §6, criterion 2). These refusals need one, so the parity test ignores them in Kelir's answer. Each is in `TENANT_CODES` in `crates/studio-core/tests/parity.rs`.

| Kelir's code | Why the CLI cannot decide it | Where it is decided |
|---|---|---|
| `ROLE_NOT_LIVE` | Reads the tenant's roles | `kelir plan` (System Design §8.2), and Kelir at publish |
| `DEPARTMENT_NOT_LIVE` | Reads the tenant's departments | Kelir at publish |

The case `wf_dead_role` holds this line: Kelir refuses it at publish, and the CLI accepts it.

Not compared at all:

- **The manifest**: it is judged by Kelir's PMS 1.1.0 meta-schema itself, copied from the pinned commit, and Kelir has no route that takes a manifest yet.
- **A document type wrong both in itself and in its numbering rule.** Kelir takes the two in separate requests and never reaches the rule of a type it refused, so each case is wrong in one. The CLI reports both.
- **A document type's enumerations and JSON types** (`defaultSecurityLevel`, `status`, `sequenceScope`, `gapPolicy`): Kelir refuses them while reading the request, without a rule code, and KARF's property table refuses them under its own.
- **A numbering rule's `nextSequence`**: KARF forbids it in a file (R-22).
- **Lists** and **menus**: KARF's own property tables check them, and Kelir has no shared validator for them.
- **Keys, names and sizes** around a definition (`formKey`, `title`, the 1 MiB bound): KARF checks them under its own codes.
