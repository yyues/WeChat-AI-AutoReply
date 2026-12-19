import { useEffect, useMemo, useState } from 'react'
import {
  Alert,
  App as AntdApp,
  Button,
  Empty,
  Flex,
  Form,
  Input,
  Modal,
  Popconfirm,
  Select,
  Space,
  Switch,
  Table,
  Tag,
  Tooltip,
  Typography,
  theme,
} from 'antd'
import type { TableColumnsType } from 'antd'
import {
  DeleteOutlined,
  EditOutlined,
  FileTextOutlined,
  MessageOutlined,
  PlusOutlined,
  SearchOutlined,
  ThunderboltOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { del, errorText, get, post } from '../api'
import type {
  CustomReplyMatchItem,
  CustomReplyPayload,
  CustomReplyPreviewResult,
  CustomReplyRule,
} from '../types'

const TextArea = Input.TextArea

const RULE_SKELETON = `## 适用场景
（描述什么聊天场景下使用这条规则，例如：同事询问工作进度、客户催交付）

## 触发关键词
示例词1, 示例词2

## 预期回复
（写清语气、立场、必须包含的要点与示例回复，AI 会严格按此生成）
- 先给明确结论，再补充时间节点
- 示例：收到，我这边今天下班前把最新进度同步给你。

## 禁止事项
（不能说的话、不能承诺的事）
- 不要客服腔，不要分点罗列`

const CONTENT_PLACEHOLDER = `# 工作沟通

## 适用场景
同事、客户或合作伙伴询问工作进度、会议安排、文档交付等事务。

## 触发关键词
工作, 项目, 进度, 会议, 方案, 汇报

## 预期回复
- 语气专业但不僵硬，先给明确结论，再补充时间节点
- 示例：收到，我这边今天下班前把最新进度同步给你。

## 禁止事项
- 不要用客服腔，不要分点罗列`

function plainMarkdownSummary(md: string, limit = 140): string {
  const s = String(md || '')
    .replace(/^#{1,6}\s+/gm, '')
    .replace(/[*_`>]/g, '')
    .replace(/^\s*[-*+]\s+/gm, '')
    .split(/\s+/)
    .filter(Boolean)
    .join(' ')
  return s.length <= limit ? s : s.slice(0, limit - 1) + '…'
}

interface EditState {
  open: boolean
  editMode: boolean
  name: string
  content: string
}

function RuleEditorModal(props: {
  state: EditState
  templates: Record<string, string>
  onCancel: () => void
  onSubmit: (name: string, content: string, editMode: boolean) => Promise<boolean>
}) {
  const { token } = theme.useToken()
  const [form] = Form.useForm()
  const [submitting, setSubmitting] = useState(false)
  const [tpl, setTpl] = useState<string | undefined>(undefined)
  const tplKeys = Object.keys(props.templates || {})

  useEffect(() => {
    if (!props.state.open) return
    form.setFieldsValue({ name: props.state.name, content: props.state.content })
    setTpl(undefined)
  }, [props.state.open])

  async function handleOk() {
    let values: any
    try {
      values = await form.validateFields()
    } catch {
      return
    }
    const name = String(values.name || '').trim()
    const content = String(values.content || '')
      .replace(/\r\n/g, '\n')
      .replace(/\r/g, '\n')
      .trim()
    if (!content) {
      form.setFields([{ name: 'content', errors: ['请填写规则 Markdown 内容。'] }])
      return
    }
    setSubmitting(true)
    try {
      const ok = await props.onSubmit(name, content, props.state.editMode)
      if (ok) props.onCancel()
    } finally {
      setSubmitting(false)
    }
  }

  function insertSkeleton() {
    const cur = String(form.getFieldValue('content') || '').trim()
    if (!cur) {
      form.setFieldValue('content', RULE_SKELETON)
      return
    }
    form.setFieldValue('content', `${cur}\n\n${RULE_SKELETON}`)
  }

  return (
    <Modal
      open={props.state.open}
      title={
        <Space>
          <MessageOutlined />
          {props.state.editMode ? '编辑自定义回复规则' : '新增自定义回复规则'}
        </Space>
      }
      width={780}
      okText="保存规则"
      cancelText="取消"
      confirmLoading={submitting}
      onOk={handleOk}
      onCancel={props.onCancel}
      styles={{ body: { maxHeight: '72vh', overflowY: 'auto' } }}
    >
      <Form form={form} layout="vertical">
        <Form.Item
          label="规则名称（按聊天场景命名，如：工作沟通、朋友闲聊、临时邀约）:"
          name="name"
          rules={[{ required: true, whitespace: true, message: '请填写规则名称（如：工作沟通）。' }]}
        >
          <Input
            readOnly={props.state.editMode}
            placeholder="例如：工作沟通、朋友闲聊、临时邀约"
            allowClear
          />
        </Form.Item>

        {tplKeys.length > 0 && (
          <div style={{ marginBottom: 12 }}>
            <Select
              value={tpl}
              style={{ width: '100%' }}
              placeholder="套用场景模板（可选，会覆盖下方 Markdown 文档）..."
              options={tplKeys.map((k) => ({ label: k, value: k }))}
              onChange={(v) => {
                setTpl(undefined)
                const tplText = props.templates[v]
                if (!tplText) return
                form.setFieldValue('content', tplText)
                if (!props.state.editMode && !String(form.getFieldValue('name') || '').trim()) {
                  form.setFieldValue('name', v)
                }
              }}
            />
          </div>
        )}

        <Flex justify="space-between" align="center" style={{ marginBottom: 6 }}>
          <Space size={6}>
            <FileTextOutlined />
            <Typography.Text strong>预期回复文档（Markdown，用 ## 小标题分节）</Typography.Text>
          </Space>
          <Button size="small" icon={<ThunderboltOutlined />} onClick={insertSkeleton}>
            插入规则骨架
          </Button>
        </Flex>

        <Form.Item
          name="content"
          rules={[{ required: true, whitespace: true, message: '请填写规则 Markdown 内容。' }]}
          extra="「## 触发关键词」用逗号或顿号分隔，当前消息或最近聊天记录出现任一关键词即命中；不写关键词则作为常驻规则始终生效。其余内容（适用场景、预期回复、示例、禁止事项）会原样作为预期输出要求交给 AI。"
        >
          <TextArea
            rows={16}
            placeholder={CONTENT_PLACEHOLDER}
            style={{ fontFamily: token.fontFamily, fontSize: 13 }}
          />
        </Form.Item>

        <Typography.Text type="secondary" style={{ fontSize: 12 }}>
          保存后自动以 Markdown 文件归档到知识库（「自定义回复-规则名.md」），对所有好友生效，并可在「测试沙盒」中验证回复效果。
        </Typography.Text>
      </Form>
    </Modal>
  )
}

function MatchPreviewModal(props: { open: boolean; onClose: () => void }) {
  const { notification } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [messageText, setMessageText] = useState('在吗？今晚一起吃个饭不？')
  const [history, setHistory] = useState('')
  const [loading, setLoading] = useState(false)
  const [result, setResult] = useState<CustomReplyPreviewResult | null>(null)

  useEffect(() => {
    if (props.open) setResult(null)
  }, [props.open])

  async function runPreview() {
    if (!messageText.trim()) {
      notification.warning({ message: '请输入要测试的消息内容', placement: 'topRight' })
      return
    }
    setLoading(true)
    try {
      const res = await post<CustomReplyPreviewResult>('/api/custom-replies/preview', {
        message: messageText,
        history,
      })
      setResult(res)
    } catch (e) {
      notification.error({ message: '匹配测试失败', description: errorText(e), placement: 'topRight' })
    } finally {
      setLoading(false)
    }
  }

  const matched: CustomReplyMatchItem[] = result?.matched || []

  return (
    <Modal
      open={props.open}
      title={
        <Space>
          <SearchOutlined />
          规则命中测试
        </Space>
      }
      width={640}
      footer={
        <Space>
          <Button onClick={props.onClose}>关闭</Button>
          <Button type="primary" icon={<SearchOutlined />} loading={loading} onClick={runPreview}>
            开始匹配测试
          </Button>
        </Space>
      }
      onCancel={props.onClose}
    >
      <Flex vertical gap={10}>
        <div>
          <Typography.Text style={{ display: 'block', marginBottom: 4 }}>模拟收到的新消息</Typography.Text>
          <TextArea
            rows={3}
            value={messageText}
            onChange={(e) => setMessageText(e.target.value)}
            placeholder="输入一条模拟收到的微信消息..."
          />
        </div>
        <div>
          <Typography.Text style={{ display: 'block', marginBottom: 4 }}>
            最近聊天记录（可选，用于提高场景匹配准确度）
          </Typography.Text>
          <TextArea
            rows={2}
            value={history}
            onChange={(e) => setHistory(e.target.value)}
            placeholder="例如：对方：最近项目好忙啊 / 我：是啊，月底要交付"
          />
        </div>

        {result && (
          <>
            {matched.length === 0 ? (
              <Alert
                type="info"
                showIcon
                message="当前消息未命中任何已启用规则"
                description="消息和最近聊天记录中没有出现任何规则的触发关键词；未写触发关键词的规则会作为常驻规则命中。此时 AI 将按常规人设回复。"
              />
            ) : (
              <Flex vertical gap={8}>
                <Typography.Text type="secondary">
                  将向 AI 注入 {matched.length} 条预期输出规则：
                </Typography.Text>
                {matched.map((m) => (
                  <div
                    key={m.name}
                    style={{
                      border: `1px solid ${token.colorBorder}`,
                      borderRadius: 8,
                      padding: '8px 12px',
                    }}
                  >
                    <Flex align="center" justify="space-between" gap={8} wrap>
                      <Typography.Text strong>{m.name}</Typography.Text>
                      {m.always ? (
                        <Tag color="blue">常驻规则</Tag>
                      ) : (
                        <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                          匹配分 {m.score}
                        </Typography.Text>
                      )}
                    </Flex>
                    {m.hit_keywords.length > 0 && (
                      <Space size={4} wrap style={{ marginTop: 6 }}>
                        <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                          命中关键词：
                        </Typography.Text>
                        {m.hit_keywords.map((k) => (
                          <Tag key={k} color="success">
                            {k}
                          </Tag>
                        ))}
                      </Space>
                    )}
                  </div>
                ))}
              </Flex>
            )}
          </>
        )}
      </Flex>
    </Modal>
  )
}

export default function CustomReplyPage() {
  const { message, notification, modal } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [data, setData] = useState<CustomReplyPayload | null>(null)
  const [previewOpen, setPreviewOpen] = useState(false)
  const [editState, setEditState] = useState<EditState>({
    open: false,
    editMode: false,
    name: '',
    content: '',
  })

  async function reload() {
    try {
      const res = await get<CustomReplyPayload>('/api/custom-replies')
      setData(res)
    } catch (e) {
      notification.error({ message: '加载失败', description: errorText(e), placement: 'topRight' })
    }
  }

  useEffect(() => {
    reload()
  }, [])

  const rules = useMemo(() => data?.rules || [], [data])

  async function toggleRule(row: CustomReplyRule, checked: boolean) {
    try {
      const r = await post<{ message: string }>('/api/custom-replies/toggle', {
        name: row.name,
        enabled: checked,
      })
      message.success({ content: r.message })
      await reload()
    } catch (e) {
      notification.error({ message: '操作失败', description: errorText(e), placement: 'topRight' })
    }
  }

  async function saveRule(name: string, content: string, editMode: boolean): Promise<boolean> {
    const doSave = async () => {
      try {
        const existing = rules.find((r) => r.name === name)
        const r = await post<{ message: string; title?: string }>('/api/custom-replies', {
          name,
          content,
          enabled: existing ? existing.enabled : true,
        })
        message.success({ content: `${r.title || '已保存'}：${r.message}` })
        await reload()
        return true
      } catch (e) {
        notification.error({ message: '保存失败', description: errorText(e), placement: 'topRight' })
        return false
      }
    }
    if (!editMode) {
      const existing = rules.some((r) => r.name.trim().toLowerCase() === name.trim().toLowerCase())
      if (existing) {
        return new Promise<boolean>((resolve) => {
          modal.confirm({
            title: '覆盖确认',
            content: `自定义回复规则【${name}】已存在，确定覆盖吗？`,
            okText: '确定',
            cancelText: '取消',
            onOk: async () => {
              const ok = await doSave()
              resolve(ok)
              return ok
            },
            onCancel: () => resolve(false),
          })
        })
      }
    }
    return doSave()
  }

  async function deleteRule(name: string) {
    try {
      await del(`/api/custom-replies/${encodeURIComponent(name)}`)
      message.info({ content: `已删除自定义回复规则【${name}】。` })
      await reload()
    } catch (e) {
      notification.error({ message: '删除失败', description: errorText(e), placement: 'topRight' })
    }
  }

  function addRule() {
    setEditState({ open: true, editMode: false, name: '', content: '' })
  }

  function editRule(row: CustomReplyRule) {
    setEditState({ open: true, editMode: true, name: row.name, content: row.content })
  }

  const columns: TableColumnsType<CustomReplyRule> = [
    {
      title: '规则名称',
      dataIndex: 'name',
      width: 180,
      render: (v: string, row) => (
        <Space size={6}>
          <span style={{ fontWeight: 500 }}>{v}</span>
          {row.always && (
            <span
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                padding: '0 7px',
                height: 20,
                lineHeight: '20px',
                borderRadius: 999,
                fontSize: 11,
                color: token.colorPrimary,
                border: `1px solid ${token.colorBorder}`,
              }}
            >
              常驻
            </span>
          )}
        </Space>
      ),
    },
    {
      title: '触发关键词',
      dataIndex: 'keywords',
      width: 240,
      render: (kws: string[], row) => {
        if (row.always || !kws || kws.length === 0) {
          return (
            <Tooltip title="文档中没有「## 触发关键词」小节，规则会始终生效">
              <span style={{ color: token.colorTextTertiary }}>未设置（常驻生效）</span>
            </Tooltip>
          )
        }
        const shown = kws.slice(0, 4)
        const rest = kws.slice(4)
        return (
          <Space size={4} wrap>
            {shown.map((k) => (
              <span
                key={k}
                style={{
                  display: 'inline-block',
                  padding: '0 6px',
                  height: 20,
                  lineHeight: '20px',
                  fontSize: 12,
                  borderRadius: 4,
                  color: token.colorTextSecondary,
                  background: token.colorFillSecondary,
                }}
              >
                {k}
              </span>
            ))}
            {rest.length > 0 && (
              <Tooltip title={rest.join('、')}>
                <span style={{ fontSize: 12, color: token.colorTextTertiary }}>+{rest.length}</span>
              </Tooltip>
            )}
          </Space>
        )
      },
    },
    {
      title: '预期回复文档摘要（Markdown）',
      dataIndex: 'content',
      ellipsis: true,
      render: (v: string, row) => {
        const summary = plainMarkdownSummary(v)
        return (
          <span title={summary} style={{ color: token.colorTextSecondary }}>
            {summary}
            <span style={{ marginLeft: 6, fontSize: 12, color: token.colorTextTertiary }}>
              {row.char_count} 字
            </span>
          </span>
        )
      },
    },
    {
      title: '启用',
      dataIndex: 'enabled',
      width: 76,
      align: 'center',
      render: (v: boolean, row) => (
        <Switch size="small" checked={v} onChange={(checked) => toggleRule(row, checked)} />
      ),
    },
    {
      title: '操作',
      key: 'actions',
      width: 96,
      align: 'right',
      render: (_, row) => (
        <Space size={0} className="row-actions">
          <Tooltip title="编辑">
            <Button
              type="text"
              size="small"
              icon={<EditOutlined />}
              aria-label="编辑"
              onClick={() => editRule(row)}
            />
          </Tooltip>
          <Popconfirm
            title={`删除规则「${row.name}」？`}
            description="删除后对应 Markdown 文档会从知识库移除，不可恢复。"
            okText="删除"
            okButtonProps={{ danger: true }}
            cancelText="取消"
            onConfirm={() => deleteRule(row.name)}
          >
            <Tooltip title="删除">
              <Button
                type="text"
                size="small"
                danger
                icon={<DeleteOutlined />}
                aria-label="删除"
              />
            </Tooltip>
          </Popconfirm>
        </Space>
      ),
    },
  ]

  return (
    <Flex vertical gap={12} className="page">
      <PageHeader
        title="自定义回复"
        description={`共 ${rules.length} 条 · 用 Markdown 维护各场景的预期回复，消息命中后 AI 会严格按你的预期生成；自动归档到知识库（「自定义回复-规则名.md」）`}
        extra={
          <Button icon={<SearchOutlined />} onClick={() => setPreviewOpen(true)}>
            规则命中测试
          </Button>
        }
      />

      <Flex align="center" gap={8}>
        <Button type="primary" icon={<PlusOutlined />} onClick={addRule}>
          新增回复规则
        </Button>
      </Flex>

      <Table<CustomReplyRule>
        className="flat-table"
        size="middle"
        rowKey="name"
        columns={columns}
        dataSource={rules}
        pagination={false}
        scroll={{ y: 'calc(100vh - 260px)' }}
        onRow={(record) => ({
          onDoubleClick: () => editRule(record),
        })}
        locale={{
          emptyText: (
            <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="暂无自定义回复规则">
              <Button type="primary" icon={<PlusOutlined />} onClick={addRule}>
                新增回复规则
              </Button>
            </Empty>
          ),
        }}
      />

      <RuleEditorModal
        state={editState}
        templates={data?.templates || {}}
        onCancel={() => setEditState((s) => ({ ...s, open: false }))}
        onSubmit={saveRule}
      />

      <MatchPreviewModal open={previewOpen} onClose={() => setPreviewOpen(false)} />
    </Flex>
  )
}
