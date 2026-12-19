# -*- coding: utf-8 -*-
"""主动发起引擎：在合适时机为指定联系人起草一条主动开场消息。

原则：
- 草稿确认制：引擎只生成草稿写入 runtime/proactive/drafts.json，人工确认后才调用 DB 引擎发送；
- 闸门优先于模型：免打扰、活跃时段、每日配额、冷却、未回复熔断全部用本地规则硬判，不通过就不调用大模型；
- 状态与草稿由守护进程单写，控制中心只读草稿并写入命令文件（runtime/proactive/commands/*.json）。
"""
import json
import os
import re
import threading
import time
import uuid

BASE_DIR = os.path.dirname(os.path.abspath(__file__))
RUNTIME_DIR = os.path.join(BASE_DIR, "runtime", "proactive")

STAGES = ("初识破冰", "熟悉升温", "暧昧试探", "冷却观察")

STAGE_GOALS = {
    "初识破冰": "轻松建立熟悉感，围绕对方刚提过的兴趣或小事，一次只聊一个点，不急于拉近关系",
    "熟悉升温": "自然延续共同话题，适度分享自己的日常和感受，让对话有来有回",
    "暧昧试探": "语气可以轻松亲密一点，带一点「想起你」的细节，但不越界、不油腻",
    "冷却观察": "对方最近回应偏冷，只做随手的小分享，不追问近况、不索取回复",
}

DEFAULT_CONTACT_PLAN = {
    "enabled": True,
    "stage": "初识破冰",
    "daily_max": 1,
    "min_gap_hours": 20.0,
    "recontact_hours": 72.0,
    "max_unanswered": 2,
    "cooldown_hours": 72.0,
    "active_window": ["09:30", "21:30"],
    "cautions": "",
    "goal": "",
    "avoid_words": [],
}

DEFAULT_PROACTIVE = {
    "enabled": False,
    "check_interval_seconds": 20.0,
    "quiet_hours": ["23:00", "08:00"],
    "contacts": {},
}

DEFAULT_AVOID_WORDS = ("在吗", "在干嘛", "在么", "吃了吗", "睡了吗", "想你了")

DRAFT_TTL_SECONDS = 24 * 3600
DRAFT_KEEP_LIMIT = 60
MAX_DRAFT_CHARS = 100
MAX_RISK_CHARS = 110


# ---------------------------------------------------------------------------
# 配置规范化
# ---------------------------------------------------------------------------
def _clamp_int(val, default, lo, hi):
    try:
        out = default if isinstance(val, bool) or val is None else int(float(val))
    except Exception:
        out = default
    return max(lo, min(hi, out))


def _clamp_float(val, default, lo, hi):
    try:
        out = default if isinstance(val, bool) or val is None else float(val)
    except Exception:
        out = default
    if out != out or out in (float("inf"), float("-inf")):
        out = default
    return max(lo, min(hi, out))


def _norm_hhmm(value, default):
    text = str(value or "").strip()
    m = re.match(r"^(\d{1,2})[:：](\d{2})$", text)
    if not m:
        return default
    hour, minute = int(m.group(1)), int(m.group(2))
    if 0 <= hour <= 23 and 0 <= minute <= 59:
        return f"{hour:02d}:{minute:02d}"
    return default


def _norm_window(raw, default):
    if isinstance(raw, (list, tuple)) and len(raw) >= 2:
        start = _norm_hhmm(raw[0], default[0])
        end = _norm_hhmm(raw[1], default[1])
        return [start, end]
    return list(default)


def normalize_contact_plan(raw):
    out = dict(DEFAULT_CONTACT_PLAN)
    if isinstance(raw, dict):
        for key in DEFAULT_CONTACT_PLAN:
            if key in raw and raw[key] is not None:
                out[key] = raw[key]
    out["enabled"] = bool(out.get("enabled", True))
    out["stage"] = out.get("stage") if out.get("stage") in STAGES else STAGES[0]
    out["daily_max"] = _clamp_int(out.get("daily_max"), 1, 1, 3)
    out["min_gap_hours"] = round(_clamp_float(out.get("min_gap_hours"), 20.0, 1.0, 240.0), 1)
    out["recontact_hours"] = round(_clamp_float(out.get("recontact_hours"), 72.0, 12.0, 720.0), 1)
    out["max_unanswered"] = _clamp_int(out.get("max_unanswered"), 2, 1, 5)
    out["cooldown_hours"] = round(_clamp_float(out.get("cooldown_hours"), 72.0, 12.0, 720.0), 1)
    out["active_window"] = _norm_window(out.get("active_window"), ["09:30", "21:30"])
    out["cautions"] = str(out.get("cautions") or "").strip()[:300]
    out["goal"] = str(out.get("goal") or "").strip()[:120]
    words = out.get("avoid_words")
    out["avoid_words"] = (
        [str(w).strip() for w in words if isinstance(w, str) and str(w).strip()][:30]
        if isinstance(words, list)
        else []
    )
    return out


