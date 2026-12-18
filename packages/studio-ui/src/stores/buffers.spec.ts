import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import { api, ApiError } from '@/api'
import type { AppInfo, Disk, Ref } from '@/types'
import { isDirty, useBuffers } from './buffers'
import { useWorkspace } from './workspace'

vi.mock('@/api', async (original) => ({
  ...(await original<typeof import('@/api')>()),
  api: {
    app: vi.fn(),
    definitions: vi.fn(async () => []),
    validate: vi.fn(async () => ({ ok: true, violations: [], counts: {}, deferred: [] })),
    definition: vi.fn(),
    save: vi.fn(),
    create: vi.fn(),
  },
}))

const leave: Ref = { kind: 'form', key: 'leave' }
let disk: Disk | null

/** A server that holds one file, with the real one's compare-and-set. */
beforeEach(() => {
  setActivePinia(createPinia())
  sessionStorage.clear()
  disk = { digest: 'd:one\n', text: 'one\n' }
  vi.mocked(api.app).mockResolvedValue({ root: '/app' } as AppInfo)
  vi.mocked(api.definition).mockImplementation(async (r) => {
    if (!disk) throw new ApiError(404, { code: 'KS-SRV-702', message: 'there is no form/leave' })
    return { kind: r.kind, key: r.key, path: 'forms/leave.json', ...disk }
  })
  vi.mocked(api.save).mockImplementation(async (_r, text, base) => {
    if (disk?.digest !== base) {
      throw new ApiError(409, { code: 'KS-SRV-709', message: 'changed' }, disk)
    }
    disk = { digest: `d:${text}`, text }
    return {
      ...disk,
      validation: { ok: true, violations: [], counts: { error: 0, warning: 0 }, deferred: [] },
    }
  })
  vi.mocked(api.create).mockImplementation(async (r) => {
    disk = { digest: 'd:new', text: 'new' }
    return { ...r, path: 'forms/leave.json' }
  })
})

const elsewhere = (text: string) => (disk = { digest: `d:${text}`, text })

async function opened() {
  const buffers = useBuffers()
  await buffers.show(leave)
  return { buffers, b: buffers.active! }
}

