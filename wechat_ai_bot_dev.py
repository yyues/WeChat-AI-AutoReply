# -*- coding: utf-8 -*-
"""PC 微信 AI 自动回复后台守护进程（数据库直读监听版）。"""
import ctypes
from ctypes import wintypes
import hashlib
import json
import math
import os
import re
import sys
import time

import requests

try:
    import knowledge_base as kb_engine
except Exception:
    kb_engine = None

try:
    import media_vision as mv_engine
except Exception:
    mv_engine = None

try:
    import skills_engine
except Exception:
    skills_engine = None

try:
    import chat_prompt_builder
except Exception:
    chat_prompt_builder = None

try:
    from wechat_db_engine import WechatDBEngine
except Exception:
    WechatDBEngine = None

try:
    import proactive_engine
except Exception:
    proactive_engine = None

kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
kernel32.CreateMutexW.argtypes = [ctypes.c_void_p, wintypes.BOOL, wintypes.LPCWSTR]
kernel32.CreateMutexW.restype = wintypes.HANDLE
kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
kernel32.CloseHandle.restype = wintypes.BOOL

if getattr(sys, "frozen", False):
    BASE_DIR = os.path.dirname(sys.executable)
else:
    BASE_DIR = os.path.dirname(os.path.abspath(__file__))

CONFIG_FILE = os.path.join(BASE_DIR, "wechat_config_dev.json")
PID_FILE = os.path.join(BASE_DIR, "wechat_bot_dev.pid")
LOG_FILE = os.path.join(BASE_DIR, "wechat_bot_dev.log")

try:
    if sys.stdout:
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    if sys.stderr:
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")
except Exception:
    pass

LOG_MAX_BYTES = 5 * 1024 * 1024
LOG_BACKUP_COUNT = 3
_LOG_ROTATE_CHECK_CNT = 0


def _rotate_log_if_needed():
    global _LOG_ROTATE_CHECK_CNT
    _LOG_ROTATE_CHECK_CNT += 1
    if _LOG_ROTATE_CHECK_CNT % 50 != 1:
        return
    try:
        if not os.path.exists(LOG_FILE) or os.path.getsize(LOG_FILE) < LOG_MAX_BYTES:
            return
        for idx in range(LOG_BACKUP_COUNT, 0, -1):
            src = LOG_FILE if idx == 1 else f"{LOG_FILE}.{idx - 1}"
            dst = f"{LOG_FILE}.{idx}"
            if os.path.exists(src):
                try:
                    os.replace(src, dst)
                except Exception:
                    pass
    except Exception:
        pass


def log(msg):
    timestamp = time.strftime("[%Y-%m-%d %H:%M:%S]")
    line = f"{timestamp} {msg}"
    try:
        print(line, flush=True)
    except Exception:
        try:
            print(line.encode("gbk", errors="ignore").decode("gbk"), flush=True)
        except Exception:
            pass
    try:
        _rotate_log_if_needed()
        with open(LOG_FILE, "a", encoding="utf-8") as f:
            f.write(line + "\n")
    except Exception:
        pass


# =============================================================================
# 1. CONFIG
# =============================================================================
_LAST_GOOD_CONFIG = None
_LAST_CONFIG_SIG = None
_LAST_CONFIG_API_KEY = ""
GEN_FAIL_RETRY = {}
_LAST_GEN_ERROR_KIND = None
_LAST_NO_KEY_LOG_TS = 0.0
_CFG_WARNED = set()

DEFAULT_CONFIG = {
    "whitelist_mode": True,
    "whitelist": ["好友备注A", "好友备注B"],
    "blacklist": ["文件传输助手", "微信团队", "订阅号", "公众号", "服务号"],
    "ai_engine": "openai_api",
    "openai_api": {
        "api_key": "",
        "api_base": "https://api.xiaomimimo.com/v1",
        "model": "mimo-v2.6-flash",
        "temperature": 0.7,
    },
    "system_prompt": (
        "你现在是微信账号的主人（真实本人）。请以我（主人本人）的第一人称、自然口语、亲切随和的日常语气直接回复微信好友的消息。"
        "就像我本人在用手机打字聊天一样自然。严禁透露任何AI、机器人或助理身份，严禁使用客套机械的客服腔，严禁输出任何解释或markdown格式，直接输出我回复的那句话。"
    ),
    "default_persona": "默认",
    "chat_analyze_prompt": "",
    "reply_delay_seconds": 0.0,
    "check_interval_seconds": 0.8,
    "reply_debounce_seconds": 0.8,
    "ignored_keywords": ["按住鼠标", "语音输入文字", "按住说话", "按Enter发送", "发送(S)"],
    "friend_personas": {},
    "friend_skills": {},
    "wechat_data_dir": "",
    "wechat_account": "",
    "wechat_source": {"interval": 1.0, "resolve_refresh_seconds": 30.0},
    "context_history_count": 20,
    "context_history_max_chars": 3000,
}


