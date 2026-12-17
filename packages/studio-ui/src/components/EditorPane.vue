<script setup lang="ts">
import { nextTick, useTemplateRef, watch } from 'vue'

import { Alert } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { type Buffer, isDirty, useBuffers } from '@/stores/buffers'
import { useProblems } from '@/stores/problems'
import ConflictBanner from './ConflictBanner.vue'
import JsonEditor from './JsonEditor.vue'

const props = defineProps<{ buffer: Buffer }>()

const buffers = useBuffers()
const problems = useProblems()
const editor = useTemplateRef('editor')

// Also right after the tab was opened for it.
watch(
  () => problems.target,
  async (target) => {
    if (target?.id !== props.buffer.id) return
    await nextTick()
    editor.value?.reveal(target.pointer)
    problems.target = null
  },
  { immediate: true },
)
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
        @click="buffers.discard(buffer)"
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
    <JsonEditor
      ref="editor"
      :model-value="buffer.text"
      class="flex-1"
      :label="`${buffer.path} as JSON`"
      :problems="problems.inFile(buffer.path)"
      @update:model-value="buffers.edit(buffer, $event)"
    />
  </div>
</template>
