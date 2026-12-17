<script setup lang="ts">
import { MergeView } from '@codemirror/merge'
import { EditorState } from '@codemirror/state'
import { EditorView } from '@codemirror/view'
import { onBeforeUnmount, onMounted, useTemplateRef } from 'vue'

import { look } from '@/lib/editor'

const props = defineProps<{ left: string; right: string; leftLabel: string; rightLabel: string }>()

const host = useTemplateRef('host')
let view: MergeView | undefined

const side = (doc: string, label: string) => ({
  doc,
  extensions: [
    look,
    EditorState.readOnly.of(true),
    EditorView.lineWrapping,
    EditorView.contentAttributes.of({ 'aria-label': label }),
  ],
})

onMounted(() => {
  view = new MergeView({
    parent: host.value!,
    a: side(props.left, props.leftLabel),
    b: side(props.right, props.rightLabel),
    collapseUnchanged: { margin: 3 },
  })
})
onBeforeUnmount(() => view?.destroy())
</script>

<template>
  <div>
    <div class="grid grid-cols-2 gap-2 pb-2 text-xs font-medium text-muted-foreground">
      <span>{{ leftLabel }}</span>
      <span>{{ rightLabel }}</span>
    </div>
    <div ref="host" class="max-h-[60vh] overflow-auto rounded-md border" />
  </div>
</template>
