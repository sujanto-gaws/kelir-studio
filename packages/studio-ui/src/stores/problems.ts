import { defineStore } from 'pinia'
import { computed, reactive, ref, watch } from 'vue'

import { api, ApiError } from '@/api'
import { kelirCheck } from '@/lib/checker'
import type { Violation } from '@/types'
import { type Buffer, useBuffers } from './buffers'
import { useWorkspace } from './workspace'

/** Pause in typing before Kelir's rules run, and before the server is asked. */
const KELIR_AFTER = 150
const SERVER_AFTER = 500

/** What is wrong with text that is not saved; `null` while not known. */
interface Live {
  /** Kelir's own rules, run in the browser. */
  kelir: Violation[] | null
  /** The server's answer: the rules of the app's files, and Kelir's again. */
  server: Violation[] | null
}

/** Everything wrong with the app as it would be if every open tab were saved. */
export const useProblems = defineStore('problems', () => {
  const workspace = useWorkspace()
  const buffers = useBuffers()
  const live = reactive(new Map<string, Live>())
  /** The place a click asked for, until its editor has gone there. */
  const target = ref<{ id: string; pointer: string } | null>(null)

  const checked = new Map<string, string>()
  const timers = new Map<string, ReturnType<typeof setTimeout>[]>()

  function forget(id: string): void {
    timers.get(id)?.forEach(clearTimeout)
    timers.delete(id)
    checked.delete(id)
    live.delete(id)
  }

  /** Takes an answer unless the text has moved on since it was asked for. */
  function settle(b: Buffer, text: string, part: Partial<Live>): void {
    const entry = live.get(b.id)
    if (entry && checked.get(b.id) === text) Object.assign(entry, part)
  }

  async function askKelir(b: Buffer, text: string): Promise<void> {
    const found = await kelirCheck(b.kind, text)
    settle(b, text, { kelir: found && found.map((v) => ({ ...v, file: b.path })) })
  }

  async function askServer(b: Buffer, text: string): Promise<void> {
    try {
      const report = await api.check(b, text)
      settle(b, text, { server: report.violations.filter((v) => v.file === b.path) })
    } catch (e) {
      if (!(e instanceof ApiError)) throw e
      if (e.code !== 'KS-WSP-010') return
      const { code, message } = e.detail
      const broken: Violation = { code, message, severity: 'error', file: b.path, pointer: '' }
      settle(b, text, { kelir: [], server: [broken] })
    }
  }

  function schedule(b: Buffer): void {
    const text = b.text
    timers.get(b.id)?.forEach(clearTimeout)
    checked.set(b.id, text)
    if (!live.has(b.id)) live.set(b.id, { kelir: null, server: null })
    timers.set(b.id, [
      setTimeout(() => void askKelir(b, text), KELIR_AFTER),
      setTimeout(() => void askServer(b, text), SERVER_AFTER),
    ])
  }

  watch(
    () => buffers.dirty.map((b) => [b.id, b.text]),
    () => {
      const dirty = new Set(buffers.dirty.map((b) => b.id))
      for (const id of [...live.keys()]) if (!dirty.has(id)) forget(id)
      for (const b of buffers.dirty) if (checked.get(b.id) !== b.text) schedule(b)
    },
    { deep: true },
  )
  // What other files hold decides whether a reference leads anywhere.
  watch(
    () => workspace.report,
    () => buffers.dirty.forEach((b) => void askServer(b, b.text)),
  )

  const violations = computed<Violation[]>(() => {
    const disk = workspace.report?.violations ?? []
    const unsaved = buffers.dirty.filter((b) => live.has(b.id))
    const replaced = new Set(unsaved.map((b) => b.path))
    return [
      ...disk.filter((v) => !replaced.has(v.file)),
      ...unsaved.flatMap((b) => {
        const { kelir, server } = live.get(b.id)!
        // Until the first answer, what was wrong before.
        const rest = server ?? disk.filter((v) => v.file === b.path)
        return kelir ? [...kelir, ...rest.filter((v) => !v.kelirCode)] : rest
      }),
    ]
  })

  const inFile = (path: string) => violations.value.filter((v) => v.file === path)

  const errorsIn = computed(() => {
    const out = new Map<string, number>()
    for (const v of violations.value) {
      if (v.severity === 'error') out.set(v.file, (out.get(v.file) ?? 0) + 1)
    }
    return out
  })
  const count = (severity: Violation['severity']) =>
    violations.value.filter((v) => v.severity === severity).length

  return { violations, inFile, errorsIn, count, target }
})
