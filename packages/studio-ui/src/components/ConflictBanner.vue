<script setup lang="ts">
import { computed, defineAsyncComponent, ref } from 'vue'

import { Alert } from '@kelir/builders/ui/alert'
import { Button } from '@kelir/builders/ui/button'
import { Dialog } from '@kelir/builders/ui/dialog'
import { type Buffer, isDirty, useBuffers } from '@/stores/buffers'

const props = defineProps<{ buffer: Buffer }>()

const CompareView = defineAsyncComponent(() => import('./CompareView.vue'))
const buffers = useBuffers()
const comparing = ref(false)
const disk = computed(() => (props.buffer.conflict === 'gone' ? null : props.buffer.conflict))

async function keep(): Promise<void> {
  comparing.value = false
  await buffers.keepMine(props.buffer)
}

function take(): void {
  comparing.value = false
  buffers.takeDisk(props.buffer)
}
</script>

<template>
  <Alert class="flex flex-wrap items-center gap-2 rounded-none border-x-0 border-t-0 bg-muted">
    <template v-if="disk">
      <p class="mr-auto">
        <strong>{{ buffer.path }} changed on disk.</strong> You have unsaved changes to it too.
      </p>
      <Button size="sm" variant="outline" @click="comparing = true">Compare</Button>
      <Button size="sm" variant="outline" :disabled="buffer.saving" @click="keep">
        Keep mine
      </Button>
      <Button size="sm" variant="outline" :disabled="buffer.saving" @click="take">
        Take disk
      </Button>
    </template>
    <template v-else>
      <p class="mr-auto">
        <strong>{{ buffer.path }} was deleted on disk.</strong>
        <template v-if="isDirty(buffer)"> You have unsaved changes to it.</template>
      </p>
      <Button size="sm" variant="outline" :disabled="buffer.saving" @click="keep">
        Save it again
      </Button>
      <Button size="sm" variant="outline" @click="take">Close it</Button>
    </template>
  </Alert>

  <Dialog
    v-if="disk"
    v-model:open="comparing"
    class="max-w-6xl"
    :title="buffer.path"
    description="The file changed on disk while you were editing it. One version replaces the other."
  >
    <CompareView
      :key="disk.digest"
      :left="disk.text"
      :right="buffer.text"
      left-label="On disk"
      right-label="Yours, not saved"
    />
    <template #footer>
      <Button variant="outline" @click="keep">Keep mine</Button>
      <Button variant="outline" @click="take">Take disk</Button>
    </template>
  </Dialog>
</template>
