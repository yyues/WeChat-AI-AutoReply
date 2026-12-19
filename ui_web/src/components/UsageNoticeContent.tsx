import { Flex, Typography, theme } from 'antd'
import {
  CloudServerOutlined,
  RobotOutlined,
  SafetyCertificateOutlined,
  WarningOutlined,
} from '@ant-design/icons'

export const USAGE_NOTICE_ACK_KEY = 'usage_notice_ack_v1'

export function isUsageNoticeAcked(): boolean {
  try {
    return localStorage.getItem(USAGE_NOTICE_ACK_KEY) === '1'
  } catch {
    return false
  }
}

export function ackUsageNotice(): void {
  try {
    localStorage.setItem(USAGE_NOTICE_ACK_KEY, '1')
  } catch {
    // 本地存储不可用时忽略，仅影响下次是否再次提示
  }
}

interface NoticeSection {
  key: string
  icon: React.ReactNode
  tone?: 'warning'
  title: string
  intro: string
  points: string[]
}

const NOTICE_SECTIONS: NoticeSection[] = [
  {
    key: 'ai',
    icon: <RobotOutlined />,
    title: 'AI 仅用于聊天回复',
    intro:
      '本应用的全部 AI 能力仅用于帮您生成微信聊天回复，不涉及聊天回复以外的任何用途。',
    points: [
      '自动回复、主动聊天、AI 解析等功能，均只读取并服务于您的微信聊天场景。',
      'AI 生成的内容可能存在错误或不妥，是否采纳、是否发送由您自行判断和决定。',
      '我们不会将您的聊天内容用于模型训练、营销或其他任何二次用途。',
    ],
  },
  {
    key: 'privacy',
    icon: <SafetyCertificateOutlined />,
    title: '不收集、不存储任何个人信息',
    intro: '本应用没有账号体系，桌面端不会收集或存储您的任何个人信息。',
    points: [
      '不收集、不保存您的微信账号、密码、通讯录、聊天记录等任何个人数据。',
      '回复时仅在您的本机读取微信本地数据库，不会将聊天数据上传至我们的服务器。',
      '您在设置中填写的配置、档案、知识库等仅保存在本机工作目录，由您自行掌控和删除。',
    ],
  },
  {
    key: 'upload',
    icon: <CloudServerOutlined />,
    title: '不上报任何数据至服务器',
    intro: '本应用不包含任何统计、埋点或遥测，不会向我们的服务器上报任何数据。',
    points: [
      '除生成回复或解析时，必要的聊天内容会发送至您自行配置的大模型 API 外，不会向任何其他服务器传输数据。',
      '发送至大模型服务的数据受对应服务商的隐私政策约束，请自行选择可信赖的服务商。',
      '应用没有云端账号、远程日志或数据同步功能，您的使用情况不会被回传。',
    ],
  },
  {
    key: 'risk',
    icon: <WarningOutlined />,
    tone: 'warning',
    title: '使用风险提示',
    intro: '请在使用前充分了解以下风险，并自行判断是否继续使用。',
    points: [
      '本应用通过读取微信本地数据库并进行自动化操作，可能违反《微信软件许可及服务协议》，存在账号被限制或封禁的风险。',
      'AI 生成的回复可能存在事实错误或表达不当，请勿用于违法违规、欺诈、骚扰或侵权等用途。',
      '使用本应用产生的一切后果由使用者自行承担，请遵守当地法律法规，并在合规前提下审慎使用。',
    ],
  },
]

export default function UsageNoticeContent({ compact = false }: { compact?: boolean }) {
  const { token } = theme.useToken()

  return (
    <Flex vertical gap={compact ? 12 : 16}>
      {NOTICE_SECTIONS.map((section) => (
        <div key={section.key}>
          <Flex align="center" gap={8} style={{ marginBottom: 6 }}>
            <span
              style={{
                color: section.tone === 'warning' ? token.colorWarning : token.colorPrimary,
                fontSize: 15,
                display: 'inline-flex',
              }}
            >
              {section.icon}
            </span>
            <Typography.Text strong style={{ fontSize: compact ? 13 : 14 }}>
              {section.title}
            </Typography.Text>
          </Flex>
          <Typography.Paragraph
            style={{
              margin: '0 0 4px',
              fontSize: 13,
              lineHeight: 1.7,
              color: token.colorTextSecondary,
            }}
          >
            {section.intro}
          </Typography.Paragraph>
          <Flex vertical gap={4}>
            {section.points.map((point) => (
              <Flex key={point} align="flex-start" gap={6}>
                <span style={{ color: token.colorTextTertiary, lineHeight: '21px' }}>·</span>
                <Typography.Text style={{ fontSize: 13, lineHeight: '21px' }}>{point}</Typography.Text>
              </Flex>
            ))}
          </Flex>
        </div>
      ))}
    </Flex>
  )
}
