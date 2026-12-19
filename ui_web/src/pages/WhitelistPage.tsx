import { useEffect, useMemo, useState } from 'react'
import {
  Alert,
  App as AntdApp,
  Badge,
  Button,
  Card,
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
  Tabs,
  Tag,
  Tooltip,
  Typography,
  theme,
} from 'antd'
import type { TableColumnsType } from 'antd'
import {
  CheckCircleOutlined,
  DeleteOutlined,
  PlusOutlined,
  SearchOutlined,
  SettingOutlined,
  StopOutlined,
  SyncOutlined,
  TeamOutlined,
  UserOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { errorText, get, post, put } from '../api'
import type {
  ListBindingOptions,
  ListsPayload,
  TargetConfig,
  WechatCandidateFriend,
  WechatCandidateGroup,
  WechatCandidatesPayload,
} from '../types'

type ListKind = 'whitelist' | 'blacklist'
type CandidateTab = 'friends' | 'groups'

interface ListRow {
  value: string
}

const EMPTY_TARGET_CONFIG: TargetConfig = {
  kind: '',
  username: '',
  my_persona: '',
  custom_replies: [],
  member_profiles: [],
}

function shortNames(names: string[], max = 2): string {
  const list = (names || []).filter(Boolean)
  if (list.length <= max) return list.join('、')
  return `${list.slice(0, max).join('、')} 等${list.length}个`
}

function kindLabel(kind: string): string {
  if (kind === 'group') return '群聊'
  if (kind === 'friend') return '好友'
  return ''
}

function WhitelistConfigModal(props: {
  open: boolean
  name: string
  config: TargetConfig
  options: ListBindingOptions
  onCancel: () => void
  onSubmit: (values: TargetConfig) => Promise<boolean>
}) {
  const { token } = theme.useToken()
  const [form] = Form.useForm()
  const [submitting, setSubmitting] = useState(false)

  useEffect(() => {
    if (!props.open) return
    const cfg = props.config || EMPTY_TARGET_CONFIG
    form.setFieldsValue({
      kind: cfg.kind || undefined,
      my_persona: cfg.my_persona || undefined,
      custom_replies: cfg.custom_replies || [],
      member_profiles: cfg.member_profiles || [],
    })
  }, [props.open, props.name])

  const personaOptions = useMemo(() => {
    const names = Array.from(
      new Set([...(props.options?.my_personas || []), ...(props.config?.my_persona ? [props.config.my_persona] : [])]),
    )
    return names.map((n) => ({ label: n, value: n }))
  }, [props.options, props.config])

  const replyOptions = useMemo(() => {
    const base = props.options?.custom_replies || []
    const map = new Map(base.map((r) => [r.name, r.enabled]))
    for (const n of props.config?.custom_replies || []) {
      if (!map.has(n)) map.set(n, false)
    }
    return Array.from(map.entries()).map(([name, enabled]) => ({
      label: enabled ? name : `${name}（已停用/不存在）`,
      value: name,
    }))
  }, [props.options, props.config])

  const memberOptions = useMemo(() => {
    const names = new Set<string>()
    for (const n of props.options?.contact_profiles || []) names.add(n)
    for (const n of props.config?.member_profiles || []) names.add(n)
    names.delete(props.name)
    names.delete('默认')
    return Array.from(names).map((n) => ({ label: n, value: n }))
  }, [props.options, props.config, props.name])

  async function handleOk() {
    let values: any
    try {
      values = await form.validateFields()
    } catch {
      return
    }
    setSubmitting(true)
    try {
      const ok = await props.onSubmit({
        kind: values.kind || '',
        username: props.config?.username || '',
        my_persona: values.my_persona || '',
        custom_replies: Array.isArray(values.custom_replies) ? values.custom_replies : [],
        member_profiles: Array.isArray(values.member_profiles) ? values.member_profiles : [],
      })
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
          <SettingOutlined />
          配置「{props.name}」的回复绑定
        </Space>
      }
      width={640}
      okText="保存配置"
      cancelText="取消"
      confirmLoading={submitting}
      onOk={handleOk}
      onCancel={props.onCancel}
      styles={{ body: { maxHeight: '70vh', overflowY: 'auto' } }}
    >
      <Form form={form} layout="vertical" style={{ marginTop: 4 }}>
        <Form.Item
          label="对象类型（可选，用于标记与展示）:"
          name="kind"
          extra="从微信列表添加时会自动识别；手动添加的条目可在此指定。"
        >
          <Select
            allowClear
            placeholder="自动 / 未指定"
            options={[
              { label: '好友（单人聊天）', value: 'friend' },
              { label: '群聊（多人聊天 / 群主）', value: 'group' },
            ]}
          />
        </Form.Item>

        <Form.Item
          label="我在这个好友/群聊里使用的人设（我的档案）:"
          name="my_persona"
          extra="决定 AI 在这里以什么身份、关系定位和语气说话；不选则跟随联系人档案或默认我的档案。"
        >
          <Select
            allowClear
            showSearch
            optionFilterProp="label"
            placeholder="跟随默认（不指定）"
            options={personaOptions}
          />
        </Form.Item>

        <Form.Item
          label="预期回复规则（自定义回复）:"
          name="custom_replies"
          extra="选择后，该好友/群聊只在这些规则里匹配；不选则默认使用全部已启用的自定义回复规则。"
        >
          <Select
            mode="multiple"
            allowClear
            showSearch
            optionFilterProp="label"
            placeholder="不选 = 使用全部已启用规则"
            options={replyOptions}
          />
        </Form.Item>

        <Form.Item
          label="群内其他好友的信息（联系人档案）:"
          name="member_profiles"
          style={{ marginBottom: 0 }}
          extra={
            <span>
              群聊场景生效：把所选好友的「联系人档案」注入该群聊的回复上下文，帮助 AI 区分群内其他成员、接住各自提到的事。可到
              <Typography.Text strong> 设置 → 联系人档案 </Typography.Text>
              补充这些好友的信息。
            </span>
          }
        >
          <Select
            mode="multiple"
            allowClear
            showSearch
            optionFilterProp="label"
            placeholder="选择要在群聊中识别的其他好友（来自联系人档案）"
            options={memberOptions}
            notFoundContent={<span style={{ color: token.colorTextTertiary }}>暂无联系人档案</span>}
          />
        </Form.Item>
      </Form>
    </Modal>
  )
}

function WechatCandidatesModal(props: {
  open: boolean
  whitelist: string[]
  onClose: () => void
  onAdd: (name: string, kind: 'friend' | 'group', username: string) => Promise<boolean>
}) {
  const { token } = theme.useToken()
  const [loading, setLoading] = useState(false)
  const [payload, setPayload] = useState<WechatCandidatesPayload | null>(null)
  const [tab, setTab] = useState<CandidateTab>('friends')
  const [search, setSearch] = useState('')
  const [hideAdded, setHideAdded] = useState(false)
  const [addingKey, setAddingKey] = useState('')

  const wlSet = useMemo(
    () => new Set((props.whitelist || []).map((w) => String(w || '').trim().toLowerCase())),
    [props.whitelist],
  )

  async function load() {
    setLoading(true)
    try {
      const res = await get<WechatCandidatesPayload>('/api/whitelist/candidates')
      setPayload(res)
    } catch (e) {
      setPayload({ friends: [], groups: [], error: errorText(e) })
    } finally {
      setLoading(false)
    }
  }

  useEffect(() => {
    if (!props.open) return
    setSearch('')
    setHideAdded(false)
    setAddingKey('')
    load()
  }, [props.open])

  const keyword = search.trim().toLowerCase()
  const friendRows = useMemo(() => {
    return (payload?.friends || []).filter((f) => {
      if (hideAdded && wlSet.has(f.name.toLowerCase())) return false
      if (!keyword) return true
      return f.name.toLowerCase().includes(keyword) || f.username.toLowerCase().includes(keyword)
    })
  }, [payload, keyword, hideAdded, wlSet])

  const groupRows = useMemo(() => {
    return (payload?.groups || []).filter((g) => {
      if (hideAdded && wlSet.has(g.name.toLowerCase())) return false
      if (!keyword) return true
      return (
        g.name.toLowerCase().includes(keyword) ||
        g.username.toLowerCase().includes(keyword) ||
        (g.owner || '').toLowerCase().includes(keyword)
      )
    })
  }, [payload, keyword, hideAdded, wlSet])

  async function handleAdd(name: string, kind: 'friend' | 'group', username: string) {
    if (addingKey) return
    setAddingKey(username)
    try {
      await props.onAdd(name, kind, username)
    } finally {
      setAddingKey('')
    }
  }

  const friendColumns: TableColumnsType<WechatCandidateFriend> = [
    {
      title: '好友名称（备注 / 昵称）',
      dataIndex: 'name',
      render: (v: string) => (
        <Space size={6}>
          <UserOutlined style={{ color: token.colorTextTertiary }} />
          <Typography.Text strong>{v}</Typography.Text>
          {wlSet.has(v.toLowerCase()) && <Tag color="success">已在白名单</Tag>}
        </Space>
      ),
    },
    {
      title: '微信号 / 内部 ID',
      dataIndex: 'username',
      width: 220,
      ellipsis: true,
      render: (v: string) => (
        <Typography.Text type="secondary" style={{ fontSize: 12 }}>
          {v}
        </Typography.Text>
      ),
    },
    {
      title: '操作',
      width: 92,
      align: 'right',
      render: (_, row) =>
        wlSet.has(row.name.toLowerCase()) ? (
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            已添加
          </Typography.Text>
        ) : (
          <Button
            type="link"
            size="small"
            icon={<PlusOutlined />}
            loading={addingKey === row.username}
            onClick={() => handleAdd(row.name, 'friend', row.username)}
          >
            添加
          </Button>
        ),
    },
  ]

  const groupColumns: TableColumnsType<WechatCandidateGroup> = [
    {
      title: '群聊名称',
      dataIndex: 'name',
      render: (v: string, row) => (
        <Space size={6} wrap>
          <TeamOutlined style={{ color: token.colorTextTertiary }} />
          <Typography.Text strong>{v}</Typography.Text>
          {row.owner_is_self && <Tag color="blue">我创建的群</Tag>}
          {wlSet.has(v.toLowerCase()) && <Tag color="success">已在白名单</Tag>}
        </Space>
      ),
    },
    {
      title: '群主',
      dataIndex: 'owner',
      width: 150,
      ellipsis: true,
      render: (v: string, row) =>
        v ? (
          <span>
            {v}
            {row.owner_is_self ? '（我）' : ''}
          </span>
        ) : (
          <Typography.Text type="secondary">—</Typography.Text>
        ),
    },
    {
      title: '成员数',
      dataIndex: 'member_count',
      width: 80,
      align: 'center',
      render: (v: number) => v || '—',
    },
    {
      title: '操作',
      width: 92,
      align: 'right',
      render: (_, row) =>
        wlSet.has(row.name.toLowerCase()) ? (
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            已添加
          </Typography.Text>
        ) : (
          <Button
            type="link"
            size="small"
            icon={<PlusOutlined />}
            loading={addingKey === row.username}
            onClick={() => handleAdd(row.name, 'group', row.username)}
          >
            添加
          </Button>
        ),
    },
  ]

  const friendCount = payload?.friends?.length || 0
  const groupCount = payload?.groups?.length || 0

  return (
    <Modal
      open={props.open}
      title={
        <Space>
          <SyncOutlined />
          从微信添加好友 / 群聊
        </Space>
      }
      width={820}
      footer={
        <Space>
          <Button icon={<SyncOutlined />} loading={loading} onClick={load}>
            刷新列表
          </Button>
          <Button onClick={props.onClose}>关闭</Button>
        </Space>
      }
      onCancel={props.onClose}
    >
      {payload?.error ? (
        <Alert
          type="warning"
          showIcon
          style={{ marginBottom: 10 }}
          message="无法读取微信好友/群聊列表"
          description={`${payload.error}。你仍可关闭此窗口后手动输入备注名添加；请确认 PC 微信已登录并解锁本地数据库。`}
        />
      ) : null}

      <Flex gap={8} align="center" wrap style={{ marginBottom: 10 }}>
        <Input
          prefix={<SearchOutlined style={{ color: token.colorTextTertiary }} />}
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          placeholder={tab === 'friends' ? '搜索好友名称 / 微信号...' : '搜索群名 / 群主...'}
          allowClear
          style={{ width: 260 }}
        />
        <Space size={6}>
          <Switch size="small" checked={hideAdded} onChange={setHideAdded} />
          <Typography.Text type="secondary">隐藏已在白名单的条目</Typography.Text>
        </Space>
      </Flex>

      <Tabs
        activeKey={tab}
        onChange={(k) => setTab(k as CandidateTab)}
        items={[
          {
            key: 'friends',
            label: (
              <Space size={6}>
                <UserOutlined />
                好友
                <Badge count={friendCount} showZero color="blue" overflowCount={9999} />
              </Space>
            ),
            children: (
              <Table<WechatCandidateFriend>
                size="small"
                rowKey="username"
                columns={friendColumns}
                dataSource={friendRows}
                loading={loading}
                pagination={{ pageSize: 50, showSizeChanger: false, hideOnSinglePage: true }}
                scroll={{ y: 360 }}
                locale={{
                  emptyText: (
                    <Empty
                      image={Empty.PRESENTED_IMAGE_SIMPLE}
                      description={loading ? '正在读取微信联系人...' : '没有匹配的好友'}
                    />
                  ),
                }}
              />
            ),
          },
          {
            key: 'groups',
            label: (
              <Space size={6}>
                <TeamOutlined />
                群聊 / 群主
                <Badge count={groupCount} showZero color="purple" overflowCount={999} />
              </Space>
            ),
            children: (
              <Table<WechatCandidateGroup>
                size="small"
                rowKey="username"
                columns={groupColumns}
                dataSource={groupRows}
                loading={loading}
                pagination={{ pageSize: 20, showSizeChanger: false, hideOnSinglePage: true }}
                scroll={{ y: 360 }}
                locale={{
                  emptyText: (
                    <Empty
                      image={Empty.PRESENTED_IMAGE_SIMPLE}
                      description={loading ? '正在读取微信群聊...' : '没有匹配的群聊'}
                    />
                  ),
                }}
              />
            ),
          },
        ]}
      />
    </Modal>
  )
}

export default function WhitelistPage() {
  const { message, notification } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [data, setData] = useState<ListsPayload | null>(null)
  const [activeTab, setActiveTab] = useState<ListKind>('whitelist')
  const [search, setSearch] = useState('')
  const [newWl, setNewWl] = useState('')
  const [newBl, setNewBl] = useState('')
  const [configName, setConfigName] = useState<string | null>(null)
  const [candidatesOpen, setCandidatesOpen] = useState(false)

  useEffect(() => {
    get<ListsPayload>('/api/lists')
      .then(setData)
      .catch((e) => {
        notification.error({ message: '加载失败', description: errorText(e), placement: 'topRight' })
      })
  }, [notification])

  async function toggleMode(checked: boolean) {
    const prev = data
    if (data) setData({ ...data, whitelist_mode: checked })
    try {
      const res = await put<ListsPayload>('/api/whitelist/mode', { enabled: checked })
      setData(res)
    } catch (e) {
      if (prev) setData(prev)
      notification.error({ message: '操作失败', description: errorText(e), placement: 'topRight' })
    }
  }

  async function addItem(kind: ListKind) {
    const value = (kind === 'whitelist' ? newWl : newBl).trim()
    if (!value) {
      message.warning(kind === 'whitelist' ? '请输入好友备注名或群名' : '请输入要屏蔽的名称或前缀')
      return
    }
    try {
      const res = await post<ListsPayload>(`/api/lists/${kind}/add`, { value })
      setData(res)
      if (kind === 'whitelist') setNewWl('')
      else setNewBl('')
      message.success(kind === 'whitelist' ? `已添加白名单：${value}` : `已添加屏蔽项：${value}`)
    } catch (e) {
      notification.error({ message: '添加失败', description: errorText(e), placement: 'topRight' })
    }
  }

  async function addCandidate(name: string, kind: 'friend' | 'group', username: string): Promise<boolean> {
    try {
      const res = await post<ListsPayload>('/api/whitelist/add', { name, kind, username })
      setData(res)
      message.success(`已添加${kind === 'group' ? '群聊' : '好友'}：${name}`)
      return true
    } catch (e) {
      notification.error({ message: '添加失败', description: errorText(e), placement: 'topRight' })
      return false
    }
  }

  async function removeItem(kind: ListKind, value: string) {
    try {
      const res = await post<ListsPayload>(`/api/lists/${kind}/remove`, { value })
      setData(res)
      message.success(kind === 'whitelist' ? `已从白名单移除：${value}` : `已移除屏蔽项：${value}`)
    } catch (e) {
      notification.error({ message: '移除失败', description: errorText(e), placement: 'topRight' })
    }
  }

  async function saveTargetConfig(values: TargetConfig): Promise<boolean> {
    if (!configName) return false
    try {
      const res = await post<ListsPayload>('/api/whitelist/config', {
        name: configName,
        ...values,
      })
      setData(res)
      message.success(`已保存【${configName}】的绑定配置，后台下一条消息即生效。`)
      return true
    } catch (e) {
      notification.error({ message: '保存失败', description: errorText(e), placement: 'topRight' })
      return false
    }
  }

  function renderWhitelistTable() {
    const source = data?.whitelist || []
    const keyword = search.trim().toLowerCase()
    const rows: ListRow[] = source
      .filter((item) => !keyword || item.toLowerCase().includes(keyword))
      .map((value) => ({ value }))

    const columns: TableColumnsType<ListRow> = [
      {
        title: '好友 / 群聊备注名',
        dataIndex: 'value',
        width: 220,
        render: (value: string) => {
          const kind = data?.target_configs?.[value]?.kind || ''
          return (
            <Space size={6} wrap>
              <Typography.Text strong>{value}</Typography.Text>
              {kind === 'group' && <Tag color="purple">群聊</Tag>}
              {kind === 'friend' && <Tag color="blue">好友</Tag>}
              {data?.target_configs?.[value]?.username ? (
                <Tooltip title={`已绑定微信 ID：${data?.target_configs?.[value]?.username}`}>
                  <Tag icon={<CheckCircleOutlined />} color="success" style={{ marginInlineEnd: 0 }}>
                    精准识别
                  </Tag>
                </Tooltip>
              ) : null}
            </Space>
          )
        },
      },
      {
        title: '回复绑定配置（我的档案 / 预期回复 / 群友信息）',
        dataIndex: 'value',
        render: (value: string) => {
          const cfg = data?.target_configs?.[value]
          if (
            !cfg ||
            (!cfg.my_persona && !(cfg.custom_replies || []).length && !(cfg.member_profiles || []).length)
          ) {
            return (
              <Typography.Text type="secondary">
                未配置（点击右侧「配置」绑定人设、预期回复规则与群内好友档案）
              </Typography.Text>
            )
          }
          return (
            <Space size={6} wrap>
              <Tag color={cfg.my_persona ? 'blue' : 'default'}>
                人设：{cfg.my_persona || '跟随默认'}
              </Tag>
              {cfg.custom_replies.length > 0 ? (
                <Tooltip title={cfg.custom_replies.join('、')}>
                  <Tag color="gold">预期回复：{shortNames(cfg.custom_replies)}</Tag>
                </Tooltip>
              ) : (
                <Tag>预期回复：全部已启用规则</Tag>
              )}
              {cfg.member_profiles.length > 0 && (
                <Tooltip title={cfg.member_profiles.join('、')}>
                  <Tag color="cyan">群友档案：{shortNames(cfg.member_profiles)}</Tag>
                </Tooltip>
              )}
            </Space>
          )
        },
      },
      {
        title: '操作',
        width: 150,
        align: 'right',
        render: (_, record) => (
          <Space size={0} className="row-actions">
            <Button
              type="link"
              size="small"
              icon={<SettingOutlined />}
              onClick={() => setConfigName(record.value)}
            >
              配置
            </Button>
            <Popconfirm
              title={`从白名单移除「${record.value}」？`}
              description="该对象的绑定配置也会一并移除。"
              okText="移除"
              cancelText="取消"
              okButtonProps={{ danger: true }}
              onConfirm={() => removeItem('whitelist', record.value)}
            >
              <Button type="text" size="small" danger icon={<DeleteOutlined />}>
                移除
              </Button>
            </Popconfirm>
          </Space>
        ),
      },
    ]

    return (
      <Flex vertical gap={10}>
        <Flex wrap gap={8} align="center">
          <Input
            prefix={<SearchOutlined style={{ color: token.colorTextTertiary }} />}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="搜索白名单好友 / 群聊..."
            allowClear
            style={{ width: 200 }}
          />
          <div style={{ flex: 1 }} />
          <Button icon={<SyncOutlined />} onClick={() => setCandidatesOpen(true)}>
            从微信添加好友 / 群聊
          </Button>
          <Input
            value={newWl}
            onChange={(e) => setNewWl(e.target.value)}
            onPressEnter={() => addItem('whitelist')}
            placeholder="手动输入好友备注名或群名..."
            allowClear
            style={{ width: 230 }}
          />
          <Button type="primary" icon={<PlusOutlined />} onClick={() => addItem('whitelist')}>
            添加
          </Button>
        </Flex>
        <Table<ListRow>
          size="small"
          rowKey="value"
          columns={columns}
          dataSource={rows}
          pagination={false}
          scroll={{ y: 360 }}
          locale={{
            emptyText: (
              <Empty
                image={Empty.PRESENTED_IMAGE_SIMPLE}
                description={keyword ? '没有匹配的白名单对象' : '暂无白名单好友/群聊'}
              >
                {!keyword && (
                  <Button type="primary" icon={<SyncOutlined />} onClick={() => setCandidatesOpen(true)}>
                    从微信添加好友 / 群聊
                  </Button>
                )}
              </Empty>
            ),
          }}
        />
      </Flex>
    )
  }

  function renderBlacklistTable() {
    const source = data?.blacklist || []
    const keyword = search.trim().toLowerCase()
    const rows: ListRow[] = source
      .filter((item) => !keyword || item.toLowerCase().includes(keyword))
      .map((value) => ({ value }))

    const columns: TableColumnsType<ListRow> = [
      {
        title: '屏蔽名称 / 前缀',
        dataIndex: 'value',
        render: (value: string) => <Typography.Text>{value}</Typography.Text>,
      },
      {
        title: '匹配方式',
        width: 120,
        render: () => <Tag>名称 / 前缀</Tag>,
      },
      {
        title: '操作',
        width: 96,
        align: 'right',
        render: (_, record) => (
          <Popconfirm
            title={`移除屏蔽项「${record.value}」？`}
            okText="移除"
            cancelText="取消"
            okButtonProps={{ danger: true }}
            onConfirm={() => removeItem('blacklist', record.value)}
          >
            <Button type="text" size="small" danger icon={<DeleteOutlined />}>
              移除
            </Button>
          </Popconfirm>
        ),
      },
    ]

    return (
      <Flex vertical gap={10}>
        <Flex wrap gap={8} align="center">
          <Input
            prefix={<SearchOutlined style={{ color: token.colorTextTertiary }} />}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="搜索黑名单..."
            allowClear
            style={{ width: 220 }}
          />
          <div style={{ flex: 1 }} />
          <Input
            value={newBl}
            onChange={(e) => setNewBl(e.target.value)}
            onPressEnter={() => addItem('blacklist')}
            placeholder="输入屏蔽名称或前缀，回车或点击添加..."
            allowClear
            style={{ width: 280 }}
          />
          <Button type="primary" icon={<PlusOutlined />} onClick={() => addItem('blacklist')}>
            添加屏蔽
          </Button>
        </Flex>
        <Table<ListRow>
          size="small"
          rowKey="value"
          columns={columns}
          dataSource={rows}
          pagination={false}
          scroll={{ y: 360 }}
          locale={{
            emptyText: (
              <Empty
                image={Empty.PRESENTED_IMAGE_SIMPLE}
                description={keyword ? '没有匹配的名单项' : '暂无屏蔽项'}
              />
            ),
          }}
        />
      </Flex>
    )
  }

  const whitelistCount = data?.whitelist?.length || 0
  const blacklistCount = data?.blacklist?.length || 0
  const activeConfig = configName ? data?.target_configs?.[configName] || EMPTY_TARGET_CONFIG : EMPTY_TARGET_CONFIG
  const bindingOptions: ListBindingOptions =
    data?.options || { my_personas: [], contact_profiles: [], custom_replies: [] }

  return (
    <Flex vertical gap={10} className="page">
      <PageHeader
        title="白名单与防扰防火墙"
        description="可从微信读取并添加好友/群聊，并为每个对象绑定「我的档案 / 预期回复规则 / 群内好友档案」，让扫描识别与生成回复更精准"
      />

      <Card size="small" styles={{ body: { padding: '10px 12px' } }}>
        <Flex vertical gap={8}>
          <Flex align="center" gap={12} wrap>
            <Switch checked={!!data?.whitelist_mode} onChange={toggleMode} />
            <Typography.Text strong>白名单模式</Typography.Text>
            <Typography.Text type="secondary">
              {data?.whitelist_mode
                ? '仅自动回复下方白名单内的指定好友 / 群聊'
                : '关闭中：将回复所有单人好友（不包含群聊），仅建议测试时使用'}
            </Typography.Text>
          </Flex>
          {data?.whitelist_mode ? (
            <Alert
              type="info"
              showIcon
              message="当前仅自动回复白名单中的好友/群聊，其他会话、服务号与黑名单均已隔离；群聊需显式加入白名单后生效。"
            />
          ) : (
            <Alert
              type="warning"
              showIcon
              message="安全提示：关闭白名单模式后将自动回复所有单人好友（群聊不参与），仅建议测试时使用，日常使用强烈建议保持开启。"
            />
          )}
        </Flex>
      </Card>

      <Card size="small" styles={{ body: { padding: 12 } }}>
        <Tabs
          activeKey={activeTab}
          onChange={(key) => {
            setActiveTab(key as ListKind)
            setSearch('')
          }}
          items={[
            {
              key: 'whitelist',
              label: (
                <Space size={6}>
                  <CheckCircleOutlined style={{ color: token.colorSuccess }} />
                  白名单
                  <Badge count={whitelistCount} showZero color="blue" overflowCount={999} />
                </Space>
              ),
              children: renderWhitelistTable(),
            },
            {
              key: 'blacklist',
              label: (
                <Space size={6}>
                  <StopOutlined style={{ color: token.colorError }} />
                  黑名单
                  <Badge count={blacklistCount} showZero color="default" overflowCount={999} />
                </Space>
              ),
              children: renderBlacklistTable(),
            },
          ]}
        />
      </Card>

      <WhitelistConfigModal
        open={!!configName}
        name={configName || ''}
        config={activeConfig}
        options={bindingOptions}
        onCancel={() => setConfigName(null)}
        onSubmit={saveTargetConfig}
      />

      <WechatCandidatesModal
        open={candidatesOpen}
        whitelist={data?.whitelist || []}
        onClose={() => setCandidatesOpen(false)}
        onAdd={addCandidate}
      />
    </Flex>
  )
}