def _normalize_runtime_config(loaded):
    cfg = dict(DEFAULT_CONFIG)
    cfg.update(loaded)
    src_default = dict(DEFAULT_CONFIG["wechat_source"])
    src_loaded = loaded.get("wechat_source") if isinstance(loaded.get("wechat_source"), dict) else {}
    src = dict(src_default)
    src.update(src_loaded)
    try:
        src["interval"] = max(0.5, min(10.0, float(src.get("interval", 1.0))))
    except Exception:
        src["interval"] = 1.0
    try:
        src["resolve_refresh_seconds"] = max(
            5.0, min(600.0, float(src.get("resolve_refresh_seconds", 30.0)))
        )
    except Exception:
        src["resolve_refresh_seconds"] = 30.0
    cfg["wechat_source"] = src
    try:
        cfg["reply_debounce_seconds"] = max(
            0.0, min(5.0, float(cfg.get("reply_debounce_seconds", 0.8)))
        )
    except Exception:
        cfg["reply_debounce_seconds"] = 0.8
    try:
        cfg["context_history_count"] = max(
            5, min(100, int(float(cfg.get("context_history_count", 20))))
        )
    except Exception:
        cfg["context_history_count"] = 20
    try:
        cfg["context_history_max_chars"] = max(
            500, min(10000, int(float(cfg.get("context_history_max_chars", 3000))))
        )
    except Exception:
        cfg["context_history_max_chars"] = 3000
    cfg["wechat_data_dir"] = str(cfg.get("wechat_data_dir") or "").strip()
    cfg["wechat_account"] = str(cfg.get("wechat_account") or "").strip()
    if chat_prompt_builder is not None:
        cfg = chat_prompt_builder.normalize_chat_prompt_config(cfg)
    if proactive_engine is not None:
        cfg["proactive"] = proactive_engine.normalize_proactive_config(cfg.get("proactive"))
    return cfg


def load_config():
    global _LAST_GOOD_CONFIG, _LAST_CONFIG_SIG, _LAST_CONFIG_API_KEY
    if os.path.exists(CONFIG_FILE):
        try:
            st = os.stat(CONFIG_FILE)
            cur_sig = (st.st_mtime_ns, st.st_size)
        except OSError:
            cur_sig = None

        if cur_sig is not None and cur_sig == _LAST_CONFIG_SIG and _LAST_GOOD_CONFIG is not None:
            return _LAST_GOOD_CONFIG

        for attempt in range(3):
            try:
                with open(CONFIG_FILE, "r", encoding="utf-8") as f:
                    loaded = json.load(f)
                if isinstance(loaded, dict):
                    oa = loaded.get("openai_api") if isinstance(loaded.get("openai_api"), dict) else {}
                    new_key = str(oa.get("api_key") or loaded.get("api_key") or "").strip()
                    if new_key and new_key != _LAST_CONFIG_API_KEY:
                        GEN_FAIL_RETRY.clear()
                    _LAST_CONFIG_API_KEY = new_key
                    _LAST_GOOD_CONFIG = _normalize_runtime_config(loaded)
                    try:
                        st_after = os.stat(CONFIG_FILE)
                        _LAST_CONFIG_SIG = (st_after.st_mtime_ns, st_after.st_size)
                    except OSError:
                        _LAST_CONFIG_SIG = cur_sig
                    return _LAST_GOOD_CONFIG
                break
            except Exception:
                if attempt < 2:
                    time.sleep(0.03 * (attempt + 1))
        if _LAST_GOOD_CONFIG is not None:
            return _LAST_GOOD_CONFIG
    return _normalize_runtime_config({})


