import { useEffect, useMemo, useState } from 'react'
import type { ReactNode } from 'react'
import {
  App as AntdApp,
  Button,
  Checkbox,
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
  ContactsOutlined,
  DeleteOutlined,
  EditOutlined,
  FileTextOutlined,
  PlusOutlined,
  ToolOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { del, errorText, get, post } from '../api'
import type { ContactProfile, ProfilesPayload } from '../types'

const TextArea = Input.TextArea

interface ContactRow {
  contact: string
  myPersona: string
  skills: string
  summary: string
}

const CONTACT_SECTIONS: Array<{ key: string; title: string }> = [
  { key: 'persona', title: '专属人设 / 关系定位' },
  { key: 'basic_info', title: '对方基本信息' },
  { key: 'cautions', title: '注意事项' },
  { key: 'events', title: '关键事件节点' },
]

const CONTACT_CONTENT_PLACEHOLDER = `## 专属人设 / 关系定位
（对TA的说话方式、关系定位与称呼，最高优先级）

## 对方基本信息
（身份、关系、工作/学业、家庭、喜好、性格、近况等）

## 注意事项
（称呼、雷区、禁忌、不能主动提的事）

## 关键事件节点
- [2026-05] 事件描述

可按需增删小标题，例如：## 共同爱好 / ## 最近动态 / ## 聊天禁忌`

function markdownSectionKey(title: string): string {
  const t = String(title || '').replace(/\s+/g, '')
  if (!t) return ''
  if (t.includes('人设') || t.includes('关系定位') || t.includes('说话方式')) return 'persona'
  if (t.includes('基本信息') || t.includes('基本资料')) return 'basic_info'
  if (t.includes('注意') || t.includes('雷区') || t.includes('禁忌')) return 'cautions'
  if (t.includes('事件')) return 'events'
  return ''
}

function markdownHeadingLines(text: string): Array<{ index: number; title: string; key: string }> {
  const out: Array<{ index: number; title: string; key: string }> = []
  String(text || '')
    .replace(/\r\n/g, '\n')
    .split('\n')
    .forEach((line, index) => {
      const m = line.match(/^#{1,2}\s+(.*?)\s*#*\s*$/)
      if (m) out.push({ index, title: m[1].trim(), key: markdownSectionKey(m[1]) })
    })
  return out
}

function upsertMarkdownSection(md: string, key: string, title: string, body: string): string {
  const lines = String(md || '').replace(/\r\n/g, '\n').split('\n')
  const headings = markdownHeadingLines(lines.join('\n'))
  const secIdx = headings.findIndex((h) => h.key === key)
  if (secIdx < 0) {
    const trimmed = lines.join('\n').trim()
    return trimmed ? `${trimmed}\n\n## ${title}\n${body}` : `## ${title}\n${body}`
  }
  const start = headings[secIdx].index
  const end = secIdx + 1 < headings.length ? headings[secIdx + 1].index : lines.length
  const before = lines.slice(0, start + 1)
  while (before.length > 1 && before[before.length - 1].trim() === '') before.pop()
  const after = lines.slice(end)
  const merged = [...before, body, '']
  if (after.length) merged.push(...after)
  return merged.join('\n').replace(/\n{3,}/g, '\n\n').trim()
}

function ensureMarkdownSections(md: string): string {
  let out = String(md || '').trim()
  for (const sec of CONTACT_SECTIONS) {
    const has = markdownHeadingLines(out).some((h) => h.key === sec.key)
    if (!has) {
      const block = sec.key === 'events' ? `## ${sec.title}\n- [时间] 事件描述` : `## ${sec.title}`
      out = out ? `${out}\n\n${block}` : block
    }
  }
  return out
}

function plainMarkdownSummary(md: string, limit = 120): string {
  const s = String(md || '')
    .replace(/^#{1,6}\s+/gm, '')
    .replace(/[*_`>]/g, '')
    .replace(/^\s*[-*+]\s+/gm, '')
    .split(/\s+/)
    .filter(Boolean)
    .join(' ')
  return s.length <= limit ? s : s.slice(0, limit - 1) + '…'
}

function renderInlineMarkdown(text: string): ReactNode[] {
  return String(text || '')
    .split(/(\*\*[^*]+\*\*)/g)
    .filter((p) => p !== '')
    .map((p, i) =>
      p.startsWith('**') && p.endsWith('**') ? (
        <strong key={i}>{p.slice(2, -2)}</strong>
      ) : (
        <span key={i}>{p}</span>
      ),
    )
}

function MarkdownPreview(props: { text: string; border: string; background: string }) {
  const text = String(props.text || '').replace(/\r\n/g, '\n')
  if (!text.trim()) {
    return (
      <Typography.Text type="secondary">
        （实时预览：在上方输入带 # / ## 小标题的 Markdown 内容）
      </Typography.Text>
    )
  }
  const blocks: ReactNode[] = []
  text.split('\n').forEach((line, i) => {
    const h = line.match(/^(#{1,6})\s+(.*?)\s*#*\s*$/)
    if (h) {
      const level = h[1].length
      const size = level <= 1 ? 18 : level === 2 ? 16 : 14
      blocks.push(
        <div key={i} style={{ fontSize: size, fontWeight: 600, margin: '8px 0 4px' }}>
          {renderInlineMarkdown(h[2])}
        </div>,
      )
      return
    }
    const li = line.match(/^\s*[-*+]\s+(.*)$/)
    if (li) {
      blocks.push(
        <div key={i} style={{ paddingLeft: 14, margin: '2px 0' }}>
          • {renderInlineMarkdown(li[1])}
        </div>,
      )
      return
    }
    if (!line.trim()) return
    blocks.push(
      <div key={i} style={{ margin: '4px 0' }}>
        {renderInlineMarkdown(line)}
      </div>,
    )
  })
  return (
    <div
      style={{
        padding: '8px 12px',
        border: `1px solid ${props.border}`,
        borderRadius: 6,
        background: props.background,
        maxHeight: 200,
        overflowY: 'auto',
        fontSize: 13,
        lineHeight: 1.6,
      }}
    >
      {blocks}
    </div>
  )
}

function ContactProfileModal(props: {
  open: boolean
  editMode: boolean
  initialContact: string
  initialProfile: ContactProfile | null
  whitelist: string[]
  availableSkills: string[]
  selfProfileNames: string[]
  defaultPersona: string
  templates: Record<string, string>
  onCancel: () => void
  onSubmit: (contact: string, profile: ContactProfile, editMode: boolean) => Promise<boolean>
}) {
  const { message } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [form] = Form.useForm()
  const [submitting, setSubmitting] = useState(false)
  const [quickContact, setQuickContact] = useState<string | undefined>(undefined)
  const [tpl, setTpl] = useState<string | undefined>(undefined)
  const [checkedSkills, setCheckedSkills] = useState<string[]>([])
  const [extraSkills, setExtraSkills] = useState('')
  const contentValue = Form.useWatch('content', form) || ''

  const tplKeys = Object.keys(props.templates || {})
  const selfNames = Array.from(new Set(props.selfProfileNames.filter(Boolean)))
  const currentMy = String(props.initialProfile?.my_persona || '').trim()
  const myPersonaOptions = [
    { label: `跟随默认（${props.defaultPersona || '默认'}）`, value: '' },
    ...selfNames.map((n) => ({ label: n, value: n })),
  ]
  if (currentMy && !selfNames.includes(currentMy)) {
    myPersonaOptions.push({ label: currentMy, value: currentMy })
  }
  const quickContactOptions = Array.from(
    new Set([...(props.whitelist || []).map((s) => String(s || '').trim()).filter(Boolean), '默认']),
  ).map((n) => ({ label: n, value: n }))

  useEffect(() => {
    if (!props.open) return
    const prof = props.initialProfile
    form.setFieldsValue({
      contact: props.initialContact || '',
      my_persona: prof?.my_persona || '',
      content: prof?.content || '',
    })
    const skills = prof?.skills || []
    const availSet = new Set(props.availableSkills)
    setCheckedSkills(skills.filter((s) => availSet.has(s)))
    setExtraSkills(skills.filter((s) => !availSet.has(s)).join(', '))
    setQuickContact(undefined)
    setTpl(undefined)
  }, [props.open])

  function insertSkeleton() {
    const cur = String(form.getFieldValue('content') || '')
    form.setFieldValue('content', ensureMarkdownSections(cur))
  }

  async function handleOk() {
    let values: any
    try {
      values = await form.validateFields()
    } catch {
      return
    }
    const contact = String(values.contact || '').trim()
    const extraList = String(extraSkills || '')
      .replace(/，/g, ',')
      .replace(/、/g, ',')
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean)
    const skills = [...checkedSkills]
    for (const s of extraList) {
      if (!skills.includes(s)) skills.push(s)
    }
    const profile: ContactProfile = {
      content: String(values.content || '')
        .replace(/\r\n/g, '\n')
        .trim(),
      my_persona: String(values.my_persona || '').trim(),
      skills,
    }
    if (!profile.content && !profile.my_persona && profile.skills.length === 0) {
      message.warning({ content: '请至少填写档案内容（Markdown）或绑定一项内容，避免创建空档案。' })
      return
    }
    setSubmitting(true)
    try {
      const ok = await props.onSubmit(contact, profile, props.editMode)
      if (ok) props.onCancel()
    } finally {
      setSubmitting(false)
    }
  }

  return (
    <>
      <Modal
        open={props.open}
        title={
          <Space>
            <ContactsOutlined />
            {props.editMode ? '编辑联系人档案' : '新增联系人档案'}
          </Space>
        }
        width={720}
        okText="保存档案"
        cancelText="取消"
        confirmLoading={submitting}
        onOk={handleOk}
        onCancel={props.onCancel}
        styles={{ body: { maxHeight: '68vh', overflowY: 'auto' } }}
      >
        <Form form={form} layout="vertical">
          <Form.Item
            label="联系人/群聊备注名（或填“默认”作为兜底）:"
            name="contact"
            rules={[
              {
                required: true,
                whitespace: true,
                message: '请填写联系人/群聊备注名（需与微信列表一致）。',
              },
            ]}
          >
            <Input
              readOnly={props.editMode}
              placeholder="例如：张三、三人行、或填“默认”"
              allowClear
            />
          </Form.Item>
          {!props.editMode && quickContactOptions.length > 0 && (
            <Flex gap={8} align="center" style={{ marginTop: -8, marginBottom: 12 }}>
              <Typography.Text type="secondary" style={{ whiteSpace: 'nowrap' }}>
                从白名单 / 默认快选
              </Typography.Text>
              <Select
                value={quickContact}
                style={{ width: 220 }}
                placeholder="（从白名单 / 默认快选）"
                options={quickContactOptions}
                onChange={(v) => {
                  setQuickContact(undefined)
                  if (v) form.setFieldValue('contact', v)
                }}
              />
            </Flex>
          )}

          <Form.Item label="该联系人聊天时使用我的哪份档案:" name="my_persona">
            <Select options={myPersonaOptions} />
          </Form.Item>

          {tplKeys.length > 0 && (
            <div style={{ marginBottom: 12 }}>
              <Select
                value={tpl}
                style={{ width: '100%' }}
                placeholder="一键套用关系人设模板（写入「专属人设 / 关系定位」小节，可选）..."
                options={tplKeys.map((k) => ({ label: k, value: k }))}
                onChange={(v) => {
                  setTpl(undefined)
                  const tplText = props.templates[v]
                  if (!tplText) return
                  const cur = String(form.getFieldValue('content') || '')
                  form.setFieldValue(
                    'content',
                    upsertMarkdownSection(cur, 'persona', '专属人设 / 关系定位', tplText),
                  )
                }}
              />
            </div>
          )}

          <Flex justify="space-between" align="center" style={{ marginBottom: 6 }}>
            <Space size={6}>
              <FileTextOutlined />
              <Typography.Text strong>联系人档案文档（Markdown，用 # / ## 小标题分节）</Typography.Text>
            </Space>
            <Button size="small" onClick={insertSkeleton}>
              插入小标题骨架
            </Button>
          </Flex>
          <Form.Item
            name="content"
            extra="正文按 Markdown 原文归档知识库并注入 AI Prompt，可自由增删小标题；AI 解析只会更新标准小节，你自定义的小节会保留"
          >
            <TextArea
              rows={14}
              placeholder={CONTACT_CONTENT_PLACEHOLDER}
              style={{ fontFamily: token.fontFamily }}
            />
          </Form.Item>
          <div style={{ marginBottom: 12 }}>
            <MarkdownPreview
              text={String(contentValue)}
              border={token.colorBorder}
              background={token.colorFillAlter}
            />
          </div>
        </Form>

        <Flex align="center" gap={6} style={{ margin: '12px 0 6px' }}>
          <ToolOutlined />
          <Typography.Text strong>绑定 Skill（本地技能勾选，可多选）</Typography.Text>
        </Flex>
        <Typography.Text type="secondary" style={{ display: 'block', marginBottom: 8 }}>
          已扫描到 {props.availableSkills.length} 个本地技能（项目 skills/ 与 ~/.agents/skills/）；未在列表中的可下方手动填写
        </Typography.Text>
        <div
          style={{
            padding: 10,
            border: `1px solid ${token.colorBorder}`,
            borderRadius: token.borderRadius,
            maxHeight: 150,
            overflow: 'auto',
          }}
        >
          <Checkbox.Group
            value={checkedSkills}
            onChange={(vals) => setCheckedSkills(vals as string[])}
            style={{ display: 'flex', flexDirection: 'column', gap: 6 }}
            options={props.availableSkills.map((n) => ({ label: n, value: n }))}
          />
        </div>

        <Typography.Text strong style={{ display: 'block', margin: '12px 0 6px' }}>
          其他技能名（多个用逗号分隔，可选）
        </Typography.Text>
        <Input
          value={extraSkills}
          placeholder="例如：goutoujunshi, another-skill"
          allowClear
          onChange={(e) => setExtraSkills(e.target.value)}
        />
      </Modal>
    </>
  )
}

export default function ContactProfilePage() {
  const { message, notification, modal } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [data, setData] = useState<ProfilesPayload | null>(null)
  const [contactModal, setContactModal] = useState({
    open: false,
    editMode: false,
    contact: '',
    profile: null as ContactProfile | null,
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

  const contactRows: ContactRow[] = useMemo(() => {
    if (!data) return []
    return Object.entries(data.contact_profiles).map(([contact, prof]) => {
      const myPersona = String(prof?.my_persona || '').trim()
      return {
        contact,
        myPersona: myPersona || `跟随默认（${data.default_persona}）`,
        skills: (prof?.skills || []).join(', '),
        summary: plainMarkdownSummary(String(prof?.content || ''), 140),
      }
    })
  }, [data])

  const contactColumns: TableColumnsType<ContactRow> = [
    {
      title: '联系人/群聊',
      dataIndex: 'contact',
      width: 160,
      render: (v: string) => <span style={{ fontWeight: 500 }}>{v}</span>,
    },
    {
      title: '使用我的档案',
      dataIndex: 'myPersona',
      width: 180,
      render: (v: string) => <span style={{ color: token.colorTextSecondary }}>{v}</span>,
    },
    {
      title: '绑定 Skill',
      dataIndex: 'skills',
      width: 180,
      render: (v: string, row) => {
        const skills = (data?.contact_profiles?.[row.contact]?.skills || []).filter(Boolean)
        if (skills.length === 0) {
          return <span style={{ color: token.colorTextTertiary }}>—</span>
        }
        const shown = skills.slice(0, 2)
        const rest = skills.slice(2)
        return (
          <Space size={4} wrap>
            {shown.map((s) => (
              <span
                key={s}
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
                {s}
              </span>
            ))}
            {rest.length > 0 && (
              <Tooltip title={rest.join(', ')}>
                <span style={{ fontSize: 12, color: token.colorTextTertiary }}>
                  +{rest.length}
                </span>
              </Tooltip>
            )}
          </Space>
        )
      },
    },
    {
      title: '档案内容摘要（Markdown）',
      dataIndex: 'summary',
      ellipsis: true,
      render: (v: string) => (
        <span title={v} style={{ color: token.colorTextSecondary }}>
          {v}
        </span>
      ),
    },
    {
      title: '操作',
      key: 'actions',
      width: 88,
      align: 'right',
      render: (_, row) => (
        <Space size={0} className="row-actions">
          <Tooltip title="编辑">
            <Button
              type="text"
              size="small"
              icon={<EditOutlined />}
              aria-label="编辑"
              onClick={() => editContactProfile(row)}
            />
          </Tooltip>
          <Popconfirm
            title={`删除「${row.contact}」的联系人档案？`}
            description={`会同步删除知识库中的「联系人档案-${row.contact}」。`}
            okText="删除"
            okButtonProps={{ danger: true }}
            cancelText="取消"
            onConfirm={() => deleteContactProfile(row.contact)}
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

  async function saveContactProfile(
    contact: string,
    profile: ContactProfile,
    editMode: boolean,
  ): Promise<boolean> {
    const doSave = async () => {
      try {
        const r = await post<{ message: string }>('/api/profiles/contact', { contact, profile })
        message.success({ content: `已保存并归档到知识库：${r.message}` })
        await reload()
        return true
      } catch (e) {
        notification.error({ message: '保存失败', description: errorText(e), placement: 'topRight' })
        return false
      }
    }
    if (!editMode && data) {
      const existing = Object.keys(data.contact_profiles).some(
        (k) => k.trim().toLowerCase() === contact.trim().toLowerCase(),
      )
      if (existing) {
        return new Promise<boolean>((resolve) => {
          modal.confirm({
            title: '覆盖确认',
            content: `联系人【${contact}】已存在档案，确定覆盖吗？`,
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

  function addContactProfile() {
    setContactModal({ open: true, editMode: false, contact: '', profile: null })
  }

  function editContactProfile(row: ContactRow) {
    const contact = row.contact
    const profile = data?.contact_profiles?.[contact] || null
    if (!profile) {
      message.warning({ content: '未读取到该联系人档案，请刷新后重试。' })
      reload()
      return
    }
    setContactModal({ open: true, editMode: true, contact, profile })
  }

  async function deleteContactProfile(contact: string) {
    try {
      await del(`/api/profiles/contact/${encodeURIComponent(contact)}`)
      message.info({ content: `已移除【${contact}】的联系人档案。` })
      await reload()
    } catch (e) {
      notification.error({ message: '删除失败', description: errorText(e), placement: 'topRight' })
    }
  }

  return (
    <Flex vertical gap={12} className="page">
      <PageHeader
        title="联系人档案"
        description={`共 ${contactRows.length} 位 · 每位联系人/群聊一份 Markdown 文档，可自由增删小标题，并绑定我的档案与 Skill`}
      />

      <Flex align="center" gap={8}>
        <Button type="primary" icon={<PlusOutlined />} onClick={addContactProfile}>
          新增档案
        </Button>
      </Flex>

      <Table<ContactRow>
        className="flat-table"
        size="middle"
        rowKey="contact"
        columns={contactColumns}
        dataSource={contactRows}
        pagination={false}
        scroll={{ y: 'calc(100vh - 250px)' }}
        onRow={(record) => ({
          onDoubleClick: () => editContactProfile(record),
        })}
        locale={{
          emptyText: (
            <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="暂无联系人档案">
              <Button type="primary" icon={<PlusOutlined />} onClick={addContactProfile}>
                新增档案
              </Button>
            </Empty>
          ),
        }}
      />

      {data && (
        <ContactProfileModal
          open={contactModal.open}
          editMode={contactModal.editMode}
          initialContact={contactModal.contact}
          initialProfile={contactModal.profile}
          whitelist={data.whitelist}
          availableSkills={data.available_skills}
          selfProfileNames={Object.keys(data.self_profiles)}
          defaultPersona={data.default_persona}
          templates={data.contact_templates}
          onCancel={() => setContactModal((m) => ({ ...m, open: false }))}
          onSubmit={saveContactProfile}
        />
      )}
    </Flex>
  )
}
