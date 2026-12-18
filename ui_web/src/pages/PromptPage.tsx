import { useEffect, useMemo, useState } from 'react'
import {
  App as AntdApp,
  Button,
  Card,
  Checkbox,
  Empty,
  Flex,
  Form,
  Input,
  Modal,
  Select,
  Space,
  Table,
  Typography,
  theme,
} from 'antd'
import type { TableColumnsType } from 'antd'
import {
  ContactsOutlined,
  DeleteOutlined,
  EditOutlined,
  HistoryOutlined,
  IdcardOutlined,
  PlusOutlined,
  StarOutlined,
  ToolOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { del, errorText, get, post } from '../api'
import type { ContactEvent, ContactProfile, ProfilesPayload, SelfProfile } from '../types'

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

interface ContactRow {
  contact: string
  myPersona: string
  skills: string
  eventsSummary: string
  cautionsSummary: string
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
  const [events, setEvents] = useState<ContactEvent[]>([])
  const [selectedEvent, setSelectedEvent] = useState(-1)
  const [checkedSkills, setCheckedSkills] = useState<string[]>([])
  const [extraSkills, setExtraSkills] = useState('')
  const [eventModal, setEventModal] = useState<{
    index: number | null
    time: string
    event: string
  } | null>(null)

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
      persona: prof?.persona || '',
      basic_info: prof?.basic_info || '',
      cautions: prof?.cautions || '',
    })
    const evs = (prof?.events || [])
      .map((ev) => ({
        time: String(ev?.time || '未注明').trim() || '未注明',
        event: String(ev?.event || '').trim(),
      }))
      .filter((ev) => ev.event)
    setEvents(evs)
    const skills = prof?.skills || []
    const availSet = new Set(props.availableSkills)
    setCheckedSkills(skills.filter((s) => availSet.has(s)))
    setExtraSkills(skills.filter((s) => !availSet.has(s)).join(', '))
    setSelectedEvent(-1)
    setQuickContact(undefined)
    setTpl(undefined)
    setEventModal(null)
  }, [props.open])

  function openAddEvent() {
    setEventModal({ index: null, time: '', event: '' })
  }

  function openEditEvent(idx: number) {
    if (idx < 0 || idx >= events.length) return
    const ev = events[idx]
    setEventModal({ index: idx, time: ev.time === '未注明' ? '' : ev.time, event: ev.event })
  }

  function deleteEvent() {
    if (selectedEvent < 0 || selectedEvent >= events.length) {
      message.info({ content: '请先选中一条事件。' })
      return
    }
    setEvents((prev) => prev.filter((_, i) => i !== selectedEvent))
    setSelectedEvent(-1)
  }

  function saveEventModal() {
    if (!eventModal) return
    const evText = eventModal.event.trim()
    if (!evText) {
      message.warning({ content: '请填写关键事件描述。' })
      return
    }
    const item: ContactEvent = {
      time: eventModal.time.trim() || '未注明',
      event: evText,
    }
    setEvents((prev) => {
      if (eventModal.index === null) return [...prev, item]
      return prev.map((ev, i) => (i === eventModal.index ? item : ev))
    })
    setEventModal(null)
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
      my_persona: String(values.my_persona || '').trim(),
      persona: String(values.persona || '').trim(),
      basic_info: String(values.basic_info || '').trim(),
      cautions: String(values.cautions || '').trim(),
      events,
      skills,
    }
    if (
      !profile.my_persona &&
      !profile.persona &&
      !profile.basic_info &&
      !profile.cautions &&
      profile.events.length === 0 &&
      profile.skills.length === 0
    ) {
      message.warning({ content: '请至少填写/绑定一项内容，避免创建空档案。' })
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
            {props.editMode ? '编辑联系人档案（人工微调）' : '新增联系人档案'}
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
            <div style={{ marginBottom: 8 }}>
              <Select
                value={tpl}
                style={{ width: '100%' }}
                placeholder="一键套用关系人设模板（可选）..."
                options={tplKeys.map((k) => ({ label: k, value: k }))}
                onChange={(v) => {
                  setTpl(undefined)
                  const tplText = props.templates[v]
                  if (tplText) form.setFieldValue('persona', tplText)
                }}
              />
            </div>
          )}

          <Form.Item label="专属人设 / 关系定位（对TA的说话方式与关系）:" name="persona">
            <TextArea
              rows={3}
              placeholder="例如：铁哥们互损：嘴硬心软爱拆台，1~2句短话顺着话茬反将一军..."
            />
          </Form.Item>

          <Form.Item
            label="对方基本信息（身份、关系、工作、喜好、性格、近况等）:"
            name="basic_info"
          >
            <TextArea rows={3} />
          </Form.Item>

          <Form.Item
            label="注意事项（称呼、雷区、禁忌、不能主动提的事）:"
            name="cautions"
          >
            <TextArea rows={2} />
          </Form.Item>
        </Form>

        <Flex align="center" gap={6} style={{ margin: '12px 0 8px' }}>
          <HistoryOutlined />
          <Typography.Text strong>关键事件节点（无论大小，按时间脉络记录）</Typography.Text>
        </Flex>
        <Space size={8} style={{ marginBottom: 8 }}>
          <Button size="small" icon={<PlusOutlined />} onClick={openAddEvent}>
            添加事件
          </Button>
          <Button size="small" icon={<EditOutlined />} onClick={() => openEditEvent(selectedEvent)}>
            编辑事件
          </Button>
          <Button size="small" icon={<DeleteOutlined />} onClick={deleteEvent}>
            删除事件
          </Button>
        </Space>
        <Table<ContactEvent>
          size="small"
          bordered
          pagination={false}
          dataSource={events.map((ev, i) => ({ ...ev, key: i }))}
          columns={[
            { title: '时间', dataIndex: 'time', width: 150 },
            { title: '事件节点', dataIndex: 'event' },
          ]}
          rowSelection={{
            type: 'radio',
            selectedRowKeys: selectedEvent >= 0 ? [selectedEvent] : [],
            onChange: (keys) => setSelectedEvent(typeof keys[0] === 'number' ? keys[0] : -1),
          }}
          onRow={(_, idx) => ({
            onClick: () => {
              if (idx !== undefined) setSelectedEvent(idx)
            },
            onDoubleClick: () => {
              if (idx !== undefined) openEditEvent(idx)
            },
          })}
          locale={{
            emptyText: <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="暂无事件" />,
          }}
        />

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

      <Modal
        open={!!eventModal}
        title="编辑关键事件节点"
        width={540}
        okText="保存事件"
        cancelText="取消"
        onOk={saveEventModal}
        onCancel={() => setEventModal(null)}
      >
        {eventModal && (
          <Form layout="vertical">
            <Form.Item label="时间（如 2026-05 / 去年冬天，留空记为未注明）:">
              <Input
                value={eventModal.time}
                placeholder="例如：2026-05-20、去年冬天、未注明"
                allowClear
                onChange={(e) => setEventModal({ ...eventModal, time: e.target.value })}
              />
            </Form.Item>
            <Form.Item label="事件节点（无论大小，记录关键事实）:" style={{ marginBottom: 0 }}>
              <TextArea
                rows={4}
                value={eventModal.event}
                placeholder="例如：开始准备跳槽，目标杭州后端岗位"
                onChange={(e) => setEventModal({ ...eventModal, event: e.target.value })}
              />
            </Form.Item>
          </Form>
        )}
      </Modal>
    </>
  )
}

