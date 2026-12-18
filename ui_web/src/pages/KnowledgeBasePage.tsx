import { useEffect, useState } from 'react'
import {
  App as AntdApp,
  Button,
  Card,
  Divider,
  Empty,
  Flex,
  Form,
  Input,
  InputNumber,
  Modal,
  Space,
  Switch,
  Table,
  Tag,
  Typography,
  Upload,
} from 'antd'
import type { TableColumnsType } from 'antd'
import {
  DeleteOutlined,
  EditOutlined,
  EyeOutlined,
  FolderOpenOutlined,
  IdcardOutlined,
  SaveOutlined,
  SearchOutlined,
  SyncOutlined,
  UploadOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { errorText, get, post, postForm, put } from '../api'
import type { ActionResult, KbDoc, KbPayload } from '../types'

const TextArea = Input.TextArea
const INIT_TEST_OUT =
  '提示：双击上方文档可快速切换「启用/停用」；也可在【AI 仿真测试沙盒】直接测试结合知识库后的真实回复效果。'

export default function KnowledgeBasePage() {
  const { message, notification, modal } = AntdApp.useApp()
  const [data, setData] = useState<KbPayload | null>(null)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [uploading, setUploading] = useState(false)
  const [noteOpen, setNoteOpen] = useState(false)
  const [noteForm] = Form.useForm()
  const [previewDoc, setPreviewDoc] = useState<KbDoc | null>(null)
  const [query, setQuery] = useState('')
  const [searching, setSearching] = useState(false)
  const [testOut, setTestOut] = useState(INIT_TEST_OUT)
  const [enabled, setEnabled] = useState(true)
  const [topK, setTopK] = useState(3)
  const [maxChars, setMaxChars] = useState(1800)
  const [savingParams, setSavingParams] = useState(false)
  const [togglingEnabled, setTogglingEnabled] = useState(false)

  function applyPayload(payload: KbPayload) {
    setData(payload)
    setEnabled(payload.config.enabled)
    setTopK(payload.config.top_k)
    setMaxChars(payload.config.max_context_chars)
  }

  async function refresh(preserveId?: string | null) {
    try {
      const payload = await get<KbPayload>('/api/kb')
      applyPayload(payload)
      if (preserveId !== undefined) {
        const exists = payload.docs.some((d) => d.id === preserveId)
        setSelectedId(exists ? preserveId : null)
      }
    } catch (e) {
      notification.error({ message: '加载失败', description: errorText(e), placement: 'topRight' })
    }
  }

  useEffect(() => {
    refresh()
  }, [])

  const selectedDoc = data?.docs.find((d) => d.id === selectedId) || null

  async function toggleEnabled(checked: boolean) {
    setTogglingEnabled(true)
    setEnabled(checked)
    try {
      const payload = await put<KbPayload>('/api/kb/config', { enabled: checked })
      applyPayload(payload)
    } catch (e) {
      setEnabled(!checked)
      notification.error({ message: '操作失败', description: errorText(e), placement: 'topRight' })
    } finally {
      setTogglingEnabled(false)
    }
  }

  async function saveParams() {
    if (savingParams) return
    setSavingParams(true)
    try {
      const payload = await put<KbPayload>('/api/kb/config', {
        enabled,
        top_k: topK ?? 3,
        max_context_chars: maxChars ?? 1800,
      })
      applyPayload(payload)
      message.success('保存成功：知识库检索参数已保存并热生效。')
    } catch (e) {
      notification.error({ message: '保存失败', description: errorText(e), placement: 'topRight' })
    } finally {
      setSavingParams(false)
    }
  }

  async function handleUpload(files: File[]) {
    if (!files.length) return
    setUploading(true)
    try {
      const form = new FormData()
      files.forEach((f) => form.append('files', f, f.name))
      const res = await postForm<ActionResult>('/api/kb/upload', form)
      if (res.level === 'success') {
        message.success(`${res.title}：${res.content}`)
      } else {
        notification.error({
          message: res.title || '导入失败',
          description: <div style={{ whiteSpace: 'pre-wrap' }}>{res.content}</div>,
          placement: 'topRight',
          duration: 0,
        })
      }
      await refresh()
    } catch (e) {
      notification.error({ message: '导入失败', description: errorText(e), placement: 'topRight' })
    } finally {
      setUploading(false)
    }
  }

  function openNewNote() {
    noteForm.setFieldsValue({ title: '个人常用资料与问答', body: '' })
    setNoteOpen(true)
  }

  async function submitNote() {
    let values: any
    try {
      values = await noteForm.validateFields()
    } catch {
      return
    }
    const body = String(values.body || '')
    if (!body.trim()) {
      message.warning('内容为空：请输入笔记内容后再保存入库。')
      return
    }
    try {
      const r = await post<{ message: string }>('/api/kb/note', {
        title: String(values.title || '').trim(),
        body: body.trim(),
      })
      message.success(`保存成功：${r.message}`)
      setNoteOpen(false)
      await refresh()
    } catch (e) {
      notification.error({ message: '保存失败', description: errorText(e), placement: 'topRight' })
    }
  }

  async function toggleDoc(doc?: KbDoc) {
    const target = doc || selectedDoc
    if (!target) {
      message.info('请先在列表中选中一份文档。')
      return
    }
    if (target.managed_kind) {
      notification.warning({
        message: '受管档案',
        description: '我的档案 / 联系人档案由「聊天 Prompt」自动维护，请到该页编辑或删除。',
        placement: 'topRight',
      })
      return
    }
    try {
      await post('/api/kb/toggle', { id: target.id })
      await refresh(target.id)
    } catch (e) {
      notification.error({ message: '操作失败', description: errorText(e), placement: 'topRight' })
    }
  }

  async function previewSelected() {
    if (!selectedDoc) {
      message.info('请先选中要预览的文档。')
      return
    }
    try {
      const doc = await get<KbDoc>(`/api/kb/doc/${encodeURIComponent(selectedDoc.id)}`)
      setPreviewDoc({ ...selectedDoc, ...doc })
    } catch (e) {
      notification.error({ message: '预览失败', description: errorText(e), placement: 'topRight' })
    }
  }

  function deleteSelected() {
    if (!selectedDoc) {
      message.info('请先选中要删除的文档。')
      return
    }
    if (selectedDoc.managed_kind) {
      notification.warning({
        message: '受管档案',
        description: '我的档案 / 联系人档案由「聊天 Prompt」自动维护，请到该页编辑或删除。',
        placement: 'topRight',
      })
      return
    }
    const docName = selectedDoc.name
    modal.confirm({
      title: '确认删除',
      content: `确定要从知识库中删除【${docName}】吗？（不会影响您电脑原位置的源文件）`,
      okText: '确定',
      cancelText: '取消',
      onOk: async () => {
        try {
          await post('/api/kb/delete', { id: selectedDoc.id })
          message.info(`已删除：知识库文档【${docName}】已移除。`)
          setSelectedId(null)
          await refresh(null)
        } catch (e) {
          notification.error({ message: '删除失败', description: errorText(e), placement: 'topRight' })
        }
      },
    })
  }

  async function openFolder() {
    try {
      await post('/api/kb/open-folder')
    } catch (e) {
      notification.error({ message: '打开失败', description: errorText(e), placement: 'topRight' })
    }
  }

  async function runSearch() {
    if (!query.trim()) {
      message.warning('请输入测试问题！')
      return
    }
    if (searching) return
    setSearching(true)
    try {
      const res = await post<{ text: string }>('/api/kb/search', {
        query: query.trim(),
        enabled,
        top_k: topK,
        max_context_chars: maxChars,
      })
      setTestOut(res.text)
      await refresh()
    } catch (e) {
      notification.error({ message: '检索失败', description: errorText(e), placement: 'topRight' })
    } finally {
      setSearching(false)
    }
  }

  const columns: TableColumnsType<KbDoc> = [
    {
      title: '状态',
      dataIndex: 'enabled',
      width: 110,
      align: 'center',
      render: (_, doc) =>
        doc.managed_kind ? (
          <Tag icon={<IdcardOutlined />}>档案</Tag>
        ) : doc.enabled ? (
          <Tag color="success">启用</Tag>
        ) : (
          <Tag>停用</Tag>
        ),
    },
    { title: '文档名称', dataIndex: 'name' },
    {
      title: '归属好友',
      dataIndex: 'friend',
      width: 110,
      align: 'center',
      render: (v: string) => v || '通用',
    },
    { title: '格式', dataIndex: 'ext', width: 80, align: 'center' },
    { title: '字数', dataIndex: 'char_count', width: 90, align: 'right' },
    { title: '切片数', dataIndex: 'chunk_count', width: 90, align: 'right' },
    { title: '导入时间', dataIndex: 'added_at', width: 170, align: 'center' },
  ]

  const fmtTxt = data?.pdf_supported
    ? '支持格式: .txt / .md / .docx / .csv / .pdf'
    : '支持格式: .txt / .md / .docx / .csv（安装 pypdf 后支持 .pdf）'

  const previewText = previewDoc
    ? (previewDoc.chunks || []).length
      ? (previewDoc.chunks || [])
          .map((ch, i) => {
            const idx = (ch.idx ?? i) + 1
            return `--- [切片 #${idx} | ${ch.char_count ?? 0} 字] ---\n${ch.text || ''}`
          })
          .join('\n\n')
      : '（无切片内容）'
    : ''

  return (
    <Flex vertical gap={10} className="page">
      <PageHeader
        title="个人知识库 (Lightweight RAG)"
        description={`≤3000字自动全量挂载，大文档本地 BM25 智能召回，上传后自动热生效  |  ${fmtTxt}`}
      />

      <Card size="small" styles={{ body: { padding: 12 } }}>
        <Flex vertical gap={10}>
          <Flex align="center" gap={12} wrap>
            <Switch checked={enabled} loading={togglingEnabled} onChange={toggleEnabled} />
            <Typography.Text>
              {enabled ? '启用个人知识库辅助回复' : '个人知识库已停用'}
            </Typography.Text>
            <div style={{ flex: 1 }} />
            <Typography.Text strong type={data?.stats_ok ? 'success' : 'secondary'}>
              {data?.stats_text || '状态: 加载中...'}
            </Typography.Text>
          </Flex>
          <Flex wrap align="center" gap={8}>
            <Upload
              multiple
              showUploadList={false}
              accept=".txt,.md,.docx,.csv,.pdf"
              beforeUpload={(file, fileList) => {
                if (file === fileList[fileList.length - 1]) {
                  handleUpload(fileList as unknown as File[])
                }
                return false
              }}
            >
              <Button type="primary" icon={<UploadOutlined />} loading={uploading}>
                上传文件
              </Button>
            </Upload>
            <Button icon={<EditOutlined />} onClick={openNewNote}>
              新建笔记
            </Button>
            <Button icon={<SyncOutlined />} onClick={() => toggleDoc()}>
              启用 / 停用
            </Button>
            <Button icon={<EyeOutlined />} onClick={previewSelected}>
              预览内容
            </Button>
            <Button danger icon={<DeleteOutlined />} onClick={deleteSelected}>
              删除选中
            </Button>
            <div style={{ flex: 1 }} />
            <Button icon={<FolderOpenOutlined />} onClick={openFolder}>
              打开目录
            </Button>
          </Flex>
          <Table<KbDoc>
            size="small"
            rowKey="id"
            columns={columns}
            dataSource={data?.docs || []}
            pagination={false}
            scroll={{ y: 300 }}
            rowSelection={{
              type: 'radio',
              selectedRowKeys: selectedId ? [selectedId] : [],
              onChange: (keys) => setSelectedId((keys[0] as string) || null),
            }}
            onRow={(record) => ({
              onClick: () => setSelectedId(record.id),
              onDoubleClick: () => toggleDoc(record),
            })}
            locale={{
              emptyText: <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="暂无知识库文档" />,
            }}
          />
        </Flex>
      </Card>

      <Card
        size="small"
        styles={{ body: { padding: 12 } }}
        title={
          <Space>
            <SearchOutlined />
            检索测试
          </Space>
        }
      >
        <Flex wrap align="center" gap={8} style={{ marginBottom: 8 }}>
          <Input
            style={{ flex: 1, minWidth: 180 }}
            value={query}
            placeholder="输入测试问题，验证知识库能否命中..."
            allowClear
            onChange={(e) => setQuery(e.target.value)}
            onPressEnter={runSearch}
          />
          <Button type="primary" icon={<SearchOutlined />} loading={searching} onClick={runSearch}>
            测试命中
          </Button>
          <Divider type="vertical" />
          <Typography.Text>Top-K</Typography.Text>
          <InputNumber
            min={1}
            max={8}
            value={topK}
            style={{ width: 78 }}
            onChange={(v) => setTopK(typeof v === 'number' ? v : 3)}
          />
          <Typography.Text>上限(字)</Typography.Text>
          <InputNumber
            min={500}
            max={6000}
            step={200}
            value={maxChars}
            style={{ width: 100 }}
            onChange={(v) => setMaxChars(typeof v === 'number' ? v : 1800)}
          />
          <Button icon={<SaveOutlined />} loading={savingParams} onClick={saveParams}>
            保存
          </Button>
        </Flex>
        <TextArea readOnly rows={3} value={testOut} style={{ resize: 'none' }} />
      </Card>

      <Modal
        open={noteOpen}
        title="新建纯文本知识笔记"
        width={600}
        okText="保存并入库"
        cancelText="取消"
        onOk={submitNote}
        onCancel={() => setNoteOpen(false)}
      >
        <Form form={noteForm} layout="vertical">
          <Form.Item label="笔记标题" name="title">
            <Input placeholder="例如：个人常用资料与问答" allowClear />
          </Form.Item>
          <Form.Item
            label="知识内容（可直接粘贴个人日程、商品报价、常见问题 FAQ 等）"
            name="body"
            style={{ marginBottom: 0 }}
          >
            <TextArea rows={10} placeholder="在此输入或粘贴知识库内容..." />
          </Form.Item>
        </Form>
      </Modal>

      <Modal
        open={!!previewDoc}
        title={previewDoc ? `文档切片预览 - ${previewDoc.name}` : ''}
        width={700}
        footer={[
          <Button key="close" type="primary" onClick={() => setPreviewDoc(null)}>
            关闭
          </Button>,
        ]}
        onCancel={() => setPreviewDoc(null)}
      >
        {previewDoc && (
          <>
            <Typography.Paragraph type="secondary" style={{ marginBottom: 12 }}>
              {`文档：${previewDoc.name}  |  状态：${previewDoc.enabled ? '启用' : '停用'}  |  总字数：${previewDoc.char_count}  |  切片数：${(previewDoc.chunks || []).length}`}
              {previewDoc.friend ? `  |  归属好友：${previewDoc.friend}` : ''}
            </Typography.Paragraph>
            <TextArea
              readOnly
              value={previewText}
              className="mono-area"
              style={{ minHeight: 340, resize: 'none' }}
            />
          </>
        )}
      </Modal>
    </Flex>
  )
}