def cfg_float(dct, key, default):
    """健壮读取非负有限数字配置项：非法/NaN/Inf/负数/缺失时回退默认值，每个键只告警一次防刷屏"""
    try:
        raw = dct.get(key, default)
        if raw is None or isinstance(raw, bool):
            raise ValueError("invalid type")
        val = float(raw)
        if not math.isfinite(val) or val < 0.0:
            raise ValueError("out of range")
        return val
    except Exception:
        if key not in _CFG_WARNED:
            _CFG_WARNED.add(key)
            log(f"⚠️ [配置项无效] {key} 不是合法非负数字，已回退默认值 {default}")
        return float(default)


# =============================================================================
# 2. NAME MATCHING HELPERS（沿用原防串发匹配语义，供规则复用与回归测试）
# =============================================================================
def normalize_for_match(text):
    if not text:
        return ""
    t = str(text).lower().strip()
    t = re.sub(r"\s+", "", t)
    t = t.replace("0", "o").replace("1", "l").replace("i", "l")
    t_clean = re.sub(r"[\^_\~\-\.\,\'\"\`\*\#\@\!\:\;\|\/\\]", "", t)
    return t_clean


_GROUP_KEYWORDS_RE = re.compile(r"群聊|交流群|互助群|通知群|工作群|家族群|同乡群|部门群")
_GROUP_TAIL_NAME_RE = re.compile(r"^.{0,6}(?:交流群|互助群|通知群|工作群|家族群|同乡群|部门群|群聊)$")
_HEADER_TYPING_SUFFIX_RE = re.compile(r"(?:\s*[·•]\s*输入中[.…]*|\s+(?:对方)?正在输入[.…]*)$")


def _has_group_member_count(text):
    if not text:
        return False
    t = str(text).strip()
    if re.search(r"[\(（]\s*\d+\s*[\)）]\s*$", t):
        return True
    name_seg = re.split(r"\s+", t, maxsplit=1)[0]
    if re.search(r"[\(（]\s*\d+\s*[\)）]$", name_seg):
        return True
    parts = re.split(r"\s+", t)
    for idx in range(1, len(parts)):
        if re.match(r"^[\(（]\s*\d+\s*[\)）]$", parts[idx]):
            return True
    return False


def is_group_chat_name(text):
    if not text:
        return False
    t = str(text).strip()
    if _GROUP_KEYWORDS_RE.search(t):
        return True
    return _has_group_member_count(t)


