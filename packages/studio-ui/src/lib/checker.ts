import type { Kind, Violation } from '@/types'

/** A violation in the text given, which has no file yet. */
export type Found = Omit<Violation, 'file'>

let worker: Worker | null | undefined
let last = 0
const waiting = new Map<number, (found: Found[] | null) => void>()

function failed(): void {
  worker = null
  waiting.forEach((done) => done(null))
  waiting.clear()
}

/** Starts loading Kelir's rules, once. Called when the page is in use already. */
export function load(): void {
  if (worker !== undefined) return
  try {
    worker = new Worker(new URL('../check.worker.ts', import.meta.url), { type: 'module' })
  } catch {
    failed()
    return
  }
  worker.onerror = failed
  worker.onmessage = (e: MessageEvent<{ n: number; found: string | null }>) => {
    const { n, found } = e.data
    waiting.get(n)?.(found === null ? null : JSON.parse(found))
    waiting.delete(n)
  }
}

/** What Kelir refuses in `text`; `null` when its rules did not load. */
export function kelirCheck(kind: Kind, text: string): Promise<Found[] | null> {
  load()
  if (!worker) return Promise.resolve(null)
  const n = ++last
  worker.postMessage({ n, kind, text })
  return new Promise((done) => waiting.set(n, done))
}
