import { useEffect, useRef, useState } from 'react'
import {
  App as AntdApp,
  Avatar,
  Badge,
  Button,
  Card,
  Checkbox,
  Flex,
  Space,
  Tooltip,
  Typography,
  theme,
} from 'antd'
import {
  DeleteOutlined,
  EyeInvisibleOutlined,
  EyeOutlined,
  FileTextOutlined,
  PauseCircleOutlined,
  PlayCircleOutlined,
  PushpinOutlined,
  ReloadOutlined,
  RobotOutlined,
  WechatOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { errorText, post } from '../api'
import type { ActionResult, Status } from '../types'

type BadgeStatus = 'success' | 'processing' | 'default' | 'error' | 'warning'

function badgeOf(state?: string): BadgeStatus {
  if (state === 'ok') return 'success'
  if (state === 'error') return 'error'
  if (state === 'paused') return 'warning'
  return 'default'
}

export default function HomePage() {
  const { message, notification } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [status, setStatus] = useState<Status | null>(null)
  const [logs, setLogs] = useState('')
  const [autoScroll, setAutoScroll] = useState(true)
  const [busyAction, setBusyAction] = useState<string | null>(null)
  const logRef = useRef<HTMLDivElement>(null)
  const prevPausedRef = useRef(false)

  useEffect(() => {
    const es = new EventSource('/api/stream')
    es.onmessage = (ev) => {
      try {
        const msg = JSON.parse(ev.data)
        if (msg.type === 'logs') {
          setLogs((prev) => {
            const next = msg.reset ? msg.data || '' : prev + (msg.data || '')
            return next.length > 500000 ? next.slice(next.length - 300000) : next
          })
        } else if (msg.type === 'status') {
          setStatus(msg.data)
        }
      } catch {
        // ignore malformed events
      }
    }
    return () => es.close()
  }, [])

  useEffect(() => {
    if (autoScroll && logRef.current) {
      logRef.current.scrollTop = logRef.current.scrollHeight
    }
  }, [logs, autoScroll])

  useEffect(() => {
    if (!status) return
    const paused = !!status.bot_paused
    if (paused && !prevPausedRef.current) {
      notification.warning({
        message: '自动回复已暂停',
        description:
          '检测到微信在 AI 运行期间被最小化，还原窗口或点击「隐藏微信至离屏」即可恢复。',
        key: 'bot-paused',
        placement: 'topRight',
      })
    }
    prevPausedRef.current = paused
  }, [status, notification])

  function showResult(r: ActionResult) {
    if (!r || !r.level) return
    const title = r.title || '提示'
    const content = r.content || ''
    if (r.level === 'error') {
      notification.error({ message: title, description: content || undefined, placement: 'topRight' })
    } else if (r.level === 'warning') {
      notification.warning({ message: title, description: content || undefined, placement: 'topRight' })
    } else if (r.level === 'success') {
      message.success(content ? `${title}：${content}` : title)
    } else if (r.level === 'info') {
      message.info(content ? `${title}：${content}` : title)
    }
  }

  async function runAction(kind: 'start' | 'stop' | 'restart' | 'offscreen' | 'shortcut') {
    const endpoints: Record<string, string> = {
      start: '/api/bot/start',
      stop: '/api/bot/stop',
      restart: '/api/bot/restart',
      offscreen: '/api/wechat/toggle-offscreen',
      shortcut: '/api/desktop-shortcut',
    }
    if (kind === 'start' || kind === 'stop' || kind === 'restart') {
      if (busyAction) return
      setBusyAction(kind)
    }
    try {
      const r = await post<ActionResult>(endpoints[kind])
      showResult(r)
    } catch (e) {
      notification.error({ message: '操作失败', description: errorText(e), placement: 'topRight' })
    } finally {
      if (kind === 'start' || kind === 'stop' || kind === 'restart') setBusyAction(null)
    }
  }

  async function openLog() {
    try {
      const r = await post<ActionResult>('/api/logs/open')
      showResult(r)
    } catch (e) {
      notification.error({ message: '打开失败', description: errorText(e), placement: 'topRight' })
    }
  }

  async function clearLogs() {
    try {
      await post('/api/logs/clear')
    } catch (e) {
      notification.error({ message: '清空失败', description: errorText(e), placement: 'topRight' })
    }
  }

  const wxState = status?.wx_state || 'idle'
  const botState = status?.bot_state || 'idle'
  const wxText = status?.wx_text || '检测中...'
  const botText = status?.bot_text || '检测中...'
  const colorOf = (s: string) =>
    s === 'ok'
      ? token.colorSuccess
      : s === 'error'
        ? token.colorError
        : s === 'paused'
          ? token.colorWarning
          : token.colorTextTertiary
  const botTip =
    botState === 'idle'
      ? '启动前请将微信左侧消息列表滑至顶层，防止消息识别不到'
      : botState === 'paused'
        ? '微信已被最小化，AI 暂缓抓图回复；还原窗口或点击「隐藏微信至离屏」即可恢复。'
        : ''

  const statusItem = (
    icon: React.ReactNode,
    title: string,
    state: string,
    text: string,
  ) => (
    <Flex align="center" gap={10} style={{ minWidth: 0 }}>
      <Avatar
        size={32}
        shape="square"
        icon={icon}
        style={{ backgroundColor: token.colorPrimaryBg, color: token.colorPrimary, flexShrink: 0 }}
      />
      <Flex vertical style={{ minWidth: 0 }}>
        <Typography.Text strong style={{ fontSize: 13, lineHeight: '20px' }}>
          {title}
        </Typography.Text>
        <Badge
          status={badgeOf(state)}
          text={
            <Typography.Text
              style={{ color: colorOf(state), fontSize: 13, lineHeight: '20px' }}
              ellipsis
            >
              {text}
            </Typography.Text>
          }
        />
      </Flex>
    </Flex>
  )

  const botNode = statusItem(<RobotOutlined />, 'AI 守护进程', botState, botText)

  return (
    <Flex vertical gap={10} className="page" style={{ height: '100%', minHeight: 0 }}>
      <PageHeader
        title="控制台与实时监控"
        description="实时监测微信客户端连接、AI 后台守护进程与消息自动回复流水"
      />

      <Flex gap={10} align="stretch">
        <Card
          size="small"
          style={{ flex: 1, minWidth: 0 }}
          styles={{ body: { padding: '10px 12px' } }}
        >
          {statusItem(<WechatOutlined />, '微信客户端', wxState, wxText)}
        </Card>
        <Card
          size="small"
          style={{ flex: 1, minWidth: 0 }}
          styles={{ body: { padding: '10px 12px' } }}
        >
          {botTip ? <Tooltip title={botTip}>{botNode}</Tooltip> : botNode}
        </Card>
      </Flex>

      <Flex wrap align="center" justify="space-between" gap={8} style={{ padding: '0 2px' }}>
        <Space wrap size={8}>
          <Button
            type="primary"
            icon={<PlayCircleOutlined />}
            loading={busyAction === 'start'}
            disabled={!!busyAction && busyAction !== 'start'}
            onClick={() => runAction('start')}
          >
            启动 AI 自动回复
          </Button>
          <Button
            icon={<PauseCircleOutlined />}
            loading={busyAction === 'stop'}
            disabled={!!busyAction && busyAction !== 'stop'}
            onClick={() => runAction('stop')}
          >
            停止守护
          </Button>
          <Button
            icon={<ReloadOutlined />}
            loading={busyAction === 'restart'}
            disabled={!!busyAction && busyAction !== 'restart'}
            onClick={() => runAction('restart')}
          >
            重启服务
          </Button>
          <Button
            icon={status?.wx_offscreen ? <EyeOutlined /> : <EyeInvisibleOutlined />}
            onClick={() => runAction('offscreen')}
          >
            {status?.wx_offscreen ? '召唤微信回桌面' : '隐藏微信至离屏'}
          </Button>
        </Space>
        <Button icon={<PushpinOutlined />} onClick={() => runAction('shortcut')}>
          生成桌面快捷方式
        </Button>
      </Flex>

      <Card
        size="small"
        style={{ flex: 1, minHeight: 0, display: 'flex', flexDirection: 'column' }}
        styles={{
          body: {
            flex: 1,
            minHeight: 0,
            display: 'flex',
            flexDirection: 'column',
            gap: 8,
            padding: 12,
          },
        }}
      >
        <Flex justify="space-between" align="center" gap={12} wrap>
          <Flex vertical gap={0}>
            <Space size={6}>
              <FileTextOutlined style={{ color: token.colorPrimary }} />
              <Typography.Text strong>实时运行日志</Typography.Text>
            </Space>
            <Typography.Text type="secondary" style={{ fontSize: 12 }}>
              实时记录未读红点捕获、好友消息与 AI 回复详情
            </Typography.Text>
          </Flex>
          <Space wrap size={8}>
            <Checkbox checked={autoScroll} onChange={(e) => setAutoScroll(e.target.checked)}>
              自动滚动
            </Checkbox>
            <Button icon={<FileTextOutlined />} onClick={openLog}>
              打开日志文件
            </Button>
            <Button icon={<DeleteOutlined />} onClick={clearLogs}>
              清空日志
            </Button>
          </Space>
        </Flex>
        <div className="log-viewer" ref={logRef}>
          {logs}
        </div>
      </Card>
    </Flex>
  )
}
