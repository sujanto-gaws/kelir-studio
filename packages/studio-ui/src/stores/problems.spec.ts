import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import { api, ApiError } from '@/api'
import { type Found, kelirCheck } from '@/lib/checker'
import type { Report, Violation } from '@/types'
import { useBuffers } from './buffers'
import { useProblems } from './problems'
import { useWorkspace } from './workspace'

vi.mock('@/lib/checker', () => ({ kelirCheck: vi.fn() }))
vi.mock('@/api', async (original) => ({
  ...(await original<typeof import('@/api')>()),
  api: { definition: vi.fn(), check: vi.fn() },
}))

const PATH = 'forms/leave.json'
const v = (message: string, file = PATH, kelirCode?: string): Violation => ({
  code: 'X',
  severity: 'error',
  file,
  pointer: '',
  message,
  kelirCode,
})
const report = (...violations: Violation[]) => ({ violations }) as Report
const kelir = (message: string): Found[] => [
  { code: 'KS-VAL-100', severity: 'error', pointer: '', message, kelirCode: 'K' },
]

beforeEach(async () => {
  vi.useFakeTimers()
  setActivePinia(createPinia())
  vi.mocked(api.definition).mockResolvedValue({
    kind: 'form',
    key: 'leave',
    path: PATH,
    digest: 'd',
    text: '{}',
  })
  vi.mocked(api.check).mockReset().mockResolvedValue(report())
  vi.mocked(kelirCheck).mockReset().mockResolvedValue([])
  useWorkspace().report = report(v('on disk'), v('elsewhere', 'forms/other.json'))
  useProblems()
  await useBuffers().show({ kind: 'form', key: 'leave' })
})
afterEach(() => vi.useRealTimers())

const shown = () =>
  useProblems()
    .violations.map((x) => x.message)
    .sort()
async function type(text: string, wait = 0) {
  useBuffers().edit(useBuffers().active!, text)
  await nextTick()
  await vi.advanceTimersByTimeAsync(wait)
}

it('shows the files on disk until something is typed', () => {
  expect(shown()).toEqual(['elsewhere', 'on disk'])
  expect(kelirCheck).not.toHaveBeenCalled()
})

it('adds up Kelir’s rules from the browser and the rest from the server', async () => {
  vi.mocked(kelirCheck).mockResolvedValue(kelir('kelir'))
  vi.mocked(api.check).mockResolvedValue(
    report(v('reference'), v('kelir', PATH, 'K'), v('manifest', 'plugin.json')),
  )
  await type('{"a":1}', 200)
  expect(shown()).toEqual(['elsewhere', 'kelir', 'on disk'])
  await type('{"a":1}', 1000)
  expect(shown()).toEqual(['elsewhere', 'kelir', 'reference'])
})

it('uses the server for Kelir’s rules when they did not load', async () => {
  vi.mocked(kelirCheck).mockResolvedValue(null)
  vi.mocked(api.check).mockResolvedValue(report(v('kelir', PATH, 'K')))
  await type('{"a":1}', 1000)
  expect(shown()).toEqual(['elsewhere', 'kelir'])
})

it('asks once for a burst of typing, and drops a late answer', async () => {
  let late!: (found: Found[]) => void
  vi.mocked(kelirCheck).mockReturnValueOnce(new Promise((done) => (late = done)))
  for (const text of ['{"a":', '{"a":1', '{"a":1}']) await type(text, 50)
  await vi.advanceTimersByTimeAsync(200)
  expect(kelirCheck).toHaveBeenCalledTimes(1)
  await type('{"a":2}', 1000)
  late(kelir('for the old text'))
  await vi.advanceTimersByTimeAsync(0)
  expect(shown()).toEqual(['elsewhere'])
})

it('tells of text that is not JSON', async () => {
  vi.mocked(api.check).mockRejectedValue(
    new ApiError(422, { code: 'KS-WSP-010', message: 'not JSON' }),
  )
  await type('{', 1000)
  expect(shown()).toEqual(['elsewhere', 'not JSON'])
})

it('goes back to the files on disk once nothing is unsaved', async () => {
  await type('{"a":1}', 1000)
  expect(shown()).toEqual(['elsewhere'])
  useBuffers().discard(useBuffers().active!)
  await nextTick()
  expect(shown()).toEqual(['elsewhere', 'on disk'])
})

it('asks again when another file changed', async () => {
  await type('{"a":1}', 1000)
  vi.mocked(api.check).mockResolvedValue(report(v('its list is gone')))
  useWorkspace().report = report()
  await vi.advanceTimersByTimeAsync(0)
  expect(shown()).toEqual(['its list is gone'])
})
