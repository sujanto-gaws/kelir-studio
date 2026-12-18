<script setup lang="ts">
import { provideBuildersHost } from '@kelir/builders'
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'

import { ApiError } from '@/api'
import AppNavigator from '@/components/AppNavigator.vue'
import CloseDialog from '@/components/CloseDialog.vue'
import DeleteDialog from '@/components/DeleteDialog.vue'
import EditorTabs from '@/components/EditorTabs.vue'
import NewDialog from '@/components/NewDialog.vue'
import RenameDialog from '@/components/RenameDialog.vue'
import PlanDialog from '@/components/PlanDialog.vue'
import QuickOpen from '@/components/QuickOpen.vue'
import { Alert } from '@kelir/builders/ui/alert'
import { Button } from '@kelir/builders/ui/button'
import { Select } from '@kelir/builders/ui/select'
import ValidationPanel from '@/components/ValidationPanel.vue'
import { type Buffer, isDirty, useBuffers } from '@/stores/buffers'
import { useConnection } from '@/stores/connection'
import { useEnvs } from '@/stores/envs'
import { useProblems } from '@/stores/problems'
import { useWorkspace } from '@/stores/workspace'
import { studioHost } from '@/lib/host'
import { idOf, type Kind, type Ref, type Row } from '@/types'

// Below every builder and preview: the lookups they show.
provideBuildersHost(studioHost)

const connection = useConnection()
const workspace = useWorkspace()
const buffers = useBuffers()
const problems = useProblems()
const envs = useEnvs()

const count = (n: number, what: string) => `${n} ${what}${n === 1 ? '' : 's'}`
const name = computed(() => workspace.app?.manifest?.name ?? workspace.app?.manifest?.id)
const problem = ref('')

const adding = ref<{ kind: Kind; from?: Row }>({ kind: 'form' })
const isAdding = ref(false)
const renaming = ref<Row | null>(null)
const isRenaming = ref(false)
const removing = ref<Row | null>(null)
const isRemoving = ref(false)
const closing = ref<Buffer | null>(null)
const isClosing = ref(false)
const isSearching = ref(false)
const isPlanning = ref(false)

const envOptions = computed(() =>
  (workspace.app?.envs ?? []).map((e) => ({ value: e.name, label: e.name })),
)

async function open(r: Ref, pointer?: string): Promise<void> {
  problem.value = ''
  try {
    await buffers.show(r)
    if (pointer !== undefined) problems.target = { id: idOf(r), pointer }
  } catch (e) {
    if (!(e instanceof ApiError)) throw e
    problem.value = `${r.key} was not opened: ${e.message}`
  }
}

function add(kind: Kind, from?: Row): void {
  adding.value = { kind, from }
  isAdding.value = true
}

function rename(row: Row): void {
  renaming.value = row
  isRenaming.value = true
}

function remove(row: Row): void {
  removing.value = row
  isRemoving.value = true
}

function close(b: Buffer): void {
  if (isDirty(b)) {
    closing.value = b
    isClosing.value = true
  } else {
    buffers.close(b)
  }
}

function onKey(e: KeyboardEvent): void {
  if (!(e.ctrlKey || e.metaKey) || e.altKey || connection.state === 'no-link') return
  const key = e.key.toLowerCase()
  if (key === 's' && !e.shiftKey) {
    if (buffers.active) void buffers.save(buffers.active)
  } else if (key === 'p' && !e.shiftKey) {
    isSearching.value = true
  } else if (key === 'v' && e.shiftKey) {
    void workspace.refresh()
  } else {
    return
  }
  e.preventDefault()
}

function onLeave(e: BeforeUnloadEvent): void {
  if (buffers.dirty.length) e.preventDefault()
}

// The link pasted into a page that is already open changes only the hash.
const onHash = () => void (location.hash && connection.connect())

onMounted(() => {
  addEventListener('keydown', onKey, true)
  addEventListener('beforeunload', onLeave)
  addEventListener('hashchange', onHash)
  void connection.connect()
})
onBeforeUnmount(() => {
  removeEventListener('keydown', onKey, true)
  removeEventListener('beforeunload', onLeave)
  removeEventListener('hashchange', onHash)
})
</script>