def is_name_matched_strict(contact_name, whitelist, is_header=False):
    if not contact_name or not str(contact_name).strip():
        return False, ""

    def _build_fuzzy_prefix_regex(name_clean):
        tokens = []
        for ch in name_clean:
            if ch.isspace():
                continue
            low = ch.lower()
            if low in ("0", "o"):
                tokens.append("[0oO]")
            elif low in ("1", "i", "l"):
                tokens.append("[1iIlL]")
            elif re.match(r"[\^_\~\-\.\,\'\"\`\*\#\@\!\:\;\|\/\\]", ch):
                tokens.append(r"[\^_\~\-\.\,\'\"\`\*\#\@\!\:\;\|\/\\]?")
            else:
                tokens.append(re.escape(ch))
        if not tokens:
            return None
        return re.compile(r"^\s*" + r"\s*".join(tokens), re.IGNORECASE)

    c_raw = str(contact_name).strip()

    if is_header:
        if is_group_chat_name(c_raw):
            return False, ""
        c_title = _HEADER_TYPING_SUFFIX_RE.sub("", c_raw).strip()
        if not c_title:
            return False, ""
        has_ellipsis = bool(re.search(r"(?:\.{2,}|…+)$", c_title))
        c_stem = re.sub(r"(?:\.{2,}|…+)$", "", c_title).strip() if has_ellipsis else c_title
        norm_title = normalize_for_match(c_title)
        norm_stem = normalize_for_match(c_stem)
        if not norm_title:
            return False, ""
        for t in whitelist:
            if not isinstance(t, str):
                continue
            t_clean = t.strip()
            if not t_clean:
                continue
            norm_w = normalize_for_match(t_clean)
            if not norm_w:
                continue
            if norm_title == norm_w:
                return True, t_clean
            if has_ellipsis and len(norm_stem) >= 3 and norm_w.startswith(norm_stem) and len(norm_w) > len(norm_stem):
                return True, t_clean
        return False, ""

    raw_variants = [c_raw]
    stripped = re.sub(r"^\d{1,2}(?=[^\d])", "", c_raw).strip()
    if stripped and stripped != c_raw:
        raw_variants.append(stripped)

    for r in raw_variants:
        if _has_group_member_count(r):
            return False, ""

    for r in raw_variants:
        has_ellipsis = bool(re.search(r"(?:\.{2,}|…+)$", r))
        r_stem = re.sub(r"(?:\.{2,}|…+)$", "", r).strip() if has_ellipsis else r
        norm_ocr = normalize_for_match(r)
        norm_stem = normalize_for_match(r_stem)
        if not norm_ocr:
            continue
        for t in whitelist:
            if not isinstance(t, str):
                continue
            t_clean = t.strip()
            if not t_clean or is_group_chat_name(t_clean):
                continue
            norm_w = normalize_for_match(t_clean)
            if not norm_w:
                continue
            if norm_ocr == norm_w:
                return True, t_clean
            if len(norm_w) < 2 or len(norm_ocr) < 2:
                continue
            if norm_ocr.startswith(norm_w):
                m = re.match(re.escape(t_clean), r, re.IGNORECASE)
                if not m:
                    fuzzy_re = _build_fuzzy_prefix_regex(t_clean)
                    m = fuzzy_re.match(r) if fuzzy_re else None
                if not m:
                    continue
                tail = r[m.end():]
                if tail and re.match(r"[0-9A-Za-z\u4e00-\u9fff_\-\.]", tail[0]):
                    continue
                tail_s = tail.strip()
                if tail_s and _GROUP_TAIL_NAME_RE.match(tail_s):
                    continue
                return True, t_clean
            if has_ellipsis and len(norm_stem) >= 3 and norm_w.startswith(norm_stem) and len(norm_w) > len(norm_stem):
                if not is_group_chat_name(r):
                    return True, t_clean
            if (not has_ellipsis) and len(norm_ocr) >= 6 and norm_w.startswith(norm_ocr) and len(norm_w) <= len(norm_ocr) + 1:
                if not is_group_chat_name(r):
                    return True, t_clean

    return False, ""


# =============================================================================
# 3. LLM BRAIN & REPLY GENERATION
# =============================================================================
def clean_ai_reply(reply):
    if not reply:
        return ""
    reply = re.sub(r"<think>.*?</think>", "", reply, flags=re.DOTALL | re.IGNORECASE)
    reply = re.sub(r"<think>.*$", "", reply, flags=re.DOTALL | re.IGNORECASE)
    reply = re.sub(r"(?m)^\s{0,3}#{1,6}\s+", "", reply)
    reply = re.sub(r"\*\*(.+?)\*\*", r"\1", reply, flags=re.DOTALL)
    reply = re.sub(r"__(.+?)__", r"\1", reply, flags=re.DOTALL)
    reply = re.sub(r"`([^`]+)`", r"\1", reply)
    reply = reply.strip()
    if (reply.startswith('"') and reply.endswith('"')) or (reply.startswith("“") and reply.endswith("”")):
        if len(reply) >= 2:
            reply = reply[1:-1].strip()
    return reply


def resolve_friend_persona(cfg, sender):
    """按好友备注名解析千人千面专属人设，支持去空格/忽略大小写容错及「默认」兜底。"""
    fp = cfg.get("friend_personas")
    if not isinstance(fp, dict) or not fp:
        return "", None, False

    target = str(sender or "").strip()
    if target:
        val = fp.get(target)
        if isinstance(val, str) and val.strip():
            return val.strip(), target, False
        for k, v in fp.items():
            if isinstance(k, str) and isinstance(v, str) and k.strip() == target and v.strip():
                return v.strip(), k.strip(), False
        target_low = target.lower()
        for k, v in fp.items():
            if isinstance(k, str) and isinstance(v, str) and k.strip().lower() == target_low and v.strip():
                return v.strip(), k.strip(), False

    for k, v in fp.items():
        if isinstance(k, str) and isinstance(v, str) and k.strip() == "默认" and v.strip():
            return v.strip(), "默认", True

    return "", None, False


