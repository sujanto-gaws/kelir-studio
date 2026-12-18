import { defineStore } from 'pinia'
import { computed, reactive, ref, watch } from 'vue'

import { api, ApiError } from '@/api'
import { idOf, type Disk, type KsError, type Ref } from '@/types'
import { useWorkspace } from './workspace'

/** An open definition: the text in the editor, and the file it started from. */
export interface Buffer extends Ref {
  id: string
  path: string
  text: string
  /** What the file held when last read or saved, and its digest. */
  saved: string
  digest: string
  /** The file changed while `text` has changes too; `gone` when it was deleted. */
  conflict: Disk | 'gone' | null
  error: KsError | null
  saving: boolean
  savedAt: number | null
  /** From before the page was reloaded. */
  recovered: boolean
  view: View
}

/** How a tab shows its definition. Kinds Kelir has no builder for have JSON only. */
export type View = 'builder' | 'preview' | 'json'

export const viewsOf = (kind: string): View[] =>
  kind === 'form'
    ? ['builder', 'preview', 'json']
    : kind === 'workflow'
      ? ['builder', 'json']
      : ['json']

type Kept = Pick<Buffer, 'kind' | 'key' | 'path' | 'text' | 'saved' | 'digest'> & {
  view?: View
}

/** The editor holds `\n` only; a save writes `\n` too. */
const lines = (text: string) => text.replace(/\r\n?/g, '\n')

export const isDirty = (b: Buffer) => b.text !== b.saved

