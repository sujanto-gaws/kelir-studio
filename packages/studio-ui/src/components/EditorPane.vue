<script setup lang="ts">
import { computed, defineAsyncComponent, nextTick, ref, useTemplateRef, watch } from 'vue'

import { insideDefinition } from '@/lib/definition'

import { Alert } from '@kelir/builders/ui/alert'
import { Button } from '@kelir/builders/ui/button'
import { type Buffer, isDirty, useBuffers, type View, viewsOf } from '@/stores/buffers'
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
// The builders carry their drag library and engine: off the first load.
const FormBuilderView = defineAsyncComponent(() => import('./form/FormBuilderView.vue'))
const FormPreview = defineAsyncComponent(() => import('./form/FormPreview.vue'))
const WorkflowBuilderView = defineAsyncComponent(() => import('./workflow/WorkflowBuilderView.vue'))
const builder = useTemplateRef<{ focusPointer(pointer: string): boolean }>('builder')

const views = computed(() => viewsOf(props.buffer.kind))
const NAMES: Record<View, string> = { builder: 'Builder', preview: 'Preview', json: 'JSON' }

function show(view: View): void {
  buffers.setView(props.buffer, view)
  wantsCompare.value = false
}

/** Alt+1, Alt+2, … */
function onKey(e: KeyboardEvent): void {
  const view = views.value[Number(e.key) - 1]
  if (e.altKey && view) {
    e.preventDefault()
    show(view)
  }
}
const wantsCompare = ref(false)
const comparing = computed(() => wantsCompare.value && envs.name !== null)

// Also right after the tab was opened for it.
watch(
  () => problems.target,
  async (target) => {
    if (target?.id !== props.buffer.id) return
    wantsCompare.value = false
    problems.target = null
    // To the component when the builder draws one, else to the JSON.
    const inside = insideDefinition(target.pointer)
    if (props.buffer.view === 'builder' && inside !== null) {
      await nextTick()
      if (builder.value?.focusPointer(inside)) return
    }
    buffers.setView(props.buffer, 'json')
    await nextTick()
    editor.value?.reveal(target.pointer)
  },
  { immediate: true },
)
</script>

<template>
  <div class="flex h-full min-h-0 flex-col" @keydown="onKey">
    <div class="flex items-center gap-2 border-b px-3 py-1.5 text-sm">
      <span class="truncate text-muted-foreground">{{ buffer.path }}</span>
      <div
        v-if="views.length > 1"
        role="group"
        aria-label="Show it as"
        class="ml-2 flex rounded-md border p-0.5"
      >
        <button
          v-for="(view, i) in views"
          :key="view"
          type="button"
          :aria-pressed="buffer.view === view && !comparing"
          :title="`${NAMES[view]} (Alt+${i + 1})`"
          class="rounded px-2 py-0.5"
          :class="
            buffer.view === view && !comparing
              ? 'bg-secondary font-medium'
              : 'text-muted-foreground'
          "
          @click="show(view)"
        >
          {{ NAMES[view] }}
        </button>
      </div>
      <span class="mr-auto" />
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
    <template v-else-if="buffer.view !== 'json'">
      <WorkflowBuilderView
        v-if="buffer.view === 'builder' && buffer.kind === 'workflow'"
        ref="builder"
        class="min-h-0 flex-1"
        :buffer="buffer"
        @json="show('json')"
      />
      <FormBuilderView
        v-else-if="buffer.view === 'builder'"
        ref="builder"
        class="min-h-0 flex-1"
        :buffer="buffer"
        @json="show('json')"
      />
      <FormPreview v-else class="min-h-0 flex-1" :text="buffer.text" />
    </template>
    <JsonEditor
      v-show="!comparing && buffer.view === 'json'"
      ref="editor"
      :model-value="buffer.text"
      class="flex-1"
      :label="`${buffer.path} as JSON`"
      :problems="problems.inFile(buffer.path)"
      @update:model-value="buffers.edit(buffer, $event)"
    />
  </div>
</template>
