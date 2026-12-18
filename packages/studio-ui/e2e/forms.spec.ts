import { type Page } from '@playwright/test'

import { expect, test } from './studio'

const NOTE = 'forms/supplier_note.json'

async function openNote(page: Page, url: string) {
  await page.goto(url)
  await page
    .getByRole('navigation')
    .getByRole('button', { name: /^supplier_note/ })
    .first()
    .click()
  await expect(page.getByRole('button', { name: 'Builder', pressed: true })).toBeVisible()
}

const inFile = (text: string) =>
  JSON.parse(text).definition.components as { type: string; label?: string; key?: string }[]

test('a form is built with Kelir’s builder, and saved as a file', async ({ page, app }) => {
  await openNote(page, app.url)
  const before = inFile(app.read(NOTE)).length
  await page.getByRole('button', { name: /^Add Text field to / }).click()
  const label = page.getByLabel('Label', { exact: true })
  await label.fill('Delivery address')
  const nav = page.getByRole('navigation')
  await expect(nav.getByRole('img', { name: 'unsaved' })).toBeVisible()
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(nav.getByRole('img', { name: 'unsaved' })).toHaveCount(0)

  const saved = inFile(app.read(NOTE))
  expect(saved).toHaveLength(before + 1)
  expect(saved.at(-1)).toMatchObject({ type: 'textfield', label: 'Delivery address' })
  // Only the component is new: the rest of the file is as it was.
  expect(app.git('diff', '--stat')).toMatch(/^ forms\/supplier_note.json \| \d+ \+*\n/)
  expect(app.git('diff')).not.toMatch(/^-(?!--)/m)
  await expect(page.getByText(/^0 errors/)).toBeVisible()

  await page.getByRole('button', { name: 'Preview', exact: true }).click()
  await expect(page.getByLabel('Delivery address')).toBeVisible()
  await page.getByRole('button', { name: 'JSON', exact: true }).click()
  await expect(page.getByRole('textbox', { name: `${NOTE} as JSON` })).toContainText(
    'Delivery address',
  )
})

test('the JSON and the builder show the same text', async ({ page, app }) => {
  await openNote(page, app.url)
  const first = inFile(app.read(NOTE))[0].label!
  await page.getByRole('button', { name: 'JSON', exact: true }).click()
  const editor = page.getByRole('textbox', { name: `${NOTE} as JSON` })
  await editor.click()
  await page.keyboard.press('ControlOrMeta+Home')
  await page.keyboard.press('ControlOrMeta+f')
  await page.getByRole('textbox', { name: 'Find' }).pressSequentially(`"label": "${first}`)
  await page.keyboard.press('Enter')
  await page.keyboard.press('Escape')
  await page.keyboard.insertText('"label": "Changed in JSON')
  await page.getByRole('button', { name: 'Builder', exact: true }).click()
  await expect(page.getByTestId('form-palette')).toBeVisible()
  await expect(page.getByText('Changed in JSON').first()).toBeVisible()

  // A change to the text while the builder shows it: the builder follows.
  await page.getByRole('button', { name: 'Discard changes' }).click()
  await expect(page.getByText('Changed in JSON')).toHaveCount(0)
  await expect(page.getByText(first).first()).toBeVisible()

  // Not JSON: the builder says so, and leads back.
  await page.getByRole('button', { name: 'JSON', exact: true }).click()
  await editor.click()
  await page.keyboard.press('ControlOrMeta+End')
  await page.keyboard.insertText('{')
  await page.getByRole('button', { name: 'Builder', exact: true }).click()
  await expect(
    page.getByText('The builder cannot show this file. The file is not JSON.'),
  ).toBeVisible()
  await page.getByRole('button', { name: 'Edit it as JSON' }).click()
  await expect(editor).toBeVisible()
})

test('a click on a problem leads to its component, or else to the JSON', async ({ page, app }) => {
  // A data component with no key, which Kelir refuses, and a key no file can have.
  const body = JSON.parse(app.read(NOTE))
  const at = body.definition.components.findIndex((c: { key?: string }) => c.key)
  const { type, label } = body.definition.components[at]
  delete body.definition.components[at].key
  body.formKey = 'Bad Key'
  app.write(NOTE, `${JSON.stringify(body, null, 2)}\n`)
  await openNote(page, app.url)
  const card = page.getByRole('button', { name: new RegExp(`^Select .* “${label}”$`) })
  await expect(card).toBeVisible()
  expect(type).toBe('textarea')
  // Kelir's own message, on the card.
  await expect(page.locator('li', { has: card }).last()).toContainText(
    '"key" is a required property',
  )

  await page
    .locator('button', { hasText: `components/${at}` })
    .first()
    .click()
  await expect(card).toBeFocused()
  await expect(page.getByRole('button', { name: 'Builder', pressed: true })).toBeVisible()

  await page.locator('button', { hasText: '/formKey' }).first().click()
  await expect(page.getByRole('button', { name: 'JSON', pressed: true })).toBeVisible()
  await expect(page.getByRole('textbox', { name: `${NOTE} as JSON` })).toBeVisible()
})

test('a lookup in the preview shows sample options, and asks no Kelir', async ({ page, app }) => {
  await openNote(page, app.url)
  const asked: string[] = []
  page.on('request', (r) => asked.push(new URL(r.url()).pathname))
  await page.getByRole('button', { name: /^Add Lookup to / }).click()
  await page.getByLabel('Label', { exact: true }).fill('Supplier')
  await page.getByLabel('Master data source').selectOption('supplier')
  await page.getByRole('button', { name: 'Preview', exact: true }).click()
  await page.getByLabel('Search Supplier').fill('2')
  const field = page.getByLabel('Supplier', { exact: true })
  await expect(field).toContainText('Sample 2 (supplier)')
  await expect(field).not.toContainText('Sample 1')
  expect(
    asked.filter((p) => !p.startsWith('/assets/') && !p.startsWith('/_studio/api/v1/validate')),
  ).toEqual([])
})
