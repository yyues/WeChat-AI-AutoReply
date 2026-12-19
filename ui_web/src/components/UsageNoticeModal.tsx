import { useEffect, useState } from 'react'
import { Button, Checkbox, Divider, Flex, Modal, Typography, theme } from 'antd'
import { SafetyCertificateOutlined } from '@ant-design/icons'
import UsageNoticeContent, { ackUsageNotice } from './UsageNoticeContent'

function exitApp() {
  const api = (window as any).pywebview?.api
  if (api && typeof api.close === 'function') {
    try {
      api.close()
    } catch {
      // 浏览器开发模式下忽略
    }
  }
}

export default function UsageNoticeModal({
  open,
  review = false,
  onClose,
  onAgree,
}: {
  open: boolean
  review?: boolean
  onClose?: () => void
  onAgree?: () => void
}) {
  const { token } = theme.useToken()
  const [checked, setChecked] = useState(false)

  useEffect(() => {
    if (open) setChecked(false)
  }, [open])

  function agree() {
    ackUsageNotice()
    onAgree?.()
  }

  return (
    <Modal
      open={open}
      centered
      width={660}
      title={
        <Flex align="center" gap={8}>
          <SafetyCertificateOutlined style={{ color: token.colorPrimary }} />
          <span>使用声明</span>
        </Flex>
      }
      closable={review}
      maskClosable={false}
      keyboard={false}
      onCancel={review ? onClose : undefined}
      footer={
        review ? (
          <Button type="primary" onClick={onClose}>
            我知道了
          </Button>
        ) : (
          <Flex align="center" justify="space-between" gap={12} wrap>
            <Button type="text" onClick={exitApp} style={{ paddingInline: 0 }}>
              暂不使用，退出应用
            </Button>
            <Flex align="center" gap={12}>
              <Checkbox checked={checked} onChange={(e) => setChecked(e.target.checked)}>
                我已阅读并同意上述声明
              </Checkbox>
              <Button type="primary" disabled={!checked} onClick={agree}>
                同意并开始使用
              </Button>
            </Flex>
          </Flex>
        )
      }
    >
      <Typography.Paragraph
        style={{ margin: '4px 0 12px', fontSize: 13, lineHeight: 1.7, color: token.colorTextSecondary }}
      >
        欢迎使用微信 AI 回复助手。开始前请仔细阅读以下声明：本应用仅用于聊天回复，不收集、不存储、不上报您的任何个人信息。
      </Typography.Paragraph>
      <div style={{ maxHeight: '52vh', overflowY: 'auto', paddingRight: 4 }}>
        <UsageNoticeContent compact />
      </div>
      {!review && (
        <>
          <Divider style={{ margin: '12px 0' }} />
          <Typography.Text style={{ fontSize: 12, color: token.colorTextTertiary }}>
            点击「同意并开始使用」即表示您已阅读并理解上述全部内容，自愿承担使用本应用的相关风险。
          </Typography.Text>
        </>
      )}
    </Modal>
  )
}
