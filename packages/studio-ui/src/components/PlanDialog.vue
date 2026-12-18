<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import { api, ApiError } from '@/api'
import { Alert } from '@kelir/builders/ui/alert'
import { Button } from '@kelir/builders/ui/button'
import { Dialog } from '@kelir/builders/ui/dialog'
import { useBuffers } from '@/stores/buffers'
import { KIND_LABELS, type KsError, type Plan, type Ref } from '@/types'

const props = defineProps<{ env: string }>()
const open = defineModel<boolean>('open', { required: true })

const buffers = useBuffers()
const plan = ref<Plan | null>(null)
const error = ref<KsError | null>(null)
const busy = ref(false)

async function load(): Promise<void> {
  busy.value = true
  plan.value = error.value = null
  try {
    plan.value = await api.plan(props.env)
  } catch (e) {
    if (!(e instanceof ApiError)) throw e
    error.value = e.detail
  } finally {
    busy.value = false
  }
}
watch(open, (isOpen) => void (isOpen && load()))

const nameOf = (r: Ref) => `${KIND_LABELS[r.kind].one} ${r.key}`
const SIGNS = { add: '+', remove: '-', replace: '~', move: '>' }

const phases = computed(() => {
  if (!plan.value) return []
  const { apply, publish } = plan.value.phases
  return [
    { title: 'Staged as drafts, which users do not see', command: 'apply', actions: apply },
    { title: 'Goes live', command: 'publish', actions: publish },
  ].filter((p) => p.actions.length > 0)
})
</script>

<template>
  <Dialog
    v-model:open="open"
    class="max-w-4xl"
    :title="`Plan for ${env}`"
    description="What publishing the saved files would do. The studio changes nothing there itself."
  >
    <p v-if="busy">Asking {{ env }}…</p>
    <Alert v-if="error" variant="destructive">
      <strong>No plan:</strong> {{ error.message }}
      <span v-if="error.hint"> ({{ error.hint }})</span>
    </Alert>
    <div v-if="plan" class="space-y-4">
      <p v-if="buffers.dirty.length" class="text-muted-foreground">
        Unsaved changes in {{ buffers.dirty.map((b) => b.key).join(', ') }} are not part of it.
      </p>
      <section v-if="plan.blocked.length">
        <h3 class="font-medium text-destructive">
          Blocked: nothing can go there until this is settled
        </h3>
        <ul>
          <li v-for="(b, i) in plan.blocked" :key="i" class="py-1">
            <strong>{{ nameOf(b.ref) }}</strong>: {{ b.reason }}
            <span class="text-muted-foreground">
              {{ b.hint }} <span class="font-mono text-xs">{{ b.code }}</span>
            </span>
          </li>
        </ul>
      </section>
      <section v-for="phase in phases" :key="phase.command">
        <h3 class="font-medium">{{ phase.title }}</h3>
        <ul>
          <li v-for="a in phase.actions" :key="a.seq" class="py-1">
            <strong>{{ nameOf(a.ref) }}</strong>: {{ a.action }}, {{ a.detail }}
            <ul class="pl-4 font-mono text-xs text-muted-foreground">
              <li v-for="(c, i) in a.changes" :key="i">
                {{ SIGNS[c.op] }} {{ c.path }} {{ c.summary }}
              </li>
            </ul>
          </li>
        </ul>
      </section>
      <p v-if="phases.length === 0 && plan.blocked.length === 0">Nothing to change.</p>
      <p v-if="plan.noOp.length" class="text-muted-foreground">
        Already the same: {{ plan.noOp.map(nameOf).join(', ') }}.
      </p>
      <ul v-if="plan.warnings.length" class="list-disc pl-5 text-muted-foreground">
        <li v-for="w in plan.warnings" :key="w">{{ w }}</li>
      </ul>
      <section v-if="phases.length && plan.blocked.length === 0">
        <h3 class="font-medium">To do it, in a terminal</h3>
        <pre
          class="mt-1 rounded-md bg-muted p-3"
        ><template v-for="p in phases" :key="p.command">kelir {{ p.command }} --env {{ env }}
</template></pre>
      </section>
    </div>
    <template #footer>
      <Button variant="outline" :loading="busy" @click="load">Ask again</Button>
    </template>
  </Dialog>
</template>
