import { useEffect, useState } from 'react'
import {
  App as AntdApp,
  Button,
  Card,
  Col,
  Divider,
  Flex,
  Form,
  Input,
  InputNumber,
  Row,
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
          title="AI 引擎与回复行为设置"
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
        <Card size="small" styles={{ body: { padding: 14 } }}>
          <Form form={form} layout="vertical" className="compact-form">
            <Space size={6} style={{ marginBottom: 8 }}>
              <ApiOutlined style={{ color: token.colorPrimary }} />
              <Typography.Text strong>大模型通用 API 配置</Typography.Text>
            </Space>

            <Row gutter={12}>
              <Col xs={24} md={12}>
                <Form.Item
                  label="API Base URL"
                  name="api_base"
                  rules={[{ required: true, message: '请输入 API Base URL' }]}
                >
                  <Input
                    placeholder="例如: https://api.xiaomimimo.com/v1 或 https://api.deepseek.com/v1"
                    allowClear
                  />
                </Form.Item>
              </Col>
              <Col xs={24} md={12}>
                <Form.Item
                  label="模型 ID (Model)"
                  name="model"
                  rules={[{ required: true, message: '请输入模型 ID' }]}
                >
                  <Input
                    placeholder="例如: mimo-v2.6-flash, deepseek-chat, gpt-4o-mini"
                    allowClear
                  />
                </Form.Item>
              </Col>
              <Col xs={24} md={12}>
                <Form.Item label="API Key" name="api_key">
                  <Input.Password placeholder="输入您的 API Key（点击右侧眼睛图标可明文核对）" />
                </Form.Item>
              </Col>
              <Col xs={24} md={12}>
                <Form.Item
                  label="采样温度 (Temp)"
                  name="temperature"
                  extra="建议 0.6 ~ 0.8，越高越活泼有梗，越低越严谨稳定"
                >
                  <InputNumber min={0} max={2} step={0.1} precision={2} style={{ width: 140 }} />
                </Form.Item>
              </Col>
            </Row>

            <Divider style={{ margin: '6px 0 10px' }} />

            <Space size={6} style={{ marginBottom: 8 }}>
              <ThunderboltOutlined style={{ color: token.colorPrimary }} />
              <Typography.Text strong>回复格式与拟人行为参数</Typography.Text>
            </Space>

            <Row gutter={12}>
              <Col xs={24} md={6}>
                <Form.Item label="AI 回复前缀" name="include_prefix" valuePropName="checked">
                  <Switch checkedChildren="开启" unCheckedChildren="关闭" />
                </Form.Item>
              </Col>
              <Col xs={24} md={18}>
                <Form.Item label="前缀文本" name="reply_prefix">
                  <Input disabled={!includePrefix} placeholder="[AI自动回复] " />
                </Form.Item>
              </Col>
              <Col xs={24} md={12}>
                <Form.Item
                  label="拟人回复延迟 (秒)"
                  name="reply_delay_seconds"
                  extra="模拟真人打字思考时间，降低高频秒回机械感"
                >
                  <InputNumber min={0} max={10} step={0.5} precision={1} style={{ width: 140 }} />
                </Form.Item>
              </Col>
              <Col xs={24} md={12}>
                <Form.Item
                  label="后台巡检间隔 (秒)"
                  name="check_interval_seconds"
                  extra="控制扫描微信未读红点的周期，默认 0.8 秒"
                >
                  <InputNumber min={0.3} max={5} step={0.1} precision={1} style={{ width: 140 }} />
                </Form.Item>
              </Col>
              <Col xs={24} md={12}>
                <Form.Item
                  label={
                    <Space size={4}>
                      <PictureOutlined />
                      好友图片识别
                    </Space>
                  }
                  name="enable_image_vision"
                  valuePropName="checked"
                  extra="自动裁图直传多模态模型，支持照片 / 表情包"
                  style={{ marginBottom: 0 }}
                >
                  <Switch checkedChildren="开启" unCheckedChildren="关闭" />
                </Form.Item>
              </Col>
              <Col xs={24} md={12}>
                <Form.Item
                  label={
                    <Space size={4}>
                      <AudioOutlined />
                      好友语音自动转文字
                    </Space>
                  }
                  name="enable_voice_to_text"
                  valuePropName="checked"
                  extra="安全触发微信「转文字」后识别回复"
                  style={{ marginBottom: 0 }}
                >
                  <Switch checkedChildren="开启" unCheckedChildren="关闭" />
                </Form.Item>
              </Col>
            </Row>
          </Form>
        </Card>
      )}
    </Flex>
  )
}
