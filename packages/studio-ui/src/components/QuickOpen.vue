<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import { Dialog } from '@kelir/builders/ui/dialog'
import { Input } from '@kelir/builders/ui/input'
import { useWorkspace } from '@/stores/workspace'
import { idOf, KIND_LABELS, type Ref } from '@/types'

const open = defineModel<boolean>('open', { required: true })
const emit = defineEmits<{ open: [r: Ref] }>()

const workspace = useWorkspace()
const search = ref('')
const at = ref(0)

const found = computed(() => {
  const words = search.value.toLowerCase().split(/\s+/)
  return workspace.rows.filter(
    (r) =>
      r.digest !== null &&
      words.every((w) => `${r.kind} ${r.key} ${r.title ?? ''}`.toLowerCase().includes(w)),
  )
})

watch(search, () => (at.value = 0))
watch(open, async (isOpen) => {
  search.value = ''
  if (!isOpen) return
  // After the dialog has taken the focus.
  await nextTick()
  await nextTick()
  document.getElementById('quick-open')?.focus()
})

function move(by: number): void {
  const n = found.value.length
  if (n) at.value = (at.value + by + n) % n
}

function choose(r: Ref | undefined): void {
  if (!r) return
  open.value = false
  emit('open', r)
}
</script>

<template>
  <Dialog v-model:open="open" title="Open a definition">
    <Input
      id="quick-open"
      v-model="search"
      placeholder="Key or title"
      autocomplete="off"
      role="combobox"
      aria-label="Key or title"
      aria-controls="quick-open-found"
      aria-expanded="true"
      :aria-activedescendant="found[at] && `found-${idOf(found[at])}`"
      @keydown.down.prevent="move(1)"
      @keydown.up.prevent="move(-1)"
      @keydown.enter.prevent="choose(found[at])"
    />
    <ul id="quick-open-found" role="listbox" class="mt-2 max-h-80 overflow-y-auto">
      <li
        v-for="(r, i) in found"
        :id="`found-${idOf(r)}`"
        :key="idOf(r)"
        role="option"
        :aria-selected="i === at"
        class="flex cursor-pointer justify-between gap-4 rounded-md px-2 py-1.5"
        :class="i === at && 'bg-secondary'"
        @mousemove="at = i"
        @click="choose(r)"
      >
        <span class="truncate">{{ r.key }}</span>
        <span class="shrink-0 text-muted-foreground">{{ KIND_LABELS[r.kind].one }}</span>
      </li>
    </ul>
    <p v-if="found.length === 0" class="px-2 py-1.5 text-muted-foreground">Nothing matches.</p>
  </Dialog>
</template>
