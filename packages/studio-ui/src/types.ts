/** The local API's shapes (docs/design/03 §4). */

export const KINDS = ['form', 'workflow', 'document-type', 'list', 'menu'] as const
export type Kind = (typeof KINDS)[number]

export const KIND_LABELS: Record<Kind, { one: string; many: string }> = {
  form: { one: 'form', many: 'Forms' },
  workflow: { one: 'workflow', many: 'Workflows' },
  'document-type': { one: 'document type', many: 'Document types' },
  list: { one: 'list', many: 'Lists' },
  menu: { one: 'menu entry', many: 'Menus' },
}

export interface Ref {
  kind: Kind
  key: string
}

/** Two keys that differ only by case are one file. */
export const idOf = (r: Ref): string => `${r.kind}/${r.key.toLowerCase()}`

export interface KsError {
  code: string
  message: string
  hint?: string
  file?: string
}

export interface AppInfo {
  manifest: { id?: string; name?: string; version?: string } | null
  root: string
  gitBranch: string | null
  gitDirty: boolean | null
  cliVersion: string
  envs: { name: string; baseUrl: string; tenant: string | null }[]
  /** The one `kelir studio --env` named. */
  env: string | null
  error?: KsError
  envsError?: KsError
}

export interface Row extends Ref {
  path: string
  /** `null` when the manifest lists it and there is no file. */
  digest: string | null
  title: string | null
  gitStatus: 'clean' | 'modified' | 'added' | 'untracked' | null
  error?: KsError
}

/** What a file holds: `text` exactly, whatever it is. */
export interface Disk {
  digest: string
  text: string
}

export interface Definition extends Ref, Disk {
  path: string
}

export interface Violation {
  code: string
  severity: 'error' | 'warning'
  file: string
  pointer: string
  /** Kelir's own code, when the rule is Kelir's. */
  kelirCode?: string
  message: string
}

export interface Report {
  ok: boolean
  violations: Violation[]
  counts: { error: number; warning: number }
  deferred: string[]
}

/** Who the server is signed in as, on an environment. */
export interface Who {
  env: string
  baseUrl: string
  tenant: string | null
  kelirVersion: string
  username: string
}

/** A definition as an environment has it; `remote` is laid out as the file is. */
export interface Remote {
  remote: string | null
  remoteLabel: string | null
  notes: string[]
}

export interface Role {
  roleCode: string
  name: string
}

export interface Action {
  seq: number
  action: string
  ref: Ref
  detail: string
  changes: { op: 'add' | 'remove' | 'replace' | 'move'; path: string; summary: string }[]
}

/** What the page shows of `plan@1`. */
export interface Plan {
  createdAt: string
  target: { env: string; kelirVersion: string; account: string }
  phases: { apply: Action[]; publish: Action[] }
  noOp: Ref[]
  blocked: { ref: Ref; code: string; reason: string; hint?: string }[]
  warnings: string[]
}
