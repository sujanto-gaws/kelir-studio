<script setup lang="ts">
import { ref, watch } from 'vue'

import { api, ApiError } from '@/api'
import { Button } from '@kelir/builders/ui/button'
import { Dialog } from '@kelir/builders/ui/dialog'
import { Input } from '@kelir/builders/ui/input'
import { Label } from '@kelir/builders/ui/label'
import { useBuffers } from '@/stores/buffers'
import { useWorkspace } from '@/stores/workspace'
import { KIND_LABELS, type Kind, type Row } from '@/types'

const props = defineProps<{ kind: Kind; from?: Row }>()
const open = defineModel<boolean>('open', { required: true })

const key = ref('')
const error = ref('')
const busy = ref(false)
const buffers = useBuffers()
const workspace = useWorkspace()

watch(open, () => {
  key.value = ''
  error.value = ''
})

async function create(): Promise<void> {
  busy.value = true
  error.value = ''
  try {
    const made = await api.create({ kind: props.kind, key: key.value.trim() }, props.from)
    void workspace.refresh()
    await buffers.show(made)
    open.value = false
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
    :title="from ? `Duplicate ${from.key}` : `New ${KIND_LABELS[kind].one}`"
    :description="from && 'Copies the file as it is on disk.'"
  >
    <form id="new-definition" class="space-y-2" @submit.prevent="create">
      <Label for="new-key">Key</Label>
      <Input
        id="new-key"
        v-model="key"
        autocomplete="off"
        required
        :invalid="error !== ''"
        described-by="new-key-help"
      />
      <p id="new-key-help" :class="error ? 'text-destructive' : 'text-muted-foreground'">
        {{ error || 'It names the file, and cannot be changed once it is in Kelir.' }}
      </p>
    </form>
    <template #footer>
      <Button variant="outline" @click="open = false">Cancel</Button>
      <Button type="submit" form="new-definition" :loading="busy" :disabled="!key.trim()">
        Create
      </Button>
    </template>
  </Dialog>
</template>
