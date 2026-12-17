<script setup lang="ts">
import { linter } from '@codemirror/lint'
import { EditorState, StateEffect } from '@codemirror/state'
import { EditorView } from '@codemirror/view'
import { onBeforeUnmount, onMounted, useTemplateRef, watch } from 'vue'

import { difference, editing } from '@/lib/editor'
import { locate } from '@/lib/pointer'
import { suggestRoles } from '@/lib/roles'
import { useEnvs } from '@/stores/envs'
import type { Violation } from '@/types'

const props = defineProps<{ label: string; problems: Violation[] }>()
const text = defineModel<string>({ required: true })

const host = useTemplateRef('host')
const envs = useEnvs()
let view: EditorView | undefined

const recheck = StateEffect.define()
/** Marks in the text what the panel lists. */
const marks = linter(
  ({ state }) =>
    props.problems.map((v) => ({
      ...locate(state, v.pointer),
      severity: v.severity,
      message: v.message,
    })),
  {
    delay: 50,
    needsRefresh: (u) => u.transactions.some((t) => t.effects.some((e) => e.is(recheck))),
  },
)
watch(
  () => props.problems,
  (now, before) => {
    if (JSON.stringify(now) !== JSON.stringify(before))
      view?.dispatch({ effects: recheck.of(null) })
  },
)

onMounted(() => {
  view = new EditorView({
    parent: host.value!,
    state: EditorState.create({
      doc: text.value,
      extensions: [
        editing,
        marks,
        suggestRoles(() => envs.roles),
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

/** Puts the cursor where a JSON Pointer leads. */
function reveal(pointer: string): void {
  if (!view) return
  const { from, to } = locate(view.state, pointer)
  view.dispatch({
    selection: { anchor: from, head: to },
    effects: EditorView.scrollIntoView(from, { y: 'center' }),
  })
  view.focus()
}

defineExpose({ reveal })
</script>

<template>
  <div ref="host" class="h-full min-h-0 overflow-hidden" />
</template>
