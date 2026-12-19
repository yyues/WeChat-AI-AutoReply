import { useEffect, useState } from 'react'
import {
  App as AntdApp,
  Button,
  Card,
  Flex,
  Form,
  Input,
  InputNumber,
  Modal,
  Popconfirm,
  Space,
  Spin,
  Switch,
  Table,
  Tag,
  Tooltip,
  Typography,
  Upload,
  theme,
} from 'antd'
import type { TableColumnsType } from 'antd'
import {
  DeleteOutlined,
  EditOutlined,
  ReloadOutlined,
  SaveOutlined,
  SmileOutlined,
  UploadOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { errorText, get, post, put } from '../api'
import type { StickerConfig, StickerEntry, StickersPayload } from '../types'

const SOURCE_META: Record<string, { label: string; color: string }> = {
  upload: { label: '手动上传', color: 'blue' },
  collected: { label: '自动收集', color: 'green' },
  favorites: { label: '收藏表情', color: 'purple' },
}

const INPUT_WIDTH = 300
const NUM_WIDTH = 120

export default function StickerPage() {
  const { message, notification } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [configForm] = Form.useForm<StickerConfig>()
  const [editForm] = Form.useForm()
  const [data, setData] = useState<StickersPayload | null>(null)
  const [loading, setLoading] = useState(true)
  const [savingConfig, setSavingConfig] = useState(false)
  const [editing, setEditing] = useState<StickerEntry | null>(null)
  const [savingEdit, setSavingEdit] = useState(false)

  async function load(syncForm = false) {
    setLoading(true)
    try {
      const payload = await get<StickersPayload>('/api/stickers')
      setData(payload)
      if (syncForm) configForm.setFieldsValue(payload.config)
    } catch (e) {
      notification.error({ message: '加载失败', description: errorText(e), placement: 'topRight' })
    } finally {
      setLoading(false)
    }
  }

  useEffect(() => {
    load(true)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  async function saveConfig() {
    if (savingConfig) return
    let values: StickerConfig
    try {
      values = await configForm.validateFields()
    } catch {
      return
    }
    setSavingConfig(true)
    try {
      const payload = await put<StickersPayload>('/api/stickers/config', values)
      setData(payload)
      configForm.setFieldsValue(payload.config)
      message.success('表情包配置已保存，后台守护进程将自动生效。')
    } catch (e) {
      notification.error({ message: '保存失败', description: errorText(e), placement: 'topRight' })
    } finally {
      setSavingConfig(false)
    }
  }

  async function toggleEnabled(entry: StickerEntry, enabled: boolean) {
    try {
      const payload = await post<StickersPayload>('/api/stickers/update', { id: entry.id, enabled })
      setData(payload)
    } catch (e) {
      notification.error({ message: '操作失败', description: errorText(e), placement: 'topRight' })
    }
  }

  async function removeEntry(entry: StickerEntry) {
    try {
      const payload = await post<StickersPayload>('/api/stickers/delete', { id: entry.id })
      setData(payload)
      message.success(`已删除表情包「${entry.name}」`)
    } catch (e) {
      notification.error({ message: '删除失败', description: errorText(e), placement: 'topRight' })
    }
  }

  function openEdit(entry: StickerEntry) {
    setEditing(entry)
    editForm.setFieldsValue({
      name: entry.name,
      tags: (entry.tags || []).join('，'),
      description: entry.description || '',
      enabled: entry.enabled !== false,
    })
  }

  async function submitEdit() {
    if (!editing || savingEdit) return
    let values: any
    try {
      values = await editForm.validateFields()
    } catch {
      return
    }
    const rawTags = typeof values.tags === 'string' ? values.tags : ''
    const tags = rawTags
      .split(/[,，、;；\s]+/)
      .map((t: string) => t.trim())
      .filter((t: string) => t.length > 0)
    setSavingEdit(true)
    try {
      const payload = await post<StickersPayload>('/api/stickers/update', {
        id: editing.id,
        name: values.name || '',
        tags,
        description: values.description || '',
        enabled: values.enabled !== false,
      })
      setData(payload)
      message.success('表情包信息已更新')
      setEditing(null)
    } catch (e) {
      notification.error({ message: '保存失败', description: errorText(e), placement: 'topRight' })
    } finally {
      setSavingEdit(false)
    }
  }

  const columns: TableColumnsType<StickerEntry> = [
    {
      title: '预览',
      width: 78,
      render: (_, row) => (
        <img
          src={row.url}
          alt={row.name}
          style={{
            width: 48,
            height: 48,
            objectFit: 'contain',
            borderRadius: 4,
            background: token.colorFillTertiary,
            display: 'block',
          }}
        />
      ),
    },
    {
      title: '名称 / 画面描述',
      dataIndex: 'name',
      render: (name: string, row) => (
        <Flex vertical gap={2}>
          <Typography.Text strong>{name}</Typography.Text>
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            {row.description || '暂无描述'}
          </Typography.Text>
        </Flex>
      ),
    },
    {
      title: '情绪标签',
      dataIndex: 'tags',
      width: 220,
      render: (tags: string[]) =>
        tags && tags.length > 0 ? (
          <Space size={4} wrap>
            {tags.map((t) => (
              <Tag key={t} color="blue" style={{ marginInlineEnd: 0 }}>
                {t}
              </Tag>
            ))}
          </Space>
        ) : (
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            未打标签（AI 不会选用）
          </Typography.Text>
        ),
    },
    {
      title: '来源',
      dataIndex: 'source',
      width: 96,
      render: (source: string) => {
        const meta = SOURCE_META[source] || { label: source || '未知', color: 'default' }
        return <Tag color={meta.color}>{meta.label}</Tag>
      },
    },
    {
      title: '启用',
      dataIndex: 'enabled',
      width: 80,
      render: (enabled: boolean, row) => (
        <Switch size="small" checked={enabled !== false} onChange={(v) => toggleEnabled(row, v)} />
      ),
    },
    {
      title: '操作',
      width: 140,
      align: 'right',
      render: (_, row) => (
        <Space size={0} className="row-actions">
          <Tooltip title="编辑名称、标签和描述">
            <Button type="link" size="small" icon={<EditOutlined />} onClick={() => openEdit(row)}>
              编辑
            </Button>
          </Tooltip>
          <Popconfirm
            title={`删除表情包「${row.name}」？`}
            description="删除后文件会一并移除，无法恢复。"
            okText="删除"
            cancelText="取消"
            okButtonProps={{ danger: true }}
            onConfirm={() => removeEntry(row)}
          >
            <Button type="text" size="small" danger icon={<DeleteOutlined />}>
              删除
            </Button>
          </Popconfirm>
        </Space>
      ),
    },
  ]

  const stats = data?.stats

  return (
    <Flex vertical gap={10} className="page">
      <PageHeader
        title="表情包"
        description="自动收集好友发来的动画表情，AI 可在回复末尾按情绪标签挑选发送"
        extra={
          <Button icon={<ReloadOutlined />} onClick={() => load(false)} loading={loading}>
            刷新
          </Button>
        }
      />

      {loading && !data ? (
        <Flex justify="center" style={{ padding: 40 }}>
          <Spin />
        </Flex>
      ) : (
        <>
          <Card
            size="small"
            title={
              <Space size={6}>
                <SmileOutlined style={{ color: token.colorPrimary }} />
                <span>全局开关与发送策略</span>
              </Space>
            }
            extra={
              <Button type="primary" icon={<SaveOutlined />} loading={savingConfig} onClick={saveConfig}>
                保存策略
              </Button>
            }
          >
            <Form
              form={configForm}
              layout="horizontal"
              colon={false}
              labelCol={{ flex: '148px' }}
              labelAlign="left"
            >
              <Form.Item label="允许 AI 回复表情包">
                <Form.Item name="enabled" valuePropName="checked" noStyle>
                  <Switch checkedChildren="开启" unCheckedChildren="关闭" />
                </Form.Item>
              </Form.Item>
              <Form.Item label="发送概率">
                <Flex align="center" gap={12}>
                  <Form.Item name="probability" noStyle>
                    <InputNumber min={0} max={1} step={0.05} precision={2} style={{ width: NUM_WIDTH }} />
                  </Form.Item>
                  <span style={{ color: token.colorTextTertiary, fontSize: 12 }}>
                    AI 选中表情包后，再按该概率决定是否真的发送（0~1，1 表示每次都发）
                  </span>
                </Flex>
              </Form.Item>
              <Form.Item label="同一好友冷却">
                <Flex align="center" gap={12}>
                  <Form.Item name="cooldown_seconds" noStyle>
                    <InputNumber min={0} max={86400} step={30} style={{ width: NUM_WIDTH }} suffix="秒" />
                  </Form.Item>
                  <span style={{ color: token.colorTextTertiary, fontSize: 12 }}>
                    冷却期内同一好友最多发送 1 个表情包，避免刷屏
                  </span>
                </Flex>
              </Form.Item>
              <Form.Item label="自动收集收到的表情">
                <Flex align="center" gap={12}>
                  <Form.Item name="collect_received" valuePropName="checked" noStyle>
                    <Switch checkedChildren="开启" unCheckedChildren="关闭" />
                  </Form.Item>
                  <span style={{ color: token.colorTextTertiary, fontSize: 12 }}>
                    好友发来「动画表情」时自动解密并保存到本地表情库（按 md5 去重）
                  </span>
                </Flex>
              </Form.Item>
              <Form.Item label="自动打情绪标签" style={{ marginBottom: 0 }}>
                <Flex align="center" gap={12}>
                  <Form.Item name="auto_tag" valuePropName="checked" noStyle>
                    <Switch checkedChildren="开启" unCheckedChildren="关闭" />
                  </Form.Item>
                  <span style={{ color: token.colorTextTertiary, fontSize: 12 }}>
                    新收集的表情会用多模态模型自动生成情绪标签和画面描述（需已配置 API Key）
                  </span>
                </Flex>
              </Form.Item>
            </Form>
          </Card>

          <Card
            size="small"
            title={
              <Space size={8} wrap>
                <span>表情库</span>
                {stats && (
                  <Typography.Text type="secondary" style={{ fontWeight: 400, fontSize: 12 }}>
                    共 {stats.total} 个 · 启用 {stats.enabled} 个 · 已打标 {stats.tagged} 个
                  </Typography.Text>
                )}
              </Space>
            }
            extra={
              <Upload
                multiple
                accept="image/png,image/jpeg,image/gif,image/webp"
                action="/api/stickers/upload"
                name="files"
                showUploadList={false}
                onChange={(info) => {
                  if (info.file.status === 'done') {
                    const res = info.file.response as StickersPayload | undefined
                    if (res?.message) message.success(res.message)
                    load(false)
                  } else if (info.file.status === 'error') {
                    notification.error({
                      message: '上传失败',
                      description: `${info.file.name} 上传失败`,
                      placement: 'topRight',
                    })
                  }
                }}
              >
                <Button icon={<UploadOutlined />}>上传表情图片 / GIF</Button>
              </Upload>
            }
          >
            <Table<StickerEntry>
              size="small"
              rowKey="id"
              columns={columns}
              dataSource={data?.stickers || []}
              pagination={(data?.stickers || []).length > 10 ? { pageSize: 10, showSizeChanger: false } : false}
              locale={{ emptyText: '表情库为空：可手动上传，或等待好友发来动画表情自动收集' }}
            />
          </Card>
        </>
      )}

      <Modal
        open={!!editing}
        title="编辑表情包"
        okText="保存"
        cancelText="取消"
        confirmLoading={savingEdit}
        onOk={submitEdit}
        onCancel={() => setEditing(null)}
        destroyOnClose
      >
        <Form form={editForm} layout="vertical" style={{ marginTop: 8 }}>
          <Form.Item label="名称" name="name">
            <Input style={{ width: INPUT_WIDTH }} maxLength={30} placeholder="例如：狗头、点赞" />
          </Form.Item>
          <Form.Item
            label="情绪标签"
            name="tags"
            extra="AI 通过标签选择表情包，建议填 1~4 个简短中文情绪词（如：开心、无语、点赞、晚安）"
          >
            <Input style={{ width: INPUT_WIDTH }} placeholder="多个标签用逗号分隔，或留空由 AI 自动识别" />
          </Form.Item>
          <Form.Item label="画面描述" name="description">
            <Input.TextArea rows={2} maxLength={60} showCount placeholder="简短描述画面内容，供 AI 判断使用场景" />
          </Form.Item>
          <Form.Item label="启用" name="enabled" valuePropName="checked" style={{ marginBottom: 0 }}>
            <Switch checkedChildren="启用" unCheckedChildren="停用" />
          </Form.Item>
        </Form>
      </Modal>
    </Flex>
  )
}
