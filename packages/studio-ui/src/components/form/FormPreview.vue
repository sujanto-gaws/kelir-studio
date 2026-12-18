<script setup lang="ts">
import { JfssForm } from '@kelir/builders/renderer'
import type { JfssDefinition } from '@kelir/builders/types'
import { computed, ref } from 'vue'

import { readDefinition } from '@/lib/definition'

/**
 * The form as a document would show it, through Kelir's renderer (FR-UI-003).
 * Lookups show sample options; nothing is sent anywhere.
 */
const props = defineProps<{ text: string }>()

const read = computed(() => readDefinition<JfssDefinition>(props.text))
const pressed = ref<{ action: string; values: Record<string, unknown> } | null>(null)
</script>

<template>
  <div class="space-y-4 overflow-y-auto p-4">
    <p v-if="!read.ok" class="text-sm">The preview cannot show this file. {{ read.why }}</p>
    <template v-else>
      <p class="text-sm text-muted-foreground">
        As a document shows it. Lookups list sample options, and no button sends anything.
      </p>
      <div class="max-w-3xl rounded-lg border p-4">
        <!-- Drawn again when the definition changes, so no stale value survives. -->
        <JfssForm
          :key="JSON.stringify(read.definition)"
          :definition="read.definition"
          @action="(action, values) => (pressed = { action, values })"
        />
      </div>
      <section
        v-if="pressed"
        aria-label="What the form would send"
        class="max-w-3xl space-y-1 text-sm"
      >
        <h3 class="font-semibold">{{ pressed.action }} would send</h3>
        <pre class="overflow-x-auto rounded-md bg-muted p-3 font-mono text-xs">{{
          JSON.stringify(pressed.values, null, 2)
        }}</pre>
      </section>
    </template>
  </div>
</template>
