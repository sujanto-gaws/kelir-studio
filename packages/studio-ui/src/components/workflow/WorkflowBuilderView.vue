<script setup lang="ts">
import { Plus, Redo2, Undo2 } from '@lucide/vue'
import type { JwssDefinition } from '@kelir/builders/types'
import { Alert } from '@kelir/builders/ui/alert'
import { Button } from '@kelir/builders/ui/button'
import { Input } from '@kelir/builders/ui/input'
import { Label } from '@kelir/builders/ui/label'
import { Select } from '@kelir/builders/ui/select'
import { Table, TableBody, TableHead, TableHeader, TableRow } from '@kelir/builders/ui/table'
import { Textarea } from '@kelir/builders/ui/textarea'
import { cn } from '@kelir/builders/ui/utils'
import {
  conditionVariables,
  createWorkflowPointerFocus,
  isAboveGraphCeiling,
  isAboveListThreshold,
  starterDefinition,
  STATE_KINDS,
  type StateKind,
  useWorkflowDraft,
  WORKFLOW_EDITOR,
  workflowGraphCountOf,
  WorkflowGraphDeclined,
  WorkflowStateCard,
  WorkflowTransitionRow,
} from '@kelir/builders/workflow-builder'
import { computed, defineAsyncComponent, h, provide, reactive, ref, watch } from 'vue'

import { detailPath, holds, readDefinition, writeWorkflow } from '@/lib/definition'
import { type Buffer, useBuffers } from '@/stores/buffers'
import { useProblems } from '@/stores/problems'

/**
 * Kelir's workflow editor over a tab's text (FR-UI-004): the state list with
 * each state's transitions, and the graph beside it, as Kelir's own page has
 * them. As with forms, the text stays what is saved.
 */
const props = defineProps<{ buffer: Buffer }>()
const emit = defineEmits<{ json: [] }>()

const buffers = useBuffers()
const problems = useProblems()

const why = ref('')
const draft = useWorkflowDraft(starterDefinition())
const definition = draft.definition
const readable = computed(() => why.value === '')

const collapsible = ref(false)
const opened = reactive(new Set<string>())
const drawnBodies = reactive(new Set<string>())

watch(
  () => props.buffer.text,
  (text) => {
    // What the builder wrote itself comes back here; it holds that already.
    if (readable.value && holds(text, definition.value)) return
    const read = readDefinition<JwssDefinition>(text)
    why.value = read.ok ? '' : read.why
    if (!read.ok) return
    opened.clear()
    drawnBodies.clear()
    collapsible.value = isAboveListThreshold(read.definition)
    draft.load(structuredClone(read.definition))
  },
  { immediate: true },
)

watch(definition, (now) => {
  if (!readable.value || holds(props.buffer.text, now)) return
  buffers.edit(props.buffer, writeWorkflow(props.buffer.text, now as never))
})

/** The problems of this file, by their path in the body, as Kelir's editor takes a verdict. */
const fieldErrors = computed<Record<string, string>>(() => {
  const out: Record<string, string> = {}
  for (const v of problems.inFile(props.buffer.path)) {
    const path = detailPath(v.pointer)
    out[path] = out[path] ? `${out[path]} ${v.message}` : v.message
  }
  return out
})

const view = ref<'list' | 'graph'>('list')
const VIEWS = [
  { value: 'list', label: 'List' },
  { value: 'graph', label: 'Graph' },
] as const

/** The graph carries Vue Flow and dagre: fetched when it first shows (Kelir ADR-0046). */
const WorkflowGraph = defineAsyncComponent({
  loader: () => import('@kelir/builders/workflow-graph'),
  loadingComponent: () => h('p', { class: 'text-sm text-muted-foreground' }, 'Drawing the graph…'),
  errorComponent: () =>
    h(
      'p',
      { class: 'text-sm text-muted-foreground' },
      'The graph could not be drawn. The list holds the same workflow.',
    ),
})
const graphCount = computed(() => workflowGraphCountOf(definition.value))
const graphDeclined = computed(() => isAboveGraphCeiling(graphCount.value))

