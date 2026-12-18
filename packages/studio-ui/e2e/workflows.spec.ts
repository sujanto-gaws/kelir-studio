import { type Page } from '@playwright/test'

import { expect, test } from './studio'

const FLOW = 'workflows/pr_approval.json'

async function openFlow(page: Page, url: string) {
  await page.goto(url)
  await page
    .getByRole('navigation')
    .getByRole('button', { name: /^pr_approval/ })
    .click()
  await expect(page.getByRole('button', { name: 'Builder', pressed: true })).toBeVisible()
  await expect(page.getByLabel('Workflow key')).toHaveValue('pr_approval')
}

const read = (text: string) => JSON.parse(text)

test('a workflow is edited with Kelir’s editor, and saved as a file', async ({ page, app }) => {
  await openFlow(page, app.url)
  const nav = page.getByRole('navigation')
  await expect(nav.getByRole('img', { name: 'unsaved' })).toHaveCount(0)
  const before = read(app.read(FLOW)).definition.states.length

  await page.getByLabel('Name', { exact: true }).first().fill('Purchase approval')
  await page.getByRole('button', { name: 'Final state' }).click()
  await expect(nav.getByRole('img', { name: 'unsaved' })).toBeVisible()
  // Undone, and done again.
  await page.getByRole('button', { name: 'Undo' }).click()
  await expect(page.getByRole('button', { name: 'Redo' })).toBeEnabled()
  await page.getByRole('button', { name: 'Redo' }).click()
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(nav.getByRole('img', { name: 'unsaved' })).toHaveCount(0)

  const saved = read(app.read(FLOW))
  expect(saved.definition.states).toHaveLength(before + 1)
  // The file's name follows the one the editor shows, as Kelir sends both.
  expect([saved.name, saved.definition.name]).toEqual(['Purchase approval', 'Purchase approval'])
  expect(app.git('diff', '--name-only').trim()).toBe(FLOW)

  // A change to the text while the editor shows it: the editor follows.
  const name = page.getByLabel('Name', { exact: true }).first()
  await name.fill('Not kept')
  await page.getByRole('button', { name: 'Discard changes' }).click()
  await expect(name).toHaveValue('Purchase approval')
})

test('the graph draws the workflow, and a problem leads to its row', async ({ page, app }) => {
  // A transition to a state that is not there, which Kelir refuses.
  const body = read(app.read(FLOW))
  const at = body.definition.transitions.length - 1
  body.definition.transitions[at].to = 'NOWHERE'
  app.write(FLOW, `${JSON.stringify(body, null, 2)}\n`)
  await openFlow(page, app.url)

  await page.getByRole('tab', { name: 'Graph' }).click()
  await expect(page.getByText(/^\d+ states, \d+ transitions/)).toBeVisible()
  // Each state, and the one the transition names that is not there.
  await expect(page.locator('.vue-flow__node')).toHaveCount(body.definition.states.length + 1)

  // From the graph, a click on the problem opens the list at its row.
  const problem = page.locator('button', { hasText: `/transitions/${at}` }).first()
  await problem.click()
  await expect(page.getByRole('tab', { name: 'List' })).toHaveAttribute('aria-selected', 'true')
  const focused = page.locator(':focus')
  await expect(focused).toBeVisible()
  expect(await focused.evaluate((e) => e.closest('tr') !== null)).toBe(true)
  // Kelir's message, on that row.
  const message = (await problem.locator('span').nth(1).textContent())!.trim()
  await expect(page.locator('tr', { has: focused }).last()).toContainText(message)
  await expect(page.getByRole('button', { name: 'Builder', pressed: true })).toBeVisible()
})
