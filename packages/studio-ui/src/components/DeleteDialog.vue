<script setup lang="ts">
import { ref, watch } from 'vue'

import { api, ApiError } from '@/api'
import { Button } from '@kelir/builders/ui/button'
import { Dialog } from '@kelir/builders/ui/dialog'
import { isDirty, useBuffers } from '@/stores/buffers'
import { useWorkspace } from '@/stores/workspace'
import type { Row } from '@/types'

const props = defineProps<{ row: Row }>()
const open = defineModel<boolean>('open', { required: true })

const error = ref('')
const busy = ref(false)
const buffers = useBuffers()
const workspace = useWorkspace()

watch(open, () => (error.value = ''))

async function remove(): Promise<void> {
  busy.value = true
  error.value = ''
  try {
    await api.remove(props.row, props.row.digest)
    const b = buffers.find(props.row)
    if (b) buffers.close(b)
    open.value = false
  } catch (e) {
    if (!(e instanceof ApiError)) throw e
    error.value = e.message
  } finally {
    busy.value = false
    void workspace.refresh()
  }
}

const hasUnsaved = () => {
  const b = buffers.find(props.row)
  return b !== undefined && isDirty(b)
}
</script>

<template>
  <Dialog v-model:open="open" :title="`Delete ${row.key}?`">
    <p>
      This deletes <code>{{ row.path }}</code> and takes it off <code>plugin.json</code>. What is
      already in Kelir stays there.
    </p>
    <p v-if="row.gitStatus === 'untracked'" class="mt-2">
      The file is not in git, so it cannot be brought back.
    </p>
    <p v-if="hasUnsaved()" class="mt-2">Your unsaved changes to it are lost too.</p>
    <p v-if="error" role="alert" class="mt-2 text-destructive">Not deleted: {{ error }}</p>
    <template #footer>
      <Button variant="outline" @click="open = false">Cancel</Button>
      <Button variant="destructive" :loading="busy" @click="remove">Delete</Button>
    </template>
  </Dialog>
</template>