describe('buffers', () => {
  it('saves what was typed, and is then clean', async () => {
    const { buffers, b } = await opened()
    expect(isDirty(b)).toBe(false)
    b.text = 'two\n'
    expect(isDirty(b)).toBe(true)
    await buffers.save(b)
    expect(disk?.text).toBe('two\n')
    expect(isDirty(b)).toBe(false)
  })

  it('keeps what is typed while a save is under way', async () => {
    const { buffers, b } = await opened()
    b.text = 'two\n'
    const answer = vi.mocked(api.save).getMockImplementation()!
    vi.mocked(api.save).mockImplementationOnce(async (...args) => {
      b.text = 'two and more\n'
      return answer(...args)
    })
    await buffers.save(b)
    expect([disk?.text, b.text, isDirty(b)]).toEqual(['two\n', 'two and more\n', true])
    await buffers.save(b)
    expect(disk?.text).toBe('two and more\n')
  })

  it('reloads a file changed elsewhere, when nothing here is unsaved', async () => {
    const { buffers, b } = await opened()
    elsewhere('theirs\n')
    await buffers.reconcile(b)
    expect([b.text, b.conflict, isDirty(b)]).toEqual(['theirs\n', null, false])
  })

  it('asks when both changed, and overwrites only once told to', async () => {
    const { buffers, b } = await opened()
    b.text = 'mine\n'
    elsewhere('theirs\n')
    await buffers.reconcile(b)
    expect(b).toMatchObject({ text: 'mine\n', conflict: disk })
    await buffers.save(b)
    expect(disk?.text).toBe('theirs\n')
    await buffers.keepMine(b)
    expect([disk?.text, b.conflict, isDirty(b)]).toEqual(['mine\n', null, false])
  })

  it('finds the conflict on saving, when no event told of it', async () => {
    const { buffers, b } = await opened()
    b.text = 'mine\n'
    elsewhere('theirs\n')
    await buffers.save(b)
    expect([disk?.text, b.conflict]).toEqual(['theirs\n', disk])
    buffers.takeDisk(b)
    expect([b.text, isDirty(b), b.conflict]).toEqual(['theirs\n', false, null])
  })

  it('asks again when the file changes after it was shown', async () => {
    const { buffers, b } = await opened()
    b.text = 'mine\n'
    elsewhere('theirs\n')
    await buffers.reconcile(b)
    elsewhere('theirs, later\n')
    await buffers.keepMine(b)
    expect([disk?.text, b.conflict]).toEqual(['theirs, later\n', disk])
  })

  it('makes a deleted file again only when told to', async () => {
    const { buffers, b } = await opened()
    b.text = 'mine\n'
    disk = null
    await buffers.save(b)
    expect([b.conflict, disk]).toEqual(['gone', null])
    await buffers.keepMine(b)
    expect([disk!.text, b.conflict]).toEqual(['mine\n', null])
  })

  it('forgives a file that went and came back, as git does', async () => {
    const { buffers, b } = await opened()
    const before = disk
    disk = null
    await buffers.reconcile(b)
    expect(b.conflict).toBe('gone')
    disk = before
    await buffers.reconcile(b)
    expect(b.conflict).toBe(null)
  })

  it('does not take the line ends of Windows for a change', async () => {
    elsewhere('one\r\ntwo\r\n')
    const { b } = await opened()
    // As the editor holds it: else the first key press would change every line.
    expect(b.text).toBe('one\ntwo\n')
    expect(isDirty(b)).toBe(false)
  })

  it('follows a definition to its new key, and stays the tab in view', async () => {
    const { buffers, b } = await opened()
    buffers.renamed(leave, { kind: 'form', key: 'absence', path: 'forms/absence.json' })
    expect([b.key, b.path, buffers.activeId]).toEqual([
      'absence',
      'forms/absence.json',
      'form/absence',
    ])
    expect(buffers.find(leave)).toBeUndefined()
    expect(buffers.find({ kind: 'form', key: 'ABSENCE' })).toBe(b)
    // Another's tab is not touched.
    buffers.renamed(
      { kind: 'form', key: 'other' },
      { kind: 'form', key: 'x', path: 'forms/x.json' },
    )
    expect(buffers.open.map((o) => o.key)).toEqual(['absence'])
  })

  it('shows forms and workflows in the builder, and other kinds as JSON only', async () => {
    const { buffers, b } = await opened()
    expect(b.view).toBe('builder')
    buffers.setView(b, 'json')
    expect(b.view).toBe('json')
    await buffers.show({ kind: 'list', key: 'mine' })
    const list = buffers.active!
    expect(list.view).toBe('json')
    buffers.setView(list, 'builder')
    expect(list.view).toBe('json')
    await buffers.show({ kind: 'workflow', key: 'flow' })
    const flow = buffers.active!
    expect(flow.view).toBe('builder')
    buffers.setView(flow, 'preview')
    expect(flow.view).toBe('builder')
  })

  it('keeps the view of an unsaved tab through a reload', async () => {
    const { buffers, b } = await opened()
    useWorkspace().app = { root: '/app' } as AppInfo
    buffers.restore()
    buffers.edit(b, 'changed\n')
    buffers.setView(b, 'preview')
    await nextTick()
    setActivePinia(createPinia())
    useWorkspace().app = { root: '/app' } as AppInfo
    const again = useBuffers()
    again.restore()
    expect(again.open.map((o) => [o.key, o.view, o.recovered])).toEqual([
      ['leave', 'preview', true],
    ])
  })

  it('opens one tab for a key however it is spelled', async () => {
    const { buffers } = await opened()
    await Promise.all([buffers.show(leave), buffers.show({ kind: 'form', key: 'LEAVE' })])
    expect(buffers.open).toHaveLength(1)
  })

  it('brings unsaved changes back after a reload, for the same app only', async () => {
    await useWorkspace().refresh()
    const { buffers, b } = await opened()
    buffers.restore()
    b.text = 'mine\n'
    await nextTick()

    setActivePinia(createPinia())
    vi.mocked(api.app).mockResolvedValueOnce({ root: '/other' } as AppInfo)
    await useWorkspace().refresh()
    useBuffers().restore()
    expect(useBuffers().open).toEqual([])

    setActivePinia(createPinia())
    await useWorkspace().refresh()
    const after = useBuffers()
    after.restore()
    expect(after.active).toMatchObject({ text: 'mine\n', saved: 'one\n', recovered: true })
    elsewhere('theirs\n')
    await after.reconcileAll()
    expect(after.active).toMatchObject({ text: 'mine\n', conflict: disk })
  })
})
