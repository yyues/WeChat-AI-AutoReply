import { useEffect, useState } from 'react'
import {
  Alert,
  App as AntdApp,
  Badge,
  Button,
  Card,
  Empty,
  Flex,
  Input,
  Popconfirm,
  Space,
  Switch,
  Table,
  Tabs,
  Tag,
  Typography,
  theme,
} from 'antd'
import type { TableColumnsType } from 'antd'
import {
  CheckCircleOutlined,
  DeleteOutlined,
  PlusOutlined,
  SearchOutlined,
  StopOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { errorText, get, post, put } from '../api'
import type { ListsPayload } from '../types'

type ListKind = 'whitelist' | 'blacklist'

interface ListRow {
  value: string
}

export default function WhitelistPage() {
  const { message, notification } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [data, setData] = useState<ListsPayload | null>(null)
  const [activeTab, setActiveTab] = useState<ListKind>('whitelist')
  const [search, setSearch] = useState('')
  const [newWl, setNewWl] = useState('')
  const [newBl, setNewBl] = useState('')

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
      message.warning(kind === 'whitelist' ? '请输入好友备注名' : '请输入要屏蔽的名称或前缀')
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

  async function removeItem(kind: ListKind, value: string) {
    try {
      const res = await post<ListsPayload>(`/api/lists/${kind}/remove`, { value })
      setData(res)
      message.success(kind === 'whitelist' ? `已从白名单移除：${value}` : `已移除屏蔽项：${value}`)
    } catch (e) {
      notification.error({ message: '移除失败', description: errorText(e), placement: 'topRight' })
    }
  }

  function renderList(kind: ListKind) {
    const source = kind === 'whitelist' ? data?.whitelist || [] : data?.blacklist || []
    const keyword = search.trim().toLowerCase()
    const rows: ListRow[] = source
      .filter((item) => !keyword || item.toLowerCase().includes(keyword))
      .map((value) => ({ value }))

    const columns: TableColumnsType<ListRow> = [
      {
        title: kind === 'whitelist' ? '好友备注名' : '屏蔽名称 / 前缀',
        dataIndex: 'value',
        render: (value: string) => <Typography.Text>{value}</Typography.Text>,
      },
      {
        title: '匹配方式',
        width: 120,
        render: () =>
          kind === 'whitelist' ? (
            <Tag color="blue">精确匹配</Tag>
          ) : (
            <Tag>名称 / 前缀</Tag>
          ),
      },
      {
        title: '操作',
        width: 96,
        align: 'right',
        render: (_, record) => (
          <Popconfirm
            title={kind === 'whitelist' ? `从白名单移除「${record.value}」？` : `移除屏蔽项「${record.value}」？`}
            okText="移除"
            cancelText="取消"
            okButtonProps={{ danger: true }}
            onConfirm={() => removeItem(kind, record.value)}
          >
            <Button type="text" size="small" danger icon={<DeleteOutlined />}>
              移除
            </Button>
          </Popconfirm>
        ),
      },
    ]

    const currentInput = kind === 'whitelist' ? newWl : newBl
    const setCurrentInput = kind === 'whitelist' ? setNewWl : setNewBl

    return (
      <Flex vertical gap={10}>
        <Flex wrap gap={8} align="center">
          <Input
            prefix={<SearchOutlined style={{ color: token.colorTextTertiary }} />}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder={kind === 'whitelist' ? '搜索白名单好友...' : '搜索黑名单...'}
            allowClear
            style={{ width: 220 }}
          />
          <div style={{ flex: 1 }} />
          <Input
            value={currentInput}
            onChange={(e) => setCurrentInput(e.target.value)}
            onPressEnter={() => addItem(kind)}
            placeholder={
              kind === 'whitelist'
                ? '输入好友备注名，回车或点击添加...'
                : '输入屏蔽名称或前缀，回车或点击添加...'
            }
            allowClear
            style={{ width: 280 }}
          />
          <Button type="primary" icon={<PlusOutlined />} onClick={() => addItem(kind)}>
            {kind === 'whitelist' ? '添加好友' : '添加屏蔽'}
          </Button>
        </Flex>
        <Table<ListRow>
          size="small"
          rowKey="value"
          columns={columns}
          dataSource={rows}
          pagination={false}
          scroll={{ y: 340 }}
          locale={{
            emptyText: (
              <Empty
                image={Empty.PRESENTED_IMAGE_SIMPLE}
                description={
                  keyword
                    ? '没有匹配的名单项'
                    : kind === 'whitelist'
                      ? '暂无白名单好友'
                      : '暂无屏蔽项'
                }
              />
            ),
          }}
        />
      </Flex>
    )
  }

  const whitelistCount = data?.whitelist?.length || 0
  const blacklistCount = data?.blacklist?.length || 0

  return (
    <Flex vertical gap={10} className="page">
      <PageHeader
        title="白名单与防扰防火墙"
        description="严格控制允许触发 AI 回复的联系人，物理级隔离群聊、公众号与服务号"
      />

      <Card size="small" styles={{ body: { padding: '10px 12px' } }}>
        <Flex vertical gap={8}>
          <Flex align="center" gap={12} wrap>
            <Switch checked={!!data?.whitelist_mode} onChange={toggleMode} />
            <Typography.Text strong>白名单模式</Typography.Text>
            <Typography.Text type="secondary">
              {data?.whitelist_mode
                ? '仅自动回复下方白名单内的指定好友'
                : '关闭中：将回复所有单人好友，仅建议测试时使用'}
            </Typography.Text>
          </Flex>
          {data?.whitelist_mode ? (
            <Alert
              type="info"
              showIcon
              message="当前仅自动回复白名单中的好友，群聊、服务号与黑名单均已隔离。"
            />
          ) : (
            <Alert
              type="warning"
              showIcon
              message="安全提示：关闭白名单模式后将自动回复所有单人好友（群聊识别为启发式无法 100% 拦截），日常使用强烈建议保持开启。"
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
              children: renderList('whitelist'),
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
              children: renderList('blacklist'),
            },
          ]}
        />
      </Card>
    </Flex>
  )
}
