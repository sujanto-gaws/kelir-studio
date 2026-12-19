import { cpSync } from 'node:fs'

import { expect, test } from './studio'

/**
 * Phase 3's exit demo (SRS §9.3): a new form and a new workflow are authored
 * with Kelir's builders, the files change on disk, and an edit made outside
 * reloads in the open builder. `scripts/exit-demo.sh` then publishes what this
 * wrote to a throwaway Kelir: with `DEMO_OUT` set, the app is copied there.
 */
test('a form and a workflow are authored in the builders', async ({ page, app }) => {
  await page.goto(app.url)
  const nav = page.getByRole('navigation')
  const dialog = page.getByRole('dialog')
  const save = page.getByRole('button', { name: 'Save', exact: true })
  const unsaved = nav.getByRole('img', { name: 'unsaved' })
  const label = page.getByLabel('Label', { exact: true })

  // The form: three fields from the palette, one of them required.
  await nav.getByRole('button', { name: 'New form' }).click()
  await dialog.getByLabel('Key').fill('leave_request')
  await page.keyboard.press('Enter')
  await expect(page.getByRole('button', { name: 'Builder', pressed: true })).toBeVisible()
  await page.getByRole('button', { name: /^Add Date to / }).click()
  await label.fill('First day')
  await page.getByRole('button', { name: /^Add Number to / }).click()
  await label.fill('Days')
  await page.getByRole('button', { name: /^Add Text area to / }).click()
  await label.fill('Reason')
  await page.getByLabel('Required', { exact: true }).check()

  // Kelir's renderer draws it.
  await page.getByRole('button', { name: 'Preview', exact: true }).click()
  for (const field of ['First day', 'Days', 'Reason']) {
    await expect(page.getByLabel(field, { exact: false }).first()).toBeVisible()
  }
  await page.getByRole('button', { name: 'Builder', exact: true }).click()
  await save.click()
  await expect(unsaved).toHaveCount(0)
  const form = JSON.parse(app.read('forms/leave_request.json'))
  expect(form.definition.components.map((c: { type: string }) => c.type)).toEqual([
    'date',
    'number',
    'textarea',
  ])

  // An edit made outside reloads in the open builder.
  app.edit('forms/leave_request.json', '"label": "Days"', '"label": "Working days"')
  await expect(page.getByRole('button', { name: /^Select .* “Working days”$/ })).toBeVisible()
  await expect(unsaved).toHaveCount(0)

  // The workflow: a manager's review between the draft and the end.
  await nav.getByRole('button', { name: 'New workflow' }).click()
  await dialog.getByLabel('Key').fill('leave_approval')
  await page.keyboard.press('Enter')
  await expect(page.getByLabel('Workflow key')).toHaveValue('leave_approval')
  await page.getByLabel('Name', { exact: true }).first().fill('Leave approval')
  await page.getByRole('button', { name: 'State with a task' }).click()
  const added = page.getByRole('region', { name: 'State NEW_APPROVAL' })
  await added.getByLabel('Name', { exact: true }).fill('Manager review')
  await added.getByLabel('Task name', { exact: true }).fill('Review the leave request')
  await added.getByLabel(/role code$/).fill('ROLE-ADMIN')
  await added.getByLabel('Code', { exact: true }).fill('REVIEW')
  // The code is taken when the field is left.
  await page.keyboard.press('Tab')
  const review = page.getByRole('region', { name: 'State REVIEW' })
  await expect(review).toBeVisible()
  // The draft is submitted for review, and the review approves it.
  const draft = page.getByRole('region', { name: 'State DRAFT' })
  await draft.getByLabel('Transition 1: to').selectOption('REVIEW')
  await review.getByRole('button', { name: 'Add transition' }).click()
  await review.getByLabel(/^Transition \d+: action$/).selectOption('APPROVE')
  await review.getByLabel(/^Transition \d+: to$/).selectOption('DONE')
  await review.getByLabel(/^Transition \d+ allowed by: role code$/).fill('ROLE-ADMIN')

  await page.getByRole('tab', { name: 'Graph' }).click()
  await expect(page.locator('.vue-flow__node')).toHaveCount(3)
  await expect(page.locator('.vue-flow__edge')).toHaveCount(2)
  await save.click()
  await expect(unsaved).toHaveCount(0)
  // Nothing is wrong with the app; the sample has one warning of its own.
  await expect(page.getByText(/^0 errors, 1 warning$/)).toBeVisible()

  const flow = JSON.parse(app.read('workflows/leave_approval.json')).definition
  expect(flow.states.map((s: { code: string }) => s.code)).toEqual(['DRAFT', 'DONE', 'REVIEW'])
  expect(
    flow.transitions.map((t: { from: string; to: string; action: string }) => [
      t.from,
      t.action,
      t.to,
    ]),
  ).toEqual([
    ['DRAFT', 'SUBMIT', 'REVIEW'],
    ['REVIEW', 'APPROVE', 'DONE'],
  ])

  // What git shows: the two new files, and their two lines in the manifest.
  expect(app.git('status', '--short').trimEnd().split('\n').sort()).toEqual([
    ' M plugin.json',
    '?? forms/leave_request.json',
    '?? workflows/leave_approval.json',
  ])
  expect(app.git('diff', '--numstat').trim()).toBe('2\t0\tplugin.json')

  if (process.env.DEMO_OUT) cpSync(app.root, process.env.DEMO_OUT, { recursive: true })
})
