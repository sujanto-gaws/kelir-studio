<script setup lang="ts">
import { X } from '@lucide/vue'

import { type Buffer, isDirty, useBuffers } from '@/stores/buffers'
import EditorPane from './EditorPane.vue'

const emit = defineEmits<{ close: [buffer: Buffer] }>()
const buffers = useBuffers()

function step(e: KeyboardEvent, by: number): void {
  const { open } = buffers
  const i = open.findIndex((b) => b.id === buffers.activeId)
  const next = open[(i + by + open.length) % open.length]
  buffers.activeId = next.id
  const list = (e.currentTarget as HTMLElement).closest('[role=tablist]')
  list?.querySelectorAll<HTMLElement>('[role=tab]')[open.indexOf(next)]?.focus()
}
</script>

<template>
  <div class="flex h-full min-h-0 flex-col">
    <div
      role="tablist"
      aria-label="Open definitions"
      class="flex overflow-x-auto border-b bg-muted"
    >
      <div
        v-for="b in buffers.open"
        :key="b.id"
        class="flex shrink-0 items-center border-r text-sm"
        :class="b.id === buffers.activeId ? 'bg-background' : 'text-muted-foreground'"
      >
        <button
          :id="`tab-${b.id}`"
          type="button"
          role="tab"
          class="py-2 pl-3"
          :aria-selected="b.id === buffers.activeId"
          :aria-controls="`pane-${b.id}`"
          :tabindex="b.id === buffers.activeId ? 0 : -1"
          @click="buffers.activeId = b.id"
          @keydown.left="step($event, -1)"
          @keydown.right="step($event, 1)"
        >
          {{ b.key }}
          <span v-if="isDirty(b)" title="Unsaved changes" role="img" aria-label="unsaved">●</span>
        </button>
        <button
          type="button"
          class="mx-1 rounded p-1 hover:bg-secondary"
          :aria-label="`Close ${b.key}`"
          @click="emit('close', b)"
        >
          <X class="size-3.5" aria-hidden="true" />
        </button>
      </div>
    </div>
    <!-- All stay, so that each keeps its place and its undo steps. -->
    <div
      v-for="b in buffers.open"
      v-show="b.id === buffers.activeId"
      :id="`pane-${b.id}`"
      :key="b.id"
      role="tabpanel"
      :aria-labelledby="`tab-${b.id}`"
      class="min-h-0 flex-1"
    >
      <EditorPane :buffer="b" />
    </div>
  </div>
</template>
