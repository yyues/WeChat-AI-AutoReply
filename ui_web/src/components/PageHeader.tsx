import { Flex, Typography } from 'antd'

export default function PageHeader({
  title,
  description,
  extra,
}: {
  title: React.ReactNode
  description?: React.ReactNode
  extra?: React.ReactNode
}) {
  return (
    <Flex align="flex-start" justify="space-between" gap={12} wrap>
      <Flex vertical gap={2} style={{ minWidth: 0, flex: 1 }}>
        <Typography.Title level={4} style={{ margin: 0, fontWeight: 500 }}>
          {title}
        </Typography.Title>
        {description ? (
          <Typography.Text type="secondary" style={{ fontSize: 13 }}>
            {description}
          </Typography.Text>
        ) : null}
      </Flex>
      {extra ? <div style={{ flexShrink: 0 }}>{extra}</div> : null}
    </Flex>
  )
}
