import { afterEach, describe, expect, it } from 'vitest'
import {
  BlockNoteEditor,
  BlockNoteSchema,
  createBlockSpec,
  createInlineContentSpec,
  defaultBlockSpecs,
  defaultInlineContentSpecs,
} from '@blocknote/core'
import {
  normalizeNoteMath,
  noteClipboardMarkdown,
  parseNoteMarkdown,
} from '@/features/notes/model/markdown'
import type { NoteBlock } from '@/lib/notes-api'

const math = createBlockSpec(
  { type: 'math', content: 'none', propSchema: { formula: { default: '' } } },
  { render: () => ({ dom: document.createElement('div') }) }
)
const inlineMath = createInlineContentSpec(
  { type: 'inlineMath', content: 'none', propSchema: { formula: { default: '' } } },
  { render: () => ({ dom: document.createElement('span') }) }
)
const learning = createBlockSpec(
  {
    type: 'learning',
    content: 'none',
    propSchema: {
      kind: { default: '' }, markdown: { default: '' }, prompt: { default: '' },
      data: { default: '{}' }, sourceUrl: { default: '' },
    },
  },
  { render: () => ({ dom: document.createElement('div') }) }
)
const schema = BlockNoteSchema.create({
  blockSpecs: { ...defaultBlockSpecs, math: math(), learning: learning() },
  inlineContentSpecs: { ...defaultInlineContentSpecs, inlineMath },
})
const editors: (typeof schema.BlockNoteEditor)[] = []
afterEach(() => editors.splice(0).forEach(editor => editor._tiptapEditor.destroy()))
function editor() {
  const instance = BlockNoteEditor.create({ schema })
  editors.push(instance)
  return instance
}
function parse(markdown: string) {
  const instance = editor()
  return parseNoteMarkdown(markdown, text => instance.tryParseMarkdownToBlocks(text) as NoteBlock[])
}
function formulas(blocks: NoteBlock[]) {
  return [...JSON.stringify(blocks).matchAll(/"formula":"((?:\\.|[^"\\])*)"/g)]
    .map(match => JSON.parse(`"${match[1]}"`) as string)
}

