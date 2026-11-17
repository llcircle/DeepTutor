import { fromMarkdown } from 'mdast-util-from-markdown'
import { mathFromMarkdown } from 'mdast-util-math'
import { math as mathSyntax } from 'micromark-extension-math'
import type { RootContent } from 'mdast'
import type { NoteBlock } from '@/lib/notes-api'
import { hasInlineMathCandidate } from '@/lib/latex-normalize'

interface Span {
  start: number
  end: number
  formula?: string
  diagram?: string
  display?: boolean
}
type Inline = {
  type: string
  text?: string
  styles?: Record<string, unknown>
  content?: unknown
  props?: Record<string, unknown>
}

function escaped(text: string, index: number): boolean {
  let count = 0
  while (index > 0 && text[--index] === '\\') count++
  return count % 2 === 1
}

/** 先识别原文中的公式，再交给块编辑器；避免下划标、反斜杠和竖线被当作 Markdown。 */
function specialSpans(markdown: string): Span[] {
  if (!markdown.includes('$') && !/\\[([]/.test(markdown) &&
    !/(?:`{3,}|~{3,})(?:mermaid|flow|seq)\b/.test(markdown)) return []
  const spans: Span[] = []
  const opaque: { start: number; end: number }[] = []
  const visit = (node: RootContent) => {
    const start = node.position?.start.offset
    const end = node.position?.end.offset
    if (start === undefined || end === undefined) return
    const raw = markdown.slice(start, end)
    if (['code', 'inlineCode', 'html', 'image', 'definition'].includes(node.type)) {
      opaque.push({ start, end })
      if (node.type === 'code' && ['mermaid', 'flow', 'seq'].includes(node.lang || '') &&
        /\n[^\n]*(?:`{3,}|~{3,})[ \t]*$/.test(raw)) {
        spans.push({ start, end, diagram: node.lang! })
      }
      return
    }
    if ('children' in node) node.children.forEach(child => visit(child as RootContent))
    // 链接标签允许公式，但目标地址不能被改写。
    if (node.type === 'link') {
      const labelEnd = node.children.at(-1)?.position?.end.offset ?? start
      opaque.push({ start: labelEnd, end })
    }
  }
  fromMarkdown(markdown).children.forEach(visit)
  for (const match of markdown.matchAll(/\$\$([\s\S]*?)\$\$|\\\(([\s\S]*?)\\\)|\\\[([\s\S]*?)\\\]/g)) {
    const start = match.index!
    const end = start + match[0].length
    if (escaped(markdown, start) || opaque.some(span => start < span.end && end > span.start))
      continue
    const before = markdown.slice(markdown.lastIndexOf('\n', start - 1) + 1, start)
    const after = markdown.slice(end, markdown.indexOf('\n', end) < 0
      ? markdown.length : markdown.indexOf('\n', end))
    const prefix = before.replace(/(?:[-+*]|\d+[.)]) /g, marker => ' '.repeat(marker.length))
    const formula = (match[1] ?? match[2] ?? match[3]).split('\n')
      .map((line, index) => index && prefix && line.startsWith(prefix) ? line.slice(prefix.length) : line)
      .join('\n').trim()
    spans.push({
      start, end,
      formula,
      display: match[2] === undefined && /^[\s>*+\-\d.)]*$/.test(before) && !after.trim(),
    })
  }
  // 块公式先遮蔽，再仅启用行内数学语法。这样 $$ 紧贴公式时不会被当成
  // 围栏元信息，未闭合的 $$ 也不会把之后的列表和表格全部吞掉。
  let inlineSource = markdown
  for (const span of [...spans].sort((a, b) => b.start - a.start)) {
    inlineSource = inlineSource.slice(0, span.start) +
      markdown.slice(span.start, span.end).replace(/[^\r\n]/g, 'X') + inlineSource.slice(span.end)
  }
  const inlineTree = fromMarkdown(inlineSource, {
    extensions: [{ text: mathSyntax().text }],
    mdastExtensions: [mathFromMarkdown()],
  })
  const visitInline = (node: RootContent) => {
    if (node.type === 'inlineMath') {
      const start = node.position!.start.offset!
      const end = node.position!.end.offset!
      if (hasInlineMathCandidate(markdown.slice(start, end)) &&
        !opaque.some(span => start < span.end && end > span.start)) {
        spans.push({ start, end, formula: node.value })
      }
    } else if ('children' in node) node.children.forEach(child => visitInline(child as RootContent))
  }
  inlineTree.children.forEach(visitInline)
  return spans.sort((a, b) => a.start - b.start)
}

