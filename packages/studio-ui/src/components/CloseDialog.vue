<script setup lang="ts">
import { Button } from '@kelir/builders/ui/button'
import { Dialog } from '@kelir/builders/ui/dialog'
import { type Buffer, isDirty, useBuffers } from '@/stores/buffers'

const props = defineProps<{ buffer: Buffer }>()
const open = defineModel<boolean>('open', { required: true })
const buffers = useBuffers()

function discard(): void {
  buffers.close(props.buffer)
  open.value = false
}

async function save(): Promise<void> {
  await buffers.save(props.buffer)
  // Still unsaved: the tab says why.
  if (!isDirty(props.buffer)) buffers.close(props.buffer)
  open.value = false
}
</script>

<template>
  <Dialog v-model:open="open" :title="`Save ${buffer.key} before closing?`">
    <p>It has changes that are not saved.</p>
    <template #footer>
      <Button variant="outline" @click="open = false">Cancel</Button>
      <Button variant="outline" @click="discard">Close without saving</Button>
      <Button :loading="buffer.saving" :disabled="buffer.conflict !== null" @click="save">
        Save and close
      </Button>
    </template>
  </Dialog>
</template>
