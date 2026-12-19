import { useEffect, useState } from 'react'
import {
  App as AntdApp,
  Button,
  Card,
  Divider,
  Flex,
  Form,
  Input,
  InputNumber,
  Space,
  Spin,
  Switch,
  Typography,
  theme,
} from 'antd'
import {
  ApiOutlined,
  AudioOutlined,
  PictureOutlined,
  SaveOutlined,
  ThunderboltOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { errorText, get, put } from '../api'
import type { EngineConfig } from '../types'

const INPUT_WIDTH = 300
const NUM_WIDTH = 120

export default function EnginePage() {
  const { message, notification } = AntdApp.useApp()
  const { token } = theme.useToken()
  const [form] = Form.useForm<EngineConfig>()
  const [loaded, setLoaded] = useState(false)
  const [saving, setSaving] = useState(false)
  const includePrefix = Form.useWatch('include_prefix', form)

  useEffect(() => {
    get<EngineConfig>('/api/engine')
      .then((cfg) => {
        form.setFieldsValue(cfg)
        setLoaded(true)
      })
      .catch((e) => {
        notification.error({ message: '加载失败', description: errorText(e), placement: 'topRight' })
      })
  }, [form, notification])

  async function save() {
    if (saving) return
    let values: EngineConfig
    try {
      values = await form.validateFields()
    } catch {
      return
    }
    setSaving(true)
    try {
      await put('/api/engine', values)
      message.success('保存成功：配置已成功写入，后台 AI 守护进程将自动应用最新设置。')
    } catch (e) {
      notification.error({ message: '保存失败', description: errorText(e), placement: 'topRight' })
    } finally {
      setSaving(false)
    }
  }

  const hintStyle = { color: token.colorTextTertiary, fontSize: 12, whiteSpace: 'nowrap' as const }

  function Hint({ children }: { children: React.ReactNode }) {
    return <span style={hintStyle}>{children}</span>
  }

  const sectionTitle = (icon: React.ReactNode, text: string) => (
    <Space size={6} style={{ marginBottom: 4 }}>
      <span style={{ color: token.colorPrimary, display: 'inline-flex' }}>{icon}</span>
      <Typography.Text strong>{text}</Typography.Text>
    </Space>
  )

  return (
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
          title="AI 引擎配置"
          description="兼容 OpenAI 标准协议，保存后后台热加载"
          extra={
            <Button
              type="primary"
              icon={<SaveOutlined />}
              loading={saving}
              disabled={!loaded}
              onClick={save}
            >
              保存所有配置并生效
            </Button>
          }
        />
      </div>

      {!loaded ? (
        <Flex justify="center" style={{ padding: 40 }}>
          <Spin />
        </Flex>
      ) : (
        <Card size="small" styles={{ body: { padding: '16px 18px 6px' } }}>
          <Form
            form={form}
            layout="horizontal"
            colon={false}
            labelCol={{ flex: '148px' }}
            labelAlign="left"
            className="engine-form"
          >
            {sectionTitle(<ApiOutlined />, '大模型通用 API 配置')}

            <Form.Item
              label="API Base URL"
              name="api_base"
              rules={[{ required: true, message: '请输入 API Base URL' }]}
            >
              <Input
                style={{ width: INPUT_WIDTH }}
                placeholder="https://api.xiaomimimo.com/v1"
                allowClear
              />
            </Form.Item>

            <Form.Item
              label="模型 ID"
              name="model"
              rules={[{ required: true, message: '请输入模型 ID' }]}
            >
              <Input
                style={{ width: INPUT_WIDTH }}
                placeholder="例如: deepseek-chat, gpt-4o-mini"
                allowClear
              />
            </Form.Item>

            <Form.Item label="API Key" name="api_key">
              <Input.Password
                style={{ width: INPUT_WIDTH }}
                placeholder="输入您的 API Key（点击右侧眼睛图标可明文核对）"
              />
            </Form.Item>

            <Form.Item label="采样温度">
              <Flex align="center" gap={12}>
                <Form.Item name="temperature" noStyle>
                  <InputNumber min={0} max={2} step={0.1} precision={2} style={{ width: NUM_WIDTH }} />
                </Form.Item>
                <Hint>建议 0.6 ~ 0.8，越高越活泼有梗，越低越严谨稳定</Hint>
              </Flex>
            </Form.Item>

            <Divider style={{ margin: '14px 0 12px' }} />

            {sectionTitle(<ThunderboltOutlined />, '回复格式与拟人行为参数')}

            <Form.Item label="AI 回复前缀">
              <Flex align="center" gap={12}>
                <Form.Item name="include_prefix" valuePropName="checked" noStyle>
                  <Switch checkedChildren="开启" unCheckedChildren="关闭" />
                </Form.Item>
                <Hint>开启后回复内容开头会自动附带下方前缀文本</Hint>
              </Flex>
            </Form.Item>

            <Form.Item label="前缀文本" name="reply_prefix">
              <Input style={{ width: INPUT_WIDTH }} disabled={!includePrefix} placeholder="[AI自动回复] " />
            </Form.Item>

            <Form.Item label="拟人回复延迟">
              <Flex align="center" gap={12}>
                <Form.Item name="reply_delay_seconds" noStyle>
                  <InputNumber
                    min={0}
                    max={10}
                    step={0.5}
                    precision={1}
                    suffix="秒"
                    style={{ width: NUM_WIDTH }}
                  />
                </Form.Item>
                <Hint>模拟真人打字思考时间，降低高频秒回机械感</Hint>
              </Flex>
            </Form.Item>

            <Form.Item label="后台巡检间隔">
              <Flex align="center" gap={12}>
                <Form.Item name="check_interval_seconds" noStyle>
                  <InputNumber
                    min={0.3}
                    max={5}
                    step={0.1}
                    precision={1}
                    suffix="秒"
                    style={{ width: NUM_WIDTH }}
                  />
                </Form.Item>
                <Hint>控制扫描微信未读红点的周期，默认 0.8 秒</Hint>
              </Flex>
            </Form.Item>

            <Form.Item label="好友图片识别">
              <Flex align="center" gap={12}>
                <Form.Item name="enable_image_vision" valuePropName="checked" noStyle>
                  <Switch checkedChildren="开启" unCheckedChildren="关闭" />
                </Form.Item>
                <Hint>自动裁图直传多模态模型，支持照片 / 表情包</Hint>
              </Flex>
            </Form.Item>

            <Form.Item label="好友语音自动转文字">
              <Flex align="center" gap={12}>
                <Form.Item name="enable_voice_to_text" valuePropName="checked" noStyle>
                  <Switch checkedChildren="开启" unCheckedChildren="关闭" />
                </Form.Item>
                <Hint>安全触发微信「转文字」后识别回复</Hint>
              </Flex>
            </Form.Item>
          </Form>
        </Card>
      )}
    </Flex>
  )
}
