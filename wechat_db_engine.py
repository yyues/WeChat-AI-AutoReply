# -*- coding: utf-8 -*-
"""微信数据库直读消息引擎：SQLCipher 解密读取 + Listener 监听 + 上下文 + 回读验真发送。"""
import html as _html
import os
import re
import threading
import time
from dataclasses import dataclass, field
from typing import Callable, Dict, List, Optional, Set

try:
    import media_vision as mv_engine
except Exception:
    mv_engine = None


DEFAULT_CONTEXT_COUNT = 20
DEFAULT_CONTEXT_MAX_CHARS = 3000
DEFAULT_DEBOUNCE_SECONDS = 0.8

CHAT_ANALYZE_TIME_RANGES = [
    ("1m", "近1个月", 30),
    ("3m", "近3个月", 90),
    ("6m", "近半年", 180),
    ("1y", "近1年", 365),
    ("2y", "近2年", 730),
    ("3y", "近3年", 1095),
    ("4y", "近4年", 1460),
    ("5y", "近5年", 1825),
]
CHAT_ANALYZE_RANGE_DAYS = {k: days for k, _label, days in CHAT_ANALYZE_TIME_RANGES}
CHAT_ANALYZE_RANGE_LABELS = {k: label for k, label, _days in CHAT_ANALYZE_TIME_RANGES}

VOICE_PROMPT_TEXT = (
    "（好友发来一段语音，当前无法识别语音内容，请用主人自然口语礼貌告诉对方刚那条语音没听清、让对方打字说一下）"
)


def _cfg_float(cfg, key, default, lo=None, hi=None):
    try:
        raw = cfg.get(key, default)
        if raw is None or isinstance(raw, bool):
            raise ValueError
        val = float(raw)
        if val != val or val in (float("inf"), float("-inf")):
            raise ValueError
    except Exception:
        val = float(default)
    if lo is not None:
        val = max(lo, val)
    if hi is not None:
        val = min(hi, val)
    return val


def _cfg_int(cfg, key, default, lo=None, hi=None):
    try:
        raw = cfg.get(key, default)
        if raw is None or isinstance(raw, bool):
            raise ValueError
        val = int(float(raw))
    except Exception:
        val = int(default)
    if lo is not None:
        val = max(lo, val)
    if hi is not None:
        val = min(hi, val)
    return val


def _norm_name(text):
    t = str(text or "").strip()
    return re.sub(r"\s+", "", t).casefold()


def _strip_member_count(text):
    return re.sub(r"[\(（]\s*\d+\s*[\)）]\s*$", "", str(text or "").strip()).strip()


def _target_config_for(cfg, name):
    """读取白名单对象（好友/群聊）的绑定配置，缺失返回空字典。"""
    if not isinstance(cfg, dict):
        return {}
    configs = cfg.get("target_configs")
    if not isinstance(configs, dict):
        return {}
    target = str(name or "").strip()
    if not target:
        return {}
    item = configs.get(target)
    if isinstance(item, dict):
        return item
    target_low = target.lower()
    for k, v in configs.items():
        if isinstance(v, dict) and str(k or "").strip().lower() == target_low:
            return v
    return {}


def _clean_group_content(content, sender_username=""):
    text = str(content or "")
    if sender_username:
        prefix = sender_username + ":"
        if text.startswith(prefix):
            text = text[len(prefix):].lstrip("\n ")
    text = re.sub(r"^wxid_[A-Za-z0-9_-]+:\s*", "", text, count=1)
    return text.strip()


def _extract_xml_title(text):
    if not text or "<title>" not in text:
        return ""
    m = re.search(r"<title>(.*?)</title>", text, flags=re.DOTALL | re.IGNORECASE)
    if not m:
        return ""
    raw = re.sub(r"<!\[CDATA\[(.*?)\]\]>", r"\1", m.group(1), flags=re.DOTALL)
    raw = re.sub(r"<[^>]+>", "", raw)
    return _html.unescape(raw).strip()


@dataclass
class TargetInfo:
    username: str
    canonical: str
    display_name: str
    send_name: str
    is_group: bool = False


@dataclass
class MessageItem:
    username: str
    local_id: object
    sort_seq: int
    create_time: int
    mtype: str
    sender_username: str
    sender_name: str
    content: str
    text: str = ""
    images: List[dict] = field(default_factory=list)
    is_group: bool = False


def open_wechat_db(cfg=None):
    """按配置打开本地微信数据库（可复用密钥缓存）。"""
    from wechatauto import WeChatDB

    cfg = cfg or {}
    kwargs = {}
    db_dir = str(cfg.get("wechat_data_dir") or "").strip()
    account = str(cfg.get("wechat_account") or "").strip()
    if db_dir:
        kwargs["db_dir"] = db_dir
    if account:
        kwargs["account"] = account
    return WeChatDB(**kwargs)


