<script setup lang="ts">
import { onMounted, ref } from 'vue'

import { api, ApiError } from '@/api'
import { Alert } from '@kelir/builders/ui/alert'
import { Button } from '@kelir/builders/ui/button'
import type { Buffer } from '@/stores/buffers'
import type { KsError, Remote } from '@/types'
import CompareView from './CompareView.vue'

const props = defineProps<{ buffer: Buffer; env: string }>()

const found = ref<Remote | null>(null)
const error = ref<KsError | null>(null)
const busy = ref(false)

async function load(): Promise<void> {
  busy.value = true
  error.value = null
  try {
    found.value = await api.remote(props.env, props.buffer)
  } catch (e) {
    if (!(e instanceof ApiError)) throw e
    found.value = null
    error.value = e.detail
  } finally {
    busy.value = false
  }
}
onMounted(load)
</script>

<template>
  <div class="space-y-3 overflow-auto p-3 text-sm">
    <div class="flex items-center gap-3">
      <p class="mr-auto">
        <template v-if="found?.remote === null">Not live on {{ env }}.</template>
        <template v-else-if="found && found.remote === buffer.text">
          The same as on {{ env }}.
        </template>
        <template v-else-if="busy">Asking {{ env }}…</template>
      </p>
      <Button size="sm" variant="outline" :loading="busy" @click="load">Ask again</Button>
    </div>
    <Alert v-if="error" variant="destructive">
      {{ error.message }}
      <span v-if="error.hint"> ({{ error.hint }})</span>
    </Alert>
    <ul v-if="found?.notes.length" class="list-disc pl-5 text-muted-foreground">
      <li v-for="note in found.notes" :key="note">{{ note }}</li>
    </ul>
    <CompareView
      v-if="found && found.remote !== null && found.remote !== buffer.text"
      :key="found.remote + buffer.text"
      :left="found.remote"
      :right="buffer.text"
      :left-label="`On ${env}, ${found.remoteLabel}`"
      right-label="Yours, in this tab"
    />
  </div>
</template>
