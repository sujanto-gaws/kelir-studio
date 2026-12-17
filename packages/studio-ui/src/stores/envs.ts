import { defineStore } from 'pinia'
import { computed, ref } from 'vue'

import { api, ApiError } from '@/api'
import type { KsError, Role, Who } from '@/types'

/** The environment chosen to read from. None is asked anything before that. */
export const useEnvs = defineStore('envs', () => {
  const chosen = ref('')
  const who = ref<Who | null>(null)
  const roles = ref<Role[]>([])
  const error = ref<KsError | null>(null)
  const busy = ref(false)

  /** The environment in use: chosen, and it let the server in. */
  const name = computed(() => who.value?.env ?? null)

  async function choose(env: string): Promise<void> {
    chosen.value = env
    who.value = error.value = null
    roles.value = []
    busy.value = env !== ''
    if (!env) return
    try {
      const answer = await api.whoami(env)
      if (chosen.value !== env) return
      who.value = answer
      // Suggestions only: an account that may not list roles types them.
      const found = await api.roles(env).catch(() => [])
      if (chosen.value === env) roles.value = found
    } catch (e) {
      if (!(e instanceof ApiError)) throw e
      if (chosen.value === env) error.value = e.detail
    } finally {
      if (chosen.value === env) busy.value = false
    }
  }

  return { chosen, who, name, roles, error, busy, choose }
})