export default function PromptPage() {
  const { message, notification, modal } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [data, setData] = useState<ProfilesPayload | null>(null)
  const [selectedMy, setSelectedMy] = useState<string | null>(null)
  const [selectedContact, setSelectedContact] = useState<string | null>(null)
  const [myModal, setMyModal] = useState({
    open: false,
    editMode: false,
    name: '',
    profile: null as SelfProfile | null,
  })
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

  const contactRows: ContactRow[] = useMemo(() => {
    if (!data) return []
    return Object.entries(data.contact_profiles).map(([contact, prof]) => {
      const events = prof?.events || []
      let evText = '0 条'
      if (events.length > 0) {
        const latest = events[events.length - 1]
        evText = `${events.length} 条（最新：[${latest?.time || '未注明'}] ${latest?.event || ''}）`
      }
      const myPersona = String(prof?.my_persona || '').trim()
      return {
        contact,
        myPersona: myPersona || `跟随默认（${data.default_persona}）`,
        skills: (prof?.skills || []).join(', '),
        eventsSummary: summarize(evText, 80),
        cautionsSummary: summarize(String(prof?.cautions || ''), 100),
      }
    })
  }, [data])

  const myColumns: TableColumnsType<MyRow> = [
    { title: '档案名称', dataIndex: 'name', width: 200 },
    {
      title: '默认',
      dataIndex: 'isDefault',
      width: 100,
      align: 'center',
      render: (v: boolean) =>
        v ? (
          <Space size={4}>
            <StarOutlined style={{ color: token.colorWarning }} />
            默认
          </Space>
        ) : (
          ''
        ),
    },
    {
      title: '内容摘要',
      dataIndex: 'summary',
      render: (v: string) => <span title={v}>{v}</span>,
    },
  ]

  const contactColumns: TableColumnsType<ContactRow> = [
    { title: '联系人/群聊', dataIndex: 'contact', width: 150 },
    { title: '使用我的档案', dataIndex: 'myPersona', width: 170 },
    { title: '绑定 Skill', dataIndex: 'skills', width: 140 },
    {
      title: '关键事件',
      dataIndex: 'eventsSummary',
      width: 210,
      ellipsis: true,
    },
    { title: '注意事项', dataIndex: 'cautionsSummary', ellipsis: true },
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

  function editMyProfile(row?: MyRow) {
    const name = row?.name ?? selectedMy
    if (!name || !data) {
      message.info({ content: '请先在表格中选中一份我的档案。' })
      return
    }
    const profile = data.self_profiles[name] || null
    setMyModal({ open: true, editMode: true, name, profile })
  }

  function deleteMyProfile() {
    const name = selectedMy
    if (!name || !data) {
      message.info({ content: '请先在表格中选中要删除的我的档案。' })
      return
    }
    if (name === data.default_persona) {
      message.warning({ content: '默认我的档案不能删除，请先把其他档案设为默认。' })
      return
    }
    const bound = Object.entries(data.contact_profiles)
      .filter(([, prof]) => String(prof?.my_persona || '').trim() === name)
      .map(([c]) => c)
    let content = `确定要删除我的档案【${name}】吗？`
    if (bound.length > 0) {
      content += `\n以下联系人将回落默认档案：${bound.join(', ')}`
    }
    modal.confirm({
      title: '确认删除',
      content: <div style={{ whiteSpace: 'pre-wrap' }}>{content}</div>,
      okText: '确定',
      cancelText: '取消',
      onOk: async () => {
        try {
          await del(`/api/profiles/self/${encodeURIComponent(name)}`)
          message.info({ content: `我的档案【${name}】已从知识库移除。` })
          setSelectedMy(null)
          await reload()
        } catch (e) {
          notification.error({ message: '删除失败', description: errorText(e), placement: 'topRight' })
        }
      },
    })
  }

  async function setDefaultMyProfile() {
    const name = selectedMy
    if (!name) {
      message.info({ content: '请先在表格中选中要设为默认的我的档案。' })
      return
    }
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

  function editContactProfile(row?: ContactRow) {
    const contact = row?.contact ?? selectedContact
    if (!contact || !data) {
      message.info({ content: '请先在表格中选中一位联系人/群聊档案。' })
      return
    }
    const profile = data.contact_profiles[contact] || null
    if (!profile) {
      message.warning({ content: '未读取到该联系人档案，请刷新后重试。' })
      reload()
      return
    }
    setContactModal({ open: true, editMode: true, contact, profile })
  }

  function deleteContactProfile() {
    const contact = selectedContact
    if (!contact) {
      message.info({ content: '请先在表格中选中要删除的联系人档案。' })
      return
    }
    modal.confirm({
      title: '确认删除',
      content: (
        <div style={{ whiteSpace: 'pre-wrap' }}>
          {`确定要删除【${contact}】的联系人档案吗？\n会同步删除知识库中的「联系人档案-${contact}」。`}
        </div>
      ),
      okText: '确定',
      cancelText: '取消',
      onOk: async () => {
        try {
          await del(`/api/profiles/contact/${encodeURIComponent(contact)}`)
          message.info({ content: `已移除【${contact}】的联系人档案。` })
          setSelectedContact(null)
          await reload()
        } catch (e) {
          notification.error({ message: '删除失败', description: errorText(e), placement: 'topRight' })
        }
      },
    })
  }

  return (
    <Flex vertical gap={10} className="page">
      <PageHeader
        title="聊天 Prompt"
        description="配置我的档案（不同聊天场景的人设）、联系人档案（基本信息/注意事项/关键事件），并按好友/群聊绑定我的档案与 Skill"
      />

      <Card
        size="small"
        title={
          <Space>
            <IdcardOutlined style={{ color: token.colorPrimary }} />
            我的档案（我的人设）
          </Space>
        }
        extra={
          <Space wrap>
            <Button icon={<PlusOutlined />} onClick={addMyProfile}>
              新增
            </Button>
            <Button icon={<EditOutlined />} onClick={() => editMyProfile()}>
              编辑
            </Button>
            <Button danger icon={<DeleteOutlined />} onClick={deleteMyProfile}>
              删除
            </Button>
            <Button icon={<StarOutlined />} onClick={setDefaultMyProfile}>
              设为默认
            </Button>
          </Space>
        }
      >
        <Typography.Paragraph type="secondary" style={{ marginBottom: 8 }}>
          我的档案自动归档到知识库（「我的档案-名称.txt」）；可按场景建立多份，每份包含场景人设 Prompt、基本信息与注意事项，并在联系人上绑定对应档案
        </Typography.Paragraph>
        <Table<MyRow>
          size="small"
          rowKey="name"
          columns={myColumns}
          dataSource={myRows}
          pagination={false}
          scroll={{ y: 190 }}
          rowSelection={{
            type: 'radio',
            selectedRowKeys: selectedMy ? [selectedMy] : [],
            onChange: (keys) => setSelectedMy((keys[0] as string) || null),
          }}
          onRow={(record) => ({
            onClick: () => setSelectedMy(record.name),
            onDoubleClick: () => editMyProfile(record),
          })}
          locale={{
            emptyText: <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="暂无我的档案" />,
          }}
        />
      </Card>

      <Card
        size="small"
        title={
          <Space>
            <ContactsOutlined style={{ color: token.colorPrimary }} />
            联系人 / 群聊档案与绑定
          </Space>
        }
        extra={
          <Space wrap>
            <Button icon={<PlusOutlined />} onClick={addContactProfile}>
              新增
            </Button>
            <Button icon={<EditOutlined />} onClick={() => editContactProfile()}>
              编辑
            </Button>
            <Button danger icon={<DeleteOutlined />} onClick={deleteContactProfile}>
              删除
            </Button>
          </Space>
        }
      >
        <Typography.Paragraph type="secondary" style={{ marginBottom: 8 }}>
          联系人档案自动归档到知识库（「联系人档案-名称.txt」）；由「AI 解析」自动总结完善，也可在此人工微调人设、基本信息、注意事项、关键事件，并绑定我的档案与 Skill；填「默认」可作兜底
        </Typography.Paragraph>
        <Table<ContactRow>
          size="small"
          rowKey="contact"
          columns={contactColumns}
          dataSource={contactRows}
          pagination={false}
          scroll={{ y: 260 }}
          rowSelection={{
            type: 'radio',
            selectedRowKeys: selectedContact ? [selectedContact] : [],
            onChange: (keys) => setSelectedContact((keys[0] as string) || null),
          }}
          onRow={(record) => ({
            onClick: () => setSelectedContact(record.contact),
            onDoubleClick: () => editContactProfile(record),
          })}
          locale={{
            emptyText: (
              <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="暂无联系人档案" />
            ),
          }}
        />
      </Card>

      {data && (
        <>
          <MyProfileModal
            open={myModal.open}
            editMode={myModal.editMode}
            initialName={myModal.name}
            initialProfile={myModal.profile}
            templates={data.self_templates}
            onCancel={() => setMyModal((m) => ({ ...m, open: false }))}
            onSubmit={saveMyProfile}
          />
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
        </>
      )}
    </Flex>
  )
}
