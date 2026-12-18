export type RouteKey = 'home' | 'engine' | 'prompt' | 'analyze' | 'whitelist' | 'kb' | 'sandbox';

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
  my_persona: string;
  persona: string;
  basic_info: string;
  cautions: string;
  events: ContactEvent[];
  skills: string[];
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

export interface ListsPayload {
  whitelist_mode: boolean;
  whitelist: string[];
  blacklist: string[];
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
}

export interface AnalyzeStatus {
  busy: boolean;
  status: string;
  friend: string;
  message: string;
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
