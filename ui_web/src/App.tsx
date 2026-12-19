import { useEffect, useMemo, useState } from 'react'
import {
  App as AntdApp,
  Button,
  ConfigProvider,
  Layout,
  Menu,
  Space,
  Tooltip,
  Typography,
  theme as antdTheme,
} from 'antd'
import zhCN from 'antd/locale/zh_CN'
import {
  BookOutlined,
  BorderOutlined,
  BulbFilled,
  BulbOutlined,
  CloseOutlined,
  HomeOutlined,
  MinusOutlined,
  RobotOutlined,
  SearchOutlined,
  SettingOutlined,
  SmileOutlined,
  TeamOutlined,
  ThunderboltOutlined,
  WechatOutlined,
} from '@ant-design/icons'
import { get } from './api'
import { buildTheme } from './theme'
import type { RouteKey } from './types'
import HomePage from './pages/HomePage'
import SettingsPage from './pages/SettingsPage'
import AnalyzePage from './pages/AnalyzePage'
import WhitelistPage from './pages/WhitelistPage'
import KnowledgeBasePage from './pages/KnowledgeBasePage'
import SandboxPage from './pages/SandboxPage'
import ProactivePage from './pages/ProactivePage'
import StickerPage from './pages/StickerPage'
import UsageNoticeModal from './components/UsageNoticeModal'
import { isUsageNoticeAcked } from './components/UsageNoticeContent'

const NAV_ITEMS: { key: RouteKey; label: string; icon: React.ReactNode }[] = [
  { key: 'home', label: '控制台', icon: <HomeOutlined /> },
  { key: 'proactive', label: '主动聊天', icon: <ThunderboltOutlined /> },
  { key: 'analyze', label: 'AI 解析', icon: <SearchOutlined /> },
  { key: 'whitelist', label: '白名单', icon: <TeamOutlined /> },
  { key: 'kb', label: '知识库', icon: <BookOutlined /> },
  { key: 'stickers', label: '表情包', icon: <SmileOutlined /> },
  { key: 'sandbox', label: '测试沙盒', icon: <RobotOutlined /> },
]

function getInitialDark(): boolean {
  const saved = localStorage.getItem('theme')
  if (saved === 'dark') return true
  if (saved === 'light') return false
  return !!(window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches)
}

function callWindow(action: 'minimize' | 'toggle_maximize' | 'close') {
  const api = (window as any).pywebview?.api
  if (api && typeof api[action] === 'function') {
    try {
      api[action]()
    } catch {
      // ignore in browser dev mode
    }
  }
}

