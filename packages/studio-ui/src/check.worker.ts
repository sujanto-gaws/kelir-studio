/** Runs Kelir's rules off the page's thread, so that checking a large form
 * never holds up typing. */
import init, { check } from './wasm/studio_wasm'

const ready = init()

addEventListener('message', async (e: MessageEvent<{ n: number; kind: string; text: string }>) => {
  const { n, kind, text } = e.data
  try {
    await ready
    postMessage({ n, found: check(kind, text) })
  } catch {
    postMessage({ n, found: null })
  }
})