def resolve_contact_candidates(db, entry):
    """按备注/昵称/群名精确匹配联系人，返回 {username: info}。"""
    target_norm = _norm_name(entry)
    target_base = _norm_name(_strip_member_count(entry))
    found = {}

    def add_hit(username, display, nick="", remark=""):
        if not username:
            return
        names = [_norm_name(display), _norm_name(_strip_member_count(display))]
        if nick:
            names.append(_norm_name(nick))
        if remark:
            names.append(_norm_name(remark))
        if target_norm in names or target_base in names:
            found[username] = {
                "username": username,
                "display": display or nick or remark or username,
                "nick_name": nick,
                "remark": remark,
            }

    try:
        hits = db.search_contact(entry) or []
    except Exception:
        hits = []
    for h in hits:
        if not isinstance(h, dict):
            continue
        add_hit(
            str(h.get("username") or "").strip(),
            str(h.get("remark") or h.get("nick_name") or "").strip(),
            str(h.get("nick_name") or "").strip(),
            str(h.get("remark") or "").strip(),
        )

    if not found:
        try:
            sessions = db.get_sessions(limit=500) or []
        except Exception:
            sessions = []
        for s in sessions:
            if not isinstance(s, dict):
                continue
            u = str(s.get("username") or "").strip()
            if not u:
                continue
            try:
                disp = str(db.get_nickname(u) or "").strip()
            except Exception:
                disp = ""
            add_hit(u, disp)
    return found


def resolve_contact_target(db, entry):
    """解析单个联系人/群聊；找不到或重名时抛出明确异常。"""
    name = str(entry or "").strip()
    if not name:
        raise ValueError("好友备注名不能为空")
    cands = resolve_contact_candidates(db, name)
    if not cands:
        raise ValueError(f"未在微信数据库中找到【{name}】，请确认备注名/群名是否正确")
    if len(cands) > 1:
        raise ValueError(f"【{name}】匹配到 {len(cands)} 个会话，请填写更精确的备注名")
    username, cand = next(iter(cands.items()))
    display = cand["display"] or name
    send_name = str(db.get_nickname(username) or display).strip()
    if not send_name or send_name.startswith("wxid_") or send_name.endswith("@chatroom"):
        send_name = display
    return TargetInfo(
        username=username,
        canonical=name,
        display_name=display,
        send_name=send_name,
        is_group=username.endswith("@chatroom"),
    )


def normalize_chat_analyze_range(value, default="1y"):
    raw = str(value or "").strip()
    if raw in CHAT_ANALYZE_RANGE_DAYS:
        return raw
    for key, label, _days in CHAT_ANALYZE_TIME_RANGES:
        if raw == label:
            return key
    return default


def chat_analyze_range_start_ts(range_key, now=None):
    key = normalize_chat_analyze_range(range_key)
    end_ts = int(time.time() if now is None else now)
    return end_ts - CHAT_ANALYZE_RANGE_DAYS[key] * 86400


def _load_self_wxid(db):
    wxid = str(getattr(db, "wxid", "") or "")
    if not wxid:
        try:
            wxid = str((db.get_self_info() or {}).get("username") or "")
        except Exception:
            pass
    return wxid


def _load_group_member_names(db, target):
    member_names = {}
    if not target.is_group:
        return member_names
    try:
        members = db.get_group_members(target.username) or []
    except Exception:
        members = []
    for m in members:
        if not isinstance(m, dict):
            continue
        u = str(m.get("username") or "").strip()
        if not u:
            continue
        name = str(m.get("remark") or m.get("nick_name") or "").strip()
        if name:
            member_names[u] = name
    return member_names


def _format_chat_messages_lines(db, target, msgs, self_wxid, member_names):
    msgs = [
        m for m in msgs
        if isinstance(m, dict) and str(m.get("type") or "") not in ("系统消息", "音视频通话")
    ]
    msgs.sort(key=lambda m: (int(m.get("sort_seq") or 0), int(m.get("local_id") or 0)))
    lines = []
    for m in msgs:
        mtype = str(m.get("type") or "")
        content = m.get("content")
        content = content if isinstance(content, str) else str(content or "")
        sender_username = str(m.get("sender_username") or "").strip()
        if mtype == "文本":
            text = _clean_group_content(content, sender_username)
        elif mtype == "图片":
            text = "[图片]"
        elif mtype == "动画表情":
            text = "[动画表情]"
        elif mtype == "语音":
            text = "[语音]"
        elif mtype == "视频":
            text = "[视频]"
        elif mtype == "位置":
            text = "[位置]"
        elif mtype == "文件/链接/卡片":
            title = _extract_xml_title(content)
            text = f"[分享] {title}" if title else "[文件/链接/卡片]"
        elif mtype == "红包":
            text = "[红包]"
        else:
            text = f"[{mtype or '消息'}]"
        one_line = re.sub(r"\s+", " ", text).strip()
        if not one_line:
            continue

        if sender_username and self_wxid and sender_username == self_wxid:
            speaker = "我"
        elif target.is_group:
            speaker = member_names.get(sender_username, "")
            if not speaker and sender_username:
                try:
                    nick = str(db.get_nickname(sender_username) or "").strip()
                except Exception:
                    nick = ""
                if nick and not nick.startswith("wxid_"):
                    speaker = nick
            if not speaker:
                speaker = sender_username or "群成员"
        else:
            speaker = "对方"
        try:
            ts = time.strftime("%Y-%m-%d %H:%M", time.localtime(int(m.get("create_time") or 0)))
        except Exception:
            ts = "--"
        lines.append(f"[{ts}] {speaker}: {one_line}")
    return lines