const validity = ref<Record<string, boolean>>({})
const unfilledExpressions = computed(() => {
  const rows = new Set([...draft.current.value.stateKeys, ...draft.current.value.transitionKeys])
  return Object.entries(validity.value).filter(
    ([key, valid]) => !valid && rows.has(key.slice(0, key.indexOf(':'))),
  ).length
})

function isOpen(key: string): boolean {
  return !collapsible.value || opened.has(key)
}

function setOpen(key: string, open: boolean): void {
  if (open) {
    opened.add(key)
    drawnBodies.add(key)
  } else {
    opened.delete(key)
  }
}

const pointers = createWorkflowPointerFocus(() => definition.value)

provide(WORKFLOW_EDITOR, {
  draft,
  fieldErrors,
  readOnly: computed(() => false),
  variables: computed(() => conditionVariables(definition.value)),
  // The problems are checked again as the text changes: nothing to clear by hand.
  clearField: () => {},
  resetErrors: () => {},
  setValidity(key, valid) {
    validity.value = { ...validity.value, [key]: valid }
  },
  collapsible,
  isOpen,
  isDrawn: (key) => !collapsible.value || drawnBodies.has(key),
  setOpen,
  pointers,
})

const unattached = computed(() => {
  const codes = new Set(definition.value.states.map((state) => state.code))
  return definition.value.transitions
    .map((transition, at) => ({ transition, at, key: draft.current.value.transitionKeys[at] }))
    .filter(({ transition }) => !codes.has(transition.from))
})

const messageFor = (...paths: string[]) =>
  [...new Set(paths.map((path) => fieldErrors.value[path]).filter(Boolean))].join(' ')

const initialOptions = computed(() =>
  definition.value.states.map((state) => ({
    value: state.code,
    label: `${state.name} (${state.code})`,
  })),
)
const kindChoices = Object.entries(STATE_KINDS) as [StateKind, (typeof STATE_KINDS)[StateKind]][]

function setRootText(key: 'name' | 'description', value: string): void {
  draft.setRoot(key, key === 'description' && value === '' ? undefined : value)
}

function addState(kind: StateKind): void {
  draft.addState(kind)
  const keys = draft.current.value.stateKeys
  if (collapsible.value && keys.length > 0) setOpen(keys[keys.length - 1], true)
}

defineExpose({
  /**
   * Focuses the state or transition at a pointer into the definition; `false`
   * when none is drawn. From the graph, Kelir's focus opens the list first.
   */
  focusPointer: (pointer: string) => pointers.focusPointer(pointer),
})
</script>

