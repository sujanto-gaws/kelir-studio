// The JavaScript a page loads before anything is opened stays within budget
// (docs/design/03 §9).
import { readFileSync } from 'node:fs'
import { gzipSync } from 'node:zlib'

const BUDGET = 350 * 1024
const dist = new URL('../dist/', import.meta.url)
const manifest = JSON.parse(readFileSync(new URL('.vite/manifest.json', dist), 'utf8'))

const first = new Set()
const visit = (name) => {
  if (first.has(name)) return
  first.add(name)
  manifest[name].imports?.forEach(visit)
}
Object.keys(manifest)
  .filter((name) => manifest[name].isEntry)
  .forEach(visit)
if (first.size === 0) throw new Error('the manifest names no entry')

const size = [...first]
  .map((name) => gzipSync(readFileSync(new URL(manifest[name].file, dist))).length)
  .reduce((a, b) => a + b, 0)
console.log(`first load: ${(size / 1024).toFixed(0)} KB of ${BUDGET / 1024} KB, gzipped`)
if (size > BUDGET) process.exit(1)