def _load_chat_profiles(cfg):
    """从知识库读取受管档案，并兼容尚未迁移的旧配置字段。"""
    contact_map = {}
    self_map = {}
    if kb_engine is not None:
        try:
            mgr = kb_engine.get_manager()
            contact_map = mgr.list_contact_profiles()
            self_map = mgr.list_self_profiles()
        except Exception as e:
            log(f"⚠️ [聊天档案读取异常，已降级] {e}")

    legacy_skills = {}
    if skills_engine is not None:
        try:
            legacy_skills = skills_engine.sanitize_friend_skills(cfg.get("friend_skills"))
        except Exception:
            legacy_skills = {}
    legacy_personas = cfg.get("friend_personas") if isinstance(cfg.get("friend_personas"), dict) else {}
    for key in set(legacy_personas.keys()) | set(legacy_skills.keys()):
        if key in contact_map:
            continue
        contact_map[key] = {
            "my_persona": "",
            "persona": str(legacy_personas.get(key) or "").strip(),
            "basic_info": "",
            "cautions": "",
            "events": [],
            "skills": list(legacy_skills.get(key) or []),
        }
    return contact_map, self_map


def _load_custom_reply_rules(cfg):
    """从知识库读取用户维护的自定义回复规则（未启用/为空时返回空字典）。"""
    if kb_engine is None:
        return {}
    try:
        return kb_engine.get_manager().list_custom_replies()
    except Exception as e:
        log(f"⚠️ [自定义回复规则读取异常，已降级] {e}")
        return {}


