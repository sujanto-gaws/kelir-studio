import { json } from '@codemirror/lang-json'
import { EditorState } from '@codemirror/state'
import { expect, it } from 'vitest'

import { locate } from './pointer'

const doc = `{
  "definition": {
    "components": [
      { "key": "a", "rules": { "x/y~z": true } },
      { "key": "b" }
    ]
  },
  "twice": 1,
  "twice": 2
}`
const at = (pointer: string, text = doc) => {
  const state = EditorState.create({ doc: text, extensions: json() })
  const { from, to } = locate(state, pointer)
  return [state.doc.lineAt(from).number, state.sliceDoc(from, to)]
}

it.each([
  ['/definition/components/0/key', 4, '"a"'],
  ['/definition/components/1', 5, '{'],
  ['/definition/components', 3, '"components"'],
  ['/definition/components/0/rules/x~1y~0z', 4, 'true'],
  // JSON takes the last of two.
  ['/twice', 9, '2'],
  // Missing: what lacks it.
  ['/definition/formId', 2, '"definition"'],
  ['/definition/components/7/key', 3, '"components"'],
  ['', 1, '{'],
])('finds %j', (pointer, line, text) => {
  expect(at(pointer)).toEqual([line, text])
})

it('makes do with text that is not whole', () => {
  expect(at('/a/b', '')).toEqual([1, ''])
  expect(at('/a', '{ "a": ')[0]).toBe(1)
  expect(at('/a/b', '{ "a": { "b" ')[0]).toBe(1)
})