def _clip_lines_tail(lines, max_chars):
    max_chars = max(1, int(max_chars or 20000))
    kept = []
    total = 0
    for line in reversed(lines):
        add = len(line) + 1
        if total + add > max_chars:
            if not kept:
                kept.append(line[-max_chars:])
            break
        kept.append(line)
        total += add
    kept.reverse()
    return kept


def build_chat_transcript(db, target, limit=500, max_chars=20000):
    """按条数从数据库读取最近消息并转为知识库分析用的纯文本转录。"""
    if isinstance(target, dict):
        target = TargetInfo(**target)
    limit = max(1, min(int(limit or 500), 10000))
    max_chars = max(1, int(max_chars or 20000))
    try:
        raw_msgs = db.get_messages(target.username, limit=limit) or []
    except Exception as e:
        raise RuntimeError(f"读取聊天记录失败：{e}")
    self_wxid = _load_self_wxid(db)
    member_names = _load_group_member_names(db, target)
    lines = _format_chat_messages_lines(db, target, raw_msgs, self_wxid, member_names)
    clipped = _clip_lines_tail(lines, max_chars)
    return "\n".join(clipped)


def collect_chat_lines_by_range(
    db, target, range_key="1y", max_messages=50000, now=None
):
    """按时间范围读取聊天记录，返回按时间从旧到新的转录行与统计信息。"""
    if isinstance(target, dict):
        target = TargetInfo(**target)
    key = normalize_chat_analyze_range(range_key)
    end_ts = int(time.time() if now is None else now)
    since_ts = end_ts - CHAT_ANALYZE_RANGE_DAYS[key] * 86400
    max_messages = max(100, min(int(max_messages or 50000), 200000))

    self_wxid = _load_self_wxid(db)
    member_names = _load_group_member_names(db, target)

    try:
        raw = db.get_messages(target.username, limit=max_messages, offset=0) or []
    except Exception as e:
        raise RuntimeError(f"读取聊天记录失败：{e}")
    truncated_by_max = len(raw) >= max_messages
    kept = []
    for m in raw:
        if not isinstance(m, dict):
            continue
        try:
            ct = int(m.get("create_time") or 0)
        except Exception:
            ct = 0
        if ct and ct < since_ts:
            continue
        kept.append(m)

    lines = _format_chat_messages_lines(db, target, kept, self_wxid, member_names)
    stats = {
        "range_key": key,
        "range_label": CHAT_ANALYZE_RANGE_LABELS[key],
        "days": CHAT_ANALYZE_RANGE_DAYS[key],
        "since_ts": since_ts,
        "until_ts": end_ts,
        "message_count": len(lines),
        "pages_read": 1 if raw else 0,
        "truncated_by_max": truncated_by_max,
    }
    return lines, stats


