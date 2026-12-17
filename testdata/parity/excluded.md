# Parity: what is left out

`kelir validate` and Kelir must agree on every rule that needs no tenant (plan §6, criterion 2). These refusals need one, so the parity test ignores them in Kelir's answer. Each is in `TENANT_CODES` in `crates/studio-core/tests/parity.rs`.

| Kelir's code | Why the CLI cannot decide it | Where it is decided |
|---|---|---|
| `ROLE_NOT_LIVE` | Reads the tenant's roles | `kelir plan` (System Design §8.2), and Kelir at publish |
| `DEPARTMENT_NOT_LIVE` | Reads the tenant's departments | Kelir at publish |

The case `wf_dead_role` holds this line: Kelir refuses it at publish, and the CLI accepts it.

Not compared at all:

- **Document types** and the **manifest**: `kelir-schema` has no validator for either yet ([#12](https://github.com/sujanto-gaws/kelir-studio/issues/12), [#13](https://github.com/sujanto-gaws/kelir-studio/issues/13)).
- **Lists** and **menus**: KARF's own property tables check them, and Kelir has no shared validator for them.
- **Keys, names and sizes** around a definition (`formKey`, `title`, the 1 MiB bound): KARF checks them under its own codes.
