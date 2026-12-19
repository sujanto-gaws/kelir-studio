import { spawn } from 'node:child_process'
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

import type { Page } from '@playwright/test'

import { type App, expect, KELIR, test } from './studio'

const NOTE = 'forms/supplier_note.json'

async function openNote(page: Page, app: App) {
  await page.goto(app.url)
  await page
    .getByRole('navigation')
    .getByRole('button', { name: /^supplier_note/ })
    .first()
    .click()
  // A form opens in the builder.
  await page.getByRole('button', { name: 'JSON', exact: true }).click()
  const editor = page.getByRole('textbox', { name: `${NOTE} as JSON` })
  await expect(editor).toContainText('supplier_note')
  return editor
}

/** Replaces the first `from` in the editor, as someone would with find. */
async function change(page: Page, editor: ReturnType<Page['getByRole']>, from: string, to: string) {
  await editor.click()
  await page.keyboard.press('ControlOrMeta+Home')
  await page.keyboard.press('ControlOrMeta+f')
  // It reads key presses, not a value set from outside.
  await page.getByRole('textbox', { name: 'Find' }).pressSequentially(from)
  await page.keyboard.press('Enter')
  await page.keyboard.press('Escape')
  await page.keyboard.insertText(to)
}

const titleOf = (app: App) => JSON.parse(app.read(NOTE)).title as string

test('the link opens the app, and its token leaves the address bar', async ({ page, app }) => {
  await page.goto(app.url)
  await expect(page.getByRole('heading', { name: 'Forms' })).toBeVisible()
  await expect(page.getByRole('navigation').getByText('purchase_requisition')).toBeVisible()
  expect(new URL(page.url()).hash).toBe('')

  await page.reload()
  await expect(page.getByText(/Open the link that kelir studio printed/)).toBeVisible()
  // The link pasted into this same tab works.
  await page.goto(app.url)
  await expect(page.getByRole('heading', { name: 'Forms' })).toBeVisible()
})

test('an edit is saved to the file, and git shows only that', async ({ page, app }) => {
  const editor = await openNote(page, app)
  const title = titleOf(app)
  await change(page, editor, `"title": "${title}"`, '"title": "Renamed"')
  const nav = page.getByRole('navigation')
  await expect(nav.getByRole('img', { name: 'unsaved' })).toBeVisible()
  expect(titleOf(app)).toBe(title)

  await page.keyboard.press('ControlOrMeta+s')
  await expect(page.getByText(/^\s*Saved \d/)).toBeVisible()
  expect(titleOf(app)).toBe('Renamed')
  expect(app.git('diff', '--numstat').trim()).toMatch(/^1\t1\tforms\/supplier_note.json$/)
  await expect(nav.getByRole('img', { name: 'changed since the last commit' })).toBeVisible()
  await expect(nav.getByRole('img', { name: 'unsaved' })).toHaveCount(0)
})

test('what is wrong is saved and told, unless it is not JSON', async ({ page, app }) => {
  const editor = await openNote(page, app)
  await change(page, editor, '"formId": "supplier_note"', '"formId": "other"')
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.getByRole('region', { name: 'Problems' })).toContainText('KS-VAL-101')
  expect(app.read(NOTE)).toContain('"formId": "other"')

  const before = app.read(NOTE)
  await change(page, editor, '"formId": "other"', '"formId": ')
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.getByRole('alert')).toContainText('Not saved.')
  expect(app.read(NOTE)).toBe(before)
})

test('what is typed is checked at once, and a click leads to the problem', async ({
  page,
  app,
}) => {
  const asked: string[] = []
  page.on('request', (r) => asked.push(new URL(r.url()).pathname))
  const editor = await openNote(page, app)
  await expect.poll(() => asked.some((p) => p.endsWith('.wasm'))).toBe(true)
  // Only the rules in the browser are left to find it.
  await page.route('**/validate/body', (route) => route.abort())
  const problems = page.getByRole('region', { name: 'Problems' })
  await change(page, editor, '"key": "note"', '"key": "no note"')
  const found = problems.getByRole('button', { name: /components\/0\/key/ })
  await expect(found.first()).toBeVisible()
  await expect(page.locator('.cm-lintRange-error').first()).toBeVisible()
  expect(app.git('status', '--porcelain')).toBe('')

  await page.keyboard.press('ControlOrMeta+Home')
  await found.first().click()
  await expect(editor).toBeFocused()
  await expect(page.locator('.cm-activeLine')).toContainText('no note')
})

test('a reference that leads nowhere is told while typing', async ({ page, app }) => {
  await page.goto(app.url)
  await page
    .getByRole('navigation')
    .getByRole('button', { name: /^SUPPLIER_NOTE/ })
    .click()
  const editor = page.getByRole('textbox', { name: 'document-types/supplier_note.json as JSON' })
  await change(page, editor, '"formKey": "supplier_note"', '"formKey": "nowhere"')
  const problems = page.getByRole('region', { name: 'Problems' })
  await expect(problems).toContainText('nowhere')
  // And found again once the file it names is there.
  const form = JSON.parse(app.read(NOTE))
  form.formKey = form.definition.formId = 'nowhere'
  app.write('forms/nowhere.json', JSON.stringify(form))
  await expect(problems).not.toContainText('neither in this app')
})

