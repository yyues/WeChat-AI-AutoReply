import { useEffect, useRef, useState } from 'react'
import {
  Alert,
  App as AntdApp,
  Button,
  Card,
  Col,
  Flex,
  Form,
  Input,
  Row,
  Select,
  Space,
  Typography,
  theme,
} from 'antd'
import { ReloadOutlined, RobotOutlined } from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { errorText, get, post } from '../api'
import type { AnalyzePayload, AnalyzeStatus } from '../types'

const TextArea = Input.TextArea

interface AnalyzeForm {
  friend: string
  time_range: string
  prompt: string
}

export default function AnalyzePage() {
  const { message, notification } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [form] = Form.useForm<AnalyzeForm>()
  const friendValue = Form.useWatch('friend', form)
  const [cfg, setCfg] = useState<AnalyzePayload | null>(null)
  const [quick, setQuick] = useState<string | undefined>(undefined)
  const [busy, setBusy] = useState(false)
  const [statusText, setStatusText] = useState('待选择好友/群聊并解析聊天记录')
  const [statusState, setStatusState] = useState('')
  const pollingRef = useRef(false)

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

  async function runAnalyze() {
    if (busy) return
    let values: AnalyzeForm
    try {
      values = await form.validateFields()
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
        time_range: values.time_range,
        prompt: values.prompt,
      })
      const st = await get<AnalyzeStatus>('/api/analyze/status')
      setStatusText(st.message || '正在解析聊天记录，请稍候...')
    } catch (e) {
      setBusy(false)
      notification.error({ message: '提示', description: errorText(e), placement: 'topRight' })
    }
  }

  function resetPrompt() {
    if (cfg) form.setFieldValue('prompt', cfg.default_prompt)
  }

  const displayStatus =
    statusState === 'error' && statusText && !statusText.startsWith('解析失败')
      ? `解析失败：${statusText}`
      : statusText

  const resume = cfg?.resume
  const resumeMatched = !!(
    resume?.available &&
    resume.friend &&
    String(friendValue || '').trim() === resume.friend
  )

  return (
    <Flex vertical gap={10} className="page">
      <PageHeader
        title="AI 解析 · 自动完善联系人档案与关键事件"
        description="读取本地微信聊天记录，AI 自动提取对方基本信息、注意事项与关键事件节点，并自动写入/更新知识库中的联系人档案（无需手工保存）；如需微调请到「聊天 Prompt」页"
      />

      <Card
        size="small"
        title={
          <Space>
            <RobotOutlined style={{ color: token.colorPrimary }} />
            解析聊天记录 · 自动更新知识库联系人档案
          </Space>
        }
      >
        <Typography.Paragraph type="secondary" style={{ marginBottom: 8 }}>
          输入或从白名单选择好友/群聊，按所选时间范围自动读取本地微信数据库的历史聊天记录，记录较长时会自动分段总结，最终结构化合并写入知识库「联系人档案-名称」受管文档。
        </Typography.Paragraph>

        <Form form={form} layout="vertical" className="compact-form">
          {resumeMatched && !busy && resume && (
            <Alert
              type="info"
              showIcon
              style={{ marginBottom: 10 }}
              message={
                `已保存上次解析【${resume.friend}】的进度：已完成 ${resume.done}/${resume.total || '-'} 段摘要` +
                (resume.merge_done ? `、${resume.merge_done} 组合并摘要` : '') +
                '；点击下方按钮将从断点继续，无需从头重跑。'
              }
            />
          )}
          <Row gutter={12}>
            <Col flex="auto">
              <Form.Item
                label="好友/群聊备注名"
                name="friend"
                rules={[{ required: true, whitespace: true, message: '请先填写要解析的好友备注名！' }]}
              >
                <Input placeholder="需与微信好友/群聊备注名一致，例如：好友A" allowClear />
              </Form.Item>
            </Col>
            <Col flex="220px">
              <Form.Item label="白名单快选">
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
            </Col>
          </Row>

          <Form.Item
            label="解析时间范围"
            name="time_range"
            extra="按时间范围分页读取本地微信数据库并自动分段总结，无需选择文件（需 PC 微信已登录并可解密数据库）"
          >
            <Select
              style={{ width: 180 }}
              options={(cfg?.ranges || []).map((r) => ({ label: r.label, value: r.key }))}
            />
          </Form.Item>

          <Flex justify="space-between" align="center" style={{ marginBottom: 4 }}>
            <Typography.Text>解析提示词（支持 {'{friend}'} 占位符，保存后热生效）</Typography.Text>
            <Button size="small" icon={<ReloadOutlined />} onClick={resetPrompt}>
              恢复默认
            </Button>
          </Flex>
          <Form.Item name="prompt" style={{ marginBottom: 12 }}>
            <TextArea rows={7} placeholder="留空则使用默认聊天记录解析提示词..." />
          </Form.Item>

          <Flex align="center" gap={12} wrap>
            <Button type="primary" icon={<RobotOutlined />} loading={busy} onClick={runAnalyze}>
              {busy
                ? '正在解析聊天记录...'
                : resumeMatched
                  ? '继续上次解析并更新档案'
                  : 'AI 解析并更新档案'}
            </Button>
            <Typography.Text
              type={statusState === 'error' ? 'danger' : 'secondary'}
              style={{ flex: 1, minWidth: 200 }}
            >
              {displayStatus}
            </Typography.Text>
          </Flex>
        </Form>
      </Card>
    </Flex>
  )
}
