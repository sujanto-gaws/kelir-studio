<script setup lang="ts">
import { Copy, Pencil, Plus, Trash2 } from '@lucide/vue'
import { computed } from 'vue'

import { Badge } from '@kelir/builders/ui/badge'
import { Button } from '@kelir/builders/ui/button'
import { isDirty, useBuffers } from '@/stores/buffers'
import { useProblems } from '@/stores/problems'
import { useWorkspace } from '@/stores/workspace'
import { idOf, KIND_LABELS, KINDS, type Kind, type Ref, type Row } from '@/types'

const emit = defineEmits<{
  open: [r: Ref]
  add: [kind: Kind, from?: Row]
  rename: [row: Row]
  remove: [row: Row]
}>()

const workspace = useWorkspace()
const buffers = useBuffers()
const problems = useProblems()

const groups = computed(() =>
  KINDS.map((kind) => ({ kind, rows: workspace.rows.filter((r) => r.kind === kind) })),
)

const GIT = {
  modified: ['M', 'changed since the last commit'],
  added: ['A', 'new, staged in git'],
  untracked: ['?', 'new, not in git yet'],
} as const

const git = (row: Row) =>
  row.gitStatus && row.gitStatus !== 'clean' ? GIT[row.gitStatus] : undefined
const unsaved = (row: Row) => {
  const b = buffers.find(row)
  return b !== undefined && isDirty(b)
}
const faults = (row: Row) => problems.errorsIn.get(row.path) ?? (row.error ? 1 : 0)
</script>

<template>
  <nav aria-label="Definitions" class="h-full overflow-y-auto p-2 text-sm">
    <section v-for="{ kind, rows } in groups" :key="kind" class="mb-3">
      <div class="flex items-center justify-between pl-2">
        <h2 class="font-medium text-muted-foreground">{{ KIND_LABELS[kind].many }}</h2>
        <Button
          variant="ghost"
          size="icon"
          class="size-7"
          :aria-label="`New ${KIND_LABELS[kind].one}`"
          :title="`New ${KIND_LABELS[kind].one}`"
          @click="emit('add', kind)"
        >
          <Plus class="size-4" aria-hidden="true" />
        </Button>
      </div>
      <ul>
        <li
          v-for="row in rows"
          :key="idOf(row)"
          class="group relative flex items-center rounded-md hover:bg-secondary"
          :class="buffers.activeId === idOf(row) && 'bg-secondary'"
        >
          <button
            type="button"
            class="flex min-w-0 flex-1 items-center gap-1.5 px-2 py-1 text-left"
            :class="row.digest === null && 'text-muted-foreground line-through'"
            :title="row.title ?? row.error?.message ?? row.path"
            :aria-current="buffers.activeId === idOf(row) || undefined"
            :disabled="row.digest === null"
            @click="emit('open', row)"
          >
            <span class="truncate">{{ row.key }}</span>
            <span v-if="unsaved(row)" title="Unsaved changes" role="img" aria-label="unsaved">
              ●
            </span>
            <span
              v-if="git(row)"
              class="ml-auto font-mono text-xs text-primary"
              role="img"
              :title="git(row)![1]"
              :aria-label="git(row)![1]"
            >
              {{ git(row)![0] }}
            </span>
            <Badge
              v-if="faults(row)"
              variant="destructive"
              :class="git(row) ? '' : 'ml-auto'"
              :aria-label="`${faults(row)} ${faults(row) === 1 ? 'error' : 'errors'}`"
            >
              {{ faults(row) }}
            </Badge>
          </button>
          <!-- Shown to the pointer and to the keyboard, and always to readers. -->
          <span
            class="absolute right-1 flex bg-secondary opacity-0 group-focus-within:opacity-100 group-hover:opacity-100"
          >
            <button
              v-if="row.digest !== null"
              type="button"
              class="p-1"
              :aria-label="`Duplicate ${row.key}`"
              title="Duplicate"
              @click="emit('add', kind, row)"
            >
              <Copy class="size-3.5" aria-hidden="true" />
            </button>
            <button
              v-if="row.digest !== null"
              type="button"
              class="p-1"
              :aria-label="`Rename ${row.key}`"
              title="Rename"
              @click="emit('rename', row)"
            >
              <Pencil class="size-3.5" aria-hidden="true" />
            </button>
            <button
              type="button"
              class="p-1"
              :aria-label="`Delete ${row.key}`"
              title="Delete"
              @click="emit('remove', row)"
            >
              <Trash2 class="size-3.5" aria-hidden="true" />
            </button>
          </span>
        </li>
        <li v-if="rows.length === 0" class="px-2 py-1 text-xs text-muted-foreground">None</li>
      </ul>
    </section>
  </nav>
</template>