function mapInline(value: unknown, transform: (items: Inline[]) => Inline[]): unknown {
  if (!Array.isArray(value)) return value
  return transform(value.map(item =>
    item?.type === 'link' ? { ...item, content: mapInline(item.content, transform) } : item
  ))
}

function mapBlockContent(block: NoteBlock, transform: (items: Inline[]) => Inline[]): NoteBlock {
  let content = block.content
  if (block.type === 'codeBlock') return block
  if (block.type === 'table' && content && typeof content === 'object' && 'rows' in content) {
    const table = content as { rows: { cells: unknown[] }[] }
    content = {
      ...table,
      rows: table.rows.map(row => ({
        ...row,
        cells: row.cells.map(cell =>
          cell && typeof cell === 'object' && 'content' in cell
            ? { ...cell, content: mapInline(cell.content, transform) }
            : mapInline(cell, transform)
        ),
      })),
    }
  } else content = mapInline(content, transform)
  return { ...block, content }
}

export function parseNoteMarkdown(
  markdown: string,
  parse: (text: string) => NoteBlock[]
): NoteBlock[] {
  const spans = specialSpans(markdown)
  if (!spans.length) return parse(markdown)
  const nonce = `DTNOTE${crypto.randomUUID().replaceAll('-', '')}T`
  const entries = new Map(spans.map((span, index) => [`${nonce}${index}END`, span]))
  let protectedMarkdown = markdown
  for (const [token, span] of [...entries].reverse()) {
    let replacement = token
    if (span.display || span.diagram) {
      // 伪装为原生代码块以维持引用、嵌套列表和相邻段落的边界，随后仅替换该块。
      const prefix = markdown.slice(markdown.lastIndexOf('\n', span.start - 1) + 1, span.start)
        .replace(/(?:[-+*]|\d+[.)]) /g, marker => ' '.repeat(marker.length))
      replacement = `~~~${nonce}\n${prefix}${token}\n${prefix}~~~`
    }
    protectedMarkdown = protectedMarkdown.slice(0, span.start) + replacement +
      protectedMarkdown.slice(span.end)
  }
  const tokenRegex = new RegExp(`${nonce}\\d+END`, 'g')
  const restoreInline = (items: Inline[]): Inline[] => items.flatMap(item => {
    if (item.type !== 'text' || !item.text) return [item]
    const result: Inline[] = []
    let cursor = 0
    for (const match of item.text.matchAll(tokenRegex)) {
      const span = entries.get(match[0])!
      if (match.index! > cursor) result.push({ ...item, text: item.text.slice(cursor, match.index) })
      result.push({ type: 'inlineMath', props: { formula: span.formula } })
      cursor = match.index! + match[0].length
    }
    if (cursor < item.text.length) result.push({ ...item, text: item.text.slice(cursor) })
    return result
  })
  const restore = (block: NoteBlock): NoteBlock => {
    if (block.type === 'codeBlock' && block.props.language === nonce) {
      const token = (block.content as Inline[]).map(item => item.text || '').join('').trim()
      const span = entries.get(token)
      if (span) return {
        id: block.id,
        type: span.diagram ? 'learning' : 'math',
        props: span.diagram ? {
          kind: span.diagram === 'mermaid' ? 'mermaid' : 'legacy_diagram',
          markdown: markdown.slice(span.start, span.end),
          prompt: '', data: '{}', sourceUrl: '',
        } : { formula: span.formula },
        children: block.children?.map(restore) || [],
      }
    }
    const mapped = mapBlockContent(block, restoreInline)
    return { ...mapped, children: block.children?.map(restore) }
  }
  return parse(protectedMarkdown).map(restore)
}

