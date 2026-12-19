import { expect, kelirTest as test, TOKEN } from './studio'

const choose = 'Environment to compare with'

test('an environment is compared with, planned for, and only read', async ({ page, app }) => {
  await app.start([], { KELIR_TOKEN: TOKEN })
  const asked: string[] = []
  page.on('request', (r) => {
    if (r.url().includes('/envs/')) asked.push(`${r.method()} ${new URL(r.url()).pathname}`)
  })
  await page.goto(app.url)
  await page
    .getByRole('navigation')
    .getByRole('button', { name: /^purchase_requisition/ })
    .click()
  await expect(page.getByRole('button', { name: /Compare with/ })).toHaveCount(0)
  expect(asked).toEqual([])

  await page.getByLabel(choose).selectOption('dev')
  await expect(page.getByText('andi, Kelir 1.0.2')).toBeVisible()
  await page.getByRole('button', { name: 'Compare with dev' }).click()
  await expect(page.getByRole('textbox', { name: 'On dev, r5 PUBLISHED' })).toContainText(
    'What do you need?',
  )
  await expect(page.getByRole('textbox', { name: 'Yours, in this tab' })).toBeVisible()
  await page.getByRole('button', { name: 'Back to editing' }).click()
  // Back to the view it was in: a form opens in the builder.
  await expect(page.getByRole('button', { name: 'Builder', pressed: true })).toBeVisible()

  await page.getByRole('button', { name: 'Plan', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog).toContainText('form supplier_note')
  await expect(dialog).toContainText('kelir apply --env dev')
  // FR-UI-012: it names the command and has nothing that would run it.
  await expect(dialog.getByRole('button')).toHaveText(['', 'Ask again'])
  expect(asked.every((a) => a.startsWith('GET '))).toBe(true)
})

test('roles are suggested where a workflow names one', async ({ page, app }) => {
  await app.start(['--env', 'dev'], { KELIR_TOKEN: TOKEN })
  await page.goto(app.url)
  await expect(page.getByText('andi, Kelir 1.0.2')).toBeVisible()
  await page
    .getByRole('navigation')
    .getByRole('button', { name: /^pr_approval/ })
    .click()
  // A workflow opens in the builder; its JSON is where roles are suggested.
  await page.getByRole('button', { name: 'JSON', exact: true }).click()
  const line = page.locator('.cm-line', { hasText: '"roleCode": "ROLE-ADMIN"' }).first()
  await line.click()
  await page.keyboard.press('End')
  // Into the quotes, after the code.
  const text = (await line.textContent())!
  for (let i = text.length; i > text.lastIndexOf('"'); i--) await page.keyboard.press('ArrowLeft')
  for (let i = 0; i < 'ADMIN'.length; i++) await page.keyboard.press('Backspace')
  await page.keyboard.type('BU')
  const options = page.getByRole('listbox', { name: 'Completions' }).getByRole('option')
  await expect(options).toHaveText(['ROLE-BUYER'])
  // CodeMirror ignores a key that comes right as the list opens.
  await page.waitForTimeout(150)
  await page.keyboard.press('Enter')
  await expect(page.locator('.cm-line', { hasText: '"roleCode": "ROLE-BUYER"' })).toHaveCount(1)
})

test('an environment that refuses is told, and editing goes on', async ({ page, app }) => {
  await app.start(['--env', 'dev'], { KELIR_TOKEN: 'expired' })
  await page.goto(app.url)
  await expect(page.getByText('dev cannot be read.')).toBeVisible()
  // A token is not renewed by logging in: the hint is to replace it.
  await expect(page.getByText(/expired or revoked.*issue a new one/)).toBeVisible()
  await expect(page.getByText(/kelir login/)).toHaveCount(0)
  await expect(page.getByRole('button', { name: 'Plan', exact: true })).toHaveCount(0)
  await page
    .getByRole('navigation')
    .getByRole('button', { name: /^pr_approval/ })
    .click()
  // A workflow opens in the builder; its JSON is where roles are suggested.
  await page.getByRole('button', { name: 'JSON', exact: true }).click()
  await expect(page.getByRole('textbox', { name: /as JSON/ })).toBeVisible()
})
