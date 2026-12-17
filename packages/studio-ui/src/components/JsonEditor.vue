<script setup lang="ts">
import { EditorState } from '@codemirror/state'
import { EditorView } from '@codemirror/view'
import { onBeforeUnmount, onMounted, useTemplateRef, watch } from 'vue'

import { difference, editing } from '@/lib/editor'

const props = defineProps<{ label: string }>()
const text = defineModel<string>({ required: true })

const host = useTemplateRef('host')
let view: EditorView | undefined

onMounted(() => {
  view = new EditorView({
    parent: host.value!,
    state: EditorState.create({
      doc: text.value,
      extensions: [
        editing,
        EditorView.contentAttributes.of({ 'aria-label': props.label }),
        EditorView.updateListener.of((u) => {
          if (u.docChanged) text.value = u.state.doc.toString()
        }),
      ],
    }),
  })
})

// Set from outside: a save put the file in its canonical form, or it was
// reloaded from disk.
watch(text, (next) => {
  const changes = view && difference(view.state.doc, next)
  if (changes) view?.dispatch({ changes })
})

onBeforeUnmount(() => view?.destroy())

defineExpose({ focus: () => view?.focus() })
</script>

<template>
  <div ref="host" class="h-full min-h-0 overflow-hidden" />
</template>