<template>
  <main v-if="connection.state === 'no-link'" class="mx-auto max-w-md p-8">
    <h1 class="text-lg font-medium">Kelir Studio</h1>
    <p class="mt-2">
      {{ connection.why }} Open the link that <code>kelir studio</code> printed in the terminal.
    </p>
  </main>

  <div v-else class="flex h-screen flex-col">
    <header class="flex items-center gap-3 border-b px-3 py-2 text-sm">
      <h1 class="font-medium">{{ name ?? 'Kelir Studio' }}</h1>
      <span v-if="workspace.app?.manifest?.version" class="text-muted-foreground">
        {{ workspace.app.manifest.version }}
      </span>
      <span v-if="workspace.app?.gitBranch" class="text-muted-foreground">
        {{ workspace.app.gitBranch }}{{ workspace.app.gitDirty ? ', uncommitted changes' : '' }}
      </span>
      <template v-if="envOptions.length">
        <span class="ml-auto text-muted-foreground">
          <template v-if="envs.who">
            {{ envs.who.username }}, Kelir {{ envs.who.kelirVersion }}, read only
          </template>
          <template v-else-if="envs.busy">Signing in…</template>
        </span>
        <Select
          class="h-8 w-40 py-1"
          aria-label="Environment to compare with"
          placeholder="No environment"
          :options="envOptions"
          :model-value="envs.chosen"
          @update:model-value="envs.choose($event ?? '')"
        />
        <Button v-if="envs.name" size="sm" variant="outline" @click="isPlanning = true">
          Plan
        </Button>
      </template>
      <Button
        :class="envOptions.length ? '' : 'ml-auto'"
        size="sm"
        variant="outline"
        @click="isSearching = true"
      >
        Open… <kbd class="ml-2 text-xs text-muted-foreground">Ctrl P</kbd>
      </Button>
      <Button
        size="sm"
        variant="outline"
        :loading="workspace.checking"
        @click="workspace.refresh()"
      >
        Check all
      </Button>
    </header>

    <Alert
      v-if="connection.state === 'lost'"
      variant="destructive"
      class="rounded-none border-x-0 border-t-0"
    >
      <strong>No connection to <code>kelir studio</code>.</strong> Nothing can be saved. If it was
      stopped, start it again and copy your unsaved changes over: the new link opens a new page.
    </Alert>
    <Alert
      v-if="workspace.app?.error"
      variant="destructive"
      class="rounded-none border-x-0 border-t-0"
    >
      <strong>The app does not load.</strong> {{ workspace.app.error.message }}
    </Alert>
    <Alert v-if="envs.error" variant="destructive" class="rounded-none border-x-0 border-t-0">
      <strong>{{ envs.chosen }} cannot be read.</strong> {{ envs.error.message }}
      <span v-if="envs.error.hint"> ({{ envs.error.hint }})</span>
    </Alert>
    <Alert v-if="problem" variant="destructive" class="rounded-none border-x-0 border-t-0">
      {{ problem }}
    </Alert>

    <div class="grid min-h-0 flex-1 grid-cols-[16rem_1fr]">
      <AppNavigator class="border-r" @open="open" @add="add" @rename="rename" @remove="remove" />
      <div class="grid min-h-0 min-w-0 grid-rows-[minmax(0,1fr)_auto]">
        <main class="min-h-0 min-w-0">
          <EditorTabs v-if="buffers.open.length" @close="close" />
          <p v-else class="p-8 text-sm text-muted-foreground">
            Choose a definition on the left, or press Ctrl P.
          </p>
        </main>
        <ValidationPanel class="max-h-40 border-t" @open="open" />
      </div>
    </div>

    <footer class="flex gap-4 border-t px-3 py-1 text-xs text-muted-foreground" aria-label="Status">
      <span v-if="buffers.dirty.length">{{ buffers.dirty.length }} not saved</span>
      <span v-else-if="buffers.active?.savedAt">
        Saved {{ new Date(buffers.active.savedAt).toLocaleTimeString() }}
      </span>
      <span v-if="workspace.report">
        {{ count(problems.count('error'), 'error') }},
        {{ count(problems.count('warning'), 'warning') }}
      </span>
      <span class="ml-auto truncate">{{ workspace.app?.root }}</span>
    </footer>

    <NewDialog v-model:open="isAdding" v-bind="adding" />
    <RenameDialog v-if="renaming" v-model:open="isRenaming" :row="renaming" />
    <DeleteDialog v-if="removing" v-model:open="isRemoving" :row="removing" />
    <CloseDialog v-if="closing" v-model:open="isClosing" :buffer="closing" />
    <PlanDialog v-if="envs.name" v-model:open="isPlanning" :env="envs.name" />
    <QuickOpen v-model:open="isSearching" @open="open" />
  </div>
</template>
