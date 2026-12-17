import { autocompletion, type CompletionContext } from '@codemirror/autocomplete'
import { syntaxTree } from '@codemirror/language'

import type { Role } from '@/types'

/** Suggests the environment's roles inside the value of a `roleCode`. Any
 * other text can still be typed. */
export const suggestRoles = (roles: () => Role[]) =>
  autocompletion({
    override: [
      ({ state, pos }: CompletionContext) => {
        const value = syntaxTree(state).resolveInner(pos, -1)
        const name = value.parent?.getChild('PropertyName')
        const inside = value.name === 'String' && pos > value.from
        if (!inside || !name || state.sliceDoc(name.from, name.to) !== '"roleCode"') return null
        return {
          from: value.from + 1,
          options: roles().map((r) => ({ label: r.roleCode, detail: r.name })),
        }
      },
    ],
  })