def normalize_proactive_config(raw):
    out = dict(DEFAULT_PROACTIVE)
    if isinstance(raw, dict):
        if raw.get("enabled") is not None:
            out["enabled"] = bool(raw.get("enabled"))
        if raw.get("check_interval_seconds") is not None:
            out["check_interval_seconds"] = round(
                _clamp_float(raw.get("check_interval_seconds"), 20.0, 5.0, 300.0), 1
            )
        if raw.get("quiet_hours") is not None:
            out["quiet_hours"] = _norm_window(raw.get("quiet_hours"), ["23:00", "08:00"])
        contacts = raw.get("contacts")
        out["contacts"] = (
            {
                str(k).strip(): normalize_contact_plan(v)
                for k, v in contacts.items()
                if isinstance(k, str) and str(k).strip()
            }
            if isinstance(contacts, dict)
            else {}
        )
    return out


# ---------------------------------------------------------------------------
# 硬规则闸门（纯函数，便于回归测试）
# ---------------------------------------------------------------------------
def _hhmm_to_min(text, default_min):
    m = re.match(r"^(\d{1,2}):(\d{2})$", str(text or "").strip())
    if not m:
        return default_min
    return int(m.group(1)) * 60 + int(m.group(2))


def in_time_window(now_min, start_hhmm, end_hhmm):
    """判断分钟数是否落在 [start, end) 内，支持跨零点（如 23:00~08:00）。"""
    start = _hhmm_to_min(start_hhmm, 0)
    end = _hhmm_to_min(end_hhmm, 0)
    if start == end:
        return False
    if start < end:
        return start <= now_min < end
    return now_min >= start or now_min < end


def evaluate_gate(now_ts, plan, state, quiet_hours):
    """返回 (allowed, reason, cooldown_until)。cooldown_until>0 表示应把该联系人置入冷却。"""
    if not plan.get("enabled", True):
        return False, "未启用", 0.0
    lt = time.localtime(now_ts)
    now_min = lt.tm_hour * 60 + lt.tm_min
    quiet = quiet_hours or DEFAULT_PROACTIVE["quiet_hours"]
    if in_time_window(now_min, quiet[0], quiet[1]):
        return False, "免打扰时段", 0.0
    window = plan.get("active_window") or DEFAULT_CONTACT_PLAN["active_window"]
    if not in_time_window(now_min, window[0], window[1]):
        return False, "不在活跃时段", 0.0
    cooldown_until = float(state.get("cooldown_until") or 0.0)
    if cooldown_until > now_ts:
        return False, "冷却中", cooldown_until
    if state.get("backed_off"):
        # 连续未回达上限后退让：只等对方回复或人工手动发起，期间自动判断一律不再打扰
        return False, "已退让，等待对方回复", 0.0
    last_init = float(state.get("last_initiated_at") or 0.0)
    unanswered = int(state.get("unanswered") or 0)
    recontact_hours = float(plan.get("recontact_hours") or 72.0)
    if state.get("awaiting_reply"):
        if unanswered >= int(plan.get("max_unanswered") or 2):
            cooldown_hours = float(plan.get("cooldown_hours") or 72.0)
            return False, "连续未回已达上限", now_ts + cooldown_hours * 3600.0
        if last_init and (now_ts - last_init) < recontact_hours * 3600.0:
            return False, "等待对方回复", 0.0
        return True, "超时未回后的低压力重新开场", 0.0
    today = time.strftime("%Y-%m-%d", lt)
    sent_today = sum(
        1 for s in (state.get("sent") or []) if isinstance(s, dict) and s.get("date") == today
    )
    daily_max = int(plan.get("daily_max") or 1)
    if sent_today >= daily_max:
        return False, "今日主动配额已用完", 0.0
    min_gap_hours = float(plan.get("min_gap_hours") or 20.0)
    if last_init and (now_ts - last_init) < min_gap_hours * 3600.0:
        return False, "距上次主动不足最短间隔", 0.0
    return True, "ok", 0.0


# ---------------------------------------------------------------------------
# 草稿文本清洗 / 风控 / 模型输出解析
# ---------------------------------------------------------------------------
def clean_draft_message(text):
    t = str(text or "")
    t = re.sub(r"<think>.*?</think>", "", t, flags=re.DOTALL | re.IGNORECASE)
    t = re.sub(r"<think>.*$", "", t, flags=re.DOTALL | re.IGNORECASE)
    t = t.strip()
    t = re.sub(r"^```[a-zA-Z]*\s*", "", t)
    t = re.sub(r"\s*```$", "", t).strip()
    t = re.sub(r"^\s*\d+[.、)]\s*", "", t)
    t = t.replace("**", "").replace("__", "").replace("`", "")
    t = re.sub(r"^[“\"']+|[”\"']+$", "", t).strip()
    t = re.sub(r"\s*\n+\s*", " ", t).strip()
    if len(t) > MAX_DRAFT_CHARS:
        t = t[:MAX_DRAFT_CHARS].rstrip() + "…"
    return t