class WechatDBEngine:
    """基于 wechatauto-replica 的消息监听、上下文构造与发送封装。"""

    def __init__(
        self,
        cfg_getter: Callable[[], dict],
        generate_fn: Callable,
        log_fn: Callable[[str], None],
        *,
        db=None,
        media_downloader=None,
        gui=None,
        listener=None,
        send_fn=None,
    ):
        self.cfg_getter = cfg_getter
        self.generate_fn = generate_fn
        self.log = log_fn
        self.db = db
        self.media = media_downloader
        self._gui = gui
        self._listener = listener
        self._send_fn = send_fn
        # 收到“对方发来的消息”时的外部回调（主动发起引擎用来复位状态/作废草稿）
        self.peer_message_hook: Optional[Callable] = None

        self.self_wxid = ""
        self.self_display = ""
        self.targets: Dict[str, TargetInfo] = {}
        self._listening_users: Set[str] = set()
        self._known_whitelist: List[str] = []
        self._blacklist_names: List[str] = []

        self._lock = threading.RLock()
        self._pending: Dict[str, dict] = {}
        self._group_member_cache: Dict[str, Dict[str, str]] = {}
        self._stop_event = threading.Event()
        self._resolver_thread = None
        self._started = False

    # ------------------------------------------------------------------
    # 启动 / 停止
    # ------------------------------------------------------------------
    def start(self):
        if self._started:
            return
        cfg = self.cfg_getter() or {}
        if self.db is None:
            self.db = open_wechat_db(cfg)
        if self.media is None:
            try:
                from wechatauto import MediaDownloader

                self.media = MediaDownloader(self.db)
            except Exception:
                self.media = None

        try:
            self.self_wxid = str(getattr(self.db, "wxid", "") or "")
            info = self.db.get_self_info() or {}
            self.self_display = str(
                info.get("remark") or info.get("nick_name") or info.get("username") or ""
            ).strip()
        except Exception:
            self.self_display = self.self_wxid

        self._refresh_targets(initial=True)
        if self._listener is None:
            from wechatauto.db import Listener

            src = cfg.get("wechat_source") if isinstance(cfg.get("wechat_source"), dict) else {}
            interval = _cfg_float(src, "interval", 1.0, 0.5, 10.0)
            self._listener = Listener(self.db, interval=interval)
        for username in list(self.targets.keys()):
            self._attach_listener(username)
        self._listener.start()
        self._stop_event.clear()
        self._resolver_thread = threading.Thread(
            target=self._resolver_loop, name="wxdb-resolver", daemon=True
        )
        self._resolver_thread.start()
        self._started = True
        self.log(
            f"✅ [数据库直读引擎] 已启动 | 账号: {self.self_display or self.self_wxid} | "
            f"监听 {len(self.targets)} 个白名单会话"
        )
        for u, info in self.targets.items():
            kind = "群聊" if info.is_group else "好友"
            self.log(f"   👤 [{kind}] {info.canonical} -> {u} (显示名: {info.send_name})")

    def stop(self):
        self._stop_event.set()
        with self._lock:
            for st in self._pending.values():
                timer = st.get("timer")
                if timer is not None:
                    try:
                        timer.cancel()
                    except Exception:
                        pass
            self._pending.clear()
        if self._listener is not None:
            try:
                self._listener.stop()
            except Exception:
                pass
        self._started = False

    # ------------------------------------------------------------------
    # 目标解析（白名单/黑名单 → 数据库 username）
    # ------------------------------------------------------------------
    def _resolve_contact_candidates(self, entry):
        return resolve_contact_candidates(self.db, entry)

    def _resolve_whitelist_candidates(self, entry, bound_user=""):
        """优先使用白名单绑定 username 精准消歧，避免同名联系人误匹配。"""
        base = self._resolve_contact_candidates(entry)
        bound_user = str(bound_user or "").strip()
        if not bound_user or self.db is None:
            return base
        if bound_user in base:
            return {bound_user: base[bound_user]}
        try:
            hits = self.db.search_contact(bound_user) or []
        except Exception:
            hits = []
        for h in hits:
            if not isinstance(h, dict):
                continue
            if str(h.get("username") or "").strip() == bound_user:
                remark = str(h.get("remark") or "").strip()
                nick = str(h.get("nick_name") or "").strip()
                return {
                    bound_user: {
                        "username": bound_user,
                        "display": remark or nick or entry,
                        "nick_name": nick,
                        "remark": remark,
                    }
                }
        return base

    def _is_blacklisted_target(self, username, display, canonical=""):
        if username in (self.blacklist_usernames if hasattr(self, "blacklist_usernames") else set()):
            return True
        hay = f"{display}\n{canonical}".casefold()
        return any(b and b.casefold() in hay for b in self._blacklist_names)

    def _refresh_targets(self, initial=False):
        cfg = self.cfg_getter() or {}
        whitelist_mode = bool(cfg.get("whitelist_mode", True))
        whitelist = [str(w).strip() for w in (cfg.get("whitelist") or []) if isinstance(w, str) and str(w).strip()]
        blacklist = [str(b).strip() for b in (cfg.get("blacklist") or []) if isinstance(b, str) and str(b).strip()]
        self._known_whitelist = whitelist
        self._blacklist_names = blacklist
        self.blacklist_usernames = set()

        new_targets: Dict[str, TargetInfo] = {}
        if whitelist_mode:
            resolved_entries = set()
            for entry in whitelist:
                bound_cfg = _target_config_for(cfg, entry)
                bound_user = str(bound_cfg.get("username") or "").strip()
                cands = self._resolve_whitelist_candidates(entry, bound_user)
                if len(cands) > 1:
                    self.log(
                        f"⚠️ [白名单歧义] 【{entry}】匹配到 {len(cands)} 个会话，"
                        f"为避免串发已跳过: {', '.join(list(cands.keys())[:5])}"
                    )
                    continue
                if not cands:
                    if initial:
                        self.log(f"⚠️ [白名单待解析] 暂未在数据库中找到【{entry}】，将定时重试解析")
                    continue
                resolved_entries.add(entry)
                for username, cand in cands.items():
                    display = cand["display"] or entry
                    if self._is_blacklisted_target(username, display, entry):
                        continue
                    send_name = str(self.db.get_nickname(username) or display).strip()
                    if not send_name or send_name.startswith("wxid_") or send_name.endswith("@chatroom"):
                        send_name = display
                    new_targets[username] = TargetInfo(
                        username=username,
                        canonical=entry,
                        display_name=display,
                        send_name=send_name,
                        is_group=username.endswith("@chatroom"),
                    )
            # 黑名单 username 解析（用于动态新会话判断）
            for entry in blacklist:
                for u in self._resolve_contact_candidates(entry).keys():
                    self.blacklist_usernames.add(u)
        else:
            # 非白名单模式：监听现有会话中的非黑名单私聊
            try:
                sessions = self.db.get_sessions(limit=200) or []
            except Exception:
                sessions = []
            for s in sessions:
                if not isinstance(s, dict):
                    continue
                username = str(s.get("username") or "").strip()
                if not username or username.endswith("@chatroom"):
                    continue
                if username.startswith("gh_") or username in (
                    "brandservicesessionholder",
                    "brandsessionholder",
                    "filehelper",
                ):
                    continue
                display = str(self.db.get_nickname(username) or username).strip()
                if self._is_blacklisted_target(username, display):
                    continue
                new_targets[username] = TargetInfo(
                    username=username,
                    canonical=display,
                    display_name=display,
                    send_name=display,
                    is_group=False,
                )
        with self._lock:
            self.targets = new_targets
        if self._started or self._listener is not None:
            for username in list(new_targets.keys()):
                self._attach_listener(username)

    def _resolver_loop(self):
        while not self._stop_event.wait(1.0):
            cfg = self.cfg_getter() or {}
            src = cfg.get("wechat_source") if isinstance(cfg.get("wechat_source"), dict) else {}
            period = _cfg_float(src, "resolve_refresh_seconds", 30.0, 5.0, 600.0)
            if not self._stop_event.wait(max(0.0, period - 1.0)):
                try:
                    self._refresh_targets(initial=False)
                except Exception as e:
                    self.log(f"⚠️ [白名单定时解析异常] {e}")

    def _attach_listener(self, username):
        if not username or self._listener is None or username in self._listening_users:
            return
        try:
            self._listener.add_listener(username, self._on_listener_message)
            self._listening_users.add(username)
        except Exception as e:
            self.log(f"⚠️ [监听注册失败] {username}: {e}")

    def _ensure_target(self, username):
        with self._lock:
            if username in self.targets:
                return self.targets[username]
        cfg = self.cfg_getter() or {}
        whitelist_mode = bool(cfg.get("whitelist_mode", True))
        try:
            display = str(self.db.get_nickname(username) or username).strip()
        except Exception:
            display = username
        if self._is_blacklisted_target(username, display):
            return None
        is_group = username.endswith("@chatroom")

        if whitelist_mode:
            matched_entry = None
            for entry in self._known_whitelist:
                bound_cfg = _target_config_for(cfg, entry)
                bound_user = str(bound_cfg.get("username") or "").strip()
                if bound_user and bound_user == username:
                    matched_entry = entry
                    break
                if _norm_name(display) == _norm_name(entry) or _norm_name(
                    _strip_member_count(display)
                ) == _norm_name(_strip_member_count(entry)):
                    matched_entry = entry
                    break
            if not matched_entry:
                return None
            canonical = matched_entry
        else:
            if is_group or username.startswith("gh_") or username in (
                "brandservicesessionholder",
                "brandsessionholder",
                "filehelper",
            ):
                return None
            canonical = display

        send_name = str(self.db.get_nickname(username) or display).strip()
        if not send_name or send_name.startswith("wxid_") or send_name.endswith("@chatroom"):
            send_name = display
        info = TargetInfo(
            username=username,
            canonical=canonical,
            display_name=display,
            send_name=send_name,
            is_group=is_group,
        )
        with self._lock:
            self.targets[username] = info
        self._attach_listener(username)
        self.log(f"✅ [动态命中白名单] {canonical} -> {username}")
        return info

    # ------------------------------------------------------------------
    # 消息回调与聚合
    # ------------------------------------------------------------------
    def _is_self_message(self, msg, target):
        sender_username = str(msg.get("sender_username") or "").strip()
        if self.self_wxid and sender_username == self.self_wxid:
            return True
        if target and not target.is_group and sender_username and self.self_wxid:
            return sender_username == self.self_wxid
        return False

    def _group_member_name(self, group_username, wxid, refresh=False):
        if not group_username or not wxid:
            return ""
        with self._lock:
            cache = self._group_member_cache.get(group_username)
        if cache is None or refresh:
            cache = {}
            try:
                members = self.db.get_group_members(group_username) or []
            except Exception:
                members = []
            for m in members:
                if not isinstance(m, dict):
                    continue
                u = str(m.get("username") or "").strip()
                if not u:
                    continue
                name = str(m.get("remark") or m.get("nick_name") or "").strip()
                if name:
                    cache[u] = name
            with self._lock:
                self._group_member_cache[group_username] = cache
        return str(cache.get(wxid) or "")

    def _sender_display(self, msg, target=None):
        sender_username = str(msg.get("sender_username") or "").strip()
        if not sender_username:
            return "群成员"
        if sender_username == self.self_wxid:
            return self.self_display or "我"
        if target is not None and target.is_group:
            name = self._group_member_name(target.username, sender_username)
            if name:
                return name
            name = self._group_member_name(target.username, sender_username, refresh=True)
            if name:
                return name
        try:
            nicks = self.db.nickname_map() or {}
            if sender_username in nicks:
                return str(nicks[sender_username] or sender_username)
        except Exception:
            pass
        try:
            name = str(self.db.get_nickname(sender_username) or "").strip()
            if name and not name.startswith("wxid_"):
                return name
        except Exception:
            pass
        return sender_username

    def _download_message_images(self, target, msg):
        if self.media is None or mv_engine is None:
            return []
        mtype = str(msg.get("type") or "")
        local_id = msg.get("local_id")
        shard = msg.get("shard") or None
        if local_id is None:
            return []
        path = None
        try:
            if mtype == "图片":
                try:
                    path = self.media.download_image(
                        target.username, local_id, tier="best", shard=shard
                    )
                except TypeError:
                    path = self.media.download_image(target.username, local_id, tier="best")
            elif mtype == "动画表情":
                try:
                    path = self.media.download_media(
                        target.username, local_id, shard=shard
                    )
                except TypeError:
                    path = self.media.download_media(target.username, local_id)
        except Exception as e:
            self.log(f"⚠️ [媒体下载异常] {mtype} local_id={local_id}: {e}")
            return []
        if not path or not os.path.exists(path):
            return []
        try:
            data_url, img_hash = mv_engine.encode_image_file_to_data_url(path)
            if not data_url:
                return []
            return [{"data_url": data_url, "img_hash": img_hash}]
        except Exception as e:
            self.log(f"⚠️ [图片编码异常] {path}: {e}")
            return []

    def _build_item(self, target, msg):
        mtype = str(msg.get("type") or "")
        raw_content = msg.get("content")
        content = raw_content if isinstance(raw_content, str) else str(raw_content or "")
        sender_username = str(msg.get("sender_username") or "").strip()
        is_self = self._is_self_message(msg, target)
        sender_name = self._sender_display(msg, target)
        item = MessageItem(
            username=target.username,
            local_id=msg.get("local_id"),
            sort_seq=int(msg.get("sort_seq") or 0),
            create_time=int(msg.get("create_time") or 0),
            mtype=mtype,
            sender_username=sender_username,
            sender_name="我" if is_self else sender_name,
            content=content,
            is_group=target.is_group,
        )
        cfg = self.cfg_getter() or {}
        enable_image_vision = bool(cfg.get("enable_image_vision", True))
        if mtype == "文本":
            text = _clean_group_content(content, sender_username)
            ignored = [str(k).strip() for k in (cfg.get("ignored_keywords") or []) if isinstance(k, str)]
            if ignored and text.strip() in ignored:
                return None
            if not text.strip():
                return None
            item.text = text.strip()
        elif mtype == "图片":
            if enable_image_vision:
                item.images = self._download_message_images(target, msg)
            item.text = "" if item.images else "[图片]"
        elif mtype == "动画表情":
            if enable_image_vision:
                item.images = self._download_message_images(target, msg)
            item.text = "" if item.images else "[动画表情]"
        elif mtype == "语音":
            item.text = VOICE_PROMPT_TEXT
        elif mtype == "视频":
            item.text = "[视频]"
        elif mtype == "位置":
            item.text = "[位置]"
        elif mtype == "文件/链接/卡片":
            title = _extract_xml_title(content)
            item.text = f"[分享] {title}" if title else "[文件/链接/卡片]"
        elif mtype == "系统消息":
            return None
        elif mtype == "音视频通话":
            return None
        else:
            item.text = f"[{mtype or '消息'}]"
        if not item.text and not item.images:
            return None
        return item

    def _on_listener_message(self, msg, listener=None):
        try:
            if not isinstance(msg, dict):
                return
            username = str(msg.get("username") or "").strip()
            if not username:
                return
            target = self._ensure_target(username)
            if target is None:
                return
            if self._is_self_message(msg, target):
                return
            item = self._build_item(target, msg)
            if item is None:
                return
            hook = self.peer_message_hook
            if hook is not None:
                try:
                    hook(username, item)
                except Exception as e:
                    self.log(f"⚠️ [对方回复回调异常] {e}")
            self._enqueue(username, item)
        except Exception as e:
            self.log(f"⚠️ [消息回调异常] {e}")

    def _enqueue(self, username, item):
        cfg = self.cfg_getter() or {}
        debounce = _cfg_float(cfg, "reply_debounce_seconds", DEFAULT_DEBOUNCE_SECONDS, 0.0, 5.0)
        with self._lock:
            st = self._pending.get(username)
            if st is None:
                st = {"items": [], "processing": False, "timer": None}
                self._pending[username] = st
            if item.sort_seq and any(
                it.sort_seq == item.sort_seq and it.local_id == item.local_id
                for it in st["items"]
            ):
                return
            st["items"].append(item)
            self._schedule_locked(username, debounce)

    def _schedule_locked(self, username, delay):
        st = self._pending.get(username)
        if st is None:
            return
        old = st.get("timer")
        if old is not None:
            try:
                old.cancel()
            except Exception:
                pass
        timer = threading.Timer(max(0.0, float(delay)), self._flush_batch, args=(username,))
        timer.daemon = True
        st["timer"] = timer
        timer.start()

    def _flush_batch(self, username):
        with self._lock:
            st = self._pending.get(username)
            if not st or not st["items"]:
                return
            if st["processing"]:
                self._schedule_locked(username, 0.2)
                return
            batch = list(st["items"])
            st["items"] = []
            st["processing"] = True
            st["timer"] = None
        try:
            self._process_batch(username, batch)
        except Exception as e:
            self.log(f"⚠️ [消息批处理异常] {username}: {e}")
        finally:
            with self._lock:
                st = self._pending.get(username)
                if st is not None:
                    st["processing"] = False
                    if st["items"]:
                        cfg = self.cfg_getter() or {}
                        debounce = _cfg_float(
                            cfg, "reply_debounce_seconds", DEFAULT_DEBOUNCE_SECONDS, 0.0, 5.0
                        )
                        self._schedule_locked(username, debounce)

    def _process_batch(self, username, batch):
        target = self.targets.get(username)
        if target is None:
            target = self._ensure_target(username)
        if target is None:
            return
        texts = []
        images = []
        for it in batch:
            if it.text:
                if target.is_group and it.sender_name and it.sender_name != "我":
                    texts.append(f"{it.sender_name}: {it.text}")
                else:
                    texts.append(it.text)
            if it.images:
                images.extend(it.images)
        combined_text = "，".join(t for t in texts if t).strip()
        if not combined_text and not images:
            return
        min_seq = min((it.sort_seq for it in batch if it.sort_seq), default=0)
        cfg = self.cfg_getter() or {}
        context_text = self.build_chat_context(
            username,
            before_sort_seq=min_seq,
            max_count=_cfg_int(cfg, "context_history_count", DEFAULT_CONTEXT_COUNT, 5, 100),
            max_chars=_cfg_int(
                cfg, "context_history_max_chars", DEFAULT_CONTEXT_MAX_CHARS, 500, 10000
            ),
        )
        if images and combined_text:
            self.log(
                f"\n📩 [DB监听·图文聚合] 收到【{target.canonical}】消息"
                f"({len(batch)}条文字 + {len(images)}张图片/表情包): \"{combined_text}\""
            )
        elif images:
            self.log(
                f"\n🖼️ [DB监听·图片识别] 收到【{target.canonical}】发来的 "
                f"{len(images)} 张图片/表情包"
            )
        else:
            self.log(
                f"\n📩 [DB监听·连发聚合] 收到当前会话【{target.canonical}】"
                f"新消息({len(batch)}条): \"{combined_text}\""
            )
        reply = self.generate_fn(
            target.canonical,
            combined_text,
            images=images if images else None,
            chat_history_text=context_text,
        )
        reply = str(reply or "").strip()
        if not reply:
            self.log(f"⚠️ [AI 未生成回复] 会话【{target.canonical}】等待后续消息")
            return
        prefix = cfg.get("reply_prefix", "") if cfg.get("include_prefix", False) else ""
        final_reply = f"{prefix}{reply}"
        reply_delay = _cfg_float(cfg, "reply_delay_seconds", 0.0, 0.0, 120.0)
        if reply_delay > 0:
            time.sleep(reply_delay)
        self.log(f"📤 [DB发送] 正在回复【{target.canonical}】: {final_reply}")
        ok, uncertain = self.send_reply(target, final_reply)
        if ok:
            self.log(f"✅ [后台发送验收通过] 已回复【{target.canonical}】！")
        elif uncertain:
            self.log(
                f"⚠️ [发送结果未确认] 已提交发送【{target.canonical}】，"
                f"未能完成验收，为避免重复不再重试。"
            )
        else:
            self.log(f"🚫 [发送失败] 好友【{target.canonical}】本次回复未送达。")

    # ------------------------------------------------------------------
    # 真实聊天上下文
    # ------------------------------------------------------------------
    def _message_display_text(self, msg, target):
        mtype = str(msg.get("type") or "")
        content = msg.get("content")
        content = content if isinstance(content, str) else str(content or "")
        if mtype == "文本":
            sender_username = str(msg.get("sender_username") or "").strip()
            return _clean_group_content(content, sender_username)
        if mtype == "图片":
            return "[图片]"
        if mtype == "动画表情":
            return "[动画表情]"
        if mtype == "语音":
            return "[语音]"
        if mtype == "视频":
            return "[视频]"
        if mtype == "位置":
            return "[位置]"
        if mtype == "文件/链接/卡片":
            title = _extract_xml_title(content)
            return f"[分享] {title}" if title else "[文件/链接/卡片]"
        return ""

    def build_chat_context(
        self, username, before_sort_seq=0, max_count=None, max_chars=None, with_date=False
    ):
        cfg = self.cfg_getter() or {}
        if max_count is None:
            max_count = _cfg_int(cfg, "context_history_count", DEFAULT_CONTEXT_COUNT, 5, 100)
        if max_chars is None:
            max_chars = _cfg_int(
                cfg, "context_history_max_chars", DEFAULT_CONTEXT_MAX_CHARS, 500, 10000
            )
        if self.db is None or not username:
            return ""
        try:
            raw_msgs = self.db.get_messages(username, limit=max_count + 20) or []
        except Exception as e:
            self.log(f"⚠️ [上下文读取异常] {e}")
            return ""
        msgs = []
        for m in raw_msgs:
            if not isinstance(m, dict):
                continue
            try:
                seq = int(m.get("sort_seq") or 0)
            except Exception:
                seq = 0
            if before_sort_seq and seq >= before_sort_seq:
                continue
            msgs.append(m)
        msgs.sort(key=lambda m: int(m.get("sort_seq") or 0))
        if len(msgs) > max_count:
            msgs = msgs[-max_count:]
        target = self.targets.get(username)
        is_group = bool(username.endswith("@chatroom") or (target and target.is_group))
        lines = []
        for m in msgs:
            mtype = str(m.get("type") or "")
            if mtype in ("系统消息", "音视频通话"):
                continue
            text = self._message_display_text(m, target)
            if not text:
                continue
            sender_username = str(m.get("sender_username") or "").strip()
            is_self = bool(self.self_wxid and sender_username == self.self_wxid)
            if is_group:
                speaker = "我" if is_self else self._sender_display(m, target)
            else:
                speaker = "我" if is_self else "对方"
            try:
                msg_ts = int(m.get("create_time") or 0)
                if with_date:
                    # 主动发起需要判断“这件事过去多久了”，跨年消息带上年份
                    if time.localtime(msg_ts).tm_year == time.localtime().tm_year:
                        ts = time.strftime("%m-%d %H:%M", time.localtime(msg_ts))
                    else:
                        ts = time.strftime("%Y-%m-%d %H:%M", time.localtime(msg_ts))
                else:
                    ts = time.strftime("%H:%M", time.localtime(msg_ts))
            except Exception:
                ts = "--:--"
            one_line = re.sub(r"\s+", " ", text).strip()
            if len(one_line) > 200:
                one_line = one_line[:200] + "…"
            lines.append(f"[{ts}] {speaker}: {one_line}")
        kept = []
        total = 0
        for line in reversed(lines):
            add = len(line) + 1
            if kept and total + add > max_chars:
                break
            kept.append(line)
            total += add
        kept.reverse()
        if not kept:
            return ""
        body = "\n".join(kept)
        return (
            "【最近真实聊天记录（按时间从旧到新，仅供理解上下文，不要逐条复述）】\n"
            f"{body}"
        )

    # ------------------------------------------------------------------
    # 发送（旧 Win32 后台发送链路 + 像素气泡验收）
    # ------------------------------------------------------------------
    def _send_via_legacy(self, target, text):
        try:
            import wechat_legacy_sender as legacy

            hwnd, _ver = legacy.get_wechat_hwnd()
            if not hwnd:
                self.log("⚠️ [发送失败] 未找到微信主窗口")
                return False, False
            img, rect, _scale = legacy.grab_wechat_window(hwnd)
            if img is None:
                self.log("⚠️ [发送失败] 抓取微信窗口失败")
                return False, False
            W, H = img.size
            layout = legacy.compute_wechat_layout(W, H, img)
            send_target = target.send_name or target.display_name or target.canonical
            ok = legacy.send_reply_instant(hwnd, rect, layout, send_target, text)
            return bool(ok), False
        except Exception as e:
            self.log(f"⚠️ [后台发送异常] 【{target.canonical}】: {e}")
            return False, False

    def send_reply(self, target, text):
        cfg = self.cfg_getter() or {}
        if isinstance(target, dict):
            target = TargetInfo(**target)
        allowed = True
        whitelist_mode = bool(cfg.get("whitelist_mode", True))
        if whitelist_mode:
            with self._lock:
                allowed = target.username in self.targets and self.targets[target.username].canonical == target.canonical
        if not allowed:
            self.log(f"🚫 [发送拦截] 目标【{target.canonical}】不在当前白名单允许集合内")
            return False, False
        if self._send_fn is not None:
            for attempt in range(2):
                try:
                    res = self._send_fn(target, text)
                except Exception as e:
                    self.log(f"⚠️ [发送异常] 【{target.canonical}】: {e}")
                    res = (False, False)
                if isinstance(res, tuple):
                    ok, uncertain = res
                else:
                    ok, uncertain = bool(res), False
                if ok:
                    return True, False
                if uncertain:
                    return False, True
                if attempt == 0:
                    time.sleep(0.8)
            return False, False
        return self._send_via_legacy(target, text)
