import { useEffect, useMemo, useRef, useState } from 'react'
import {
  Alert,
  App as AntdApp,
  Button,
  Card,
  Checkbox,
  Collapse,
  Empty,
  Flex,
  Image,
  Input,
  Select,
  Space,
  Spin,
  Tag,
  Tooltip,
  Typography,
  Upload,
} from 'antd'
import {
  CheckCircleOutlined,
  ClearOutlined,
  CloseOutlined,
  PictureOutlined,
  PlayCircleOutlined,
  ReloadOutlined,
  RobotOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { errorText, get, post, postForm } from '../api'
import type {
  ListsPayload,
  SandboxDiagnostics,
  SandboxInspectPayload,
  SandboxRunPayload,
  SandboxRunResponse,
  SandboxStickerDiagnostics,
  SandboxTurnInput,
} from '../types'

const TextArea = Input.TextArea
const { Text } = Typography

interface TargetOption {
  value: string
  label: string
  name: string
  username: string
  kindHint: '' | 'friend' | 'group'
}

interface ChatMessage {
  id: string
  role: 'user' | 'assistant' | 'system'
  text: string
  hasImage?: boolean
  segments?: string[]
  diagnostics?: SandboxDiagnostics
  sticker?: SandboxStickerDiagnostics | null
  blocked?: boolean
  createdAt: string
}

function newId(): string {
  return `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`
}

function nowTime(): string {
  return new Date().toLocaleTimeString('zh-CN', { hour12: false })
}

/** Sandbox targets are strictly limited to whitelist entries; never scan WeChat contacts. */
function buildTargetOptions(lists: ListsPayload | null): TargetOption[] {
  const out: TargetOption[] = []
  for (const raw of lists?.whitelist || []) {
    const name = (raw || '').trim()
    if (!name) continue
    const cfg = lists?.target_configs?.[name]
    const username = (cfg?.username || '').trim()
    const kindHint: '' | 'friend' | 'group' = cfg?.kind === 'group' ? 'group' : cfg?.kind === 'friend' ? 'friend' : ''
    const skills = Array.isArray(cfg?.skills) ? cfg!.skills : []
    const labelParts = ['白名单']
    if (kindHint) labelParts.push(kindHint === 'group' ? '群聊' : '好友')
    if (skills.length > 0) labelParts.push(`技能${skills.length}`)
    out.push({
      value: `whitelist:${name}`,
      label: `${name}（${labelParts.join(' · ')}）`,
      name,
      username,
      kindHint,
    })
  }
  return out
}

export default function SandboxPage() {
  const { message, notification, modal } = AntdApp.useApp()
  const [lists, setLists] = useState<ListsPayload | null>(null)
  const [loadingTargets, setLoadingTargets] = useState(false)
  const [selectedValue, setSelectedValue] = useState('')
  const [inspectData, setInspectData] = useState<SandboxInspectPayload | null>(null)
  const [inspecting, setInspecting] = useState(false)
  const [inspectError, setInspectError] = useState('')
  const [force, setForce] = useState(false)
  const [messages, setMessages] = useState<ChatMessage[]>([])
  const [inputMsg, setInputMsg] = useState('')
  const [groupSpeaker, setGroupSpeaker] = useState('群成员')
  const [file, setFile] = useState<File | null>(null)
  const [thumb, setThumb] = useState<string | null>(null)
  const [sending, setSending] = useState(false)
  const inspectSeq = useRef(0)

  const allOptions = useMemo(() => buildTargetOptions(lists), [lists])
  const selectOptions = useMemo(
    () => allOptions.map((o) => ({ value: o.value, label: o.label })),
    [allOptions],
  )
  const selectedOption: TargetOption | null = useMemo(
    () => allOptions.find((o) => o.value === selectedValue) || null,
    [selectedValue, allOptions],
  )
  const isGroup = selectedOption?.kindHint === 'group' || !!inspectData?.target.is_group
  const whitelistEmpty = !!lists && allOptions.length === 0

  useEffect(() => {
    if (!file) {
      setThumb(null)
      return
    }
    const url = URL.createObjectURL(file)
    setThumb(url)
    return () => URL.revokeObjectURL(url)
  }, [file])

  async function loadTargets() {
    setLoadingTargets(true)
    try {
      const l = await get<ListsPayload>('/api/lists')
      setLists(l)
      const names = (l.whitelist || []).map((s) => (s || '').trim()).filter(Boolean)
      setSelectedValue((prev) => {
        const prevName = prev.startsWith('whitelist:') ? prev.slice('whitelist:'.length) : ''
        if (prevName && names.includes(prevName)) return prev
        return names.length > 0 ? `whitelist:${names[0]}` : ''
      })
    } catch (e) {
      notification.error({
        message: '读取白名单对象失败',
        description: errorText(e),
        placement: 'topRight',
      })
    } finally {
      setLoadingTargets(false)
    }
  }

  async function doInspect(option: TargetOption) {
    const seq = ++inspectSeq.current
    setInspecting(true)
    setInspectError('')
    try {
      const res = await post<SandboxInspectPayload>('/api/sandbox/inspect', {
        name: option.name,
        username: option.username || undefined,
        kindHint: option.kindHint || undefined,
      })
      if (seq !== inspectSeq.current) return
      setInspectData(res)
    } catch (e) {
      if (seq !== inspectSeq.current) return
      setInspectError(errorText(e))
      setInspectData(null)
    } finally {
      if (seq === inspectSeq.current) setInspecting(false)
    }
  }

  useEffect(() => {
    void loadTargets()
  }, [])

  useEffect(() => {
    if (loadingTargets) return
    const opt = allOptions.find((o) => o.value === selectedValue)
    if (opt) void doInspect(opt)
  }, [selectedValue, allOptions, loadingTargets])

  function handleChangeTarget(value: string) {
    const apply = () => {
      inspectSeq.current++
      setSelectedValue(value)
      setMessages([])
      setInputMsg('')
      setFile(null)
      setForce(false)
      setInspectData(null)
      setInspectError('')
      setInspecting(false)
    }
    if (messages.length > 0) {
      modal.confirm({
        title: '切换测试对象',
        content: '切换后当前沙盒内的多轮测试对话会被清空，是否继续？',
        okText: '切换',
        cancelText: '取消',
        onOk: apply,
      })
    } else {
      apply()
    }
  }

  function clearConversation() {
    if (messages.length === 0) return
    modal.confirm({
      title: '清空沙盒对话',
      content: '将清空当前沙盒内的多轮测试对话，不会影响真实微信聊天记录与配置。',
      okText: '清空',
      okButtonProps: { danger: true },
      cancelText: '取消',
      onOk: () => {
        setMessages([])
        setInputMsg('')
      },
    })
  }

  async function send() {
    if (sending) return
    const opt = selectedOption
    if (!opt) {
      message.warning('请先在白名单中选择要调试的对象')
      return
    }
    if (!inputMsg.trim() && !file) {
      message.warning('请输入发送内容，或先附带一张测试图片！')
      return
    }
    const turns: SandboxTurnInput[] = messages
      .filter((m) => m.role === 'user' || m.role === 'assistant')
      .map((m) => ({
        role: m.role as 'user' | 'assistant',
        text: m.text,
        has_image: m.role === 'user' ? !!m.hasImage : false,
      }))
    const payload: SandboxRunPayload = {
      name: opt.name,
      username: opt.username || undefined,
      kindHint: opt.kindHint || undefined,
      message: inputMsg,
      groupSpeaker: isGroup ? groupSpeaker : undefined,
      turns,
      useDbHistory: true,
      force,
    }
    setSending(true)
    try {
      const form = new FormData()
      form.append('payload', JSON.stringify(payload))
      if (file) form.append('image', file, file.name)
      const res = await postForm<SandboxRunResponse>('/api/sandbox', form)
      if (res.diagnostics) {
        const d = res.diagnostics
        setInspectData((prev) => (prev ? { ...prev, target: d.target, gate: d.gate, config: d.config } : prev))
      }
      if (res.blocked || res.error) {
        const reason = res.blocked
          ? res.blocked_reason || '真实机器人不会回复该消息'
          : res.error || 'AI 请求失败'
        setMessages((prev) => [
          ...prev,
          { id: newId(), role: 'system', text: reason, blocked: !!res.blocked, createdAt: nowTime() },
        ])
        return
      }
      const userMsg: ChatMessage = {
        id: newId(),
        role: 'user',
        text: inputMsg,
        hasImage: !!file,
        createdAt: nowTime(),
      }
      const aiMsg: ChatMessage = {
        id: newId(),
        role: 'assistant',
        text: res.final_reply || res.reply,
        segments: res.segments || [],
        diagnostics: res.diagnostics,
        sticker: res.sticker,
        createdAt: nowTime(),
      }
      setMessages((prev) => [...prev, userMsg, aiMsg])
      setInputMsg('')
      setFile(null)
    } catch (e) {
      const err = errorText(e)
      setMessages((prev) => [
        ...prev,
        { id: newId(), role: 'system', text: `请求失败：${err}`, createdAt: nowTime() },
      ])
      notification.error({ message: '测试请求失败', description: err, placement: 'topRight' })
    } finally {
      setSending(false)
    }
  }

  function renderMessage(m: ChatMessage) {
    if (m.role === 'system') {
      return (
        <Alert
          key={m.id}
          type={m.blocked ? 'warning' : 'error'}
          showIcon
          message={m.blocked ? '真实链路拦截（未调用 AI）' : '测试失败'}
          description={m.text}
        />
      )
    }
    if (m.role === 'user') {
      return (
        <Flex key={m.id} justify="flex-end">
          <div className="sandbox-bubble sandbox-bubble-user">
            {m.text ? <div className="sandbox-bubble-text">{m.text}</div> : null}
            {m.hasImage ? (
              <div style={{ marginTop: m.text ? 6 : 0 }}>
                <Tag icon={<PictureOutlined />} color="blue" style={{ marginInlineEnd: 0 }}>
                  附带图片
                </Tag>
              </div>
            ) : null}
            <div className="sandbox-bubble-meta">{m.createdAt}</div>
          </div>
        </Flex>
      )
    }
    const d = m.diagnostics
    const cfg = d?.config
    const st = m.sticker
    const diagItems = d
      ? [
          {
            key: 'diag',
            label: '诊断详情（目标 / 门禁 / 生效配置 / 历史）',
            children: (
              <pre className="sandbox-prompt-pre">
                {JSON.stringify(
                  {
                    target: d.target,
                    gate: d.gate,
                    config: d.config,
                    history: d.history,
                  },
                  null,
                  2,
                )}
              </pre>
            ),
          },
          {
            key: 'prompt',
            label: `实际送入模型的 System Prompt（${d.prompt.system_chars} 字）`,
            children: <pre className="sandbox-prompt-pre">{d.prompt.system_prompt}</pre>,
          },
        ]
      : []
    return (
      <Flex key={m.id} justify="flex-start">
        <div className="sandbox-bubble sandbox-bubble-ai">
          <div className="sandbox-bubble-text">{m.text || '（空回复）'}</div>
          {m.segments && m.segments.length > 0 ? (
            <div style={{ marginTop: 6 }}>
              <Text type="secondary" style={{ fontSize: 12 }}>
                {m.segments.length > 1 ? `真实发送：将分 ${m.segments.length} 条消息依次发送` : '真实发送：单条消息'}
              </Text>
              {m.segments.length > 1 ? (
                <Flex vertical gap={4} style={{ marginTop: 4 }}>
                  {m.segments.map((seg, idx) => (
                    <span key={idx} className="sandbox-segment-preview">
                      {idx + 1}. {seg}
                    </span>
                  ))}
                </Flex>
              ) : null}
            </div>
          ) : null}
          {st?.tag ? (
            <div style={{ marginTop: 6 }}>
              <Tag color={st.would_send ? 'green' : 'default'} style={{ marginInlineEnd: 0 }}>
                表情包：{st.tag}
                {st.matched_name ? ` → ${st.matched_name}` : '（未匹配）'} ·{' '}
                {st.would_send ? '真实链路可发送' : '真实链路不发送'}
              </Tag>
            </div>
          ) : null}
          {d?.empty_reply ? (
            <div style={{ marginTop: 6 }}>
              <Tag color="warning" style={{ marginInlineEnd: 0 }}>
                AI 空回复，真实场景不会发送
              </Tag>
            </div>
          ) : null}
          {d && cfg ? (
            <>
              <div className="sandbox-bubble-meta">
                <span>耗时 {(d.elapsed ?? 0).toFixed(2)}s</span>
                <span>
                  历史：真实 {d.history.db_count} 条 + 往轮 {d.history.sandbox_turns} 条
                </span>
                <span>技能：{cfg.skills.loaded.length ? cfg.skills.loaded.join('、') : '未启用'}</span>
                <span>我的档案：{cfg.my_persona.name}</span>
                <span>
                  联系人档案：{cfg.contact_profile.found ? cfg.contact_profile.name : '未找到'}
                </span>
                <span>
                  知识库：
                  {cfg.knowledge_base.enabled
                    ? `${cfg.knowledge_base.mode || '启用'} / 命中 ${cfg.knowledge_base.hits}`
                    : '已关闭'}
                </span>
                <span>
                  自定义规则：
                  {cfg.custom_replies.matched.length
                    ? cfg.custom_replies.matched.join('、')
                    : '未命中'}
                </span>
              </div>
              {diagItems.length > 0 ? (
                <Collapse size="small" ghost items={diagItems} style={{ marginTop: 4 }} />
              ) : null}
            </>
          ) : null}
          <div className="sandbox-bubble-meta">{m.createdAt}</div>
        </div>
      </Flex>
    )
  }

  const gate = inspectData?.gate
  const cfgInfo = inspectData?.config
  const histInfo = inspectData?.history
  const targetInfo = inspectData?.target
  const targetLineParts: string[] = []
  if (targetInfo) {
    if (targetInfo.username) targetLineParts.push(`用户名：${targetInfo.username}`)
    if (targetInfo.remark) targetLineParts.push(`备注：${targetInfo.remark}`)
    if (targetInfo.nick_name) targetLineParts.push(`昵称：${targetInfo.nick_name}`)
    if (targetInfo.send_name) targetLineParts.push(`发送搜索名：${targetInfo.send_name}`)
    if (targetInfo.is_group) targetLineParts.push('类型：群聊')
    if (targetInfo.error) targetLineParts.push(`解析说明：${targetInfo.error}`)
  }

  return (
    <Flex vertical gap={10} className="page" style={{ height: '100%', minHeight: 0 }}>
      <PageHeader
        title="AI 仿真测试沙盒"
        description="仅可选择白名单中的对象进行多轮仿真测试；自动注入该对象真实聊天记录，并展示实际生效的档案 / 技能 / 规则（不会扫描微信联系人列表）"
      />

      <Card
        size="small"
        title={
          <Flex align="center" gap={8}>
            <RobotOutlined />
            测试对象与生效配置
          </Flex>
        }
        extra={
          <Space size={6}>
            <Tooltip title="刷新白名单对象">
              <Button
                size="small"
                icon={<ReloadOutlined />}
                loading={loadingTargets}
                onClick={() => void loadTargets()}
              />
            </Tooltip>
            <Button
              size="small"
              icon={<ClearOutlined />}
              onClick={clearConversation}
              disabled={messages.length === 0}
            >
              清空对话
            </Button>
          </Space>
        }
      >
        <Flex wrap align="center" gap={8}>
          <Select
            style={{ width: 340 }}
            showSearch
            optionFilterProp="label"
            value={selectedOption ? selectedValue : undefined}
            placeholder={whitelistEmpty ? '白名单为空，请先添加白名单对象' : '选择白名单对象进行调试'}
            loading={loadingTargets}
            disabled={whitelistEmpty}
            options={selectOptions}
            onChange={handleChangeTarget}
          />
          {gate && (
            <Tag color={gate.would_reply ? 'success' : 'error'} style={{ marginInlineEnd: 0 }}>
              {gate.would_reply
                ? '真实链路：会回复'
                : `真实链路：不会回复 · ${gate.reason || '门禁拦截'}`}
            </Tag>
          )}
          {inspecting && (
            <Flex align="center" gap={6}>
              <Spin size="small" />
              <Text type="secondary" style={{ fontSize: 12 }}>
                正在读取配置与真实聊天记录...
              </Text>
            </Flex>
          )}
        </Flex>

        {whitelistEmpty && (
          <Alert
            style={{ marginTop: 10 }}
            type="info"
            showIcon
            message="当前白名单为空"
            description="测试沙盒只允许调试白名单中的对象，且不会扫描微信联系人列表。请先在「白名单」页手动输入好友备注名 / 群名并添加，再回来测试。"
          />
        )}
        {inspectError && (
          <Alert
            style={{ marginTop: 10 }}
            type="error"
            showIcon
            message="读取测试对象诊断失败"
            description={inspectError}
          />
        )}

        {inspectData && gate && cfgInfo && (
          <Spin spinning={inspecting}>
            <div style={{ marginTop: 10 }}>
              {gate.warnings.length > 0 && (
                <Alert
                  type="warning"
                  showIcon
                  style={{ marginBottom: 8 }}
                  message="配置提示"
                  description={
                    <div>
                      {gate.warnings.map((w, i) => (
                        <div key={i}>· {w}</div>
                      ))}
                    </div>
                  }
                />
              )}
              {!gate.would_reply && (
                <Alert
                  type="warning"
                  showIcon
                  style={{ marginBottom: 8 }}
                  message="真实机器人当前不会回复该对象"
                  description={
                    <span>
                      {gate.reason || '不满足白名单/黑名单门禁'}。如仍想验证该白名单对象的 Prompt / 技能效果，可在下方勾选「忽略门禁强制测试」。
                    </span>
                  }
                />
              )}
              <Flex wrap gap={6} align="center">
                <Tag color="purple" style={{ marginInlineEnd: 0 }}>
                  我的档案：{cfgInfo.my_persona.name}
                  {cfgInfo.my_persona.bound ? `（绑定「${cfgInfo.my_persona.bound}」）` : ''}
                </Tag>
                {cfgInfo.my_persona.missing_binding && (
                  <Tag color="red" style={{ marginInlineEnd: 0 }}>
                    绑定缺失：{cfgInfo.my_persona.missing_binding}
                  </Tag>
                )}
                {cfgInfo.contact_profile.found ? (
                  <Tag color="blue" style={{ marginInlineEnd: 0 }}>
                    联系人档案：{cfgInfo.contact_profile.name}
                    {cfgInfo.contact_profile.is_default ? '（默认）' : ''} · 事件{' '}
                    {cfgInfo.contact_profile.event_count} 条
                  </Tag>
                ) : (
                  <Tag color="warning" style={{ marginInlineEnd: 0 }}>
                    联系人档案：未找到（默认人设）
                  </Tag>
                )}
                {cfgInfo.skills.configured.length === 0 ? (
                  <Tag style={{ marginInlineEnd: 0 }}>专属技能：未绑定</Tag>
                ) : (
                  <>
                    {cfgInfo.skills.loaded.map((name) => (
                      <Tag key={`skill-${name}`} color="green" style={{ marginInlineEnd: 0 }}>
                        技能：{name}
                      </Tag>
                    ))}
                    {cfgInfo.skills.missing.map((name) => (
                      <Tag key={`skill-miss-${name}`} color="red" style={{ marginInlineEnd: 0 }}>
                        技能缺失：{name}
                      </Tag>
                    ))}
                  </>
                )}
                <Tag color={cfgInfo.custom_replies.bound_only ? 'gold' : 'default'} style={{ marginInlineEnd: 0 }}>
                  自定义回复：
                  {cfgInfo.custom_replies.bound_only
                    ? `仅绑定 ${cfgInfo.custom_replies.bound_names.join('、') || '（空）'}`
                    : `全部启用规则（${cfgInfo.custom_replies.enabled_total} 条）`}
                </Tag>
                {cfgInfo.custom_replies.matched.length > 0 && (
                  <Tag color="green" style={{ marginInlineEnd: 0 }}>
                    命中规则：{cfgInfo.custom_replies.matched.join('、')}
                  </Tag>
                )}
                {(targetInfo?.is_group ||
                  cfgInfo.member_profiles.configured.length > 0 ||
                  cfgInfo.member_profiles.included.length > 0) && (
                  <Tag color="cyan" style={{ marginInlineEnd: 0 }}>
                    群成员档案：
                    {cfgInfo.member_profiles.included.length > 0
                      ? cfgInfo.member_profiles.included.join('、')
                      : cfgInfo.member_profiles.configured.length > 0
                        ? '已配置但未注入'
                        : '未配置'}
                  </Tag>
                )}
                <Tag
                  color={cfgInfo.stickers.global_enabled && cfgInfo.stickers.target_enabled ? 'green' : 'default'}
                  style={{ marginInlineEnd: 0 }}
                >
                  表情包：全局{cfgInfo.stickers.global_enabled ? '开启' : '关闭'} · 该对象
                  {cfgInfo.stickers.target_enabled ? '允许' : '关闭'} · 可用{' '}
                  {cfgInfo.stickers.available_total}
                </Tag>
                <Tag color={cfgInfo.knowledge_base.enabled ? 'blue' : 'default'} style={{ marginInlineEnd: 0 }}>
                  知识库：
                  {cfgInfo.knowledge_base.enabled
                    ? `启用 · 文档 ${cfgInfo.knowledge_base.enabled_docs} 篇`
                    : '已关闭'}
                </Tag>
                {histInfo && (
                  <Tag color={histInfo.available ? 'green' : 'default'} style={{ marginInlineEnd: 0 }}>
                    真实聊天记录：
                    {histInfo.available
                      ? `${histInfo.db_count} 条 / ${histInfo.db_chars} 字`
                      : histInfo.error || '未读取'}
                  </Tag>
                )}
              </Flex>
              {targetLineParts.length > 0 && (
                <Text type="secondary" style={{ display: 'block', marginTop: 6, fontSize: 12 }}>
                  {targetLineParts.join(' · ')}
                </Text>
              )}
              {histInfo?.text && (
                <Collapse
                  size="small"
                  ghost
                  style={{ marginTop: 6 }}
                  items={[
                    {
                      key: 'history',
                      label: `查看将注入的真实聊天记录（${histInfo.db_count} 条 / ${histInfo.db_chars} 字）`,
                      children: <pre className="sandbox-prompt-pre">{histInfo.text}</pre>,
                    },
                  ]}
                />
              )}
            </div>
          </Spin>
        )}
      </Card>

      <Card
        size="small"
        title="沙盒对话（真实历史 + 多轮模拟）"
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
        <div className="sandbox-chat">
          {messages.length === 0 ? (
            <Empty
              image={Empty.PRESENTED_IMAGE_SIMPLE}
              description={
                selectedOption
                  ? '输入一条消息，开始模拟该白名单对象在真实档案 / 技能 / 历史上下文下的 AI 回复'
                  : '请先在上方选择白名单中的测试对象'
              }
            />
          ) : (
            <Flex vertical gap={10}>
              {messages.map((m) => renderMessage(m))}
            </Flex>
          )}
        </div>

        <Flex vertical gap={8}>
          {isGroup && (
            <Flex wrap align="center" gap={8}>
              <Text type="secondary" style={{ fontSize: 12 }}>
                群成员昵称
              </Text>
              <Input
                size="small"
                style={{ width: 180 }}
                value={groupSpeaker}
                onChange={(e) => setGroupSpeaker(e.target.value)}
                placeholder="默认：群成员"
              />
              <Text type="secondary" style={{ fontSize: 12 }}>
                真实群聊中 Bot 会把消息转成「发言人: 内容」再交给 AI
              </Text>
            </Flex>
          )}
          <Flex gap={8} align="flex-end">
            <TextArea
              value={inputMsg}
              onChange={(e) => setInputMsg(e.target.value)}
              placeholder="输入模拟好友发来的消息…（Enter 发送，Shift+Enter 换行）"
              autoSize={{ minRows: 1, maxRows: 4 }}
              onPressEnter={(e) => {
                if (!e.shiftKey) {
                  e.preventDefault()
                  void send()
                }
              }}
            />
            <Button
              type="primary"
              icon={<PlayCircleOutlined />}
              loading={sending}
              disabled={!selectedOption}
              onClick={() => void send()}
            >
              {sending ? '正在生成中...' : '发送测试'}
            </Button>
          </Flex>
          <Flex wrap align="center" gap={8}>
            <Upload
              showUploadList={false}
              accept=".jpg,.jpeg,.png,.webp,.bmp,.gif"
              beforeUpload={(f) => {
                setFile(f as unknown as File)
                return false
              }}
            >
              <Button size="small" icon={<PictureOutlined />}>
                附带测试图片（可选）
              </Button>
            </Upload>
            <Button size="small" icon={<CloseOutlined />} onClick={() => setFile(null)} disabled={!file}>
              清除图片
            </Button>
            {file ? (
              <Tag icon={<CheckCircleOutlined />} color="success" style={{ marginInlineEnd: 0 }}>
                {file.name}
              </Tag>
            ) : (
              <Text type="secondary" style={{ fontSize: 12 }}>
                未附带图片（选择本地图片可测试视觉模型看图回复）
              </Text>
            )}
            <Tooltip title="仅对白名单对象生效：默认按真实黑名单 / 忽略关键词 / 数据库等门禁拦截，不调用 AI；勾选后忽略这些门禁强行生成，仅用于验证 Prompt 与技能效果">
              <Checkbox checked={force} onChange={(e) => setForce(e.target.checked)}>
                忽略门禁强制测试
              </Checkbox>
            </Tooltip>
          </Flex>
          {thumb && (
            <Image
              src={thumb}
              alt="测试图片预览"
              width={160}
              height={96}
              style={{ objectFit: 'contain', borderRadius: 6 }}
            />
          )}
        </Flex>
      </Card>
    </Flex>
  )
}
