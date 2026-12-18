import { useEffect, useState } from 'react'
import {
  App as AntdApp,
  Button,
  Card,
  Col,
  Flex,
  Image,
  Input,
  Row,
  Tag,
  Typography,
  Upload,
} from 'antd'
import {
  CheckCircleOutlined,
  CloseOutlined,
  PictureOutlined,
  PlayCircleOutlined,
  RobotOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { errorText, postForm } from '../api'

const TextArea = Input.TextArea

export default function SandboxPage() {
  const { message, notification } = AntdApp.useApp()
  const [sender, setSender] = useState('测试好友')
  const [msg, setMsg] = useState('在干嘛呢？晚上一起吃个饭不？')
  const [file, setFile] = useState<File | null>(null)
  const [thumb, setThumb] = useState<string | null>(null)
  const [result, setResult] = useState('')
  const [loading, setLoading] = useState(false)

  useEffect(() => {
    if (!file) {
      setThumb(null)
      return
    }
    const url = URL.createObjectURL(file)
    setThumb(url)
    return () => URL.revokeObjectURL(url)
  }, [file])

  async function run() {
    if (loading) return
    if (!msg.trim() && !file) {
      message.warning('请输入发送内容，或先附带一张测试图片！')
      return
    }
    setLoading(true)
    setResult('正在后台调用大模型生成回复，界面保持流畅响应...\n')
    try {
      const form = new FormData()
      form.append('sender', sender.trim() || '测试好友')
      form.append('message', msg)
      if (file) form.append('image', file, file.name)
      const res = await postForm<{ text: string }>('/api/sandbox', form)
      setResult(res.text)
    } catch (e) {
      const err = errorText(e)
      setResult(`请求失败：${err}`)
      notification.error({ message: '测试请求失败', description: err, placement: 'topRight' })
    } finally {
      setLoading(false)
    }
  }

  return (
    <Flex vertical gap={10} className="page" style={{ height: '100%', minHeight: 0 }}>
      <PageHeader
        title="AI 仿真测试沙盒"
        description="模拟微信好友发送文字或图片，真实调用当前引擎、Prompt 与个人知识库验证回复效果"
      />

      <Card
        size="small"
        title={
          <Flex align="center" gap={8}>
            <RobotOutlined />
            模拟微信消息
          </Flex>
        }
      >
        <Row gutter={12} align="bottom">
          <Col xs={24} md={6}>
            <Typography.Text style={{ display: 'block', marginBottom: 4 }}>好友昵称</Typography.Text>
            <Input
              value={sender}
              allowClear
              onChange={(e) => setSender(e.target.value)}
              onPressEnter={run}
            />
          </Col>
          <Col xs={24} md={18}>
            <Typography.Text style={{ display: 'block', marginBottom: 4 }}>发送内容</Typography.Text>
            <Flex gap={8}>
              <Input
                value={msg}
                allowClear
                onChange={(e) => setMsg(e.target.value)}
                onPressEnter={run}
              />
              <Button
                type="primary"
                icon={<PlayCircleOutlined />}
                loading={loading}
                onClick={run}
              >
                {loading ? '正在生成中...' : '触发 AI 拟真回复测试'}
              </Button>
            </Flex>
          </Col>
        </Row>

        <Flex wrap align="center" gap={8} style={{ marginTop: 12 }}>
          <Upload
            showUploadList={false}
            accept=".jpg,.jpeg,.png,.webp,.bmp,.gif"
            beforeUpload={(f) => {
              setFile(f as unknown as File)
              return false
            }}
          >
            <Button icon={<PictureOutlined />}>附带测试图片（可选）</Button>
          </Upload>
          <Button icon={<CloseOutlined />} onClick={() => setFile(null)}>
            清除图片
          </Button>
          {file ? (
            <Tag icon={<CheckCircleOutlined />} color="success">
              {file.name}
            </Tag>
          ) : (
            <Typography.Text type="secondary">
              未附带图片（选择本地图片可测试视觉模型看图回复）
            </Typography.Text>
          )}
        </Flex>

        {thumb && (
          <Image
            src={thumb}
            alt="测试图片预览"
            width={200}
            height={120}
            style={{ objectFit: 'contain', marginTop: 12, borderRadius: 6 }}
          />
        )}
      </Card>

      <Card
        size="small"
        title="AI 回复输出（与微信聊天效果一致）"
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
        <TextArea
          readOnly
          className="sandbox-output-area"
          value={result}
          placeholder="点击上方「触发 AI 拟真回复测试」后，在此查看真实生成结果..."
        />
      </Card>
    </Flex>
  )
}