def generate_ai_reply(sender, message_content, images=None, chat_history_text=""):
    global _LAST_GEN_ERROR_KIND, _LAST_NO_KEY_LOG_TS
    _LAST_GEN_ERROR_KIND = None
    cfg = load_config()
    now_time = time.strftime("%H:%M")

    contact_map, self_map = _load_chat_profiles(cfg)
    if chat_prompt_builder is not None:
        system_prompt, prompt_meta = chat_prompt_builder.build_chat_prompt(
            cfg, sender, now_time, contact_map, self_map
        )
    else:
        system_prompt, prompt_meta = (cfg.get("system_prompt") or "").strip(), {
            "self_profile_name": "默认", "self_fallback": True, "missing_binding": "",
            "profile_key": None, "has_profile": False, "event_count": 0,
            "is_default_profile": False, "skills": [],
        }

    if prompt_meta.get("self_fallback"):
        log(f"🎭 [我的档案] 好友【{sender}】使用默认我的档案：{prompt_meta.get('self_profile_name')}")
    else:
        log(f"🎭 [我的档案] 好友【{sender}】已绑定我的档案：{prompt_meta.get('self_profile_name')}")
    if prompt_meta.get("missing_binding"):
        log(f"⚠️ [我的档案缺失] 绑定的档案未找到：{prompt_meta.get('missing_binding')}，已回落默认")
    if prompt_meta.get("has_profile"):
        key = prompt_meta.get("profile_key")
        suffix = "（回落默认档案）" if prompt_meta.get("is_default_profile") else ""
        log(f"🧠 [联系人档案] 已为【{sender}】命中档案（键：{key}），关键事件 {prompt_meta.get('event_count', 0)} 条{suffix}")
    else:
        log(f"🧠 [联系人档案] 好友【{sender}】暂无档案，按基础人设回复")

    if skills_engine is not None:
        try:
            skills_block, loaded_skills, missing_skills = skills_engine.build_skills_prompt_for_names(
                cfg, sender, prompt_meta.get("skills") or []
            )
            if skills_block:
                system_prompt += "\n" + skills_block
                log(f"🧩 [专属技能] 已为【{sender}】挂载内置技能: {', '.join(loaded_skills)}")
            if missing_skills:
                log(f"⚠️ [专属技能缺失] 好友【{sender}】绑定的技能未找到: {', '.join(missing_skills)}")
        except Exception as e:
            log(f"⚠️ [专属技能加载异常，已跳过] {e}")

    if kb_engine is not None:
        kb_cfg = cfg.get("knowledge_base")
        if not isinstance(kb_cfg, dict):
            kb_cfg = {"enabled": True}
        if kb_cfg.get("enabled", True):
            try:
                kb_res = kb_engine.retrieve_for_query(message_content, kb_cfg, sender=sender)
                kb_block = kb_engine.build_kb_prompt_block(kb_res)
                if kb_block:
                    system_prompt += kb_block
                    mode = kb_res.get("mode", "")
                    ms = kb_res.get("elapsed_ms", 0)
                    if mode == "direct":
                        log(f"📚 [知识库直通] 全量挂载 {kb_res.get('total_enabled_docs', 0)} 份文档 ({kb_res.get('total_enabled_chars', 0)} 字, {ms}ms)")
                    else:
                        hit_names = list(dict.fromkeys(h.get("doc_name", "") for h in kb_res.get("hits", [])))
                        log(f"📚 [知识库命中] BM25 召回 {len(kb_res.get('hits', []))} 段 ({', '.join(hit_names[:3])}, {ms}ms)")
            except Exception as e:
                log(f"⚠️ [知识库检索异常，已降级为常规回复] {e}")

    if chat_history_text:
        system_prompt += "\n" + str(chat_history_text).strip()
        log(f"🧠 [真实上下文] 已注入最近聊天记录（{len(str(chat_history_text))} 字）")

    custom_rules = _load_custom_reply_rules(cfg)
    if custom_rules and chat_prompt_builder is not None:
        try:
            target_conf = chat_prompt_builder.lookup_target_config(cfg, sender)
            rule_block, rule_meta = chat_prompt_builder.build_custom_reply_prompt(
                custom_rules,
                message_content,
                sender=sender,
                chat_history_text=chat_history_text,
                target_config=target_conf,
            )
            matched = rule_meta.get("matched") or []
            if rule_block:
                system_prompt += "\n" + rule_block
            if matched:
                desc = "、".join(
                    (m.get("name") or "未命名")
                    + (f"[{'/'.join(m.get('hit_keywords') or [])}]" if m.get("hit_keywords") else "[常驻]")
                    for m in matched
                )
                log(f"🎯 [自定义回复] 命中规则: {desc}")
            else:
                log("🎯 [自定义回复] 已配置规则但当前消息未命中，按常规回复")
        except Exception as e:
            log(f"⚠️ [自定义回复规则注入异常，已跳过] {e}")

    oa = cfg.get("openai_api") or {}
    api_base = str(oa.get("api_base") or cfg.get("api_url") or "https://api.xiaomimimo.com/v1").strip().rstrip("/")
    url = api_base if api_base.endswith("/chat/completions") else f"{api_base}/chat/completions"
    key = oa.get("api_key") or cfg.get("api_key") or ""
    model = oa.get("model") or cfg.get("api_model") or "mimo-v2.6-flash"
    temperature = cfg_float(oa, "temperature", 0.7)

    if not key or not url:
        _LAST_GEN_ERROR_KIND = "no_key"
        now_k = time.time()
        if (now_k - _LAST_NO_KEY_LOG_TS) >= 30.0:
            _LAST_NO_KEY_LOG_TS = now_k
            log("⚠️ [未配置 API Key] 未检测到 API Key，暂缓自动回复。请先在控制中心【AI 引擎设置】中配置有效 Key（保存后将自动恢复）！")
        return ""

    headers = {"Authorization": f"Bearer {key}", "Content-Type": "application/json"}
    messages = [{"role": "system", "content": system_prompt}]

    has_images = bool(images and mv_engine is not None)
    if has_images:
        user_content = mv_engine.build_multimodal_user_content(message_content, images)
    else:
        user_content = message_content
    messages.append({"role": "user", "content": user_content})

    payload = {"model": model, "messages": messages, "temperature": temperature}
    req_timeout = 25 if has_images else 12
    try:
        img_tag = f" (含 {len(images)} 张图片)" if has_images else ""
        log(f"🤖 正在调用大模型 ({model}) 回复【{sender}】{img_tag}...")
        res = requests.post(url, headers=headers, json=payload, timeout=req_timeout)
        if res.status_code == 200:
            reply = res.json()["choices"][0]["message"]["content"]
            return clean_ai_reply(reply)
        if has_images and res.status_code in (400, 422):
            log(f"⚠️ [多模态视觉受阻 HTTP {res.status_code}] 当前模型 ({model}) 可能不支持图片输入：{res.text[:120]}")
            if (message_content or "").strip():
                log("↩️ [自动降级] 已自动退回纯文本模式重试回复...")
                messages[-1] = {"role": "user", "content": message_content}
                res2 = requests.post(url, headers=headers, json={"model": model, "messages": messages, "temperature": temperature}, timeout=12)
                if res2.status_code == 200:
                    return clean_ai_reply(res2.json()["choices"][0]["message"]["content"])
                log(f"⚠️ [降级纯文本请求失败 HTTP {res2.status_code}] {res2.text[:100]}")
        else:
            log(f"⚠️ [API HTTP {res.status_code}] {res.text[:100]}")
    except Exception as e:
        log(f"⚠️ [API 请求异常] {e}")

    _LAST_GEN_ERROR_KIND = "api_error"
    return ""


