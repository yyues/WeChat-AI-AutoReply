import { useState } from 'react'
import { Alert, Button, Card, Flex, Typography, theme } from 'antd'
import { SafetyCertificateOutlined } from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import UsageNoticeContent, { isUsageNoticeAcked } from '../components/UsageNoticeContent'
import UsageNoticeModal from '../components/UsageNoticeModal'

export default function UsageNoticePage() {
  const { token } = theme.useToken()
  const [reviewOpen, setReviewOpen] = useState(false)
  const acked = isUsageNoticeAcked()

  return (
    <>
      <Flex vertical gap={10} className="page">
        <div
          style={{
            position: 'sticky',
            top: 0,
            zIndex: 10,
            background: token.colorBgLayout,
            paddingBottom: 4,
          }}
        >
          <PageHeader
            title="使用声明"
            description="AI 仅用于聊天回复 · 不收集任何个人信息 · 不上报任何数据"
            extra={
              <Button icon={<SafetyCertificateOutlined />} onClick={() => setReviewOpen(true)}>
                查看声明弹窗
              </Button>
            }
          />
        </div>

        <Alert
          type={acked ? 'success' : 'warning'}
          showIcon
          message={
            acked
              ? '您已阅读并同意本使用声明'
              : '您尚未确认本使用声明，下次启动应用时会再次弹出提示'
          }
        />

        <Card size="small" style={{ maxWidth: 860 }} styles={{ body: { padding: '16px 18px' } }}>
          <UsageNoticeContent />
        </Card>

        <Typography.Text type="secondary" style={{ fontSize: 12 }}>
          本声明适用于「微信 AI 回复助手」桌面端。如您不同意上述内容，请停止使用本应用。
        </Typography.Text>
      </Flex>

      <UsageNoticeModal open={reviewOpen} review onClose={() => setReviewOpen(false)} />
    </>
  )
}
