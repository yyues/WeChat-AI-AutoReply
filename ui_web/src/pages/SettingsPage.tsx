import { useState } from 'react'
import { Layout, Menu, Typography, theme } from 'antd'
import {
  ApiOutlined,
  ContactsOutlined,
  IdcardOutlined,
  MessageOutlined,
  SafetyCertificateOutlined,
} from '@ant-design/icons'
import EnginePage from './EnginePage'
import MyProfilePage from './MyProfilePage'
import ContactProfilePage from './ContactProfilePage'
import CustomReplyPage from './CustomReplyPage'
import UsageNoticePage from './UsageNoticePage'
import type { SettingsTabKey } from '../types'

const SETTINGS_MENU = [
  {
    key: 'engine',
    icon: <ApiOutlined />,
    label: 'AI 引擎配置',
  },
  {
    type: 'group' as const,
    label: '聊天 Prompt 配置',
    children: [
      { key: 'my-profile', icon: <IdcardOutlined />, label: '我的档案' },
      { key: 'contact-profile', icon: <ContactsOutlined />, label: '联系人档案' },
      { key: 'custom-reply', icon: <MessageOutlined />, label: '自定义回复' },
    ],
  },
  {
    type: 'group' as const,
    label: '关于与声明',
    children: [
      { key: 'usage-notice', icon: <SafetyCertificateOutlined />, label: '使用声明' },
    ],
  },
]

export default function SettingsPage() {
  const { token } = theme.useToken()
  const [tab, setTab] = useState<SettingsTabKey>('engine')
  const { Sider, Content } = Layout

  return (
    <Layout style={{ height: '100%', background: 'transparent' }}>
      <Sider
        width={200}
        theme="light"
        style={{
          background: token.colorBgContainer,
          borderRight: `1px solid ${token.colorBorderSecondary}`,
          overflow: 'auto',
        }}
      >
        <div style={{ padding: '16px 16px 10px' }}>
          <Typography.Title level={5} style={{ margin: 0, fontWeight: 500 }}>
            设置
          </Typography.Title>
        </div>
        <Menu
          mode="inline"
          theme="light"
          selectedKeys={[tab]}
          items={SETTINGS_MENU}
          onClick={({ key }) => setTab(key as SettingsTabKey)}
          style={{ borderInlineEnd: 'none', background: 'transparent', padding: '0 8px 12px' }}
        />
      </Sider>
      <Content style={{ minWidth: 0, overflow: 'auto' }}>
        {tab === 'engine' && <EnginePage />}
        {tab === 'my-profile' && <MyProfilePage />}
        {tab === 'contact-profile' && <ContactProfilePage />}
        {tab === 'custom-reply' && <CustomReplyPage />}
        {tab === 'usage-notice' && <UsageNoticePage />}
      </Content>
    </Layout>
  )
}
