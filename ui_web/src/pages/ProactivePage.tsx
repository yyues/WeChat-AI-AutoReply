import { useCallback, useEffect, useMemo, useState } from 'react'
import {
  App as AntdApp,
  AutoComplete,
  Button,
  Card,
  Col,
  Flex,
  Input,
  InputNumber,
  Popconfirm,
  Row,
  Select,
  Space,
  Switch,
  Tag,
  Typography,
} from 'antd'
import {
  ClockCircleOutlined,
  DeleteOutlined,
  EditOutlined,
  FolderOpenOutlined,
  PlusOutlined,
  ReloadOutlined,
  SendOutlined,
  ThunderboltOutlined,
} from '@ant-design/icons'
import PageHeader from '../components/PageHeader'
import { del, errorText, get, post, put } from '../api'
import type { ProactiveDraft, ProactivePayload, ProactiveState } from '../types'

const TextArea = Input.TextArea

interface PlanForm {
  name: string
  enabled: boolean
  stage: string
  daily_max: number
  min_gap_hours: number
  recontact_hours: number
  max_unanswered: number
  cooldown_hours: number
  active_window: string[]
  cautions: string
  goal: string
  avoid_words: string
}

const EMPTY_FORM: PlanForm = {
  name: '',
  enabled: true,
  stage: '初识破冰',
  daily_max: 1,
  min_gap_hours: 20,
  recontact_hours: 72,
  max_unanswered: 2,
  cooldown_hours: 72,
  active_window: ['09:30', '21:30'],
  cautions: '',
  goal: '',
  avoid_words: '',
}

const STATUS_META: Record<string, { label: string; color: string }> = {
  pending: { label: '待确认', color: 'processing' },
  sending: { label: '发送中', color: 'processing' },
  sent: { label: '已发送', color: 'success' },
  rejected: { label: '已跳过', color: 'default' },
  expired: { label: '已作废', color: 'warning' },
  failed: { label: '发送失败', color: 'error' },
}

function fmtTs(ts?: number): string {
  if (!ts) return '—'
  const d = new Date(ts * 1000)
  const p = (n: number) => String(n).padStart(2, '0')
  return `${d.getMonth() + 1}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`
}

function planToForm(p: ProactivePayload, name: string): PlanForm {
  const found = p.contacts.find((c) => c.name === name)
  const base = found ?? { ...EMPTY_FORM, name, ...p.defaults }
  return {
    name: base.name,
    enabled: base.enabled,
    stage: base.stage,
    daily_max: base.daily_max,
    min_gap_hours: base.min_gap_hours,
    recontact_hours: base.recontact_hours,
    max_unanswered: base.max_unanswered,
    cooldown_hours: base.cooldown_hours,
    active_window: [...(base.active_window || ['09:30', '21:30'])],
    cautions: base.cautions || '',
    goal: base.goal || '',
    avoid_words: (base.avoid_words || []).join('、'),
  }
}

function stateSummary(st?: ProactiveState): string {
  if (!st) return '暂无记录'
  const parts: string[] = []
  if (st.backed_off) {
    parts.push('已退让，等对方回复或手动发起')
  } else if (st.awaiting_reply) {
    parts.push(`等待对方回复（连续未回 ${st.unanswered || 1} 次）`)
  } else {
    parts.push('对方已回复 / 可正常发起')
  }
  if (st.last_initiated_at) parts.push(`上次主动 ${fmtTs(st.last_initiated_at)}`)
  if (st.cooldown_until && st.cooldown_until * 1000 > Date.now()) {
    parts.push(`冷却至 ${fmtTs(st.cooldown_until)}`)
  }
  if (st.next_generate_at && st.next_generate_at * 1000 > Date.now()) {
    parts.push(`下次判断 ${fmtTs(st.next_generate_at)}`)
  }
  if (st.last_block_reason) parts.push(`当前闸门：${st.last_block_reason}`)
  if (st.last_decision?.reason) parts.push(`最近判断：${st.last_decision.reason}`)
  return parts.join(' · ')
}

