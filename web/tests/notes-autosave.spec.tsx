import { useEffect } from 'react'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { beforeEach, expect, it, vi } from 'vitest'
import NoteWorkspace from '@/features/notes/components/NoteWorkspace'
import {
  getNote,
  listNotes,
  saveNote,
  getSuggestions,
  noteRequest,
  reviewSuggestion,
} from '@/lib/notes-api'
import type { NotePage, NoteSuggestion } from '@/lib/notes-api'
import { downloadBlob } from '@/lib/download'
import { exportCoWriterDocx } from '@/lib/co-writer-api'
import { notify } from '@/lib/notifications'
vi.mock('@/lib/download', async () => ({
  ...(await vi.importActual<typeof import('@/lib/download')>('@/lib/download')),
  downloadBlob: vi.fn(),
}))
vi.mock('@/lib/co-writer-api', () => ({ exportCoWriterDocx: vi.fn() }))
vi.mock('@/lib/notifications', () => ({ notify: vi.fn() }))
vi.mock('next/navigation', () => ({ useRouter: () => ({ push: vi.fn() }) }))
vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (key: string) => key }) }))
vi.mock('@/hooks/useAuthStatus', () => ({
  useAuthStatus: () => ({ statusAvailable: true, loading: false, enabled: false }),
}))
vi.mock('@/lib/notes-api', () => ({
  getNote: vi.fn(),
  listNotes: vi.fn(),
  saveNote: vi.fn(),
  getSuggestions: vi.fn(),
  noteRequest: vi.fn(),
  reviewSuggestion: vi.fn(),
}))
// The page's conversations run in the chat runtime; autosave does not.
vi.mock('@/features/notes/components/useNoteThreads', () => ({
  useNoteThreads: () => ({
    threads: [],
    open: null,
    bound: false,
    hasMessages: false,
    prefill: null,
    send: vi.fn(),
    openThread: vi.fn(),
    startThread: vi.fn(),
    generateBlock: vi.fn(),
    regenerate: vi.fn(),
    removeThread: vi.fn(),
    close: vi.fn(),
  }),
}))
vi.mock('@/features/notes/components/NoteEditor', () => ({
  default: function MockEditor({
    onReady,
    onChange,
    page,
    suggestions,
    onReview,
    reviewErrors,
  }: {
    onReady: (value: unknown) => void
    onChange: (value: NotePage['blocks']) => void
    page: NotePage
    suggestions: NoteSuggestion[]
    onReview: (suggestion: NoteSuggestion, accept: boolean) => void
    reviewErrors: Record<string, string>
  }) {
    useEffect(() => {
      onReady({ setEditable: vi.fn(), replace: vi.fn() })
    }, [])
    return (
      <div>
        Editor{' '}
        <button
          onClick={() =>
            onChange([{ id: 'edited', type: 'paragraph', props: {}, content: 'New content' }])
          }
        >
          Edit block
        </button>
        <output data-testid="editor-snapshot">{JSON.stringify(page.blocks)}</output>
        {suggestions.map(s => (
          <section key={s.id}>
            <button onClick={() => onReview(s, true)}>Accept {s.id}</button>
            <button onClick={() => onReview(s, false)}>Dismiss {s.id}</button>
            {reviewErrors[s.id] && <p role="alert">{reviewErrors[s.id]}</p>}
          </section>
        ))}
      </div>
    )
  },
}))
const page: NotePage = {
  id: 'abcdef123456',
  title: 'Initial',
  content: 'Body',
  blocks: [{ id: 'a', type: 'paragraph', props: {}, content: 'Body' }],
  parent_id: null,
  icon: '',
  cover: '',
  pinned: false,
  revision: 1,
  created_at: 1,
  updated_at: 1,
}
beforeEach(() => {
  localStorage.clear()
  vi.mocked(saveNote).mockReset().mockResolvedValue({ ...page, revision: 2 })
  vi.mocked(getNote).mockResolvedValue({ ...page })
  vi.mocked(listNotes).mockResolvedValue({ documents: [{ ...page, preview: 'Body' }] })
  vi.mocked(getSuggestions).mockResolvedValue({ suggestions: [] })
  vi.mocked(noteRequest).mockResolvedValue({ pages: [] })
  vi.mocked(downloadBlob).mockResolvedValue({ status: 'cancelled' })
})