/** 旧块树不重新解析整篇正文；只补齐表格、链接与嵌套块中仍保留定界符的公式。 */
export function normalizeNoteMath(blocks: NoteBlock[]): NoteBlock[] {
  const convert = (items: Inline[]): Inline[] => {
    const result: Inline[] = []
    for (let i = 0; i < items.length;) {
      if (items[i]?.type !== 'text' || items[i].styles?.code) {
        result.push(items[i++])
        continue
      }
      const run: { item: Inline; start: number; end: number }[] = []
      let text = ''
      while (i < items.length && items[i]?.type === 'text' && !items[i].styles?.code) {
        const item = items[i++]
        run.push({ item, start: text.length, end: text.length + (item.text?.length || 0) })
        text += item.text || ''
      }
      const spans = specialSpans(text).filter(span => span.formula !== undefined && !span.display)
      if (!spans.length) {
        result.push(...run.map(part => part.item))
        continue
      }
      let cursor = 0
      const emitText = (start: number, end: number) => {
        for (const part of run) {
          const from = Math.max(start, part.start)
          const to = Math.min(end, part.end)
          if (from < to) result.push({ ...part.item, text: text.slice(from, to) })
        }
      }
      for (const span of spans) {
        const parts = run.filter(part => part.start < span.end && part.end > span.start)
        const styleChanged = parts.some(part => Boolean(part.item.styles?.italic) !==
          Boolean(parts[0].item.styles?.italic))
        let formula = span.formula!
        if (styleChanged) {
          // 旧解析器会把 \sigma_{x_i} 中的 _{x_ 误读成斜体。
          // 仅恢复跨越花括号的这类明确结构；有歧义的强调不猜测、不改原文。
          const italic = parts.filter(part => part.item.styles?.italic)
          if (parts[0].item.styles?.italic ||
            !italic.every(part => part.item.text?.startsWith('{') && !part.item.text.includes('}'))) {
            continue
          }
          let raw = text.slice(span.start, span.end)
          for (const part of [...italic].reverse()) {
            const start = Math.max(span.start, part.start) - span.start
            const end = Math.min(span.end, part.end) - span.start
            raw = raw.slice(0, end) + '_' + raw.slice(end)
            raw = raw.slice(0, start) + '_' + raw.slice(start)
          }
          formula = specialSpans(raw)[0]?.formula ?? formula
        }
        emitText(cursor, span.start)
        result.push({ type: 'inlineMath', props: { formula } })
        cursor = span.end
      }
      emitText(cursor, text.length)
    }
    return result
  }
  const walk = (block: NoteBlock): NoteBlock => ({
    ...mapBlockContent(block, convert),
    children: block.children?.map(walk),
  })
  return blocks.map(walk)
}

/** 有富文本来源时，只让明确的 Markdown 源码优先；原生块和文件粘贴仍由编辑器处理。 */
export function isNoteMarkdown(text: string): boolean {
  const tree = fromMarkdown(text)
  const formatted = (node: { type: string; children?: readonly { type: string }[] }): boolean =>
    !['root', 'paragraph', 'text'].includes(node.type) ||
    Boolean(node.children?.some(formatted))
  return formatted(tree) || specialSpans(text).length > 0 ||
    /^\s*\|.+\|[ \t]*$/m.test(text)
}

export function noteClipboardMarkdown(
  clipboard: Pick<DataTransfer, 'types' | 'getData'> | null,
  inCodeBlock = false
): string | undefined {
  if (!clipboard || inCodeBlock ||
    ['blocknote/html', 'vscode-editor-data', 'Files'].some(type => clipboard.types.includes(type)))
    return undefined
  const markdown = clipboard.getData('text/markdown')
  if (markdown) return markdown
  const text = clipboard.getData('text/plain')
  return text && (!clipboard.types.includes('text/html') || isNoteMarkdown(text)) ? text : undefined
}