def check_draft_risk(text, plan, recent_texts=None):
    """返回空字符串表示通过，否则返回拦截原因。"""
    t = str(text or "").strip()
    if not t:
        return "草稿为空"
    if len(t) > MAX_RISK_CHARS:
        return "草稿过长"
    recent = {str(x).strip() for x in (recent_texts or []) if str(x).strip()}
    if t in recent:
        return "与最近主动发过的内容重复"
    words = list(DEFAULT_AVOID_WORDS) + list((plan or {}).get("avoid_words") or [])
    hits = [w for w in words if isinstance(w, str) and w and w in t]
    if hits:
        return "命中回避词：" + "、".join(dict.fromkeys(hits))
    return ""


def parse_draft_decision(raw):
    """解析模型返回的 JSON 决策；解析失败返回 None。"""
    s = str(raw or "")
    s = re.sub(r"<think>.*?</think>", "", s, flags=re.DOTALL | re.IGNORECASE)
    s = re.sub(r"<think>.*$", "", s, flags=re.DOTALL | re.IGNORECASE)
    s = s.replace("```json", "").replace("```JSON", "").replace("```", "").strip()
    start = s.find("{")
    end = s.rfind("}")
    if start < 0 or end <= start:
        return None
    try:
        data = json.loads(s[start : end + 1])
    except Exception:
        return None
    if not isinstance(data, dict):
        return None
    should = data.get("should_send")
    if isinstance(should, str):
        should = should.strip().lower() in ("true", "yes", "1", "是", "发")
    out = {
        "should_send": bool(should),
        "confidence": round(_clamp_float(data.get("confidence"), 0.0, 0.0, 1.0), 2),
        "reason": str(data.get("reason") or "").strip()[:80],
        "message": clean_draft_message(data.get("message") or ""),
        "hook": str(data.get("hook") or "").strip()[:40],
    }
    if out["should_send"] and not out["message"]:
        out["should_send"] = False
        out["reason"] = out["reason"] or "模型未给出可发送内容"
    return out


# ---------------------------------------------------------------------------
# 提示词组装
# ---------------------------------------------------------------------------
_WEEKDAYS = ("周一", "周二", "周三", "周四", "周五", "周六", "周日")


def format_elapsed(seconds):
    """把秒数转成口语化的间隔描述，用于告诉模型距上次互动过去了多久。"""
    try:
        sec = max(0.0, float(seconds))
    except Exception:
        sec = 0.0
    if sec < 300:
        return "刚刚"
    if sec < 3600:
        return f"{int(sec // 60)} 分钟"
    if sec < 86400:
        return f"{int(sec // 3600)} 小时"
    return f"{int(sec // 86400)} 天"


def build_timeline_notes(state, now_ts):
    """把状态里的时间事实整理成时间线提示，避免模型把几天前的消息当成刚发生。"""
    state = state if isinstance(state, dict) else {}
    lines = []
    last_peer = float(state.get("last_peer_msg_at") or 0.0)
    last_init = float(state.get("last_initiated_at") or 0.0)
    if last_peer:
        lines.append(f"- 对方上一条消息距今：{format_elapsed(now_ts - last_peer)}")
    else:
        lines.append("- 对方上一条消息：暂无记录")
    if last_init:
        lines.append(f"- 你上次主动发起距今：{format_elapsed(now_ts - last_init)}")
    else:
        lines.append("- 你上次主动发起：还没有主动发起过")
    if state.get("awaiting_reply"):
        lines.append(
            f"- 当前状态：等待对方回复（连续未回 {int(state.get('unanswered') or 1)} 次）"
        )
    else:
        lines.append("- 当前状态：对方最后一条已接，可以发起")
    return "\n".join(lines)


def format_recent_initiations(sent):
    lines = []
    for item in (sent or [])[-3:]:
        if not isinstance(item, dict):
            continue
        when = time.strftime("%m-%d %H:%M", time.localtime(float(item.get("at") or 0)))
        text = str(item.get("text") or "").strip()
        hook = str(item.get("hook") or "").strip()
        line = f"- [{when}] {text}"
        if hook:
            line += f"（等对方接：{hook}）"
        lines.append(line)
    return "\n".join(lines)