describe('笔记 Markdown 的真实块解析', () => {
  it('在 Markdown 解析前保护公式的下划标、星号、反斜杠与竖线', () => {
    const source = String.raw`行内 $\sigma_{x_i}=s\sqrt{d_{ii}}$ 和 $a*b*c$。

| 量 | 定义 |
| --- | --- |
| $\sigma_{x_i}$ | $\left|x_1\right|+\{x\}$ |`
    expect(formulas(parse(source))).toEqual([
      String.raw`\sigma_{x_i}=s\sqrt{d_{ii}}`, 'a*b*c',
      String.raw`\sigma_{x_i}`, String.raw`\left|x_1\right|+\{x\}`,
    ])
  })

  it('解析反斜杠公式、贴边的多行公式，并保留表格和嵌套列表', () => {
    const blocks = parse(String.raw`# 公式

行内 \(x_i=\frac{a}{b}\)。

\[
A=\begin{bmatrix}a&b\\c&d\end{bmatrix}
\]

$$\sum_{i=1}^n
x_i$$

- 父级 $x_1$
  - 子级 $y_2$

| 名称 | 值 |
| --- | --- |
| **方差** | $s_i^2$ |`)
    expect(blocks.filter(block => block.type === 'math')).toHaveLength(2)
    expect(formulas(blocks)).toEqual([
      String.raw`x_i=\frac{a}{b}`,
      String.raw`A=\begin{bmatrix}a&b\\c&d\end{bmatrix}`,
      '\\sum_{i=1}^n\nx_i', 'x_1', 'y_2', 's_i^2',
    ])
    expect(blocks.find(block => block.type === 'bulletListItem')?.children?.[0].type)
      .toBe('bulletListItem')
    expect(blocks.find(block => block.type === 'table')).toBeDefined()
  })

  it('公式中的美元符号不吞掉货币、代码、链接或未闭合输入', () => {
    const source = String.raw`门票 $5 和 $10，转义 \$x\$，行内代码 ` + '`$a_i$`' + String.raw`。

[公式 $x_i$](https://example.org/a_(b)) 和 [原文](https://example.org/$y$/)。

` + '````text\n$$\n\\(a_b\\)\n```\n````' + '\n\n$$\n未闭合'
    const blocks = parse(source)
    expect(formulas(blocks)).toEqual(['x_i'])
    expect(JSON.stringify(blocks)).toContain('门票 $5 和 $10')
    expect(JSON.stringify(blocks)).toContain('\\\\$x\\\\$')
    expect(JSON.stringify(blocks)).toContain('https://example.org/$y$/')
    expect(blocks.find(block => block.type === 'codeBlock')?.content)
      .toEqual([{ type: 'text', text: '$$\n\\(a_b\\)\n```', styles: {} }])
    expect(blocks.at(-1)?.type).toBe('paragraph')
  })

  it('保护图表围栏，不把代码示例里的图表与公式当成真实块', () => {
    const blocks = parse('```mermaid\ngraph TD\nA-->B\n```\n\n````md\n```mermaid\n$$x$$\n```\n````')
    expect(blocks.filter(block => block.type === 'learning')).toHaveLength(1)
    expect(blocks.filter(block => block.type === 'codeBlock')).toHaveLength(1)
    expect(formulas(blocks)).toEqual([])
  })

  it('公式紧邻正文时不合并段落，嵌套列表中的块公式仍保留父级', () => {
    const blocks = parse('前文\n$$\nx_i\n$$\n后文\n\n- 父级\n\n  $$\n  y_j\n  $$\n\n- 下一项')
    expect(blocks.slice(0, 3).map(block => block.type)).toEqual(['paragraph', 'math', 'paragraph'])
    expect(formulas(blocks)).toEqual(['x_i', 'y_j'])
    expect(blocks[3].type).toBe('bulletListItem')
    expect(blocks[3].children?.[0].type).toBe('math')
    expect(blocks[4].type).toBe('bulletListItem')
  })

  it('常用 Markdown 的标题、强调、引用、列表、任务、表格与代码继续可编辑', () => {
    const blocks = parse('# 标题\n\n**粗体** *斜体* ~~删除~~ [链接](https://example.org)\n\n' +
      '> 引用\n\n1. 第一项\n2. 第二项\n\n- [x] 已完成\n- [ ] 待完成\n\n---\n\n' +
      '| A | B |\n| --- | --- |\n| 甲 | 乙 |\n\n```rust\nfn main() {}\n```')
    for (const type of [
      'heading', 'paragraph', 'quote', 'numberedListItem', 'checkListItem', 'divider', 'table', 'codeBlock',
    ]) expect(blocks.some(block => block.type === type)).toBe(true)
    const text = blocks.find(block => block.type === 'paragraph')?.content
    expect(text).toEqual(expect.arrayContaining([
      expect.objectContaining({ text: '粗体', styles: { bold: true } }),
      expect.objectContaining({ text: '斜体', styles: { italic: true } }),
      expect.objectContaining({ text: '删除', styles: { strike: true } }),
      expect.objectContaining({ type: 'link', href: 'https://example.org' }),
    ]))
  })

  it('真实块序列化后可以重新打开，公式与表格不丢失', () => {
    const blocks = parse('| 量 | 值 |\n| --- | --- |\n| $x_i$ | $a_{jk}$ |\n\n$$\nE=mc^2\n$$')
    const instance = editor()
    instance.replaceBlocks(instance.document, blocks as typeof instance.document)
    const restored = instance.tryParseHTMLToBlocks(instance.blocksToFullHTML())
    expect(formulas(restored as NoteBlock[])).toEqual(['x_i', 'a_{jk}', 'E=mc^2'])
  })

  it('局部升级旧表格与链接公式，保留块编号、单元格属性、加粗和子块', () => {
    const blocks: NoteBlock[] = [{
      id: '原表格', type: 'table', props: { textColor: 'blue' }, content: {
        type: 'tableContent', columnWidths: [180], headerRows: 1,
        rows: [{ cells: [{ type: 'tableCell', props: { textAlignment: 'right' }, content: [
          { type: 'text', text: '精度 ', styles: { bold: true } },
          { type: 'text', text: '$\\sigma', styles: {} },
          { type: 'text', text: '{x', styles: { italic: true } },
          { type: 'text', text: 'i}=s\\sqrt{d_{ii}}$', styles: {} },
        ] }] }],
      }, children: [{
        id: '原子块', type: 'paragraph', props: {}, content: [{
          type: 'link', href: 'https://example.org/$y$/', content: [
            { type: 'text', text: '$x_i$', styles: {} },
          ],
        }],
      }],
    }]
    const snapshot = JSON.stringify(blocks)
    const migrated = normalizeNoteMath(blocks)
    expect(formulas(migrated)).toEqual([String.raw`\sigma_{x_i}=s\sqrt{d_{ii}}`, 'x_i'])
    expect(migrated[0].id).toBe('原表格')
    expect(migrated[0].children?.[0].id).toBe('原子块')
    expect(migrated[0].content).toMatchObject({
      columnWidths: [180], headerRows: 1,
      rows: [{ cells: [{ props: { textAlignment: 'right' }, content: [
        { type: 'text', text: '精度 ', styles: { bold: true } },
        { type: 'inlineMath' },
      ] }] }],
    })
    expect(JSON.stringify(migrated)).toContain('https://example.org/$y$/')
    expect(JSON.stringify(blocks)).toBe(snapshot)
    expect(normalizeNoteMath(migrated)).toEqual(migrated)
  })

  it('不猜测旧笔记中有歧义的强调，不改代码、货币、空块与空块树', () => {
    const blocks: NoteBlock[] = [{
      id: 'a', type: 'paragraph', props: {}, content: [
        { type: 'text', text: '$a', styles: {} },
        { type: 'text', text: 'b', styles: { italic: true } },
        { type: 'text', text: 'c$；门票 $5 和 $10', styles: {} },
        { type: 'text', text: '$x_i$', styles: { code: true } },
      ],
    }, { id: 'empty', type: 'paragraph', props: {}, content: [] }]
    expect(normalizeNoteMath(blocks)).toEqual(blocks)
    expect(normalizeNoteMath([])).toEqual([])
  })

  it('粘贴数学源码走专用解析，但保留原生块、文件、富文本和代码块的默认行为', () => {
    const clipboard = (values: Record<string, string>) => ({
      types: Object.keys(values), getData: (type: string) => values[type] || '',
    })
    expect(noteClipboardMarkdown(clipboard({ 'text/plain': '$x_i$' }))).toBe('$x_i$')
    expect(noteClipboardMarkdown(clipboard({ 'text/html': '<b>公式</b>', 'text/plain': '$x_i$' })))
      .toBe('$x_i$')
    expect(noteClipboardMarkdown(clipboard({ 'text/html': '<b>正文</b>', 'text/plain': '正文' })))
      .toBeUndefined()
    for (const type of ['blocknote/html', 'vscode-editor-data', 'Files']) {
      expect(noteClipboardMarkdown(clipboard({ [type]: '原生数据', 'text/plain': '$x_i$' })))
        .toBeUndefined()
    }
    expect(noteClipboardMarkdown(clipboard({ 'text/markdown': '$x_i$' }), true)).toBeUndefined()
  })
})
