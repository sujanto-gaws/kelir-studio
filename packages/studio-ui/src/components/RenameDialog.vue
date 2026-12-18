<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import { api, ApiError } from '@/api'
import { Button } from '@kelir/builders/ui/button'
import { Dialog } from '@kelir/builders/ui/dialog'
import { Input } from '@kelir/builders/ui/input'
import { Label } from '@kelir/builders/ui/label'
import { useBuffers } from '@/stores/buffers'
import { useWorkspace } from '@/stores/workspace'
import { KIND_LABELS, type Row } from '@/types'

const props = defineProps<{ row: Row }>()
const open = defineModel<boolean>('open', { required: true })

const key = ref('')
const error = ref('')
const busy = ref(false)
const buffers = useBuffers()
const workspace = useWorkspace()

watch(
  open,
  () => {
    key.value = props.row.key
    error.value = ''
  },
  { immediate: true },
)

// It rewrites the files that name it, so what is typed in them is saved first.
const unsaved = computed(() => buffers.dirty.map((b) => b.key))
const kind = computed(() => KIND_LABELS[props.row.kind].one)

async function rename(): Promise<void> {
  if (unsaved.value.length) return
  busy.value = true
  error.value = ''
  try {
    const done = await api.rename(props.row, key.value.trim())
    buffers.renamed(props.row, done)
    open.value = false
    await Promise.all([workspace.refresh(), buffers.reconcileAll()])
  } catch (e) {
    if (!(e instanceof ApiError)) throw e
    error.value = e.detail.hint ? `${e.message} (${e.detail.hint})` : e.message
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <Dialog
    v-model:open="open"
    :title="`Rename ${row.key}`"
    description="Renames the file, and the key wherever this app names it."
  >
    <form id="rename-definition" class="space-y-2" @submit.prevent="rename">
      <Label for="rename-key">New key</Label>
      <Input
        id="rename-key"
        v-model="key"
        autocomplete="off"
        required
        :invalid="error !== ''"
        described-by="rename-key-help"
      />
      <p v-if="error" id="rename-key-help" role="alert" class="text-destructive">
        Not renamed: {{ error }}
      </p>
      <p v-else-if="unsaved.length" id="rename-key-help" role="alert" class="text-destructive">
        Save or discard the changes to {{ unsaved.join(', ') }} first.
      </p>
      <p v-else id="rename-key-help" class="text-muted-foreground">
        Kelir cannot rename a key. Publishing creates a new {{ kind }}, and leaves
        <code>{{ row.key }}</code> as it is unless you publish with
        <code class="whitespace-nowrap">--deprecate-removed</code> once this is committed.
      </p>
    </form>
    <template #footer>
      <Button variant="outline" @click="open = false">Cancel</Button>
      <Button
        type="submit"
        form="rename-definition"
        :loading="busy"
        :disabled="unsaved.length > 0 || !key.trim() || key.trim() === row.key"
      >
        Rename
      </Button>
    </template>
  </Dialog>
</template>