def build_proactive_prompt(
    contact, plan, base_prompt, context_text, recent_initiations="", timeline="", now_ts=None
):
    now_ts = now_ts if now_ts is not None else time.time()
    lt = time.localtime(now_ts)
    now_str = time.strftime("%Y-%m-%d %H:%M", lt) + f" {_WEEKDAYS[lt.tm_wday]}"
    stage = plan.get("stage") or STAGES[0]
    stage_goal = STAGE_GOALS.get(stage, STAGE_GOALS[STAGES[0]])
    task = [
        "【本轮任务：主动发起一次聊天（不是回复对方）】",
        f"现在是 {now_str}，对方此刻没有给你发新消息。你要先判断此刻适不适合由你主动开口，再决定说什么。",
        "判断该不该发（should_send）：",
        "- 对方最近回应冷淡、你上一条还没被回复、对方说过在忙/要休息/在赶路、或刚结束一个话题又没有自然由头时，should_send=false。",
        "- 有具体由头才发：对方提过的事到了该跟进的时间点（面试、体检、考试、出差、生病、搬家）、之前没聊完的话题、与对方相关的小事分享。",
        "怎么发（message）：",
        "- 只写一条消息，1~2 句、不超过 40 字，像本人随手发的微信，口语自然。",
        "- 要具体、低压力、好接话：一个小分享、一个轻问题或一句带细节的惦记；不要空泛问候（禁止以「在吗/在干嘛/吃了吗/睡了吗/想你了」开场）。",
        "- 不查户口、不连续追问、不说教、不索取情绪价值、不油腻；严禁编造你不知道的事实或共同经历。",
        f"- 当前关系阶段【{stage}】，本阶段目标：{stage_goal}",
    ]
    goal = str(plan.get("goal") or "").strip()
    if goal:
        task.append(f"- 你的目标：{goal}")
    cautions = str(plan.get("cautions") or "").strip()
    if cautions:
        task.append(f"- 特别注意（来自联系人档案）：{cautions}")
    task += [
        "输出要求：只输出一个 JSON 对象，不要 Markdown 代码围栏或任何解释：",
        '{"should_send": true 或 false, "confidence": 0.0~1.0, "reason": "为什么现在发或不发（30字内）", '
        '"message": "要发送的话，不发则为空字符串", "hook": "发出后等待对方接话的关键话题（15字内）"}',
    ]
    blocks = []
    timeline = str(timeline or "").strip()
    if timeline:
        blocks.append("【时间线（事实依据，别把旧消息当成刚发生）】\n" + timeline)
    if recent_initiations:
        blocks.append("【你最近主动发起过的记录（避免重复同一由头）】\n" + recent_initiations)
    if context_text:
        blocks.append(str(context_text).strip())
    blocks.append(f"联系人备注名：{contact}")
    system_prompt = (str(base_prompt or "").strip() + "\n\n" + "\n".join(task)).strip()
    return system_prompt, "\n\n".join(blocks)


# ---------------------------------------------------------------------------
# 运行时文件读写（runtime/proactive）
# ---------------------------------------------------------------------------
def _ensure_dir(data_dir):
    os.makedirs(data_dir, exist_ok=True)
    return data_dir


def _read_json(path, default):
    try:
        if os.path.exists(path):
            with open(path, "r", encoding="utf-8") as f:
                data = json.load(f)
            return data
    except Exception:
        pass
    return default


def _write_json(path, data):
    tmp_path = f"{path}.{uuid.uuid4().hex[:6]}.tmp"
    try:
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(tmp_path, "w", encoding="utf-8") as f:
            json.dump(data, f, ensure_ascii=False, indent=2)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp_path, path)
    finally:
        if os.path.exists(tmp_path):
            try:
                os.remove(tmp_path)
            except Exception:
                pass


def _state_path(data_dir=None):
    return os.path.join(data_dir or RUNTIME_DIR, "state.json")


def _drafts_path(data_dir=None):
    return os.path.join(data_dir or RUNTIME_DIR, "drafts.json")


def _commands_dir(data_dir=None):
    return os.path.join(data_dir or RUNTIME_DIR, "commands")


def load_state(data_dir=None):
    data = _read_json(_state_path(data_dir), {})
    return data if isinstance(data, dict) else {}


def save_state(state, data_dir=None):
    _write_json(_state_path(data_dir), state if isinstance(state, dict) else {})


def load_drafts(data_dir=None):
    data = _read_json(_drafts_path(data_dir), [])
    return data if isinstance(data, list) else []


def save_drafts(drafts, data_dir=None):
    _write_json(_drafts_path(data_dir), drafts if isinstance(drafts, list) else [])


def write_command(command, data_dir=None):
    """控制中心写入命令文件，由守护进程消费。"""
    cid = uuid.uuid4().hex[:12]
    payload = dict(command or {})
    payload["id"] = cid
    payload.setdefault("at", time.time())
    _write_json(os.path.join(_ensure_dir(_commands_dir(data_dir)), f"{cid}.json"), payload)
    return cid


def pop_commands(data_dir=None):
    """按写入时间顺序取出并删除全部待处理命令。"""
    cdir = _commands_dir(data_dir)
    if not os.path.isdir(cdir):
        return []
    items = []
    try:
        names = [n for n in os.listdir(cdir) if n.endswith(".json")]
    except Exception:
        return []
    for name in names:
        path = os.path.join(cdir, name)
        data = _read_json(path, None)
        try:
            os.remove(path)
        except Exception:
            pass
        if isinstance(data, dict):
            items.append(data)
    items.sort(key=lambda c: float(c.get("at") or 0))
    return items