export default function ProactivePage() {
  const { message, notification } = AntdApp.useApp()
  const [payload, setPayload] = useState<ProactivePayload | null>(null)
  const [loading, setLoading] = useState(false)
  const [saving, setSaving] = useState(false)
  const [quietStart, setQuietStart] = useState('23:00')
  const [quietEnd, setQuietEnd] = useState('08:00')
  const [form, setForm] = useState<PlanForm | null>(null)
  const [draftTexts, setDraftTexts] = useState<Record<string, string>>({})
  const [busyDraft, setBusyDraft] = useState<string>('')

  const applyPayload = useCallback((p: ProactivePayload) => {
    setPayload(p)
    setQuietStart(p.quiet_hours?.[0] || '23:00')
    setQuietEnd(p.quiet_hours?.[1] || '08:00')
  }, [])

  const load = useCallback(
    async (silent = false) => {
      if (!silent) setLoading(true)
      try {
        const p = await get<ProactivePayload>('/api/proactive')
        applyPayload(p)
      } catch (e) {
        if (!silent) {
          notification.error({ message: '加载失败', description: errorText(e), placement: 'topRight' })
        }
      } finally {
        if (!silent) setLoading(false)
      }
    },
    [applyPayload, notification],
  )

  useEffect(() => {
    load()
    const timer = window.setInterval(() => load(true), 5000)
    return () => window.clearInterval(timer)
  }, [load])

  const pendingDrafts = useMemo(
    () => (payload?.drafts || []).filter((d) => d.status === 'pending'),
    [payload],
  )
  const historyDrafts = useMemo(
    () => (payload?.drafts || []).filter((d) => d.status !== 'pending').slice(0, 12),
    [payload],
  )

  async function toggleEnabled(checked: boolean) {
    try {
      const p = await put<ProactivePayload>('/api/proactive/settings', { enabled: checked })
      applyPayload(p)
      message.success(checked ? '主动发起已开启（仅生成草稿，确认后才发）' : '主动发起已关闭')
    } catch (e) {
      message.error(errorText(e))
    }
  }

  async function saveQuietHours() {
    setSaving(true)
    try {
      const p = await put<ProactivePayload>('/api/proactive/settings', {
        quiet_hours: [quietStart.trim(), quietEnd.trim()],
      })
      applyPayload(p)
      message.success('免打扰时段已保存')
    } catch (e) {
      message.error(errorText(e))
    } finally {
      setSaving(false)
    }
  }

  function openNewPlan() {
    setForm(payload ? planToForm(payload, '') : { ...EMPTY_FORM })
  }

  function openEditPlan(name: string) {
    setForm(payload ? planToForm(payload, name) : null)
  }

  function patchForm(patch: Partial<PlanForm>) {
    setForm((prev) => (prev ? { ...prev, ...patch } : prev))
  }

  async function savePlan() {
    if (!form) return
    const name = form.name.trim()
    if (!name) {
      message.warning('请填写联系人备注名（需与白名单/微信备注一致）')
      return
    }
    const plan = {
      enabled: form.enabled,
      stage: form.stage,
      daily_max: form.daily_max,
      min_gap_hours: form.min_gap_hours,
      recontact_hours: form.recontact_hours,
      max_unanswered: form.max_unanswered,
      cooldown_hours: form.cooldown_hours,
      active_window: form.active_window,
      cautions: form.cautions,
      goal: form.goal,
      avoid_words: form.avoid_words
        .split(/[、,，;；\s]+/)
        .map((w) => w.trim())
        .filter(Boolean),
    }
    try {
      const p = await post<ProactivePayload>('/api/proactive/contacts', { name, plan })
      applyPayload(p)
      setForm(null)
      message.success(`已保存联系人【${name}】的主动计划`)
    } catch (e) {
      message.error(errorText(e))
    }
  }

  async function removePlan(name: string) {
    try {
      const p = await del<ProactivePayload>(`/api/proactive/contacts/${encodeURIComponent(name)}`)
      applyPayload(p)
      message.success(`已删除【${name}】的主动计划`)
    } catch (e) {
      message.error(errorText(e))
    }
  }

  async function openFolder() {
    try {
      await post('/api/proactive/open-folder', {})
    } catch (e) {
      message.error(errorText(e))
    }
  }

  async function triggerGenerate(name: string) {
    try {
      const res = await post<{ message: string }>('/api/proactive/trigger', { contact: name })
      message.info(res.message)
      window.setTimeout(() => load(true), 1500)
    } catch (e) {
      message.error(errorText(e))
    }
  }

  async function actDraft(d: ProactiveDraft, action: 'approve' | 'reject') {
    if (busyDraft) return
    setBusyDraft(d.id)
    try {
      const text = action === 'approve' ? (draftTexts[d.id] ?? d.text) : ''
      const res = await post<{ message: string; payload: ProactivePayload }>(
        '/api/proactive/drafts/action',
        { draft_id: d.id, action, text },
      )
      if (res.payload) applyPayload(res.payload)
      message.success(res.message)
      window.setTimeout(() => load(true), 1500)
      window.setTimeout(() => load(true), 4000)
    } catch (e) {
      message.error(errorText(e))
    } finally {
      setBusyDraft('')
    }
  }

  const whitelistOptions = (payload?.whitelist || []).map((w) => ({ value: w }))

  return (
    <Flex vertical gap={10} className="page" style={{ height: '100%', minHeight: 0 }}>
      <PageHeader
        title="主动聊天"
        description="闸门规则先判该不该发，再由 AI 出草稿；草稿必须由你确认或改写后才会真正发出"
        extra={
          <Space>
            <Typography.Text type="secondary">总开关</Typography.Text>
            <Switch
              checked={!!payload?.enabled}
              onChange={toggleEnabled}
              checkedChildren="开"
              unCheckedChildren="关"
            />
            <Button icon={<ReloadOutlined />} loading={loading} onClick={() => load()}>
              刷新
            </Button>
          </Space>
        }
      />

      <Card
        size="small"
        title={
          <Flex align="center" gap={8}>
            <ClockCircleOutlined />
            免打扰时段
          </Flex>
        }
      >
        <Flex align="center" gap={8} wrap>
          <Input
            style={{ width: 96 }}
            value={quietStart}
            onChange={(e) => setQuietStart(e.target.value)}
            placeholder="23:00"
          />
          <Typography.Text type="secondary">至</Typography.Text>
          <Input
            style={{ width: 96 }}
            value={quietEnd}
            onChange={(e) => setQuietEnd(e.target.value)}
            placeholder="08:00"
          />
          <Button type="primary" loading={saving} onClick={saveQuietHours}>
            保存
          </Button>
          <Typography.Text type="secondary">
            免打扰时段内不会生成草稿；支持跨零点（如 23:00 至 08:00）
          </Typography.Text>
        </Flex>
      </Card>

      <Card
        size="small"
        title="重点联系人计划"
        extra={
          <Space>
            <Button icon={<FolderOpenOutlined />} onClick={openFolder}>
              配置文件夹（MD）
            </Button>
            <Button icon={<PlusOutlined />} onClick={openNewPlan}>
              添加联系人
            </Button>
          </Space>
        }
      >
        <Typography.Text type="secondary" style={{ fontSize: 12 }}>
          配置以 Markdown 文件维护：总设置见 proactive/settings.md，每个联系人对应 proactive/contacts/联系人名.md，
          可直接编辑或从其他 AI 复制粘贴 MD 内容，刷新后自动生效。
        </Typography.Text>
        {payload && payload.contacts.length === 0 ? (
          <Typography.Text type="secondary" style={{ display: 'block', marginTop: 8 }}>
            还没有配置联系人。先点右上角「添加联系人」，备注名要与微信白名单一致。
          </Typography.Text>
        ) : null}

        <Flex vertical gap={8}>
          {(payload?.contacts || []).map((c) => {
            const st = payload?.states?.[c.name]
            return (
              <Flex
                key={c.name}
                justify="space-between"
                align="center"
                gap={8}
                wrap
                style={{ padding: '6px 0', borderBottom: '1px solid rgba(128,128,128,0.15)' }}
              >
                <Flex vertical gap={2} style={{ minWidth: 0, flex: 1 }}>
                  <Space size={6} wrap>
                    <Typography.Text strong>{c.name}</Typography.Text>
                    <Tag color="blue">{c.stage}</Tag>
                    <Tag>每日 {c.daily_max} 条</Tag>
                    <Tag>间隔 ≥{c.min_gap_hours}h</Tag>
                    <Tag>{c.active_window?.[0]}~{c.active_window?.[1]}</Tag>
                    {!c.enabled ? <Tag color="default">已停用</Tag> : null}
                  </Space>
                  <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                    {stateSummary(st)}
                  </Typography.Text>
                </Flex>
                <Space size={6}>
                  <Button size="small" icon={<ThunderboltOutlined />} onClick={() => triggerGenerate(c.name)}>
                    立即生成草稿
                  </Button>
                  <Button size="small" icon={<EditOutlined />} onClick={() => openEditPlan(c.name)}>
                    编辑
                  </Button>
                  <Popconfirm title={`删除【${c.name}】的主动计划？`} onConfirm={() => removePlan(c.name)}>
                    <Button size="small" danger icon={<DeleteOutlined />} />
                  </Popconfirm>
                </Space>
              </Flex>
            )
          })}
        </Flex>

        {form ? (
          <Card
            size="small"
            type="inner"
            style={{ marginTop: 12 }}
            title={payload?.contacts.some((c) => c.name === form.name) ? `编辑：${form.name}` : '新增主动计划'}
            extra={
              <Space>
                <Button size="small" onClick={() => setForm(null)}>
                  取消
                </Button>
                <Button size="small" type="primary" onClick={savePlan}>
                  保存
                </Button>
              </Space>
            }
          >
            <Row gutter={[12, 8]}>
              <Col xs={24} md={12}>
                <Typography.Text type="secondary">联系人备注名（可与白名单一致）</Typography.Text>
                <AutoComplete
                  style={{ width: '100%' }}
                  value={form.name}
                  options={whitelistOptions}
                  onChange={(v) => patchForm({ name: v })}
                  placeholder="例如：白名单里的备注名"
                  filterOption={(input, option) =>
                    String(option?.value || '').toLowerCase().includes(input.toLowerCase())
                  }
                  disabled={payload?.contacts.some((c) => c.name === form.name)}
                />
              </Col>
              <Col xs={12} md={6}>
                <Typography.Text type="secondary">关系阶段</Typography.Text>
                <Select
                  style={{ width: '100%' }}
                  value={form.stage}
                  onChange={(v) => patchForm({ stage: v })}
                  options={(payload?.stages || []).map((s) => ({ value: s, label: s }))}
                />
                {payload?.stage_goals?.[form.stage] ? (
                  <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                    {payload.stage_goals[form.stage]}
                  </Typography.Text>
                ) : null}
              </Col>
              <Col xs={12} md={6}>
                <Typography.Text type="secondary">每日最多主动</Typography.Text>
                <InputNumber
                  style={{ width: '100%' }}
                  min={1}
                  max={3}
                  value={form.daily_max}
                  onChange={(v) => patchForm({ daily_max: Number(v) || 1 })}
                />
              </Col>

              <Col xs={12} md={6}>
                <Typography.Text type="secondary">最短间隔（小时）</Typography.Text>
                <InputNumber
                  style={{ width: '100%' }}
                  min={1}
                  max={240}
                  value={form.min_gap_hours}
                  onChange={(v) => patchForm({ min_gap_hours: Number(v) || 20 })}
                />
              </Col>
              <Col xs={12} md={6}>
                <Typography.Text type="secondary">等待回复重开（小时）</Typography.Text>
                <InputNumber
                  style={{ width: '100%' }}
                  min={12}
                  max={720}
                  value={form.recontact_hours}
                  onChange={(v) => patchForm({ recontact_hours: Number(v) || 72 })}
                />
              </Col>
              <Col xs={12} md={6}>
                <Typography.Text type="secondary">连续未回上限</Typography.Text>
                <InputNumber
                  style={{ width: '100%' }}
                  min={1}
                  max={5}
                  value={form.max_unanswered}
                  onChange={(v) => patchForm({ max_unanswered: Number(v) || 2 })}
                />
              </Col>
              <Col xs={12} md={6}>
                <Typography.Text type="secondary">冷却时长（小时）</Typography.Text>
                <InputNumber
                  style={{ width: '100%' }}
                  min={12}
                  max={720}
                  value={form.cooldown_hours}
                  onChange={(v) => patchForm({ cooldown_hours: Number(v) || 72 })}
                />
              </Col>

              <Col xs={12} md={6}>
                <Typography.Text type="secondary">活跃时段起</Typography.Text>
                <Input
                  value={form.active_window[0]}
                  onChange={(e) =>
                    patchForm({ active_window: [e.target.value, form.active_window[1]] })
                  }
                  placeholder="09:30"
                />
              </Col>
              <Col xs={12} md={6}>
                <Typography.Text type="secondary">活跃时段止</Typography.Text>
                <Input
                  value={form.active_window[1]}
                  onChange={(e) =>
                    patchForm({ active_window: [form.active_window[0], e.target.value] })
                  }
                  placeholder="21:30"
                />
              </Col>
              <Col xs={24} md={12}>
                <Typography.Text type="secondary">回避词（顿号或逗号分隔，命中即拦截）</Typography.Text>
                <Input
                  value={form.avoid_words}
                  onChange={(e) => patchForm({ avoid_words: e.target.value })}
                  placeholder="例如：在吗、吃了吗、太晚了"
                />
              </Col>

              <Col xs={24} md={12}>
                <Typography.Text type="secondary">这次的目标（可选，例如：自然约周末喝咖啡）</Typography.Text>
                <Input
                  value={form.goal}
                  onChange={(e) => patchForm({ goal: e.target.value })}
                  placeholder="不填则按关系阶段的默认目标"
                />
              </Col>
              <Col xs={24} md={12}>
                <Flex align="center" gap={8} style={{ marginTop: 22 }}>
                  <Switch checked={form.enabled} onChange={(v) => patchForm({ enabled: v })} />
                  <Typography.Text type="secondary">启用该联系人的主动发起</Typography.Text>
                </Flex>
              </Col>

              <Col xs={24}>
                <Typography.Text type="secondary">注意事项（称呼、雷区、禁忌，会写进提示词）</Typography.Text>
                <TextArea
                  rows={2}
                  value={form.cautions}
                  onChange={(e) => patchForm({ cautions: e.target.value })}
                  placeholder="例如：她最近在准备面试，不要催回复；不喜欢被问体重和工资"
                />
              </Col>
            </Row>
          </Card>
        ) : null}
      </Card>

      <Card
        size="small"
        title={`待确认草稿（${pendingDrafts.length}）`}
        extra={
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            确认后由后台守护进程发送并回读数据库验真
          </Typography.Text>
        }
      >
        {pendingDrafts.length === 0 ? (
          <Typography.Text type="secondary">
            暂无待确认草稿。满足闸门条件时会自动生成，也可以在上面点「立即生成草稿」。
          </Typography.Text>
        ) : null}
        <Flex vertical gap={12}>
          {pendingDrafts.map((d) => (
            <Card key={d.id} size="small" type="inner">
              <Flex justify="space-between" align="center" gap={8} wrap>
                <Space size={6} wrap>
                  <Typography.Text strong>{d.contact}</Typography.Text>
                  <Tag color={STATUS_META[d.status]?.color}>{STATUS_META[d.status]?.label || d.status}</Tag>
                  {d.stage ? <Tag color="blue">{d.stage}</Tag> : null}
                  <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                    生成于 {d.created_at_text || fmtTs(d.created_at)}
                  </Typography.Text>
                </Space>
                <Space size={6}>
                  <Button
                    size="small"
                    type="primary"
                    icon={<SendOutlined />}
                    loading={busyDraft === d.id}
                    onClick={() => actDraft(d, 'approve')}
                  >
                    确认发送
                  </Button>
                  <Button size="small" loading={busyDraft === d.id} onClick={() => actDraft(d, 'reject')}>
                    跳过
                  </Button>
                </Space>
              </Flex>
              <TextArea
                style={{ marginTop: 8 }}
                rows={2}
                value={draftTexts[d.id] ?? d.text}
                onChange={(e) => setDraftTexts((prev) => ({ ...prev, [d.id]: e.target.value }))}
              />
              <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                由头：{d.reason || '—'}
                {d.hook ? ` · 待对方接：${d.hook}` : ''}
                {typeof d.confidence === 'number' ? ` · 置信度 ${d.confidence}` : ''}
                {d.note ? ` · ${d.note}` : ''}
              </Typography.Text>
            </Card>
          ))}
        </Flex>
      </Card>

      {historyDrafts.length > 0 ? (
        <Card size="small" title="最近主动记录">
          <Flex vertical gap={6}>
            {historyDrafts.map((d) => (
              <Flex key={d.id} justify="space-between" gap={8} wrap align="center">
                <Space size={6} wrap>
                  <Tag color={STATUS_META[d.status]?.color}>{STATUS_META[d.status]?.label || d.status}</Tag>
                  <Typography.Text>{d.contact}</Typography.Text>
                  <Typography.Text type="secondary">{d.text}</Typography.Text>
                </Space>
                <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                  {d.created_at_text || fmtTs(d.created_at)}
                  {d.note ? ` · ${d.note}` : ''}
                </Typography.Text>
              </Flex>
            ))}
          </Flex>
        </Card>
      ) : null}
    </Flex>
  )
}