test('a document type is checked by Kelir’s rules while typing', async ({ page, app }) => {
  await page.goto(app.url)
  await page
    .getByRole('navigation')
    .getByRole('button', { name: /^SUPPLIER_NOTE/ })
    .click()
  const editor = page.getByRole('textbox', { name: 'document-types/supplier_note.json as JSON' })
  // Only the rules in the browser are left to find it.
  await page.route('**/validate/body', (route) => route.abort())
  await change(page, editor, '"name": "Supplier Note"', '"name": " "')
  const problems = page.getByRole('region', { name: 'Problems' })
  await expect(problems.getByRole('button', { name: /\/name · REQUIRED/ })).toBeVisible()
})

test('an outside edit reloads a file with nothing unsaved', async ({ page, app }) => {
  const editor = await openNote(page, app)
  app.edit(NOTE, `"title": "${titleOf(app)}"`, '"title": "From outside"')
  await expect(editor).toContainText('From outside')
  await expect(page.getByRole('button', { name: 'Save', exact: true })).toBeDisabled()
})

test('an outside edit over unsaved changes asks: compare, then keep mine', async ({
  page,
  app,
}) => {
  const editor = await openNote(page, app)
  const title = titleOf(app)
  await change(page, editor, `"title": "${title}"`, '"title": "Mine"')
  app.edit(NOTE, `"title": "${title}"`, '"title": "Theirs"')
  await expect(page.getByText(`${NOTE} changed on disk.`)).toBeVisible()
  await page.keyboard.press('ControlOrMeta+s')
  expect(titleOf(app)).toBe('Theirs')

  await page.getByRole('button', { name: 'Compare' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByRole('textbox', { name: 'On disk' })).toContainText('Theirs')
  await expect(dialog.getByRole('textbox', { name: 'Yours, not saved' })).toContainText('Mine')
  await dialog.getByRole('button', { name: 'Keep mine' }).click()
  await expect(page.getByText(/^\s*Saved \d/)).toBeVisible()
  expect(titleOf(app)).toBe('Mine')
})

test('take disk drops the unsaved changes', async ({ page, app }) => {
  const editor = await openNote(page, app)
  const title = titleOf(app)
  await change(page, editor, `"title": "${title}"`, '"title": "Mine"')
  app.edit(NOTE, `"title": "${title}"`, '"title": "Theirs"')
  await page.getByRole('button', { name: 'Take disk' }).click()
  await expect(editor).toContainText('Theirs')
  await expect(editor).not.toContainText('Mine')
  expect(titleOf(app)).toBe('Theirs')
})

test('a file deleted outside can be saved again', async ({ page, app }) => {
  await openNote(page, app)
  const before = app.read(NOTE)
  app.git('rm', '-q', '--cached', NOTE)
  app.git('clean', '-fq', NOTE)
  await expect(page.getByText(`${NOTE} was deleted on disk.`)).toBeVisible()
  await page.getByRole('button', { name: 'Save it again' }).click()
  await expect(page.getByText('was deleted on disk')).toHaveCount(0)
  expect(app.read(NOTE)).toBe(before)
})

test('definitions are created, duplicated and deleted', async ({ page, app }) => {
  await page.goto(app.url)
  const nav = page.getByRole('navigation')
  await nav.getByRole('button', { name: 'New workflow' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Key').fill('pr_approval')
  await dialog.getByRole('button', { name: 'Create' }).click()
  await expect(dialog).toContainText('already exists')
  await dialog.getByLabel('Key').fill('leave_approval')
  await page.keyboard.press('Enter')
  await expect(page.getByRole('tab', { name: 'leave_approval' })).toBeVisible()
  expect(JSON.parse(app.read('plugin.json')).definitions.workflows).toContain('leave_approval')

  await nav.getByRole('button', { name: 'Duplicate leave_approval' }).click()
  await dialog.getByLabel('Key').fill('copied')
  await page.keyboard.press('Enter')
  await expect(page.getByRole('tab', { name: 'copied' })).toBeVisible()

  await nav.getByRole('button', { name: 'Delete leave_approval' }).click()
  await expect(dialog).toContainText('cannot be brought back')
  await dialog.getByRole('button', { name: 'Delete' }).click()
  await expect(page.getByRole('tab', { name: 'leave_approval' })).toHaveCount(0)
  await expect(nav.getByText('leave_approval')).toHaveCount(0)
  expect(existsSync(join(app.root, 'workflows/leave_approval.json'))).toBe(false)
  expect(JSON.parse(app.read('plugin.json')).definitions.workflows).toContain('copied')
})

test('a key is renamed with what names it, and its tab follows', async ({ page, app }) => {
  await page.goto(app.url)
  const nav = page.getByRole('navigation')
  await nav.getByRole('button', { name: /^PR/ }).click()
  await nav.getByRole('button', { name: /^purchase_requisition/ }).click()
  await page.getByRole('button', { name: 'JSON', exact: true }).click()
  // Named by file: the editor of the tab before may still be on the page.
  const editorOf = (path: string) => page.getByRole('textbox', { name: `${path} as JSON` })
  const editor = editorOf('forms/purchase_requisition.json')
  await change(page, editor, '"label": "What do you need?', '"label": "Unsaved')
  await nav.getByRole('button', { name: 'Rename purchase_requisition' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog).toContainText('Save or discard the changes to purchase_requisition first')
  await expect(dialog.getByRole('button', { name: 'Rename' })).toBeDisabled()
  await dialog.getByLabel('New key').fill('requisition')
  await page.keyboard.press('Enter')
  await expect(dialog).toBeVisible()
  expect(existsSync(join(app.root, 'forms/requisition.json'))).toBe(false)
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(nav.getByRole('img', { name: 'unsaved' })).toHaveCount(0)

  await nav.getByRole('button', { name: 'Rename purchase_requisition' }).click()
  await expect(dialog).toContainText('--deprecate-removed')
  await dialog.getByLabel('New key').fill('supplier_note')
  await page.keyboard.press('Enter')
  await expect(dialog).toContainText('Not renamed: form/supplier_note already exists')
  await dialog.getByLabel('New key').fill('requisition')
  await page.keyboard.press('Enter')
  await expect(dialog).toHaveCount(0)
  await expect(page.getByRole('tab', { name: 'requisition', exact: true })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  await expect(editorOf('forms/requisition.json')).toContainText('"formId": "requisition"')
  await expect(nav.getByRole('button', { name: /^purchase_requisition/ })).toHaveCount(0)
  expect(existsSync(join(app.root, 'forms/purchase_requisition.json'))).toBe(false)
  expect(JSON.parse(app.read('document-types/pr.json')).formKey).toBe('requisition')
  // The other open tab shows what the rename wrote there.
  await page.getByRole('tab', { name: 'PR' }).click()
  await expect(editorOf('document-types/pr.json')).toContainText('"formKey": "requisition"')
  await expect(nav.getByRole('img', { name: 'unsaved' })).toHaveCount(0)
})

test('a reload keeps unsaved changes', async ({ page, app }) => {
  const editor = await openNote(page, app)
  await change(page, editor, `"title": "${titleOf(app)}"`, '"title": "Not saved yet"')
  await expect(page.getByRole('navigation').getByRole('img', { name: 'unsaved' })).toBeVisible()
  page.on('dialog', (d) => d.accept())
  await page.reload()
  await page.goto(app.url)
  await expect(page.getByText('Unsaved changes restored')).toBeVisible()
  await expect(editor).toContainText('Not saved yet')
})

test('the keyboard opens, moves between tabs and closes', async ({ page, app }) => {
  await page.goto(app.url)
  await expect(page.getByRole('navigation').getByText('supplier_note').first()).toBeVisible()
  for (const key of ['form supplier_note', 'workflow note']) {
    await page.keyboard.press('ControlOrMeta+p')
    await expect(page.getByRole('combobox', { name: 'Key or title' })).toBeFocused()
    await page.keyboard.type(key)
    await page.keyboard.press('Enter')
  }
  const tabs = page.getByRole('tablist', { name: 'Open definitions' }).getByRole('tab')
  await expect(tabs).toHaveCount(2)
  await tabs.nth(1).focus()
  await page.keyboard.press('ArrowLeft')
  await expect(tabs.nth(0)).toBeFocused()
  await expect(tabs.nth(0)).toHaveAttribute('aria-selected', 'true')
})

test('a server that stops is told', async ({ page, app }) => {
  await openNote(page, app)
  await app.stop()
  await expect(page.getByText('Nothing can be saved.')).toBeVisible()
})

test('the browser it opens gets a link that works once', async ({ page, context, app }) => {
  test.skip(process.platform !== 'linux', 'uses `script` for a terminal')
  // A browser that only writes down what it was given.
  const bin = join(app.root, '.kelir')
  mkdirSync(bin, { recursive: true })
  const given = join(bin, 'given')
  writeFileSync(
    join(bin, 'xdg-open'),
    `#!/bin/sh\necho "$1" > '${given}.new' && mv '${given}.new' '${given}'\n`,
  )
  chmodSync(join(bin, 'xdg-open'), 0o755)
  const env: NodeJS.ProcessEnv = { ...process.env, PATH: `${bin}:${process.env.PATH}` }
  delete env.CI
  const server = spawn('script', ['-qefc', `'${KELIR}' studio`, '/dev/null'], {
    cwd: app.root,
    env,
  })
  try {
    await expect.poll(() => existsSync(given), { timeout: 15_000 }).toBe(true)
    const url = readFileSync(given, 'utf8').trim()
    expect(url).toContain('/#code=')
    await page.goto(url)
    await expect(page.getByRole('heading', { name: 'Forms' })).toBeVisible()
    const second = await context.newPage()
    await second.goto(url)
    await expect(second.getByText('That link was used already.')).toBeVisible()
  } finally {
    server.kill('SIGINT')
    server.kill()
  }
})
