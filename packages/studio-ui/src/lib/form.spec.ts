import { describe, expect, it } from 'vitest'

import {
  detailPath,
  holds,
  insideDefinition,
  readDefinition,
  unsafeNumbers,
  writeDefinition,
} from './form'

const file = (definition: unknown) =>
  `${JSON.stringify({ formKey: 'f', title: 'F', definition }, null, 2)}\n`

describe('form files', () => {
  it('reads the definition, and says why it cannot', () => {
    expect(readDefinition(file({ formId: 'f' }))).toMatchObject({
      ok: true,
      definition: { formId: 'f' },
    })
    expect(readDefinition('{')).toEqual({ ok: false, why: 'The file is not JSON.' })
    expect(readDefinition('[]')).toMatchObject({ ok: false })
    expect(readDefinition('{"definition": []}')).toMatchObject({ ok: false })
  })

  it('leaves alone a number the browser would round', () => {
    expect(
      unsafeNumbers('{"a": 12345678901234567890, "b": "99999999999999999999", "c": 1.5}'),
    ).toEqual(['12345678901234567890'])
    expect(
      unsafeNumbers('{"a": 0.1234567890123456789, "b": 1e300, "c": 100000000000000000000}'),
    ).toEqual(['0.1234567890123456789'])
    expect(unsafeNumbers('{"a": "say \\"123456789012345678\\""}')).toEqual([])
    expect(readDefinition(file({ max: 1 }).replace('1', '12345678901234567890'))).toMatchObject({
      ok: false,
    })
  })

  it('writes the definition back in place, and knows when nothing changed', () => {
    const text = file({ formId: 'f', components: [] })
    const changed = writeDefinition(text, { formId: 'f', components: [{ id: 'a' }] })
    expect(Object.keys(JSON.parse(changed))).toEqual(['formKey', 'title', 'definition'])
    expect(holds(changed, { formId: 'f', components: [{ id: 'a' }] })).toBe(true)
    expect(holds(text, { formId: 'f', components: [{ id: 'a' }] })).toBe(false)
    expect(writeDefinition(text, JSON.parse(text).definition)).toBe(text)
  })

  it('turns pointers into what the builders take', () => {
    expect(detailPath('/definition/components/0/a~1b')).toBe('definition.components.0.a/b')
    expect(insideDefinition('/definition/components/2')).toBe('/components/2')
    expect(insideDefinition('/definition')).toBe('')
    expect(insideDefinition('/definitions')).toBeNull()
    expect(insideDefinition('/title')).toBeNull()
  })
})
