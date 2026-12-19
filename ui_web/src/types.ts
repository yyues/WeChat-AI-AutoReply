export type RouteKey = 'home' | 'analyze' | 'whitelist' | 'kb' | 'sandbox' | 'proactive' | 'settings';

export type SettingsTabKey = 'engine' | 'my-profile' | 'contact-profile' | 'custom-reply';

export interface Status {
  wx_text: string;
  wx_state: 'ok' | 'error' | 'idle' | string;
  wx_offscreen: boolean;
  bot_text: string;
  bot_state: 'ok' | 'paused' | 'idle' | string;
  bot_running: boolean;
  bot_pid: number | null;
  bot_paused: boolean;
}

export interface ActionResult {
  level?: 'success' | 'info' | 'warning' | 'error' | '';
  title?: string;
  content?: string;
}

export interface EngineConfig {
  api_base: string;
  api_key: string;
  model: string;
  temperature: number;
  include_prefix: boolean;
  reply_prefix: string;
  reply_delay_seconds: number;
  check_interval_seconds: number;
  enable_image_vision: boolean;
  enable_voice_to_text: boolean;
}

export interface SelfProfile {
  prompt: string;
  basic_info: string;
  cautions: string;
}

export interface ContactEvent {
  time: string;
  event: string;
}

export interface ContactProfile {
  content: string;
  my_persona: string;
  skills: string[];
  /** 兼容字段：由后端根据 Markdown 正文的标准小节自动推导 */
  persona?: string;
  basic_info?: string;
  cautions?: string;
  events?: ContactEvent[];
}

export interface ProfilesPayload {
  self_profiles: Record<string, SelfProfile>;
  contact_profiles: Record<string, ContactProfile>;
  default_persona: string;
  whitelist: string[];
  self_templates: Record<string, string>;
  contact_templates: Record<string, string>;
  available_skills: string[];
}

export interface CustomReplyRule {
  id: string;
  name: string;
  content: string;
  enabled: boolean;
  keywords: string[];
  always: boolean;
  char_count: number;
  updated_at: string;
}

export interface CustomReplyPayload {
  rules: CustomReplyRule[];
  templates: Record<string, string>;
}

export interface CustomReplyMatchItem {
  name: string;
  score: number;
  hit_keywords: string[];
  always: boolean;
}

export interface CustomReplyPreviewResult {
  matched: CustomReplyMatchItem[];
  block: string;
}

export interface TargetConfig {
  kind: '' | 'friend' | 'group' | string;
  username: string;
  my_persona: string;
  custom_replies: string[];
  member_profiles: string[];
}

export interface CustomReplyOption {
  name: string;
  enabled: boolean;
}

export interface ListBindingOptions {
  my_personas: string[];
  contact_profiles: string[];
  custom_replies: CustomReplyOption[];
}

export interface ListsPayload {
  whitelist_mode: boolean;
  whitelist: string[];
  blacklist: string[];
  target_configs: Record<string, TargetConfig>;
  options: ListBindingOptions;
}

export interface WechatCandidateFriend {
  name: string;
  username: string;
}

export interface WechatCandidateGroup {
  name: string;
  username: string;
  owner: string;
  owner_is_self: boolean;
  member_count: number;
}

export interface WechatCandidatesPayload {
  friends: WechatCandidateFriend[];
  groups: WechatCandidateGroup[];
  error: string;
}

export interface AnalyzeRange {
  key: string;
  label: string;
}

export interface AnalyzeResume {
  available: boolean;
  friend: string;
  done: number;
  total: number;
  merge_done: number;
}

export interface AnalyzePayload {
  prompt: string;
  time_range: string;
  default_prompt: string;
  ranges: AnalyzeRange[];
  whitelist: string[];
  busy: boolean;
  status_text: string;
  status: string;
  friend: string;
  resume?: AnalyzeResume;
  batch_busy?: boolean;
}

export interface AnalyzeStatus {
  busy: boolean;
  status: string;
  friend: string;
  message: string;
}

export interface AnalyzeBatchHistoryEntry {
  at: number;
  stage: string;
  message: string;
}

export interface AnalyzeBatchStall {
  at: number;
  friend: string;
  stage: string;
  message: string;
  seconds: number;
  elapsed?: number;
}

export interface AnalyzeBatchItem {
  friend: string;
  status: 'pending' | 'running' | 'ok' | 'error' | 'skipped' | 'interrupted' | string;
  stage: string;
  message: string;
  error?: string;
  elapsed?: number;
  started_at?: number;
  updated_at?: number;
  finished_at?: number;
  history?: AnalyzeBatchHistoryEntry[];
  stalls?: AnalyzeBatchStall[];
}

export interface AnalyzeBatchStatus {
  busy: boolean;
  total: number;
  done: number;
  ok: number;
  failed: number;
  current: string;
  started_at: number;
  finished_at: number;
  message: string;
  stall_threshold: number;
  items: AnalyzeBatchItem[];
  stall_log: AnalyzeBatchStall[];
}

export interface KbChunk {
  text?: string;
  char_count?: number;
  idx?: number;
}

export interface KbDoc {
  id: string;
  name: string;
  ext: string;
  enabled: boolean;
  char_count: number;
  chunk_count: number;
  added_at: string;
  friend: string;
  managed_kind: string;
  chunks?: KbChunk[];
}

export interface KbStats {
  total_docs: number;
  enabled_docs: number;
  enabled_chars: number;
  enabled_chunks: number;
  mode: string;
  direct_threshold: number;
  managed_docs: number;
}

export interface KbConfig {
  enabled: boolean;
  direct_threshold: number;
  top_k: number;
  max_context_chars: number;
}

export interface KbPayload {
  docs: KbDoc[];
  stats: KbStats | null;
  stats_text: string;
  stats_ok: boolean;
  config: KbConfig;
  pdf_supported: boolean;
}

export interface ProactiveContactPlan {
  name: string;
  enabled: boolean;
  stage: string;
  daily_max: number;
  min_gap_hours: number;
  recontact_hours: number;
  max_unanswered: number;
  cooldown_hours: number;
  active_window: string[];
  cautions: string;
  goal: string;
  avoid_words: string[];
}

export interface ProactiveDraft {
  id: string;
  contact: string;
  username?: string;
  text: string;
  reason?: string;
  hook?: string;
  confidence?: number;
  stage?: string;
  status: 'pending' | 'sent' | 'rejected' | 'expired' | 'failed' | string;
  created_at: number;
  created_at_text?: string;
  updated_at?: number;
  note?: string;
}

export interface ProactiveState {
  awaiting_reply?: boolean;
  unanswered?: number;
  backed_off?: boolean;
  next_generate_at?: number;
  last_initiated_at?: number;
  last_peer_msg_at?: number;
  cooldown_until?: number;
  last_block_reason?: string;
  last_decision?: { at?: number; should_send?: boolean; reason?: string; trigger?: string };
  sent?: { at?: number; date?: string; text?: string; hook?: string }[];
}

export interface ProactivePayload {
  enabled: boolean;
  check_interval_seconds: number;
  quiet_hours: string[];
  contacts: ProactiveContactPlan[];
  drafts: ProactiveDraft[];
  states: Record<string, ProactiveState>;
  whitelist: string[];
  stages: string[];
  stage_goals: Record<string, string>;
  defaults: Omit<ProactiveContactPlan, 'name'>;
}
