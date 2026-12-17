<script setup lang="ts">
import { Alert } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { type Buffer, isDirty, useBuffers } from '@/stores/buffers'
import ConflictBanner from './ConflictBanner.vue'
import JsonEditor from './JsonEditor.vue'

defineProps<{ buffer: Buffer }>()

const buffers = useBuffers()

function discard(b: Buffer): void {
  b.text = b.saved
  b.error = null
  b.recovered = false
}
</script>

<template>
  <div class="flex h-full min-h-0 flex-col">
    <div class="flex items-center gap-2 border-b px-3 py-1.5 text-sm">
      <span class="mr-auto truncate text-muted-foreground">{{ buffer.path }}</span>
      <span v-if="buffer.recovered" class="text-xs text-muted-foreground">
        Unsaved changes restored
      </span>
      <Button
        v-if="isDirty(buffer) && !buffer.conflict"
        size="sm"
        variant="ghost"
        :disabled="buffer.saving"
        @click="discard(buffer)"
      >
        Discard changes
      </Button>
      <Button
        size="sm"
        :loading="buffer.saving"
        :disabled="!isDirty(buffer) || buffer.conflict !== null"
        @click="buffers.save(buffer)"
      >
        Save
      </Button>
    </div>
    <ConflictBanner v-if="buffer.conflict" :buffer="buffer" />
    <Alert v-if="buffer.error" variant="destructive" class="rounded-none border-x-0 border-t-0">
      <strong>Not saved.</strong> {{ buffer.error.message }}
      <span v-if="buffer.error.hint"> ({{ buffer.error.hint }})</span>
    </Alert>
    <!-- eslint-disable-next-line vue/no-mutating-props -- the buffer is the store's -->
    <JsonEditor v-model="buffer.text" class="flex-1" :label="`${buffer.path} as JSON`" />
  </div>
</template>
