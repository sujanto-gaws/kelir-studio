import { closeBrackets, closeBracketsKeymap } from '@codemirror/autocomplete'
import { defaultKeymap, history, historyKeymap } from '@codemirror/commands'
import { json, jsonParseLinter } from '@codemirror/lang-json'
import {
  bracketMatching,
  foldGutter,
  foldKeymap,
  HighlightStyle,
  indentOnInput,
  syntaxHighlighting,
} from '@codemirror/language'
import { linter, lintGutter } from '@codemirror/lint'
import { highlightSelectionMatches, searchKeymap } from '@codemirror/search'
import { type Extension, type Text } from '@codemirror/state'
import {
  drawSelection,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
} from '@codemirror/view'
import { tags } from '@lezer/highlight'

/** Kelir's colours, light and dark, from the page's own variables. */
const theme = EditorView.theme({
  '&': { height: '100%', backgroundColor: 'var(--color-background)', fontSize: '13px' },
  '&.cm-focused': { outline: 'none' },
  '.cm-scroller': { fontFamily: 'ui-monospace, "Cascadia Code", Menlo, Consolas, monospace' },
  '.cm-content': { caretColor: 'var(--color-foreground)' },
  '.cm-cursor': { borderLeftColor: 'var(--color-foreground)' },
  '.cm-gutters': {
    backgroundColor: 'var(--color-muted)',
    color: 'var(--color-muted-foreground)',
    borderRight: '1px solid var(--color-border)',
  },
  '.cm-activeLine, .cm-activeLineGutter': {
    backgroundColor: 'color-mix(in oklab, var(--color-primary) 8%, transparent)',
  },
  '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground':
    { backgroundColor: 'color-mix(in oklab, var(--color-primary) 25%, transparent)' },
  '.cm-panels, .cm-tooltip': {
    backgroundColor: 'var(--color-card)',
    color: 'var(--color-card-foreground)',
    borderColor: 'var(--color-border)',
  },
})

const colours = HighlightStyle.define([
  { tag: tags.propertyName, color: 'var(--color-primary)' },
  { tag: tags.string, color: 'var(--color-foreground)' },
  { tag: [tags.number, tags.bool, tags.null], color: 'var(--color-destructive)' },
  { tag: tags.invalid, textDecoration: 'underline wavy var(--color-destructive)' },
])

export const look: Extension = [theme, syntaxHighlighting(colours), lineNumbers(), json()]

export const editing: Extension = [
  look,
  history(),
  foldGutter(),
  drawSelection(),
  indentOnInput(),
  bracketMatching(),
  closeBrackets(),
  highlightActiveLine(),
  highlightActiveLineGutter(),
  highlightSelectionMatches(),
  lintGutter(),
  linter(jsonParseLinter()),
  // Tab is left to move the focus, so the keyboard can leave the editor.
  keymap.of([
    ...closeBracketsKeymap,
    ...defaultKeymap,
    ...searchKeymap,
    ...historyKeymap,
    ...foldKeymap,
  ]),
]

/** The one stretch where `next` differs, so the cursor and the undo steps
 * outside it stay. */
export function difference(doc: Text, next: string) {
  const old = doc.toString()
  if (old === next) return null
  const short = Math.min(old.length, next.length)
  let from = 0
  while (from < short && old[from] === next[from]) from++
  let same = 0
  while (same < short - from && old[old.length - 1 - same] === next[next.length - 1 - same]) same++
  return { from, to: old.length - same, insert: next.slice(from, next.length - same) }
}