def load_runtime_snapshot(data_dir=None):
    return {"drafts": load_drafts(data_dir), "states": load_state(data_dir)}


# ---------------------------------------------------------------------------
# 模型调用
# ---------------------------------------------------------------------------
def call_llm_chat(cfg, system_prompt, user_prompt, temperature=0.8, timeout=(15, 90)):
    import requests

    oa = cfg.get("openai_api") if isinstance(cfg.get("openai_api"), dict) else {}
    api_base = str(oa.get("api_base") or cfg.get("api_url") or "").strip().rstrip("/")
    key = str(oa.get("api_key") or cfg.get("api_key") or "").strip()
    model = str(oa.get("model") or cfg.get("api_model") or "").strip()
    if not api_base or not key or not model:
        raise RuntimeError("未配置可用的 AI 接口（api_base / api_key / model）")
    url = api_base if api_base.endswith("/chat/completions") else f"{api_base}/chat/completions"
    payload = {
        "model": model,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": user_prompt},
        ],
        "temperature": temperature,
    }
    res = requests.post(
        url,
        headers={"Authorization": f"Bearer {key}", "Content-Type": "application/json"},
        json=payload,
        timeout=timeout,
    )
    if res.status_code != 200:
        raise RuntimeError(f"AI 接口返回 HTTP {res.status_code}: {res.text[:160]}")
    data = res.json()
    return str(((data.get("choices") or [{}])[0].get("message") or {}).get("content") or "")