# =============================================================================
# 4. DAEMON MAIN LOOP
# =============================================================================
_BOT_MUTEX_HANDLE = None
ENGINE_RETRY_SECONDS = 5.0
_ENGINE_ERROR_LOG_INTERVAL = 30.0


def _acquire_single_instance_mutex():
    global _BOT_MUTEX_HANDLE
    try:
        dir_hash = hashlib.md5(os.path.normcase(os.path.abspath(BASE_DIR)).encode("utf-8")).hexdigest()[:12]
        mutex_name = f"Local\\WeChatAIBotDev_{dir_hash}"
        handle = kernel32.CreateMutexW(None, False, mutex_name)
        if handle and ctypes.get_last_error() == 183:
            kernel32.CloseHandle(handle)
            return False
        _BOT_MUTEX_HANDLE = handle
        return True
    except Exception:
        return True


def build_base_prompt_for(sender):
    """主动发起复用与被动回复一致的我的档案/联系人档案/专属技能人设底稿。"""
    cfg = load_config()
    contact_map, self_map = _load_chat_profiles(cfg)
    if chat_prompt_builder is None:
        return (cfg.get("system_prompt") or "").strip()
    system_prompt, _meta = chat_prompt_builder.build_chat_prompt(
        cfg, sender, time.strftime("%H:%M"), contact_map, self_map
    )
    return system_prompt or ""


def main_loop():
    if not _acquire_single_instance_mutex():
        log("⚠️ [单实例保护] 检测到当前目录已有一个微信 AI 自动回复守护进程在运行，本次重复启动已自动退出。")
        return
    try:
        with open(PID_FILE, "w", encoding="utf-8") as f:
            f.write(str(os.getpid()))
    except Exception:
        pass

    log("=" * 60)
    log("🚀 PC 微信真人拟真 AI 自动回复系统【数据库直读监听版】已启动")
    log("   消息来源: 本地 SQLCipher 数据库直读（不依赖界面 OCR）")
    log("   上下文: 每次回复自动带入最近真实聊天记录")
    log("   发送闭环: 旧版后台静默发送 + 像素气泡验收")
    log("=" * 60)

    engine = None
    proactive = None
    last_err_log = 0.0
    try:
        while True:
            try:
                if WechatDBEngine is None:
                    raise RuntimeError("缺少微信数据库引擎模块 wechat_db_engine.py 或依赖 wechatauto-replica")
                if engine is None:
                    engine = WechatDBEngine(load_config, generate_ai_reply, log)
                    engine.start()
                    if proactive_engine is not None:
                        proactive = proactive_engine.ProactiveEngine(
                            load_config,
                            engine,
                            log,
                            base_prompt_fn=build_base_prompt_for,
                        )
                        engine.peer_message_hook = proactive.on_peer_message
                        proactive.start()
                time.sleep(1.0)
            except KeyboardInterrupt:
                break
            except Exception as e:
                now_ts = time.time()
                if now_ts - last_err_log >= _ENGINE_ERROR_LOG_INTERVAL:
                    last_err_log = now_ts
                    log(f"⚠️ [数据库直读引擎启动/运行异常] {e}；将在 {int(ENGINE_RETRY_SECONDS)} 秒后重试")
                if proactive is not None:
                    try:
                        proactive.stop()
                    except Exception:
                        pass
                    proactive = None
                if engine is not None:
                    try:
                        engine.stop()
                    except Exception:
                        pass
                    engine = None
                time.sleep(ENGINE_RETRY_SECONDS)
    finally:
        if proactive is not None:
            try:
                proactive.stop()
            except Exception:
                pass
        if engine is not None:
            try:
                engine.stop()
            except Exception:
                pass
        try:
            if os.path.exists(PID_FILE):
                os.remove(PID_FILE)
        except Exception:
            pass
        log("🛑 微信 AI 自动回复守护进程已停止")


if __name__ == "__main__":
    main_loop()
