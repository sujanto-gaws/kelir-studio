<script setup lang="ts">
import {
  createFormBuilder,
  duplicateKeys,
  FormBuilderCanvas,
  FormBuilderPalette,
  FormPropertiesPanel,
  locate,
  pathOf,
  provideFormBuilder,
  replaceNode,
  scopeVariables,
  setLookup,
  textlessDisplays,
} from '@kelir/builders/form-builder'
import type { JfssComponent, JfssDefinition, ValidationDetail } from '@kelir/builders/types'
import { Alert } from '@kelir/builders/ui/alert'
import { computed, ref, watch } from 'vue'

import { detailPath, holds, readDefinition, writeDefinition } from '@/lib/definition'
import { type Buffer, useBuffers } from '@/stores/buffers'
import { useProblems } from '@/stores/problems'

/**
 * Kelir's form builder over a tab's text (FR-UI-003), laid out as Kelir's own
 * page lays it out. The text stays what is saved: each change the builder
 * makes is written into it, and a change made in the JSON tab is read back.
 */
const props = defineProps<{ buffer: Buffer }>()
const emit = defineEmits<{ json: [] }>()

const buffers = useBuffers()
const problems = useProblems()

const definition = ref<JfssDefinition | null>(null)
const why = ref('')

watch(
  () => props.buffer.text,
  (text) => {
    // What the builder wrote itself comes back here; it holds that already.
    if (definition.value && holds(text, definition.value)) return
    const read = readDefinition(text)
    why.value = read.ok ? '' : read.why
    definition.value = read.ok ? structuredClone(read.definition) : null
  },
  { immediate: true },
)

watch(
  definition,
  (now) => {
    if (!now || holds(props.buffer.text, now)) return
    buffers.edit(props.buffer, writeDefinition(props.buffer.text, now))
  },
  { deep: true },
)

/** The problems of this file, where the builder shows them: on the component. */
const details = computed<ValidationDetail[]>(() =>
  problems
    .inFile(props.buffer.path)
    .filter((v) => v.pointer.startsWith('/definition/'))
    .map((v) => ({ path: detailPath(v.pointer), rule: v.code, code: v.code, message: v.message })),
)

const builder = createFormBuilder({ definition, readOnly: ref(false), details })
provideFormBuilder(builder)
builder.select(definition.value?.components[0]?.id ?? null)

const lookups = computed<Record<string, string>>(
  () => (definition.value?.settings?.lookups as Record<string, string> | undefined) ?? {},
)

const selected = computed<{ path: string; node: JfssComponent } | null>(() => {
  const id = builder.selectedId.value
  const path = definition.value && id ? pathOf(definition.value, id) : null
  const at = definition.value && path ? locate(definition.value, path) : null
  return path && at ? { path, node: at.node } : null
})

const scope = computed(() =>
  definition.value && selected.value ? scopeVariables(definition.value, selected.value.path) : [],
)
// Kelir refuses to save these; here they are told, and the file is the user's.
const repeatedKeys = computed(() => (definition.value ? duplicateKeys(definition.value) : []))
const textless = computed(() => (definition.value ? textlessDisplays(definition.value) : []))

function replaceSelected(component: JfssComponent): void {
  if (!definition.value || !selected.value) return
  definition.value =
    replaceNode(definition.value, selected.value.path, component) ?? definition.value
}

function setLookupSource(id: string, source: string): void {
  if (definition.value) definition.value = setLookup(definition.value, id, source)
}

defineExpose({
  /** Focuses the component at a pointer into the definition; `false` when none is drawn. */
  focusPointer: (pointer: string) => builder.focusPointer(pointer),
})
</script>

<template>
  <div v-if="!definition" class="space-y-3 p-4 text-sm">
    <p>The builder cannot show this file. {{ why }}</p>
    <button type="button" class="text-primary underline" @click="emit('json')">
      Edit it as JSON
    </button>
  </div>
  <div v-else class="space-y-4 overflow-y-auto p-4">
    <Alert v-if="repeatedKeys.length" variant="destructive">
      Kelir will refuse this form: two or more components use the
      {{ repeatedKeys.length === 1 ? 'key' : 'keys' }}
      {{ repeatedKeys.map((key) => `“${key}”`).join(', ') }}. A key is unique across the form.
    </Alert>
    <Alert v-if="textless.length" variant="destructive">
      Kelir will refuse this form: {{ textless.map((id) => `“${id}”`).join(', ') }}
      {{ textless.length === 1 ? 'shows' : 'show' }} no text. Give each content, or a calculation.
    </Alert>
    <div class="grid gap-6 xl:grid-cols-[12rem_minmax(0,1fr)_minmax(0,1fr)]">
      <FormBuilderPalette />
      <section class="space-y-2" aria-labelledby="components-heading">
        <h3 id="components-heading" class="text-sm font-semibold">Components</h3>
        <FormBuilderCanvas />
        <p v-if="definition.components.length === 0" class="text-sm text-muted-foreground">
          No components yet. Add one from the palette.
        </p>
      </section>
      <section class="space-y-2" aria-labelledby="properties-heading">
        <h3 id="properties-heading" class="text-sm font-semibold">Properties</h3>
        <FormPropertiesPanel
          v-if="selected"
          :key="selected.node.id"
          :component="selected.node"
          :path="selected.path"
          :disabled="false"
          :details="builder.detailsFor(selected.node.id)"
          :lookup-source="lookups[selected.node.id] ?? ''"
          :scope="scope"
          :duplicate-keys="repeatedKeys"
          @update="replaceSelected"
          @update:lookup-source="setLookupSource(selected.node.id, $event)"
        />
        <p v-else class="text-sm text-muted-foreground">Select a component to edit it.</p>
      </section>
    </div>
  </div>
</template>
