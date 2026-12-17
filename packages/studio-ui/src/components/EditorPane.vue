<script setup lang="ts">
import { computed, defineAsyncComponent, nextTick, ref, useTemplateRef, watch } from 'vue'

import { Alert } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { type Buffer, isDirty, useBuffers } from '@/stores/buffers'
import { useEnvs } from '@/stores/envs'
import { useProblems } from '@/stores/problems'
import ConflictBanner from './ConflictBanner.vue'
import JsonEditor from './JsonEditor.vue'

const props = defineProps<{ buffer: Buffer }>()

const buffers = useBuffers()
const problems = useProblems()
const envs = useEnvs()
const editor = useTemplateRef('editor')

const EnvCompare = defineAsyncComponent(() => import('./EnvCompare.vue'))
const wantsCompare = ref(false)
const comparing = computed(() => wantsCompare.value && envs.name !== null)

// Also right after the tab was opened for it.
watch(
  () => problems.target,
  async (target) => {
    if (target?.id !== props.buffer.id) return
    wantsCompare.value = false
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
      <Button
        v-if="envs.name"
        size="sm"
        variant="ghost"
        :aria-pressed="comparing"
        @click="wantsCompare = !wantsCompare"
      >
        {{ comparing ? 'Back to editing' : `Compare with ${envs.name}` }}
      </Button>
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
    <EnvCompare
      v-if="comparing"
      :key="envs.name!"
      class="min-h-0 flex-1"
      :buffer="buffer"
      :env="envs.name!"
    />
    <JsonEditor
      v-show="!comparing"
      ref="editor"
      :model-value="buffer.text"
      class="flex-1"
      :label="`${buffer.path} as JSON`"
      :problems="problems.inFile(buffer.path)"
      @update:model-value="buffers.edit(buffer, $event)"
    />
  </div>
</template>
