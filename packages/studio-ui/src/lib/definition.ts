import type { JfssDefinition } from '@kelir/builders/types'

/** What a builder edits of a file, or why it cannot. */
export type Read<T> =
  { ok: true; body: Record<string, unknown>; definition: T } | { ok: false; why: string }

const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v)

/**
 * The numbers of `text` that a browser would change: one with more digits than
 * a double holds. The builders would write them back rounded.
 */
export function unsafeNumbers(text: string): string[] {
  const found: string[] = []
  // Strings first, so that digits inside them are not taken for numbers.
  const bare = text.replace(/"(?:[^"\\]|\\.)*"/g, '""')
  for (const [token] of bare.matchAll(/-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/g)) {
    const digits = token.replace(/^-/, '').split(/[eE]/)[0].replace('.', '').replace(/^0+/, '')
    if (digits.replace(/0+$/, '').length > 15) found.push(token)
  }
  return found
}

/** The file's `definition`, when it is a JSON object with one. */
export function readDefinition<T = JfssDefinition>(text: string): Read<T> {
  let body: unknown
  try {
    body = JSON.parse(text)
  } catch {
    return { ok: false, why: 'The file is not JSON.' }
  }
  if (!isObject(body)) return { ok: false, why: 'The file is not a JSON object.' }
  if (!isObject(body.definition)) return { ok: false, why: 'The file has no `definition` object.' }
  const unsafe = unsafeNumbers(text)
  if (unsafe.length) {
    return {
      ok: false,
      why: `${unsafe.join(', ')} has more digits than the browser keeps, so it is edited as JSON only.`,
    }
  }
  return { ok: true, body, definition: body.definition as T }
}

/** `text` with its `definition` replaced, in the layout the server writes. */
export function writeDefinition(text: string, definition: unknown): string {
  const body = JSON.parse(text) as Record<string, unknown>
  body.definition = definition
  return `${JSON.stringify(body, null, 2)}\n`
}

/**
 * As [`writeDefinition`], for a workflow: a name or description the builder
 * changed is the file's too, as Kelir's editor sends both from one field.
 */
export function writeWorkflow(text: string, definition: Record<string, unknown>): string {
  const body = JSON.parse(text) as Record<string, unknown>
  const before = (body.definition ?? {}) as Record<string, unknown>
  for (const field of ['name', 'description']) {
    if (definition[field] === before[field]) continue
    if (definition[field] === undefined) delete body[field]
    else body[field] = definition[field]
  }
  body.definition = definition
  return `${JSON.stringify(body, null, 2)}\n`
}

/** Whether `definition` is what `text` holds already. */
export function holds(text: string, definition: unknown): boolean {
  const read = readDefinition(text)
  return read.ok && JSON.stringify(read.definition) === JSON.stringify(definition)
}

/** A file's pointer as the builders' detail path: `/definition/components/0` → `definition.components.0`. */
export const detailPath = (pointer: string): string =>
  pointer
    .split('/')
    .slice(1)
    .map((t) => t.replace(/~1/g, '/').replace(/~0/g, '~'))
    .join('.')

/** A file's pointer inside the definition, as the builders' `focusPointer` takes it, or `null`. */
export function insideDefinition(pointer: string): string | null {
  if (pointer === '/definition') return ''
  return pointer.startsWith('/definition/') ? pointer.slice('/definition'.length) : null
}
