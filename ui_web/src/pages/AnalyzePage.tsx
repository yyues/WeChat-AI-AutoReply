import { useEffect, useRef, useState } from 'react'
import {
  Alert,
  App as AntdApp,
  Button,
  Card,
  Collapse,
  Flex,
  Form,
  Input,
  Progress,
  Segmented,
  Select,
  Space,
  Table,
  Tag,
  Tooltip,
  Typography,
  theme,
} from 'antd'
import type { TableColumnsType } from 'antd'
import {
  ControlOutlined,
  ReloadOutlined,
  RobotOutlined,
  UnorderedListOutlined,
  UserOutlined,
  WarningOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { errorText, get, post } from '../api'
import type {
  AnalyzeBatchItem,
  AnalyzeBatchStatus,
  AnalyzePayload,
  AnalyzeStatus,
} from '../types'

const TextArea = Input.TextArea

interface AnalyzeForm {
  friend: string
  batch_friends: string[]
  time_range: string
  prompt: string
}

const BATCH_STATUS_META: Record<string, { color: string; label: string }> = {
  pending: { color: 'default', label: '排队中' },
  running: { color: 'processing', label: '解析中' },
  ok: { color: 'success', label: '已完成' },
  error: { color: 'error', label: '失败' },
  skipped: { color: 'default', label: '未执行' },
  interrupted: { color: 'warning', label: '已中断' },
}

function fmtElapsed(sec?: number): string {
  const s = Number(sec || 0)
  if (s <= 0) return '—'
  if (s < 60) return `${s.toFixed(0)} 秒`
  const m = Math.floor(s / 60)
  const r = Math.round(s % 60)
  return `${m} 分 ${r} 秒`
}

function fmtTime(ts?: number): string {
  if (!ts) return '—'
  return new Date(ts * 1000).toLocaleTimeString('zh-CN', { hour12: false })
}

export default function AnalyzePage() {
  const { message, notification } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [form] = Form.useForm<AnalyzeForm>()
  const friendValue = Form.useWatch('friend', form)
  const [mode, setMode] = useState<'single' | 'batch'>('single')
  const [cfg, setCfg] = useState<AnalyzePayload | null>(null)
  const [quick, setQuick] = useState<string | undefined>(undefined)
  const [busy, setBusy] = useState(false)
  const [statusText, setStatusText] = useState('待选择好友/群聊并解析聊天记录')
  const [statusState, setStatusState] = useState('')
  const [batch, setBatch] = useState<AnalyzeBatchStatus | null>(null)
  const [batchStarting, setBatchStarting] = useState(false)
  const pollingRef = useRef(false)
  const batchPollingRef = useRef(false)
  const prevBatchBusy = useRef<boolean | null>(null)

  useEffect(() => {
    get<AnalyzePayload>('/api/analyze')
      .then((res) => {
        setCfg(res)
        form.setFieldsValue({
          friend: res.friend || '',
          time_range: res.time_range,
          prompt: res.prompt,
        })
        setBusy(res.busy)
        setStatusText(res.status_text || '待选择好友/群聊并解析聊天记录')
        setStatusState(res.status || '')
      })
      .catch((e) => {
        notification.error({ message: '加载失败', description: errorText(e), placement: 'topRight' })
      })
    get<AnalyzeBatchStatus>('/api/analyze/batch/status')
      .then((st) => {
        prevBatchBusy.current = st.busy
        setBatch(st)
      })
      .catch(() => {})
  }, [form, notification])

  useEffect(() => {
    if (!busy) return
    const poll = async () => {
      if (pollingRef.current) return
      pollingRef.current = true
      try {
        const st = await get<AnalyzeStatus>('/api/analyze/status')
        setStatusText(st.message || '')
        if (!st.busy) {
          setBusy(false)
          setStatusState(st.status || '')
          get<AnalyzePayload>('/api/analyze')
            .then(setCfg)
            .catch(() => {})
          if (st.status === 'ok') {
            notification.success({
              message: '已自动完善联系人档案',
              description: st.message,
              placement: 'topRight',
              duration: 5,
            })
          } else if (st.status === 'error') {
            notification.error({
              message: '解析失败',
              description: st.message || '解析失败',
              placement: 'topRight',
              duration: 0,
            })
          }
        }
      } catch {
        // keep polling on transient errors
      } finally {
        pollingRef.current = false
      }
    }
    poll()
    const timer = window.setInterval(poll, 1000)
    return () => window.clearInterval(timer)
  }, [busy, notification])

  useEffect(() => {
    if (!batch?.busy) return
    const poll = async () => {
      if (batchPollingRef.current) return
      batchPollingRef.current = true
      try {
        const st = await get<AnalyzeBatchStatus>('/api/analyze/batch/status')
        setBatch(st)
      } catch {
        // keep polling on transient errors
      } finally {
        batchPollingRef.current = false
      }
    }
    const timer = window.setInterval(poll, 1000)
    return () => window.clearInterval(timer)
  }, [batch?.busy])

  useEffect(() => {
    if (!batch) return
    const was = prevBatchBusy.current
    prevBatchBusy.current = batch.busy
    if (was === true && !batch.busy) {
      get<AnalyzePayload>('/api/analyze')
        .then(setCfg)
        .catch(() => {})
      if ((batch.failed || 0) > 0) {
        notification.warning({
          message: '批量解析完成（部分失败）',
          description: batch.message,
          placement: 'topRight',
          duration: 6,
        })
      } else {
        notification.success({
          message: '批量解析完成',
          description: batch.message,
          placement: 'topRight',
          duration: 5,
        })
      }
    }
  }, [batch, notification])

  const batchBusy = !!batch?.busy

  async function runAnalyze() {
    if (busy) return
    if (batchBusy) {
      message.warning('正在批量解析中，请等待当前批次完成或稍后再试。')
      return
    }
    let values: Partial<AnalyzeForm>
    try {
      values = await form.validateFields(['friend'])
    } catch {
      return
    }
    const friend = String(values.friend || '').trim()
    if (!friend) {
      message.warning('请先填写要解析的好友备注名！')
      return
    }
    setBusy(true)
    setStatusState('')
    try {
      await post('/api/analyze', {
        friend,
        time_range: form.getFieldValue('time_range'),
        prompt: form.getFieldValue('prompt'),
      })
      const st = await get<AnalyzeStatus>('/api/analyze/status')
      setStatusText(st.message || '正在解析聊天记录，请稍候...')
    } catch (e) {
      setBusy(false)
      notification.error({ message: '提示', description: errorText(e), placement: 'topRight' })
    }
  }

  async function runBatchAnalyze() {
    if (batchBusy || batchStarting) return
    if (busy) {
      message.warning('正在单独解析聊天记录，请等待完成或稍后再试。')
      return
    }
    let values: Partial<AnalyzeForm>
    try {
      values = await form.validateFields(['batch_friends'])
    } catch {
      return
    }
    const friends = Array.from(
      new Set((values.batch_friends || []).map((f) => String(f || '').trim()).filter(Boolean)),
    )
    if (friends.length === 0) {
      message.warning('请至少选择或填写一个要解析的好友/群聊！')
      return
    }
    setBatchStarting(true)
    try {
      await post('/api/analyze/batch', {
        friends,
        time_range: form.getFieldValue('time_range'),
        prompt: form.getFieldValue('prompt'),
      })
      const st = await get<AnalyzeBatchStatus>('/api/analyze/batch/status')
      prevBatchBusy.current = true
      setBatch(st)
    } catch (e) {
      notification.error({ message: '提示', description: errorText(e), placement: 'topRight' })
    } finally {
      setBatchStarting(false)
    }
  }

  function resetPrompt() {
    if (cfg) form.setFieldValue('prompt', cfg.default_prompt)
  }

  const displayStatus =
    statusState === 'error' && statusText && !statusText.startsWith('解析失败')
      ? `解析失败：${statusText}`
      : statusText

  const singleStateTag =
    busy ? (
      <Tag color="processing">解析中</Tag>
    ) : statusState === 'ok' ? (
      <Tag color="success">已完成</Tag>
    ) : statusState === 'error' ? (
      <Tag color="error">失败</Tag>
    ) : (
      <Tag>待开始</Tag>
    )

  const resume = cfg?.resume
  const resumeMatched = !!(
    resume?.available &&
    resume.friend &&
    String(friendValue || '').trim() === resume.friend
  )

  const batchPercent = (() => {
    if (!batch || !batch.total) return 0
    const partial = batch.busy && batch.current ? 0.5 : 0
    return Math.min(100, Math.round(((batch.done + partial) / batch.total) * 100))
  })()

  const batchColumns: TableColumnsType<AnalyzeBatchItem> = [
    {
      title: '好友 / 群聊',
      dataIndex: 'friend',
      width: 170,
      render: (v: string) => <span style={{ fontWeight: 500 }}>{v}</span>,
    },
    {
      title: '状态',
      dataIndex: 'status',
      width: 96,
      render: (v: string) => {
        const meta = BATCH_STATUS_META[v] || { color: 'default', label: v || '未知' }
        return <Tag color={meta.color}>{meta.label}</Tag>
      },
    },
    {
      title: '当前阶段',
      dataIndex: 'stage',
      width: 130,
      render: (v: string, row) => (
        <Space size={4}>
          <span>{v || '—'}</span>
          {(row.stalls?.length || 0) > 0 && (
            <Tooltip
              title={`该阶段曾停留超过 ${batch?.stall_threshold ?? 60} 秒，已记录（共 ${row.stalls?.length} 次），展开查看`}
            >
              <WarningOutlined style={{ color: token.colorWarning }} />
            </Tooltip>
          )}
        </Space>
      ),
    },
    {
      title: '提示信息',
      dataIndex: 'message',
      ellipsis: true,
      render: (v: string) => (
        <span title={v} style={{ color: token.colorTextSecondary }}>
          {v || '—'}
        </span>
      ),
    },
    {
      title: '耗时',
      dataIndex: 'elapsed',
      width: 92,
      align: 'right',
      render: (v: number, row) =>
        row.status === 'pending' ? (
          <span style={{ color: token.colorTextTertiary }}>—</span>
        ) : (
          <span style={{ color: token.colorTextSecondary }}>{fmtElapsed(v)}</span>
        ),
    },
  ]

  return (
    <Flex vertical gap={12} className="page">
      <PageHeader
        title="AI 解析"
        description="读取本地微信聊天记录，AI 自动提取对方基本信息、注意事项与关键事件节点，并自动写入/更新知识库中的联系人档案"
      />

      <Form form={form} layout="vertical" className="compact-form">
        <Flex vertical gap={12}>
          <Card
            size="small"
            title={
              <Space size={8}>
                <ControlOutlined style={{ color: token.colorPrimary }} />
                <span>解析配置</span>
              </Space>
            }
          >
            <Flex align="center" gap={10} wrap style={{ marginBottom: 10 }}>
              <Typography.Text style={{ width: 88 }}>解析时间范围</Typography.Text>
              <Form.Item name="time_range" noStyle>
                <Select
                  style={{ width: 200 }}
                  options={(cfg?.ranges || []).map((r) => ({ label: r.label, value: r.key }))}
                />
              </Form.Item>
              <Typography.Text type="secondary" style={{ fontSize: 12, whiteSpace: 'nowrap' }}>
                按时间范围分页读取本地微信数据库并自动分段总结（需 PC 微信已登录并可解密数据库）
              </Typography.Text>
            </Flex>

            <Collapse
              size="small"
              ghost
              items={[
                {
                  key: 'prompt',
                  forceRender: true,
                  label: (
                    <Typography.Text type="secondary">
                      解析提示词（支持 {'{friend}'} 占位符，保存后热生效；留空使用默认提示词）
                    </Typography.Text>
                  ),
                  extra: (
                    <Button
                      size="small"
                      icon={<ReloadOutlined />}
                      onClick={(e) => {
                        e.stopPropagation()
                        resetPrompt()
                      }}
                    >
                      恢复默认
                    </Button>
                  ),
                  children: (
                    <Form.Item name="prompt" style={{ marginBottom: 0 }}>
                      <TextArea
                        rows={8}
                        className="mono-area"
                        placeholder="留空则使用默认聊天记录解析提示词..."
                      />
                    </Form.Item>
                  ),
                },
              ]}
            />
          </Card>

          <Card size="small">
            <Flex justify="space-between" align="center" gap={12} wrap style={{ marginBottom: 12 }}>
              <Segmented
                value={mode}
                onChange={(v) => setMode(v as 'single' | 'batch')}
                options={[
                  { label: '单人解析', value: 'single', icon: <UserOutlined /> },
                  { label: '批量解析', value: 'batch', icon: <UnorderedListOutlined /> },
                ]}
              />
              <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                {mode === 'single'
                  ? '解析单个好友/群聊，失败时自动保留断点可续跑'
                  : '按顺序逐个解析多个好友/群聊，实时展示进度并记录停滞阶段'}
              </Typography.Text>
            </Flex>

            {mode === 'single' ? (
              <Flex vertical gap={10}>
                {resumeMatched && !busy && resume && (
                  <Alert
                    type="info"
                    showIcon
                    message={
                      `已保存上次解析【${resume.friend}】的进度：已完成 ${resume.done}/${resume.total || '-'} 段摘要` +
                      (resume.merge_done ? `、${resume.merge_done} 组合并摘要` : '') +
                      '；点击下方按钮将从断点继续，无需从头重跑。'
                    }
                  />
                )}
                <Flex gap={10} wrap align="flex-start">
                  <Form.Item
                    label="好友/群聊备注名"
                    name="friend"
                    style={{ flex: 1, minWidth: 260, marginBottom: 0 }}
                    rules={[
                      { required: true, whitespace: true, message: '请先填写要解析的好友备注名！' },
                    ]}
                  >
                    <Input
                      placeholder="需与微信好友/群聊备注名一致，例如：好友A"
                      allowClear
                      onPressEnter={runAnalyze}
                    />
                  </Form.Item>
                  <Form.Item label="白名单快选" style={{ width: 220, marginBottom: 0 }}>
                    <Select
                      value={quick}
                      placeholder="（从白名单快选）"
                      allowClear
                      options={(cfg?.whitelist || []).map((n) => ({ label: n, value: n }))}
                      onChange={(v) => {
                        setQuick(undefined)
                        if (v) form.setFieldValue('friend', v)
                      }}
                    />
                  </Form.Item>
                </Flex>

                <Flex align="center" gap={12} wrap>
                  <Button
                    type="primary"
                    icon={<RobotOutlined />}
                    loading={busy}
                    disabled={batchBusy}
                    onClick={runAnalyze}
                  >
                    {busy
                      ? '正在解析聊天记录...'
                      : resumeMatched
                        ? '继续上次解析并更新档案'
                        : 'AI 解析并更新档案'}
                  </Button>
                  <Space size={8}>
                    {singleStateTag}
                    <Typography.Text
                      type={statusState === 'error' ? 'danger' : 'secondary'}
                      style={{ fontSize: 12 }}
                    >
                      {displayStatus}
                    </Typography.Text>
                  </Space>
                </Flex>
              </Flex>
            ) : (
              <Flex vertical gap={10}>
                <div>
                  <Flex justify="space-between" align="center" style={{ marginBottom: 4 }}>
                    <Typography.Text>
                      批量对象（好友/群聊备注名，可从白名单多选，或直接输入后回车添加）
                    </Typography.Text>
                    <Space size={4}>
                      <Button
                        size="small"
                        disabled={batchBusy || !(cfg?.whitelist || []).length}
                        onClick={() => form.setFieldValue('batch_friends', cfg?.whitelist || [])}
                      >
                        全选白名单
                      </Button>
                      <Button
                        size="small"
                        disabled={batchBusy}
                        onClick={() => form.setFieldValue('batch_friends', [])}
                      >
                        清空
                      </Button>
                    </Space>
                  </Flex>
                  <Form.Item
                    name="batch_friends"
                    style={{ marginBottom: 0 }}
                    rules={[
                      {
                        validator: async (_, value) => {
                          const list = (value || []).map((x: string) => String(x || '').trim()).filter(Boolean)
                          if (list.length === 0) {
                            throw new Error('请至少选择或填写一个要解析的好友/群聊！')
                          }
                        },
                      },
                    ]}
                  >
                    <Select
                      mode="tags"
                      disabled={batchBusy}
                      placeholder="从白名单多选，或直接输入备注名后回车（支持一次添加多个）"
                      tokenSeparators={[',', '，', '、', ';', '；']}
                      options={(cfg?.whitelist || []).map((n) => ({ label: n, value: n }))}
                      allowClear
                    />
                  </Form.Item>
                </div>

                <Flex align="center" gap={12} wrap>
                  <Button
                    type="primary"
                    icon={<UnorderedListOutlined />}
                    loading={batchStarting || batchBusy}
                    disabled={busy}
                    onClick={runBatchAnalyze}
                  >
                    {batchBusy ? '批量解析进行中...' : '开始批量解析'}
                  </Button>
                  <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                    {busy
                      ? '当前有单人解析任务进行中，请先等待其完成'
                      : batch?.message || '解析会自动更新联系人档案，无需手工保存'}
                  </Typography.Text>
                </Flex>

                {batch && batch.items.length > 0 && (
                  <div>
                    <Flex justify="space-between" align="center" style={{ marginBottom: 6 }}>
                      <Space size={8}>
                        <Typography.Text strong>实时进度</Typography.Text>
                        {batch.busy ? (
                          <Tag color="processing">解析中</Tag>
                        ) : (
                          <Tag>已结束</Tag>
                        )}
                        <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                          {batch.done}/{batch.total}
                        </Typography.Text>
                      </Space>
                      <Space size={12}>
                        <Typography.Text type="success" style={{ fontSize: 12 }}>
                          成功 {batch.ok}
                        </Typography.Text>
                        <Typography.Text type="danger" style={{ fontSize: 12 }}>
                          失败 {batch.failed}
                        </Typography.Text>
                        <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                          停滞记录 {batch.stall_log.length}
                        </Typography.Text>
                      </Space>
                    </Flex>
                    <Progress
                      percent={batchPercent}
                      status={batch.busy ? 'active' : batch.failed > 0 ? 'exception' : 'success'}
                      showInfo={false}
                      size="small"
                    />
                    {batch.stall_log.length > 0 && (
                      <Alert
                        type="warning"
                        showIcon
                        style={{ marginTop: 8 }}
                        message={`检测到 ${batch.stall_log.length} 次阶段停留过久（超过 ${batch.stall_threshold} 秒），已写入记录，可展开对应条目查看`}
                      />
                    )}
                    <Table<AnalyzeBatchItem>
                      className="flat-table"
                      size="small"
                      style={{ marginTop: 10 }}
                      rowKey="friend"
                      columns={batchColumns}
                      dataSource={batch.items}
                      pagination={false}
                      scroll={{ y: 300 }}
                      expandable={{
                        rowExpandable: (record) =>
                          (record.history?.length || 0) + (record.stalls?.length || 0) > 0,
                        expandedRowRender: (record) => (
                          <Flex vertical gap={10} style={{ padding: '4px 8px' }}>
                            <div>
                              <Typography.Text
                                type="secondary"
                                style={{ fontSize: 12, display: 'block', marginBottom: 4 }}
                              >
                                阶段记录
                              </Typography.Text>
                              <Flex vertical gap={4}>
                                {(record.history || []).map((h, i) => (
                                  <Flex key={i} align="baseline" gap={8}>
                                    <span
                                      style={{
                                        fontFamily: 'monospace',
                                        fontSize: 11,
                                        color: token.colorTextTertiary,
                                        minWidth: 62,
                                      }}
                                    >
                                      {fmtTime(h.at)}
                                    </span>
                                    <Typography.Text style={{ fontSize: 12 }}>
                                      {h.stage}
                                    </Typography.Text>
                                    <Typography.Text
                                      type="secondary"
                                      style={{ fontSize: 12 }}
                                      ellipsis={{ tooltip: h.message }}
                                    >
                                      {h.message}
                                    </Typography.Text>
                                  </Flex>
                                ))}
                              </Flex>
                            </div>
                            {(record.stalls?.length || 0) > 0 && (
                              <div>
                                <Typography.Text
                                  type="warning"
                                  style={{ fontSize: 12, display: 'block', marginBottom: 4 }}
                                >
                                  停滞记录
                                </Typography.Text>
                                <Flex vertical gap={4}>
                                  {(record.stalls || []).map((s, i) => (
                                    <Flex key={i} align="baseline" gap={8}>
                                      <span
                                        style={{
                                          fontFamily: 'monospace',
                                          fontSize: 11,
                                          color: token.colorTextTertiary,
                                          minWidth: 62,
                                        }}
                                      >
                                        {fmtTime(s.at)}
                                      </span>
                                      <Typography.Text type="warning" style={{ fontSize: 12 }}>
                                        阶段「{s.stage}」停留 {fmtElapsed(s.seconds)}
                                      </Typography.Text>
                                      <Typography.Text
                                        type="secondary"
                                        style={{ fontSize: 12 }}
                                        ellipsis={{ tooltip: s.message }}
                                      >
                                        {s.message}
                                      </Typography.Text>
                                    </Flex>
                                  ))}
                                </Flex>
                              </div>
                            )}
                          </Flex>
                        ),
                      }}
                    />
                  </div>
                )}
              </Flex>
            )}
          </Card>
        </Flex>
      </Form>
    </Flex>
  )
}
