// @vitest-environment node
/** The rules as built for the browser, against Kelir's recorded answers: the
 * corpus `crates/studio-core/tests/parity.rs` runs through the CLI. */
import { readFileSync } from 'node:fs'
import { performance } from 'node:perf_hooks'

import { beforeAll, describe, expect, it } from 'vitest'

import { check, initSync } from '@/wasm/studio_wasm'

interface Case {
  id: string
  kind: string
  definition: unknown
  refused: { pointer: string; code: string }[]
}

const file = (path: string) => readFileSync(new URL(path, import.meta.url))
const cases: Case[] = JSON.parse(file('../../../../testdata/parity/cases.json').toString())

beforeAll(() => void initSync({ module: file('../wasm/studio_wasm_bg.wasm') }))

/** As a set: one place may be refused twice for one reason, in other words. */
const set = (all: string[]) => [...new Set(all)].sort()
const refused = (kind: string, body: unknown) =>
  set(
    (JSON.parse(check(kind, JSON.stringify(body))) as { pointer: string; kelirCode: string }[]).map(
      (v) => `${v.pointer} ${v.kelirCode}`,
    ),
  )

describe('Kelir’s rules in the browser', () => {
  it.each(cases)('agree with Kelir on $id', ({ kind, definition, refused: recorded }) => {
    // A document type's case holds the whole file; the others, its `definition`.
    const body = kind === 'document-type' ? definition : { definition }
    expect(refused(kind, body)).toEqual(set(recorded.map((r) => `${r.pointer} ${r.code}`)))
  })

  it('say nothing about what is no definition', () => {
    for (const text of ['', '{', '[]', '1']) expect(check('form', text)).toBe('[]')
    expect(check('menu', '{"definition": 1}')).toBe('[]')
    expect(check('nothing', '{}')).toBe('[]')
  })

  it('check a form of 200 fields in under 150 ms (NFR-PERF-004)', () => {
    const components = Array.from({ length: 200 }, (_, i) => ({
      id: `f${i}`,
      role: 'data',
      type: 'number',
      key: `f${i}`,
      label: `Field ${i}`,
      validation: { type: 'number' },
      ...(i > 0 && { calculate: { '+': [{ var: `f${i - 1}` }, 1] } }),
    }))
    const text = JSON.stringify({ definition: { formId: 'big', version: '2.0.1', components } })
    expect(check('form', text)).toBe('[]')
    const times = Array.from({ length: 10 }, () => {
      const start = performance.now()
      check('form', text)
      return performance.now() - start
    }).sort((a, b) => a - b)
    console.log(`200 fields: ${times[5].toFixed(1)} ms, median of 10`)
    expect(times[5]).toBeLessThan(150)
  })
})