const proposal: NoteSuggestion = {
  id: 's1',
  operation: 'replace',
  block_id: 'a',
  markdown: '',
  explanation: '',
  original: page.blocks![0],
  blocks: [{ ...page.blocks![0], content: 'Accepted' }],
  status: 'pending',
}
it('flushes a newly typed edit before approval and retains the returned content on remount', async () => {
  let finish!: (value: NotePage) => void
  vi.mocked(getSuggestions).mockResolvedValue({ suggestions: [proposal] })
  vi.mocked(saveNote).mockImplementationOnce(
    () =>
      new Promise(resolve => {
        finish = resolve
      })
  )
  const accepted = {
    ...page,
    blocks: [
      ...proposal.blocks!,
      { id: 'edited', type: 'paragraph', props: {}, content: 'New content' },
    ],
    revision: 3,
  }
  vi.mocked(reviewSuggestion).mockResolvedValue(accepted)
  const ui = render(<NoteWorkspace docId={page.id} />)
  fireEvent.click(await screen.findByRole('button', { name: 'Edit block' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Accept s1' }))
  await waitFor(() => expect(saveNote).toHaveBeenCalledTimes(1))
  expect(reviewSuggestion).not.toHaveBeenCalled()
  finish({ ...page, revision: 2 })
  await waitFor(() =>
    expect(reviewSuggestion).toHaveBeenCalledWith(page.id, 's1', true, proposal.blocks)
  )
  expect(screen.getByTestId('editor-snapshot')).toHaveTextContent('Accepted')
  expect(screen.getByTestId('editor-snapshot')).toHaveTextContent('New content')
  ui.unmount()
  vi.mocked(getNote).mockResolvedValue(accepted)
  vi.mocked(getSuggestions).mockResolvedValue({ suggestions: [] })
  render(<NoteWorkspace docId={page.id} />)
  expect(await screen.findByTestId('editor-snapshot')).toHaveTextContent('Accepted')
  expect(screen.getByTestId('editor-snapshot')).toHaveTextContent('New content')
})
it('keeps conflicting edits intact and lets the user dismiss the suggestion locally', async () => {
  vi.mocked(getSuggestions).mockResolvedValue({ suggestions: [proposal] })
  vi.mocked(reviewSuggestion)
    .mockRejectedValueOnce(
      new Error('The suggested block changed. Ask Dito to revise the suggestion.')
    )
    .mockResolvedValueOnce(page)
  render(<NoteWorkspace docId={page.id} />)
  fireEvent.click(await screen.findByRole('button', { name: 'Accept s1' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Your edits are safe')
  expect(screen.getByTestId('editor-snapshot')).toHaveTextContent('Body')
  vi.mocked(getSuggestions).mockResolvedValue({ suggestions: [] })
  fireEvent.click(screen.getByRole('button', { name: 'Dismiss s1' }))
  await waitFor(() =>
    expect(screen.queryByRole('button', { name: 'Accept s1' })).not.toBeInTheDocument()
  )
  expect(reviewSuggestion).toHaveBeenLastCalledWith(page.id, 's1', false, undefined)
  expect(screen.getByTestId('editor-snapshot')).toHaveTextContent('Body')
})
it('passes current blocks back to the editor so remounts cannot restore stale content', async () => {
  vi.mocked(saveNote).mockResolvedValue({ ...page, revision: 2 })
  render(<NoteWorkspace docId={page.id} />)
  fireEvent.click(await screen.findByRole('button', { name: 'Edit block' }))
  expect(screen.getByTestId('editor-snapshot')).toHaveTextContent('New content')
  await waitFor(() => expect(saveNote).toHaveBeenCalledTimes(1), { timeout: 3000 })
  expect(vi.mocked(saveNote).mock.calls[0][1].blocks?.[0].id).toBe('edited')
  expect(screen.getByTestId('editor-snapshot')).toHaveTextContent('New content')
})
it('serializes edits made during an in-flight save against the returned revision', async () => {
  let finish!: (value: NotePage) => void
  vi.mocked(saveNote)
    .mockImplementationOnce(
      () =>
        new Promise(resolve => {
          finish = resolve
        })
    )
    .mockResolvedValueOnce({ ...page, title: 'Second', revision: 3 })
  render(<NoteWorkspace docId={page.id} />)
  const title = await screen.findByRole('textbox', { name: 'Page title' })
  fireEvent.change(title, { target: { value: 'First' } })
  await waitFor(() => expect(saveNote).toHaveBeenCalledTimes(1), { timeout: 3000 })
  fireEvent.change(title, { target: { value: 'Second' } })
  finish({ ...page, title: 'First', revision: 2 })
  await waitFor(() => expect(saveNote).toHaveBeenCalledTimes(2))
  expect(vi.mocked(saveNote).mock.calls[1][1]).toMatchObject({
    title: 'Second',
    expected_revision: 2,
  })
  await waitFor(() => expect(screen.getByText('Saved')).toBeInTheDocument())
  expect(title).toHaveValue('Second')
})
it('keeps a recovery draft on conflict instead of overwriting a newer page', async () => {
  vi.mocked(saveNote).mockRejectedValue(new Error('This page changed elsewhere'))
  render(<NoteWorkspace docId={page.id} />)
  fireEvent.change(await screen.findByRole('textbox', { name: 'Page title' }), {
    target: { value: 'Unsaved' },
  })
  await waitFor(
    () => expect(screen.getByRole('alert')).toHaveTextContent('This page changed elsewhere'),
    { timeout: 3000 }
  )
  expect(localStorage.getItem(`deeptutor.notes.draft:local:${page.id}`)).toContain('Unsaved')
})

async function exportFromMenu(format: 'Markdown' | 'Word') {
  await screen.findByRole('textbox', { name: 'Page title' })
  fireEvent.click(await screen.findByRole('button', { name: 'More page actions' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: `Export ${format}` }))
}

it('导出前等待未保存的修改落库，再导出最新正文并确认保存路径', async () => {
  let finish!: (value: NotePage) => void
  vi.mocked(saveNote)
    // 标题的自动保存可能先发出；其间编辑正文时，后续保存也要返回最新正文。
    .mockResolvedValue({ ...page, content: '最新正文：完整尾部', revision: 3 })
    .mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
  vi.mocked(downloadBlob).mockResolvedValue({
    status: 'saved', path: 'D:\\外部资料\\复习笔记.md',
  })
  render(<NoteWorkspace docId={page.id} />)
  fireEvent.change(await screen.findByRole('textbox', { name: 'Page title' }), {
    target: { value: '复习/笔记' },
  })
  fireEvent.click(screen.getByRole('button', { name: 'Edit block' }))
  await exportFromMenu('Markdown')
  await waitFor(() => expect(saveNote).toHaveBeenCalledOnce())
  expect(downloadBlob).not.toHaveBeenCalled()
  await act(async () => finish({ ...page, content: '最新正文：完整尾部', revision: 2 }))
  await waitFor(() => expect(downloadBlob).toHaveBeenCalledOnce())
  const [blob, filename] = vi.mocked(downloadBlob).mock.calls[0]
  expect(filename).toBe('复习笔记.md')
  expect(await new Promise(resolve => {
    const reader = new FileReader()
    reader.onload = () => resolve(reader.result)
    reader.readAsText(blob)
  })).toBe('最新正文：完整尾部')
  expect(notify).toHaveBeenCalledWith('Saved to D:\\外部资料\\复习笔记.md', {
    tone: 'success',
  })
  expect(vi.mocked(saveNote).mock.lastCall?.[1].blocks?.[0]).toMatchObject({ id: 'edited' })
})

it('Word 导出传递二进制完整内容，取消保存没有成功提示', async () => {
  const blob = new Blob(['word-binary'], {
    type: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
  })
  vi.mocked(exportCoWriterDocx).mockResolvedValue(blob)
  render(<NoteWorkspace docId={page.id} />)
  await exportFromMenu('Word')
  await waitFor(() => expect(downloadBlob).toHaveBeenCalledWith(blob, 'Initial.docx'))
  expect(exportCoWriterDocx).toHaveBeenCalledWith({ title: page.title, content: page.content })
  expect(notify).not.toHaveBeenCalled()
})

it('外部保存失败会显示错误，重试导出仍可成功', async () => {
  vi.mocked(downloadBlob)
    .mockRejectedValueOnce(new Error('目标目录只读'))
    .mockResolvedValueOnce({ status: 'saved', path: 'D:\\笔记.md' })
  render(<NoteWorkspace docId={page.id} />)
  await exportFromMenu('Markdown')
  expect(await screen.findByRole('alert')).toHaveTextContent('目标目录只读')
  expect(notify).not.toHaveBeenCalled()
  await exportFromMenu('Markdown')
  await waitFor(() => expect(notify).toHaveBeenCalledWith('Saved to D:\\笔记.md', {
    tone: 'success',
  }))
  expect(screen.queryByRole('alert')).toBeNull()
})
