import { defineStore } from 'pinia'
import { computed, ref } from 'vue'

import { api, ApiError } from '@/api'
import type { AppInfo, KsError, Report, Row } from '@/types'

/** The app as it is on disk: what it has, and what is wrong with it. */
export const useWorkspace = defineStore('workspace', () => {
  const app = ref<AppInfo | null>(null)
  const rows = ref<Row[]>([])
  const report = ref<Report | null>(null)
  const checking = ref(false)
  const failure = ref<KsError | null>(null)

  let running: Promise<void> | null = null
  let again = false

  async function load(): Promise<void> {
    checking.value = true
    try {
      do {
        again = false
        ;[app.value, rows.value, report.value] = await Promise.all([
          api.app(),
          api.definitions(),
          api.validate(),
        ])
      } while (again)
      failure.value = null
    } catch (e) {
      if (!(e instanceof ApiError)) throw e
      failure.value = e.detail
    } finally {
      checking.value = false
      running = null
    }
  }

  /** One look at a time; a change during it has it look once more. */
  function refresh(): Promise<void> {
    if (running) again = true
    else running = load()
    return running
  }

  const errorsIn = computed(() => {
    const out = new Map<string, number>()
    for (const v of report.value?.violations ?? []) {
      if (v.severity === 'error') out.set(v.file, (out.get(v.file) ?? 0) + 1)
    }
    return out
  })

  return { app, rows, report, checking, failure, refresh, errorsIn }
})