function Shell({
  dark,
  onToggleTheme,
  route,
  setRoute,
}: {
  dark: boolean
  onToggleTheme: () => void
  route: RouteKey
  setRoute: (r: RouteKey) => void
}) {
  const { token } = antdTheme.useToken()
  const { notification } = AntdApp.useApp()
  const { Header, Sider, Content } = Layout

  useEffect(() => {
    get<{ config_error?: string | null }>('/api/health')
      .then((res) => {
        if (res.config_error) {
          notification.error({
            message: '配置文件语法异常已自动备份',
            description: <div style={{ whiteSpace: 'pre-wrap' }}>{res.config_error}</div>,
            duration: 0,
            placement: 'topRight',
          })
        }
      })
      .catch(() => {})
  }, [notification])

  const menuItems = NAV_ITEMS.map((item) => ({
    key: item.key,
    icon: item.icon,
    label: item.label,
  }))

  return (
    <Layout style={{ height: '100vh', color: token.colorText }}>
      <Header
        style={{
          height: 48,
          lineHeight: '48px',
          padding: '0 8px 0 16px',
          background: token.colorBgContainer,
          borderBottom: `1px solid ${token.colorBorderSecondary}`,
          display: 'flex',
          alignItems: 'center',
          userSelect: 'none',
        }}
      >
        <div
          className="title-drag pywebview-drag-region"
          data-tauri-drag-region="deep"
        >
          <WechatOutlined style={{ fontSize: 18, color: token.colorPrimary }} />
          <Typography.Text strong style={{ fontSize: 13 }}>
            微信 AI 回复助手
          </Typography.Text>
        </div>
        <Space size={0}>
          <Tooltip title={dark ? '切换到亮色主题' : '切换到暗色主题'}>
            <Button
              type="text"
              icon={dark ? <BulbFilled /> : <BulbOutlined />}
              aria-label={dark ? '切换到亮色主题' : '切换到暗色主题'}
              onClick={onToggleTheme}
            />
          </Tooltip>
          <Tooltip title="最小化">
            <Button
              type="text"
              icon={<MinusOutlined />}
              aria-label="最小化"
              onClick={() => callWindow('minimize')}
            />
          </Tooltip>
          <Tooltip title="最大化 / 还原">
            <Button
              type="text"
              icon={<BorderOutlined />}
              aria-label="最大化"
              onClick={() => callWindow('toggle_maximize')}
            />
          </Tooltip>
          <Tooltip title="关闭">
            <Button
              type="text"
              danger
              icon={<CloseOutlined />}
              aria-label="关闭"
              onClick={() => callWindow('close')}
            />
          </Tooltip>
        </Space>
      </Header>

      <Layout style={{ minHeight: 0 }}>
        <Sider
          width={80}
          theme="light"
          style={{
            background: token.colorBgContainer,
            borderRight: `1px solid ${token.colorBorderSecondary}`,
          }}
        >
          <div style={{ display: 'flex', flexDirection: 'column', height: '100%' }}>
            <Menu
              mode="inline"
              theme="light"
              className="rail-menu"
              selectedKeys={route === 'settings' ? [] : [route]}
              items={menuItems}
              onClick={({ key }) => setRoute(key as RouteKey)}
              style={{ flex: 1, borderInlineEnd: 'none', background: 'transparent', paddingTop: 4 }}
            />
            <div style={{ padding: '6px 0 10px' }}>
              <Menu
                mode="inline"
                theme="light"
                className="rail-menu"
                selectedKeys={route === 'settings' ? ['settings'] : []}
                items={[
                  { key: 'settings', icon: <SettingOutlined />, label: '设置' },
                ]}
                onClick={() => setRoute('settings')}
                style={{ borderInlineEnd: 'none', background: 'transparent' }}
              />
            </div>
          </div>
        </Sider>
        <Content
          style={{
            minWidth: 0,
            overflow: route === 'settings' ? 'hidden' : 'auto',
            background: token.colorBgLayout,
          }}
        >
          {route === 'home' && <HomePage />}
          {route === 'proactive' && <ProactivePage />}
          {route === 'analyze' && <AnalyzePage />}
          {route === 'whitelist' && <WhitelistPage />}
          {route === 'kb' && <KnowledgeBasePage />}
          {route === 'stickers' && <StickerPage />}
          {route === 'sandbox' && <SandboxPage />}
          {route === 'settings' && <SettingsPage />}
        </Content>
      </Layout>
    </Layout>
  )
}

export default function App() {
  const [dark, setDark] = useState(getInitialDark)
  const [route, setRoute] = useState<RouteKey>('home')
  const [noticeOpen, setNoticeOpen] = useState(() => !isUsageNoticeAcked())

  useEffect(() => {
    document.documentElement.dataset.theme = dark ? 'dark' : 'light'
    localStorage.setItem('theme', dark ? 'dark' : 'light')
  }, [dark])

  const themeConfig = useMemo(() => buildTheme(dark), [dark])

  return (
    <ConfigProvider locale={zhCN} theme={themeConfig}>
      <AntdApp>
        <Shell
          dark={dark}
          onToggleTheme={() => setDark((d) => !d)}
          route={route}
          setRoute={setRoute}
        />
        <UsageNoticeModal open={noticeOpen} onAgree={() => setNoticeOpen(false)} />
      </AntdApp>
    </ConfigProvider>
  )
}
