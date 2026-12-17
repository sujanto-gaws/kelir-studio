import { Text } from '@codemirror/state'
import { expect, it } from 'vitest'

import { difference } from './editor'

it.each([
  ['', 'a'],
  ['a', ''],
  ['aaa', 'aa'],
  ['aa', 'aaa'],
  ['{"a":1}', '{\n  "a": 1\n}'],
  ['one two three', 'one 2 three'],
])('turns %j into %j', (before, after) => {
  const d = difference(Text.of(before.split('\n')), after)!
  expect(before.slice(0, d.from) + d.insert + before.slice(d.to)).toBe(after)
})

it('finds none in the same text', () => {
  expect(difference(Text.of(['a']), 'a')).toBe(null)
})
