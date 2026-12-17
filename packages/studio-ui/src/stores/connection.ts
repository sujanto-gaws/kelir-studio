import { defineStore } from 'pinia'
import { ref } from 'vue'

import { api, ApiError, TAB } from '@/api'
import { load } from '@/lib/checker'
import type { Kind } from '@/types'
import { useBuffers } from './buffers'
import { useEnvs } from './envs'
import { useWorkspace } from './workspace'

interface FileEvent {
  kind: Kind
  key: string
  writer?: string | null
}

/** `no-link`: the page was opened, or reloaded, without the link. */
export type State = 'connecting' | 'no-link' | 'on' | 'lost'

export const useConnection = defineStore('connection', () => {
  const state = ref<State>('connecting')
  const why = ref('')
  let source: EventSource | null = null

  async function connect(): Promise<void> {
    const hash = location.hash
    // Out of the address bar and the history at once.
    history.replaceState(null, '', '/')
    try {
      if (!(await api.connect(hash))) {
        if (state.value === 'connecting') state.value = 'no-link'
        return
      }
    } catch (e) {
      if (!(e instanceof ApiError)) throw e
      state.value = 'no-link'
      why.value = e.code === 'KS-SRV-705' ? 'That link was used already.' : e.message
      return
    }
    listen()
  }

  function listen(): void {
    const workspace = useWorkspace()
    const buffers = useBuffers()
    const envs = useEnvs()
    source?.close()
    source = api.events()

    // Comes first, also after a connection that was lost for a while.
    source.addEventListener('hello', async () => {
      state.value = 'on'
      await workspace.refresh()
      buffers.restore()
      // The page is in use; now what it needs for editing.
      load()
      if (workspace.app?.env && !envs.chosen) void envs.choose(workspace.app.env)
      await buffers.reconcileAll()
    })
    source.onerror = () => {
      // The browser tries again by itself, unless the server refused.
      state.value = 'lost'
    }
    const onFile = (e: MessageEvent<string>) => {
      const change = JSON.parse(e.data) as FileEvent
      void workspace.refresh()
      const b = buffers.find(change)
      if (b && change.writer !== TAB) void buffers.reconcile(b)
    }
    for (const name of ['file-changed', 'file-added', 'file-removed']) {
      source.addEventListener(name, onFile)
    }
    for (const name of ['manifest-changed', 'git-changed']) {
      source.addEventListener(name, () => void workspace.refresh())
    }
  }

  return { state, why, connect }
})