# ---------------------------------------------------------------------------
# 引擎
# ---------------------------------------------------------------------------
class ProactiveEngine:
    """运行在后台守护进程内的主动发起调度器（草稿确认制）。"""

    def __init__(self, cfg_getter, db_engine, log_fn, base_prompt_fn=None, llm_fn=None, data_dir=None):
        self.cfg_getter = cfg_getter
        self.db_engine = db_engine
        self.log = log_fn
        self._base_prompt_fn = base_prompt_fn
        self._llm_fn = llm_fn
        self.data_dir = data_dir or RUNTIME_DIR
        self._lock = threading.RLock()
        self._stop_event = threading.Event()
        self._thread = None
        self._warned = set()
        self._started = False

    # ---- 生命周期 ----
    def start(self):
        if self._started:
            return
        self._stop_event.clear()
        self._thread = threading.Thread(target=self._loop, name="wx-proactive", daemon=True)
        self._thread.start()
        self._started = True
        self.log("⏰ [主动发起引擎] 已启动（草稿确认制：只生成草稿，人工确认后才发送）")

    def stop(self):
        self._stop_event.set()
        self._started = False

    def _loop(self):
        interval = float(DEFAULT_PROACTIVE["check_interval_seconds"])
        while not self._stop_event.is_set():
            try:
                cfg = self.cfg_getter() or {}
                conf = normalize_proactive_config(cfg.get("proactive"))
                interval = float(conf.get("check_interval_seconds") or interval)
                self._tick(cfg, conf)
            except Exception as e:
                self.log(f"⚠️ [主动发起引擎异常] {e}")
            self._stop_event.wait(max(3.0, interval))

    # ---- 主循环 ----
    def _tick(self, cfg, conf):
        # 注意：模型调用不占用 self._lock，避免阻塞监听线程里的 on_peer_message（对方回复要立即复位）
        self._process_commands(cfg, conf)
        if not conf.get("enabled"):
            return
        contacts = conf.get("contacts") or {}
        if not contacts:
            return
        now = time.time()
        self._cleanup_drafts(now)
        for name, plan in contacts.items():
            try:
                self._maybe_generate(cfg, conf, name, plan, now)
            except Exception as e:
                self.log(f"⚠️ [主动发起·{name}] 判断/生成异常: {e}")

    def _cleanup_drafts(self, now):
        with self._lock:
            drafts = load_drafts(self.data_dir)
            changed = False
            for d in drafts:
                if not isinstance(d, dict):
                    continue
                if (
                    d.get("status") == "sending"
                    and (now - float(d.get("updated_at") or 0)) > 120
                ):
                    d["status"] = "pending"
                    d["note"] = "上次发送中断，请核对是否已发出后再决定是否重发"
                    d["updated_at"] = now
                    changed = True
                    continue
                if (
                    d.get("status") == "pending"
                    and (now - float(d.get("created_at") or 0)) > DRAFT_TTL_SECONDS
                ):
                    d["status"] = "expired"
                    d["note"] = "超过 24 小时未确认，草稿自动作废"
                    d["updated_at"] = now
                    changed = True
            if len(drafts) > DRAFT_KEEP_LIMIT:
                drafts = drafts[-DRAFT_KEEP_LIMIT:]
                changed = True
            if changed:
                save_drafts(drafts, self.data_dir)

    def _maybe_generate(self, cfg, conf, name, plan, now):
        """自动判断入口：锁内只做规则判断与状态快照，锁外读上下文并调用模型。"""
        with self._lock:
            state = load_state(self.data_dir)
            cs = state.get(name)
            if not isinstance(cs, dict):
                cs = {}
                state[name] = cs
            allowed, reason, cooldown_until = evaluate_gate(now, plan, cs, conf.get("quiet_hours"))
            if cooldown_until and float(cs.get("cooldown_until") or 0) < cooldown_until:
                cs["cooldown_until"] = cooldown_until
                cs["backed_off"] = True
                cs["last_block_reason"] = reason
                cs["updated_at"] = now
                save_state(state, self.data_dir)
                self.log(f"🧊 [主动发起·{name}] {reason}，退让冷却、等对方回复后再恢复")
                return
            if not allowed:
                if cs.get("last_block_reason") != reason:
                    cs["last_block_reason"] = reason
                    cs["updated_at"] = now
                    save_state(state, self.data_dir)
                return
            if float(cs.get("next_generate_at") or 0) > now:
                return
            if self._pending_draft_for(name, load_drafts(self.data_dir), now):
                return
            target = self._resolve_target(name)
            if target is None:
                key = f"target_missing:{name}"
                if key not in self._warned:
                    self._warned.add(key)
                    self.log(
                        f"⚠️ [主动发起·{name}] 未在当前监听白名单里找到该联系人，暂不生成草稿"
                        f"（请确认白名单备注名与联系人一致）"
                    )
                return
            snapshot = self._snapshot(cs)
            cs["last_block_reason"] = ""
            cs["updated_at"] = now
            save_state(state, self.data_dir)
        self._run_generation(cfg, name, plan, target, snapshot, now, trigger="auto")

    @staticmethod
    def _snapshot(cs):
        cs = cs if isinstance(cs, dict) else {}
        return {
            "sent": list(cs.get("sent") or []),
            "last_peer_msg_at": float(cs.get("last_peer_msg_at") or 0.0),
            "last_initiated_at": float(cs.get("last_initiated_at") or 0.0),
            "awaiting_reply": bool(cs.get("awaiting_reply")),
            "unanswered": int(cs.get("unanswered") or 0),
        }

    def _settle_state(self, name, now, next_generate_at=None, decision=None, log_line=""):
        with self._lock:
            state = load_state(self.data_dir)
            cs = state.get(name)
            if not isinstance(cs, dict):
                cs = {}
                state[name] = cs
            if next_generate_at is not None:
                cs["next_generate_at"] = next_generate_at
            if decision is not None:
                cs["last_decision"] = decision
            cs["updated_at"] = now
            save_state(state, self.data_dir)
        if log_line:
            self.log(log_line)

    def _run_generation(self, cfg, name, plan, target, snapshot, now, trigger="auto"):
        """锁外流程：取上下文 → 调模型 → 再回锁内做二次校验并落草稿。"""
        label = "手动生成" if trigger == "manual" else "自动判断"
        context_text = ""
        try:
            context_text = self.db_engine.build_chat_context(target.username, with_date=True) or ""
        except Exception as e:
            self.log(f"⚠️ [主动发起·{name}] 读取聊天上下文失败: {e}")
        base_prompt = ""
        if self._base_prompt_fn is not None:
            try:
                base_prompt = self._base_prompt_fn(name) or ""
            except Exception as e:
                self.log(f"⚠️ [主动发起·{name}] 组装基础人设失败: {e}")
        recent = format_recent_initiations(snapshot.get("sent"))
        timeline = build_timeline_notes(snapshot, now)
        system_prompt, user_prompt = build_proactive_prompt(
            name, plan, base_prompt, context_text, recent, timeline=timeline, now_ts=now
        )
        try:
            raw = self._call_llm(cfg, system_prompt, user_prompt)
        except Exception as e:
            self._settle_state(
                name,
                now,
                next_generate_at=now + 1800.0,
                log_line=f"⚠️ [主动发起·{name}] {label}失败：{e}",
            )
            return
        decision = parse_draft_decision(raw)
        with self._lock:
            state = load_state(self.data_dir)
            cs = state.get(name)
            if not isinstance(cs, dict):
                cs = {}
                state[name] = cs
            # 二次校验：生成期间对方已回复 / 已有新草稿，丢弃本次结果
            if float(cs.get("last_peer_msg_at") or 0) > snapshot["last_peer_msg_at"]:
                cs["last_decision"] = {
                    "at": now,
                    "should_send": False,
                    "reason": "生成期间对方已回复，本次草稿已丢弃",
                    "trigger": trigger,
                }
                cs["next_generate_at"] = 0.0
                cs["updated_at"] = now
                save_state(state, self.data_dir)
                self.log(f"♻️ [主动发起·{name}] 生成期间对方已回复，本次草稿已丢弃")
                return
            if self._pending_draft_for(name, load_drafts(self.data_dir), now):
                self.log(f"ℹ️ [主动发起·{name}] 已有待确认草稿，本次结果已丢弃")
                return
            if decision is None:
                cs["last_decision"] = {
                    "at": now,
                    "should_send": False,
                    "reason": "模型输出无法解析",
                    "trigger": trigger,
                }
                cs["next_generate_at"] = now + 1800.0
                cs["updated_at"] = now
                save_state(state, self.data_dir)
                self.log(f"⚠️ [主动发起·{name}] 模型输出无法解析，30 分钟后再试")
                return
            cs["last_decision"] = {
                "at": now,
                "should_send": decision["should_send"],
                "reason": decision["reason"],
                "trigger": trigger,
            }
            cs["updated_at"] = now
            if not decision["should_send"]:
                cs["next_generate_at"] = now + 2 * 3600.0
                save_state(state, self.data_dir)
                self.log(
                    f"🤔 [主动发起·{name}] {label}判断此刻暂不发起：{decision['reason'] or '无合适由头'}"
                )
                return
            risk = check_draft_risk(
                decision["message"],
                plan,
                recent_texts=[s.get("text") for s in snapshot.get("sent") or [] if isinstance(s, dict)],
            )
            if risk:
                cs["next_generate_at"] = now + 4 * 3600.0
                save_state(state, self.data_dir)
                self.log(f"🚧 [主动发起·{name}] 草稿被风控拦截（{risk}）：{decision['message']}")
                return
            drafts = load_drafts(self.data_dir)
            draft = {
                "id": uuid.uuid4().hex[:12],
                "contact": name,
                "username": target.username,
                "text": decision["message"],
                "reason": decision["reason"],
                "hook": decision["hook"],
                "confidence": decision["confidence"],
                "stage": plan.get("stage") or STAGES[0],
                "status": "pending",
                "created_at": now,
                "created_at_text": time.strftime("%Y-%m-%d %H:%M", time.localtime(now)),
                "updated_at": now,
                "note": "",
            }
            drafts.append(draft)
            save_drafts(drafts, self.data_dir)
            cs["next_generate_at"] = now + 3600.0
            save_state(state, self.data_dir)
            self.log(
                f"📝 [主动发起·{name}] 已生成待确认草稿：{decision['message']}"
                f"（理由：{decision['reason'] or '—'}，请在控制台「主动聊天」确认或改写）"
            )

    def _call_llm(self, cfg, system_prompt, user_prompt):
        if self._llm_fn is not None:
            return self._llm_fn(cfg, system_prompt, user_prompt)
        return call_llm_chat(cfg, system_prompt, user_prompt)

    def _resolve_target(self, name):
        targets = getattr(self.db_engine, "targets", None) or {}
        for t in list(targets.values()):
            if getattr(t, "canonical", "") == name and not getattr(t, "is_group", False):
                return t
        return None

    @staticmethod
    def _pending_draft_for(name, drafts, now):
        for d in drafts:
            if not isinstance(d, dict):
                continue
            if d.get("contact") != name or d.get("status") != "pending":
                continue
            if (now - float(d.get("created_at") or 0)) > DRAFT_TTL_SECONDS:
                continue
            return True
        return False

    # ---- 命令处理（确认 / 跳过 / 立即生成）----
    def _process_commands(self, cfg, conf):
        self._cleanup_drafts(time.time())
        with self._lock:
            cmds = pop_commands(self.data_dir)
        for cmd in cmds:
            action = str(cmd.get("action") or "").strip()
            try:
                if action == "generate":
                    self._handle_generate_command(cfg, conf, cmd)
                elif action in ("approve", "reject"):
                    self._handle_draft_command(cfg, conf, action, cmd)
            except Exception as e:
                self.log(f"⚠️ [主动发起] 命令处理异常（{action}）：{e}")

    def _handle_generate_command(self, cfg, conf, cmd):
        name = str(cmd.get("contact") or "").strip()
        plan = (conf.get("contacts") or {}).get(name)
        if not plan:
            self.log(f"⚠️ [主动发起] 手动生成失败：联系人【{name}】未配置主动计划")
            return
        now = time.time()
        with self._lock:
            target = self._resolve_target(name)
            if target is None:
                self.log(f"⚠️ [主动发起] 手动生成失败：当前监听里找不到【{name}】")
                return
            if self._pending_draft_for(name, load_drafts(self.data_dir), now):
                self.log(f"ℹ️ [主动发起·{name}] 已有待确认草稿，未重复生成")
                return
            state = load_state(self.data_dir)
            cs = state.get(name)
            if not isinstance(cs, dict):
                cs = {}
                state[name] = cs
            snapshot = self._snapshot(cs)
            cs["updated_at"] = now
            save_state(state, self.data_dir)
        # 手动触发绕过时间闸门，但仍走同一套出稿与风控流程
        self._run_generation(cfg, name, plan, target, snapshot, now, trigger="manual")

    def _handle_draft_command(self, cfg, conf, action, cmd):
        draft_id = str(cmd.get("draft_id") or "").strip()
        now = time.time()
        with self._lock:
            drafts = load_drafts(self.data_dir)
            draft = next(
                (
                    d
                    for d in drafts
                    if isinstance(d, dict)
                    and d.get("id") == draft_id
                    and d.get("status") == "pending"
                ),
                None,
            )
            if draft is None:
                self.log(f"⚠️ [主动发起] 命令无效：草稿 {draft_id} 不存在或已处理")
                return
            name = str(draft.get("contact") or "")
            if action == "reject":
                draft["status"] = "rejected"
                draft["note"] = str(cmd.get("note") or "已跳过")
                draft["updated_at"] = now
                save_drafts(drafts, self.data_dir)
                self.log(f"⏭️ [主动发起·{name}] 已跳过本次草稿")
                return
            text = clean_draft_message(cmd.get("text") or draft.get("text") or "")
            if not text:
                self.log(f"⚠️ [主动发起·{name}] 确认发送失败：草稿文本为空")
                return
            target = self._resolve_target(name)
            if target is None:
                draft["status"] = "failed"
                draft["note"] = "未找到联系人会话"
                draft["updated_at"] = now
                save_drafts(drafts, self.data_dir)
                self.log(f"🚫 [主动发起·{name}] 发送失败：当前监听里找不到该联系人")
                return
            draft["text"] = text
            draft["updated_at"] = now
            draft["status"] = "sending"
            save_drafts(drafts, self.data_dir)
        # 发送会操作微信窗口且耗时，放在锁外执行，避免阻塞对方回复回调
        ok, uncertain = self.db_engine.send_reply(target, text)
        with self._lock:
            drafts = load_drafts(self.data_dir)
            draft = next(
                (d for d in drafts if isinstance(d, dict) and d.get("id") == draft_id), None
            )
            if draft is not None:
                draft["updated_at"] = now
                if not (ok or uncertain):
                    draft["status"] = "pending"
                    draft["note"] = "发送未成功，可再次确认发送"
                else:
                    draft["status"] = "sent"
                    draft["note"] = "已提交，回读验真未确认" if uncertain else "已发送并回读验真"
                save_drafts(drafts, self.data_dir)
            if not (ok or uncertain):
                self.log(f"🚫 [主动发起·{name}] 发送失败：{text}")
                return
            state = load_state(self.data_dir)
            cs = state.get(name)
            if not isinstance(cs, dict):
                cs = {}
                state[name] = cs
            plan = (conf.get("contacts") or {}).get(name) or normalize_contact_plan({})
            was_awaiting = bool(cs.get("awaiting_reply"))
            cs["unanswered"] = (int(cs.get("unanswered") or 0) + 1) if was_awaiting else 1
            cs["awaiting_reply"] = True
            cs["backed_off"] = False
            cs["last_initiated_at"] = now
            cs["cooldown_until"] = 0.0
            cs["last_block_reason"] = ""
            cs["next_generate_at"] = now + float(plan.get("min_gap_hours") or 20.0) * 3600.0
            sent = list(cs.get("sent") or [])
            sent.append(
                {
                    "at": now,
                    "date": time.strftime("%Y-%m-%d", time.localtime(now)),
                    "text": text,
                    "hook": draft.get("hook") if draft else "",
                }
            )
            cs["sent"] = sent[-20:]
            cs["updated_at"] = now
            save_state(state, self.data_dir)
            self.log(f"📨 [主动发起·{name}] 已确认发送：{text}")

    # ---- 对方回复回调（由 DB 引擎在监听到非本人消息时调用）----
    def on_peer_message(self, username, item=None):
        try:
            with self._lock:
                target = None
                targets = getattr(self.db_engine, "targets", None) or {}
                target = targets.get(username)
                if target is None:
                    return
                canonical = getattr(target, "canonical", "")
                if not canonical or getattr(target, "is_group", False):
                    return
                now = time.time()
                state = load_state(self.data_dir)
                cs = state.get(canonical)
                if not isinstance(cs, dict):
                    cs = {}
                    state[canonical] = cs
                cs["awaiting_reply"] = False
                cs["unanswered"] = 0
                cs["backed_off"] = False
                cs["last_peer_msg_at"] = now
                cs["last_peer_text"] = str(getattr(item, "text", "") or "")[:80]
                cs["cooldown_until"] = 0.0
                cs["next_generate_at"] = 0.0
                cs["updated_at"] = now
                save_state(state, self.data_dir)
                drafts = load_drafts(self.data_dir)
                changed = False
                for d in drafts:
                    if (
                        isinstance(d, dict)
                        and d.get("contact") == canonical
                        and d.get("status") == "pending"
                    ):
                        d["status"] = "expired"
                        d["note"] = "对方已回复，草稿自动作废"
                        d["updated_at"] = now
                        changed = True
                if changed:
                    save_drafts(drafts, self.data_dir)
        except Exception as e:
            try:
                self.log(f"⚠️ [主动发起] 回复回调处理异常: {e}")
            except Exception:
                pass
