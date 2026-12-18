import type {
  AppInfo,
  Definition,
  Disk,
  KsError,
  Plan,
  Ref,
  Remote,
  Report,
  Role,
  Row,
  Who,
} from './types'

const BASE = '/_studio/api/v1'

/** Names this tab in the change feed, so that it knows its own saves. */
export const TAB = crypto.randomUUID()

export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly detail: KsError,
    /** For a conflict: what is on disk now, `null` when the file is gone. */
    readonly current?: Disk | null,
  ) {
    super(detail.message)
  }

  get code(): string {
    return this.detail.code
  }
}

/** Kept in memory only: a page that is reloaded needs the link again. */
let token = ''

async function call<T>(method: string, path: string, body?: object): Promise<T> {
  let answer: Response
  try {
    answer = await fetch(BASE + path, {
      method,
      headers: {
        Authorization: `Bearer ${token}`,
        ...(method === 'GET' ? {} : { 'Content-Type': 'application/json' }),
      },
      body: method === 'GET' ? undefined : JSON.stringify(body ?? {}),
    })
  } catch {
    throw new ApiError(0, { code: 'OFFLINE', message: '`kelir studio` is not running' })
  }
  if (answer.status === 204) return undefined as T
  const data = await answer.json().catch(() => null)
  if (answer.ok && data !== null) return data as T
  throw new ApiError(
    answer.status,
    data?.code ? data : { code: 'HTTP', message: `the server answered ${answer.status}` },
    data?.current,
  )
}

const refOf = ({ kind, key }: Ref): Ref => ({ kind, key })
const at = (r: Ref) => `/definitions/${r.kind}/${encodeURIComponent(r.key)}`

export const api = {
  /** Takes the token from the link, or for the code the browser was opened with. */
  async connect(hash: string): Promise<boolean> {
    const given = new URLSearchParams(hash.replace(/^#/, ''))
    const code = given.get('code')
    if (given.get('token')) token = given.get('token')!
    else if (code) token = (await call<{ token: string }>('POST', '/session', { code })).token
    else return false
    return true
  },
  events: () => new EventSource(`${BASE}/events?token=${encodeURIComponent(token)}`),
  app: () => call<AppInfo>('GET', '/app'),
  definitions: () => call<Row[]>('GET', '/definitions'),
  definition: (r: Ref) => call<Definition>('GET', at(r)),
  save: (r: Ref, text: string, baseDigest: string) =>
    call<Disk & { validation: Report }>('PUT', at(r), { text, baseDigest, tab: TAB }),
  create: (r: Ref, from?: Ref) =>
    call<Ref & { path: string }>('POST', '/definitions', {
      ...refOf(r),
      from: from && refOf(from),
      tab: TAB,
    }),
  /** The file, what refers to it and `plugin.json` (FR-WSP-007). */
  rename: (r: Ref, newKey: string) =>
    call<Ref & { path: string; changed: string[] }>('POST', `${at(r)}/rename`, {
      newKey,
      tab: TAB,
    }),
  remove: (r: Ref, baseDigest: string | null) =>
    call<void>('DELETE', at(r), { baseDigest, tab: TAB }),
  /** The report as if the file held `text`. */
  check: (r: Ref, text: string) => call<Report>('POST', '/validate/body', { ...refOf(r), text }),
  // What a Kelir holds: read only, and only once an environment is chosen.
  whoami: (env: string) => call<Who>('GET', `/envs/${env}/whoami`),
  roles: (env: string) => call<Role[]>('GET', `/envs/${env}/roles`),
  plan: (env: string) => call<Plan>('GET', `/envs/${env}/plan`),
  remote: (env: string, r: Ref) =>
    call<Remote>('GET', `/envs/${env}/diff/${r.kind}/${encodeURIComponent(r.key)}`),
  validate: () => call<Report>('POST', '/validate'),
}
