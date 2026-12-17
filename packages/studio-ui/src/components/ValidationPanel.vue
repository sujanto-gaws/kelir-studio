<script setup lang="ts">
import { computed } from 'vue'

import { useBuffers } from '@/stores/buffers'
import { useProblems } from '@/stores/problems'
import { useWorkspace } from '@/stores/workspace'
import type { Ref } from '@/types'

const emit = defineEmits<{ open: [r: Ref, pointer: string] }>()
const problems = useProblems()
const workspace = useWorkspace()
const buffers = useBuffers()

/** The open file's first, and errors before warnings. */
const violations = computed(() => {
  const here = buffers.active?.path
  return [...problems.violations].sort(
    (a, b) =>
      Number(b.file === here) - Number(a.file === here) ||
      Number(b.severity === 'error') - Number(a.severity === 'error'),
  )
})
const rowOf = (file: string) => workspace.rows.find((r) => r.path === file && r.digest !== null)
</script>

<template>
  <section aria-label="Problems" class="h-full overflow-y-auto text-sm">
    <p v-if="violations.length === 0" class="px-3 py-2 text-muted-foreground">
      {{ workspace.report ? 'No problems.' : 'Checking…' }}
    </p>
    <ul>
      <li v-for="(v, i) in violations" :key="i" class="border-b">
        <component
          :is="rowOf(v.file) ? 'button' : 'div'"
          class="flex w-full items-baseline gap-2 px-3 py-1 text-left"
          :class="rowOf(v.file) && 'hover:bg-secondary'"
          @click="rowOf(v.file) && emit('open', rowOf(v.file)!, v.pointer)"
        >
          <span
            class="shrink-0 font-medium"
            :class="v.severity === 'error' ? 'text-destructive' : 'text-muted-foreground'"
          >
            {{ v.severity === 'error' ? 'Error' : 'Warning' }}
          </span>
          <span>{{ v.message }}</span>
          <span class="ml-auto shrink-0 font-mono text-xs text-muted-foreground">
            {{ v.file }}{{ v.pointer }} · {{ v.kelirCode ?? v.code }}
          </span>
        </component>
      </li>
    </ul>
  </section>
</template>