export const useBuffers = defineStore('buffers', () => {
  const workspace = useWorkspace()
  const open = ref<Buffer[]>([])
  const activeId = ref<string | null>(null)
  const active = computed(() => open.value.find((b) => b.id === activeId.value) ?? null)
  const dirty = computed(() => open.value.filter(isDirty))

  const find = (r: Ref) => open.value.find((b) => b.id === idOf(r))

  /** One thing at a time for each file, so that a save and a look at the disk
   * do not cross. */
  const queues = new Map<string, Promise<unknown>>()
  function queued<T>(id: string, work: () => Promise<T>): Promise<T> {
    const next = (queues.get(id) ?? Promise.resolve()).then(work, work)
    queues.set(id, next)
    return next
  }

  function add(from: Kept, recovered = false): Buffer {
    const b = reactive<Buffer>({
      ...from,
      id: idOf(from),
      conflict: null,
      error: null,
      saving: false,
      savedAt: null,
      recovered,
      view: from.view && viewsOf(from.kind).includes(from.view) ? from.view : viewsOf(from.kind)[0],
    })
    open.value.push(b)
    return b
  }

  /** Opens a definition, or goes to its tab. */
  async function show(r: Ref): Promise<void> {
    const id = idOf(r)
    if (!find(r)) {
      await queued(id, async () => {
        if (find(r)) return
        const d = await api.definition(r)
        const text = lines(d.text)
        add({ kind: d.kind, key: d.key, path: d.path, digest: d.digest, text, saved: text })
      })
    }
    activeId.value = id
  }

  function close(b: Buffer): void {
    const i = open.value.findIndex((other) => other.id === b.id)
    if (i < 0) return
    open.value.splice(i, 1)
    if (activeId.value === b.id) {
      activeId.value = (open.value[i] ?? open.value[i - 1])?.id ?? null
    }
  }

  /** Its tab follows a definition to its new key. */
  function renamed(from: Ref, to: Ref & { path: string }): void {
    const b = find(from)
    if (!b) return
    const wasActive = activeId.value === b.id
    Object.assign(b, { kind: to.kind, key: to.key, path: to.path, id: idOf(to) })
    if (wasActive) activeId.value = b.id
  }

  function setView(b: Buffer, view: View): void {
    if (viewsOf(b.kind).includes(view)) b.view = view
  }

  function edit(b: Buffer, text: string): void {
    b.text = text
  }

  function discard(b: Buffer): void {
    b.text = b.saved
    b.error = null
    b.recovered = false
  }

  /** The file as it is replaces what the editor holds. */
  function take(b: Buffer, disk: Disk): void {
    b.text = b.saved = lines(disk.text)
    b.digest = disk.digest
    b.conflict = b.error = null
    b.recovered = false
  }

  async function write(b: Buffer): Promise<void> {
    const sent = b.text
    b.saving = true
    b.error = null
    try {
      const now = await api.save(b, sent, b.digest)
      // What was typed meanwhile stays, and is unsaved.
      if (b.text === sent) b.text = now.text
      b.saved = now.text
      b.digest = now.digest
      b.conflict = null
      b.recovered = false
      b.savedAt = Date.now()
    } catch (e) {
      if (!(e instanceof ApiError)) throw e
      if (e.code === 'KS-SRV-709') b.conflict = e.current ?? 'gone'
      else b.error = e.detail
    } finally {
      b.saving = false
    }
  }

  async function save(b: Buffer): Promise<void> {
    await queued(b.id, async () => {
      // A conflict is the user's to settle first.
      if (isDirty(b) && !b.conflict) await write(b)
    })
    void workspace.refresh()
  }

  /** Overwrites what is on disk, as it was shown. */
  async function keepMine(b: Buffer): Promise<void> {
    await queued(b.id, async () => {
      const disk = b.conflict
      if (!disk) return
      b.error = null
      try {
        if (disk === 'gone') {
          await api.create(b)
          b.digest = (await api.definition(b)).digest
        } else {
          b.digest = disk.digest
        }
      } catch (e) {
        if (!(e instanceof ApiError)) throw e
        b.error = e.detail
        return
      }
      await write(b)
    })
    void workspace.refresh()
  }

  function takeDisk(b: Buffer): void {
    if (b.conflict === 'gone') close(b)
    else if (b.conflict) take(b, b.conflict)
  }

  /** Looks at the file again: it changed, or may have. */
  function reconcile(b: Buffer): Promise<void> {
    return queued(b.id, async () => {
      let disk: Disk
      try {
        disk = await api.definition(b)
      } catch (e) {
        if (!(e instanceof ApiError)) throw e
        if (e.status === 404) b.conflict = 'gone'
        else if (e.status !== 0) b.error = e.detail
        return
      }
      if (disk.digest === b.digest) b.conflict = null
      else if (!isDirty(b) || lines(disk.text) === b.text) take(b, disk)
      else b.conflict = disk
    })
  }

  const reconcileAll = () => Promise.all(open.value.map(reconcile))

  // So that a reload or a crash of the tab loses nothing. Storage may be full
  // or refused, and that must not get in the way of editing.
  const KEPT = 'kelir-studio:unsaved'
  const root = computed(() => workspace.app?.root)

  function keep(): void {
    if (!restored || !root.value) return
    const unsaved = dirty.value.map(({ kind, key, path, text, saved, digest, view }): Kept => ({
      kind,
      key,
      path,
      text,
      saved,
      digest,
      view,
    }))
    try {
      if (unsaved.length) {
        sessionStorage.setItem(KEPT, JSON.stringify({ root: root.value, unsaved }))
      } else {
        sessionStorage.removeItem(KEPT)
      }
    } catch {
      // Not kept.
    }
  }

  let restored = false
  function restore(): void {
    if (restored || !root.value) return
    restored = true
    try {
      const kept = JSON.parse(sessionStorage.getItem(KEPT) ?? 'null')
      if (kept?.root !== root.value) return
      for (const b of kept.unsaved as Kept[]) {
        if (!find(b)) add(b, true)
      }
      activeId.value ??= open.value[0]?.id ?? null
    } catch {
      // Nothing to restore.
    }
  }

  watch(() => dirty.value.map((b) => [b.id, b.text, b.digest, b.view]), keep)

  return {
    open,
    activeId,
    active,
    dirty,
    find,
    show,
    close,
    renamed,
    setView,
    edit,
    discard,
    save,
    keepMine,
    takeDisk,
    reconcile,
    reconcileAll,
    restore,
  }
})
