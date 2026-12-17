import { ensureSyntaxTree, syntaxTree } from '@codemirror/language'
import type { EditorState } from '@codemirror/state'
import type { SyntaxNode } from '@lezer/common'

const VALUES = new Set(['Object', 'Array', 'String', 'Number', 'True', 'False', 'Null'])

const tokens = (pointer: string) =>
  pointer
    .split('/')
    .slice(1)
    .map((t) => t.replaceAll('~1', '/').replaceAll('~0', '~'))

/**
 * Where a JSON Pointer leads in the text, or as far as it does: a member that
 * is missing is shown at what lacks it. An object or an array is shown by its
 * name, not by all its lines.
 */
export function locate(state: EditorState, pointer: string): { from: number; to: number } {
  const tree = ensureSyntaxTree(state, state.doc.length, 500) ?? syntaxTree(state)
  const values = (node: SyntaxNode) => {
    const out: SyntaxNode[] = []
    for (let c = node.firstChild; c; c = c.nextSibling) if (VALUES.has(c.name)) out.push(c)
    return out
  }
  const nameOf = (node: SyntaxNode): string | null => {
    try {
      return JSON.parse(state.sliceDoc(node.from, node.to))
    } catch {
      return null
    }
  }

  let node = values(tree.topNode)[0]
  if (!node) return { from: 0, to: 0 }
  let name: SyntaxNode | null = null
  for (const token of tokens(pointer)) {
    let next: SyntaxNode | undefined
    let nextName: SyntaxNode | null = null
    if (node.name === 'Array') {
      next = /^\d+$/.test(token) ? values(node)[Number(token)] : undefined
    } else {
      // Of two members with one name, JSON takes the last.
      for (const member of node.getChildren('Property')) {
        const label = member.getChild('PropertyName')
        if (label && nameOf(label) === token) {
          nextName = label
          next = values(member)[0]
        }
      }
    }
    if (!next) {
      if (nextName) name = nextName
      break
    }
    node = next
    name = nextName
  }
  if (node.name !== 'Object' && node.name !== 'Array') return { from: node.from, to: node.to }
  return name ? { from: name.from, to: name.to } : { from: node.from, to: node.from + 1 }
}