<template>
  <div v-if="!readable" class="space-y-3 p-4 text-sm">
    <p>The builder cannot show this file. {{ why }}</p>
    <button type="button" class="text-primary underline" @click="emit('json')">
      Edit it as JSON
    </button>
  </div>
  <div v-else class="space-y-6 overflow-y-auto p-4">
    <div class="flex items-center gap-2">
      <Button
        variant="ghost"
        size="sm"
        aria-label="Undo"
        title="Undo"
        :disabled="!draft.canUndo.value"
        @click="draft.undo()"
      >
        <Undo2 class="size-4" aria-hidden="true" />
      </Button>
      <Button
        variant="ghost"
        size="sm"
        aria-label="Redo"
        title="Redo"
        :disabled="!draft.canRedo.value"
        @click="draft.redo()"
      >
        <Redo2 class="size-4" aria-hidden="true" />
      </Button>
    </div>

    <Alert v-if="unfilledExpressions > 0">
      {{ unfilledExpressions }}
      {{ unfilledExpressions === 1 ? 'expression has' : 'expressions have' }}
      an operand not filled in. Until it is, the file holds the last complete version.
    </Alert>

    <div class="grid gap-4 md:grid-cols-2">
      <div class="space-y-1">
        <Label for="workflow-key">Workflow key</Label>
        <Input
          id="workflow-key"
          class="font-mono"
          :model-value="definition.workflowKey"
          disabled
          described-by="workflow-key-hint"
        />
        <p id="workflow-key-hint" class="text-xs text-muted-foreground">
          It names the file. Rename it from the list on the left.
        </p>
      </div>
      <div class="space-y-1">
        <Label for="workflow-name">Name</Label>
        <Input
          id="workflow-name"
          :model-value="definition.name"
          :invalid="messageFor('name', 'definition.name') !== ''"
          @update:model-value="setRootText('name', $event)"
        />
        <p v-if="messageFor('name', 'definition.name')" class="text-xs text-destructive">
          {{ messageFor('name', 'definition.name') }}
        </p>
      </div>
      <div class="space-y-1">
        <Label for="workflow-description">Description</Label>
        <Textarea
          id="workflow-description"
          :model-value="definition.description ?? ''"
          @update:model-value="setRootText('description', $event)"
        />
      </div>
      <div class="space-y-1">
        <Label for="workflow-initial">Initial state</Label>
        <Select
          id="workflow-initial"
          :model-value="definition.initialState"
          :options="initialOptions"
          placeholder="Choose the state a submitted document enters"
          :invalid="Boolean(fieldErrors['definition.initialState'])"
          @update:model-value="draft.setRoot('initialState', String($event))"
        />
        <p v-if="fieldErrors['definition.initialState']" class="text-xs text-destructive">
          {{ fieldErrors['definition.initialState'] }}
        </p>
      </div>
    </div>

    <div class="flex flex-wrap gap-1 border-b border-border" role="tablist" aria-label="View">
      <button
        v-for="choice in VIEWS"
        :id="`workflow-view-${choice.value}-tab`"
        :key="choice.value"
        type="button"
        role="tab"
        :aria-selected="view === choice.value"
        :aria-controls="`workflow-view-${choice.value}`"
        :class="
          cn(
            '-mb-px border-b-2 px-3 py-2 text-sm font-medium transition-colors',
            view === choice.value
              ? 'border-primary text-foreground'
              : 'border-transparent text-muted-foreground hover:text-foreground',
          )
        "
        @click="view = choice.value"
      >
        {{ choice.label }}
      </button>
    </div>

    <div
      id="workflow-view-graph"
      role="tabpanel"
      aria-labelledby="workflow-view-graph-tab"
      :hidden="view !== 'graph'"
    >
      <template v-if="view === 'graph'">
        <WorkflowGraphDeclined v-if="graphDeclined" :count="graphCount" />
        <WorkflowGraph v-else :definition="definition" />
      </template>
    </div>

    <div
      id="workflow-view-list"
      class="space-y-4"
      role="tabpanel"
      aria-labelledby="workflow-view-list-tab"
      :hidden="view !== 'list'"
    >
      <div class="flex flex-wrap items-center justify-between gap-2">
        <h3 class="text-base font-semibold">States</h3>
        <div class="flex flex-wrap gap-2">
          <Button
            v-for="[kind, entry] in kindChoices"
            :key="kind"
            size="sm"
            variant="secondary"
            @click="addState(kind)"
          >
            <Plus class="mr-1 size-4" aria-hidden="true" />
            {{ entry.label }}
          </Button>
        </div>
      </div>
      <Alert v-if="messageFor('definition.states', 'definition.transitions')" variant="destructive">
        {{ messageFor('definition.states', 'definition.transitions') }}
      </Alert>
      <WorkflowStateCard
        v-for="(key, index) in draft.current.value.stateKeys"
        :key="key"
        :index="index"
      />
      <p v-if="definition.states.length === 0" class="text-sm text-muted-foreground">
        No states. A workflow needs at least two: one to start in and one to finish in.
      </p>
      <div v-if="unattached.length > 0" class="space-y-2">
        <h4 class="text-sm font-semibold">Transitions out of a state that is not declared</h4>
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Action</TableHead>
              <TableHead>To</TableHead>
              <TableHead>Allowed by</TableHead>
              <TableHead>Comment</TableHead>
              <TableHead class="text-right">Order</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            <WorkflowTransitionRow v-for="row in unattached" :key="row.key" :index="row.at" />
          </TableBody>
        </Table>
      </div>
    </div>
  </div>
</template>
