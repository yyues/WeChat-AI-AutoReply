import { useEffect, useMemo, useState } from 'react'
import {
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
  Table,
  Tooltip,
  Typography,
  theme,
} from 'antd'
import type { TableColumnsType } from 'antd'
import {
  DeleteOutlined,
  EditOutlined,
  IdcardOutlined,
  PlusOutlined,
  StarOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { del, errorText, get, post } from '../api'
import type { ProfilesPayload, SelfProfile } from '../types'

const TextArea = Input.TextArea

function summarize(text: string, limit = 140): string {
  const s = String(text || '')
    .split(/\s+/)
    .filter(Boolean)
    .join(' ')
  return s.length <= limit ? s : s.slice(0, limit - 1) + '…'
}

interface MyRow {
  name: string
  isDefault: boolean
  summary: string
}

function MyProfileModal(props: {
  open: boolean
  editMode: boolean
  initialName: string
  initialProfile: SelfProfile | null
  templates: Record<string, string>
  onCancel: () => void
  onSubmit: (name: string, profile: SelfProfile, editMode: boolean) => Promise<boolean>
}) {
  const [form] = Form.useForm()
  const [submitting, setSubmitting] = useState(false)
  const [tpl, setTpl] = useState<string | undefined>(undefined)
  const tplKeys = Object.keys(props.templates || {})

  useEffect(() => {
    if (!props.open) return
    form.setFieldsValue({
      name: props.initialName || '',
      prompt: props.initialProfile?.prompt || '',
      basic_info: props.initialProfile?.basic_info || '',
      cautions: props.initialProfile?.cautions || '',
    })
    setTpl(undefined)
  }, [props.open])

  async function handleOk() {
    let values: any
    try {
      values = await form.validateFields()
    } catch {
      return
    }
    setSubmitting(true)
    try {
      const ok = await props.onSubmit(
        String(values.name || '').trim(),
        {
          prompt: String(values.prompt || '').trim(),
          basic_info: String(values.basic_info || '').trim(),
          cautions: String(values.cautions || '').trim(),
        },
        props.editMode,
      )
      if (ok) props.onCancel()
    } finally {
      setSubmitting(false)
    }
  }

  return (
    <Modal
      open={props.open}
      title={
        <Space>
          <IdcardOutlined />
          {props.editMode ? '编辑我的档案' : '新增我的档案'}
        </Space>
      }
      width={620}
      okText="保存档案"
      cancelText="取消"
      confirmLoading={submitting}
      onOk={handleOk}
      onCancel={props.onCancel}
    >
      <Form form={form} layout="vertical">
        <Form.Item
          label="档案名称（按聊天场景命名，如：默认、家人面前、职场中）:"
          name="name"
          rules={[{ required: true, whitespace: true, message: '请填写档案名称（如：默认、职场中）。' }]}
        >
          <Input
            readOnly={props.editMode}
            placeholder="例如：默认、好友面前、职场中、恋人面前"
            allowClear
          />
        </Form.Item>

        {tplKeys.length > 0 && (
          <div style={{ marginBottom: 12 }}>
            <Select
              value={tpl}
              style={{ width: '100%' }}
              placeholder="套用场景模板（可选）..."
              options={tplKeys.map((k) => ({ label: k, value: k }))}
              onChange={(v) => {
                setTpl(undefined)
                const tplText = props.templates[v]
                if (tplText) form.setFieldValue('prompt', tplText)
              }}
            />
          </div>
        )}

        <Form.Item
          label="我的角色 / 人设 Prompt（非空；该场景下的说话风格）:"
          name="prompt"
          rules={[{ required: true, whitespace: true, message: '请填写该场景下我的角色/人设 Prompt。' }]}
        >
          <TextArea
            rows={5}
            placeholder="例如：你就是微信账号主人本人，和家人说话随和自然，1~2句短话，不客套..."
          />
        </Form.Item>

        <Form.Item
          label="该场景下我的基本信息（可选；身份定位、近况、可透露范围）:"
          name="basic_info"
        >
          <TextArea rows={3} placeholder="例如：刚工作两年，在杭州租房，最近在学做饭..." />
        </Form.Item>

        <Form.Item
          label="该场景下的注意事项（可选；边界、称呼、不能主动聊的事）:"
          name="cautions"
          style={{ marginBottom: 0 }}
        >
          <TextArea
            rows={3}
            placeholder="例如：不要主动聊工资和感情状况；不确定的事打太极，不编造细节。"
          />
        </Form.Item>
      </Form>
    </Modal>
  )
}

export default function MyProfilePage() {
  const { message, notification, modal } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [data, setData] = useState<ProfilesPayload | null>(null)
  const [myModal, setMyModal] = useState({
    open: false,
    editMode: false,
    name: '',
    profile: null as SelfProfile | null,
  })

  async function reload() {
    try {
      const res = await get<ProfilesPayload>('/api/profiles')
      setData(res)
    } catch (e) {
      notification.error({ message: '加载失败', description: errorText(e), placement: 'topRight' })
    }
  }

  useEffect(() => {
    reload()
  }, [])

  const myRows: MyRow[] = useMemo(() => {
    if (!data) return []
    return Object.entries(data.self_profiles).map(([name, prof]) => {
      let src = String(prof?.prompt || '')
      const extra = [String(prof?.basic_info || '').trim(), String(prof?.cautions || '').trim()]
        .filter(Boolean)
        .join('；')
      if (extra) src = `${src}｜${extra}`
      return { name, isDefault: name === data.default_persona, summary: summarize(src) }
    })
  }, [data])

  const myColumns: TableColumnsType<MyRow> = [
    {
      title: '档案名称',
      dataIndex: 'name',
      width: 220,
      render: (v: string, row) => (
        <Space size={6}>
          <span style={{ fontWeight: row.isDefault ? 600 : 400 }}>{v}</span>
          {row.isDefault && (
            <span
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                gap: 3,
                padding: '0 7px',
                height: 20,
                borderRadius: 999,
                fontSize: 11,
                lineHeight: '20px',
                color: token.colorPrimary,
                border: `1px solid ${token.colorBorder}`,
              }}
            >
              <StarOutlined style={{ fontSize: 11 }} />
              默认
            </span>
          )}
        </Space>
      ),
    },
    {
      title: '内容摘要',
      dataIndex: 'summary',
      render: (v: string) => (
        <span title={v} style={{ color: token.colorTextSecondary }}>
          {v}
        </span>
      ),
    },
    {
      title: '操作',
      key: 'actions',
      width: 116,
      align: 'right',
      render: (_, row) => {
        const bound = Object.entries(data?.contact_profiles || {})
          .filter(([, prof]) => String(prof?.my_persona || '').trim() === row.name)
          .map(([c]) => c)
        return (
          <Space size={0} className="row-actions">
            {!row.isDefault && (
              <Tooltip title="设为默认">
                <Button
                  type="text"
                  size="small"
                  icon={<StarOutlined />}
                  aria-label="设为默认"
                  onClick={() => setDefaultMyProfile(row.name)}
                />
              </Tooltip>
            )}
            <Tooltip title="编辑">
              <Button
                type="text"
                size="small"
                icon={<EditOutlined />}
                aria-label="编辑"
                onClick={() => editMyProfile(row)}
              />
            </Tooltip>
            {row.isDefault ? (
              <Tooltip title="默认档案不可删除，请先将其他档案设为默认">
                <Button type="text" size="small" danger disabled icon={<DeleteOutlined />} />
              </Tooltip>
            ) : (
              <Popconfirm
                title={`删除我的档案「${row.name}」？`}
                description={
                  bound.length > 0
                    ? `以下联系人将回落默认档案：${bound.join('、')}`
                    : '该档案将从知识库中移除，不可恢复。'
                }
                okText="删除"
                okButtonProps={{ danger: true }}
                cancelText="取消"
                onConfirm={() => deleteMyProfile(row.name)}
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
            )}
          </Space>
        )
      },
    },
  ]

  async function saveMyProfile(name: string, profile: SelfProfile, editMode: boolean): Promise<boolean> {
    const doSave = async () => {
      try {
        const r = await post<{ message: string; title?: string }>('/api/profiles/self', {
          name,
          profile,
        })
        message.success({ content: `${r.title || '已保存'}：${r.message}` })
        await reload()
        return true
      } catch (e) {
        notification.error({ message: '保存失败', description: errorText(e), placement: 'topRight' })
        return false
      }
    }
    if (!editMode && data) {
      const existing = Object.keys(data.self_profiles).some(
        (k) => k.trim().toLowerCase() === name.trim().toLowerCase(),
      )
      if (existing) {
        return new Promise<boolean>((resolve) => {
          modal.confirm({
            title: '覆盖确认',
            content: `我的档案【${name}】已存在，确定覆盖吗？`,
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

  function addMyProfile() {
    setMyModal({ open: true, editMode: false, name: '', profile: null })
  }

  function editMyProfile(row: MyRow) {
    const profile = data?.self_profiles[row.name] || null
    setMyModal({ open: true, editMode: true, name: row.name, profile })
  }

  async function deleteMyProfile(name: string) {
    try {
      await del(`/api/profiles/self/${encodeURIComponent(name)}`)
      message.info({ content: `我的档案【${name}】已从知识库移除。` })
      await reload()
    } catch (e) {
      notification.error({ message: '删除失败', description: errorText(e), placement: 'topRight' })
    }
  }

  async function setDefaultMyProfile(name: string) {
    try {
      const r = await post<{ message: string }>(
        `/api/profiles/self/${encodeURIComponent(name)}/default`,
      )
      message.success({ content: `已设为默认：${r.message}` })
      await reload()
    } catch (e) {
      notification.error({ message: '操作失败', description: errorText(e), placement: 'topRight' })
    }
  }

  return (
    <Flex vertical gap={12} className="page">
      <PageHeader
        title="我的档案"
        description={`共 ${myRows.length} 份 · 按聊天场景维护人设 Prompt、基本信息与注意事项，自动归档到知识库（「我的档案-名称.txt」）`}
      />

      <Flex align="center" gap={8}>
        <Button type="primary" icon={<PlusOutlined />} onClick={addMyProfile}>
          新增档案
        </Button>
      </Flex>

      <Table<MyRow>
        className="flat-table"
        size="middle"
        rowKey="name"
        columns={myColumns}
        dataSource={myRows}
        pagination={false}
        scroll={{ y: 'calc(100vh - 250px)' }}
        onRow={(record) => ({
          onDoubleClick: () => editMyProfile(record),
        })}
        locale={{
          emptyText: (
            <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="暂无我的档案">
              <Button type="primary" icon={<PlusOutlined />} onClick={addMyProfile}>
                新增档案
              </Button>
            </Empty>
          ),
        }}
      />

      {data && (
        <MyProfileModal
          open={myModal.open}
          editMode={myModal.editMode}
          initialName={myModal.name}
          initialProfile={myModal.profile}
          templates={data.self_templates}
          onCancel={() => setMyModal((m) => ({ ...m, open: false }))}
          onSubmit={saveMyProfile}
        />
      )}
    </Flex>
  )
}
