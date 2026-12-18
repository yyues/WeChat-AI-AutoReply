# -*- coding: utf-8 -*-
"""数据库直读引擎、真实上下文与发送安全回归测试（离线假数据，不连接真实微信）。"""
import os
import sys
import tempfile
import time
import types

if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")

BASE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, BASE)

import wechat_db_engine as de
import wechat_ai_bot_dev as bot


class FakeDB:
    def __init__(self):
        self.wxid = "wxid_self"
        self.contacts = [
            {"username": "wxid_self", "nick_name": "我", "remark": ""},
            {"username": "wxid_friend", "nick_name": "朋友昵称", "remark": "好友A"},
            {"username": "room1@chatroom", "nick_name": "三人行", "remark": ""},
            {"username": "wxid_dup1", "nick_name": "重名", "remark": ""},
            {"username": "wxid_dup2", "nick_name": "重名", "remark": ""},
            {"username": "wxid_black", "nick_name": "黑名单好友", "remark": ""},
        ]
        self.nicks = {c["username"]: (c["remark"] or c["nick_name"] or c["username"]) for c in self.contacts}
        self.messages = {
            "wxid_friend": [
                # 按库返回顺序：sort_seq 降序
                {"local_id": 13, "type": "文本", "sender_id": 7, "sender_username": "wxid_friend",
                 "create_time": 1797570100, "content": "在吗", "sort_seq": 300},
                {"local_id": 12, "type": "文本", "sender_id": 2, "sender_username": "wxid_self",
                 "create_time": 1797570000, "content": "昨晚那个电影挺好看", "sort_seq": 200},
                {"local_id": 11, "type": "文本", "sender_id": 7, "sender_username": "wxid_friend",
                 "create_time": 1797569900, "content": "周末去不去爬山", "sort_seq": 100},
            ],
            "room1@chatroom": [
                {"local_id": 22, "type": "文本", "sender_id": 12, "sender_username": "wxid_m1",
                 "create_time": 1797570200, "content": "wxid_m1:\n三人行群里说话", "sort_seq": 420},
                {"local_id": 21, "type": "文本", "sender_id": 2, "sender_username": "wxid_self",
                 "create_time": 1797570100, "content": "我也在", "sort_seq": 410},
            ],
        }
        self.messages["room1@chatroom"].append(
            {"local_id": 20, "type": "系统消息", "sender_id": 0, "sender_username": "",
             "create_time": 1797570000, "content": "系统提示", "sort_seq": 400}
        )

    def get_self_info(self):
        return {"username": self.wxid, "nick_name": "我", "remark": ""}

    def search_contact(self, keyword):
        out = []
        for c in self.contacts:
            if keyword in (c["nick_name"] or "") or keyword in (c["remark"] or "") or keyword in c["username"]:
                out.append(dict(c))
        return out

    def get_sessions(self, limit=100):
        return [{"username": u, "unread": 0, "summary": "", "last_time": 0, "last_sender": ""} for u in self.messages]

    def get_nickname(self, user):
        return self.nicks.get(user, user)

    def nickname_map(self):
        return dict(self.nicks)

    def get_group_members(self, chatroom_wxid):
        if chatroom_wxid == "room1@chatroom":
            return [{"username": "wxid_m1", "nick_name": "群友甲", "remark": "", "is_owner": False}]
        return []

    def get_messages(self, user, limit=20, offset=0):
        return list(self.messages.get(user, []))[offset:offset + limit]


class FakeListener:
    def __init__(self):
        self.callbacks = {}
        self.started = False
        self.stopped = False

    def add_listener(self, user, cb):
        self.callbacks.setdefault(user, []).append(cb)

    def start(self):
        self.started = True

    def stop(self):
        self.stopped = True


class FakeGui:
    def __init__(self, responses=None):
        self.responses = list(responses or [])
        self.calls = []

    def send_msg(self, text, who, verify):
        self.calls.append((text, who, verify))
        if self.responses:
            return self.responses.pop(0)
        return {"status": "成功", "message": "ok", "data": {}}


def make_cfg(**over):
    cfg = {
        "whitelist_mode": True,
        "whitelist": ["好友A", "三人行"],
        "blacklist": ["黑名单好友"],
        "ignored_keywords": ["按住说话"],
        "enable_image_vision": True,
        "reply_delay_seconds": 0,
        "include_prefix": False,
        "reply_prefix": "",
        "reply_debounce_seconds": 0.05,
        "context_history_count": 20,
        "context_history_max_chars": 3000,
        "wechat_source": {"interval": 1.0, "resolve_refresh_seconds": 30.0},
    }
    cfg.update(over)
    return cfg


def run():
    fails = []

    def check(label, cond, detail=""):
        print(f"  [{'PASS' if cond else 'FAIL'}] {label}" + (f" {detail}" if detail and not cond else ""))
        if not cond:
            fails.append(label)

    # 1. 白名单解析、黑名单、歧义拒绝、群聊显式命中
    db = FakeDB()
    logs = []
    gen_calls = []
    cfg_box = {"cfg": make_cfg()}
    engine = de.WechatDBEngine(
        lambda: cfg_box["cfg"],
        lambda sender, text, images=None, chat_history_text="": "",
        logs.append,
        db=db,
        media_downloader=object(),
        gui=FakeGui(),
        listener=FakeListener(),
        send_fn=lambda target, text: (True, False),
    )
    engine.start()
    check("好友备注精确解析为 wxid", "wxid_friend" in engine.targets, str(engine.targets))
    check("显式白名单群聊解析为 chatroom", "room1@chatroom" in engine.targets, str(engine.targets))
    check("群聊标记 is_group=True", engine.targets.get("room1@chatroom") and engine.targets["room1@chatroom"].is_group)
    check("好友 canonical=白名单名", engine.targets.get("wxid_friend") and engine.targets["wxid_friend"].canonical == "好友A")
    check("监听器已挂载白名单会话", set(engine._listening_users) == {"wxid_friend", "room1@chatroom"}, str(engine._listening_users))
    check("监听器已启动", engine._listener.started)

    amb_logs = []
    cfg_box["cfg"] = make_cfg(whitelist=["重名"])
    engine2 = de.WechatDBEngine(lambda: cfg_box["cfg"], lambda *a, **k: "", amb_logs.append,
                               db=db, media_downloader=object(), gui=FakeGui(), listener=FakeListener(),
                               send_fn=lambda target, text: (True, False))
    engine2.start()
    check("同名多联系人歧义拒绝加入监听", not engine2.targets, str(engine2.targets))
    check("歧义输出警告日志", any("白名单歧义" in x for x in amb_logs), str(amb_logs))
    engine2.stop()

    # 2. 自己消息过滤 + 文本/群发送者前缀 + 忽略词 + 语音/图片/表情占位
    def fake_gen(sender, content, images=None, chat_history_text=""):
        gen_calls.append((sender, content, images, chat_history_text))
        return "收到啦"

    engine.generate_fn = fake_gen
    engine._on_listener_message({
        "username": "wxid_friend", "local_id": 1, "type": "文本", "sender_id": 7,
        "sender_username": "wxid_self", "content": "我自己发的", "sort_seq": 1000,
        "create_time": 1797571000,
    })
    time.sleep(0.15)
    check("自己发送的消息被忽略", not gen_calls, str(gen_calls))

    engine._on_listener_message({
        "username": "wxid_friend", "local_id": 2, "type": "文本", "sender_id": 7,
        "sender_username": "wxid_friend", "content": "按住说话", "sort_seq": 1001,
        "create_time": 1797571001,
    })
    time.sleep(0.15)
    check("忽略关键词消息被过滤", not gen_calls, str(gen_calls))

    engine._on_listener_message({
        "username": "room1@chatroom", "local_id": 30, "type": "文本", "sender_id": 12,
        "sender_username": "wxid_m1", "content": "wxid_m1:\n群里有人吗", "sort_seq": 1200,
        "create_time": 1797571002,
    })
    engine._on_listener_message({
        "username": "room1@chatroom", "local_id": 31, "type": "文本", "sender_id": 12,
        "sender_username": "wxid_m1", "content": "wxid_m1:\n你在干嘛", "sort_seq": 1201,
        "create_time": 1797571003,
    })
    time.sleep(0.25)
    check("群聊连发聚合为一次生成", len(gen_calls) == 1, str(gen_calls))
    if gen_calls:
        sender, content, images, ctx = gen_calls[0]
        check("群聊 canonical 为白名单群名", sender == "三人行", sender)
        check("群聊消息带发送者名且去掉 wxid 前缀", "wxid_m1" not in content and "群里有人吗" in content and ":" in content, content)
        check("群聊上下文含发送者名/我/系统消息过滤", "三人行群里说话" in ctx and "我: 我也在" in ctx and "系统提示" not in ctx, ctx)
    gen_calls.clear()

    # 3. 语音占位、图片下载失败占位
    engine._on_listener_message({
        "username": "wxid_friend", "local_id": 40, "type": "语音", "sender_id": 7,
        "sender_username": "wxid_friend", "content": "", "sort_seq": 1300,
        "create_time": 1797571010,
    })
    time.sleep(0.2)
    check("语音消息生成语音提示占位", len(gen_calls) == 1 and "语音" in gen_calls[0][1], str(gen_calls))
    gen_calls.clear()

    engine._on_listener_message({
        "username": "wxid_friend", "local_id": 41, "type": "图片", "sender_id": 7,
        "sender_username": "wxid_friend", "content": "<img/>", "sort_seq": 1301,
        "create_time": 1797571011,
    })
    time.sleep(0.2)
    check("图片下载失败回退 [图片] 文本", len(gen_calls) == 1 and gen_calls[0][1] == "[图片]", str(gen_calls))
    gen_calls.clear()

    # 4. 真实聊天上下文：排除当前批次、顺序从旧到新、截断
    ctx = engine.build_chat_context("wxid_friend", before_sort_seq=300, max_count=20, max_chars=3000)
    check("上下文排除当前批次且按时间升序", "昨晚那个电影" in ctx and "周末去不去爬山" in ctx and "在吗" not in ctx, ctx)
    check("上下文包含对方/我 角色", "对方: 周末去不去爬山" in ctx and "我: 昨晚那个电影挺好看" in ctx, ctx)
    ctx_small = engine.build_chat_context("wxid_friend", before_sort_seq=300, max_count=20, max_chars=25)
    check("上下文字符上限截断保留最新一条", "昨晚那个电影" in ctx_small and "周末去不去爬山" not in ctx_small, ctx_small)

    # 4b. 知识库聊天记录转录（数据库直读，无需文件）
    tgt_friend = de.resolve_contact_target(db, "好友A")
    check("知识库解析解析好友目标", tgt_friend.username == "wxid_friend" and not tgt_friend.is_group, str(tgt_friend))
    tr = de.build_chat_transcript(db, tgt_friend, limit=50, max_chars=20000)
    check(
        "好友转录按时间升序且区分我/对方",
        "对方: 周末去不去爬山" in tr and "我: 昨晚那个电影挺好看" in tr
        and tr.find("周末去不去爬山") < tr.find("在吗"),
        tr,
    )
    tgt_group = de.resolve_contact_target(db, "三人行")
    tr_group = de.build_chat_transcript(db, tgt_group, limit=50, max_chars=20000)
    check(
        "群聊转录显示群成员名并过滤系统消息",
        "群友甲: 三人行群里说话" in tr_group and "我: 我也在" in tr_group
        and "系统提示" not in tr_group,
        tr_group,
    )
    tr_small = de.build_chat_transcript(db, tgt_friend, limit=50, max_chars=30)
    check("知识库转录字符截断保留最新消息", "在吗" in tr_small and "周末去不去爬山" not in tr_small, tr_small)
    try:
        de.resolve_contact_target(db, "重名")
        amb_ok = False
    except ValueError:
        amb_ok = True
    check("知识库解析重名联系人拒绝", amb_ok)
    try:
        de.resolve_contact_target(db, "不存在的人")
        none_ok = False
    except ValueError:
        none_ok = True
    check("知识库解析不存在联系人报错", none_ok)

    # 4c. 按时间范围分页拉取（1个月/3个月/半年/1年...5年）
    check(
        "时间范围键/中文标签归一化",
        de.normalize_chat_analyze_range("1m") == "1m"
        and de.normalize_chat_analyze_range("近1年") == "1y"
        and de.normalize_chat_analyze_range("非法值") == "1y",
    )
    lines_range, stats = de.collect_chat_lines_by_range(
        db, tgt_friend, range_key="1m", now=1797570100 + 10 * 86400
    )
    check(
        "按时间范围读取聊天记录并返回统计",
        len(lines_range) == 3
        and stats["message_count"] == 3
        and stats["range_label"] == "近1个月",
        f"{len(lines_range)} {stats}",
    )
    lines_old, stats_old = de.collect_chat_lines_by_range(
        db, tgt_friend, range_key="1m", now=1797570100 + 400 * 86400
    )
    check("时间范围外的旧消息被过滤", len(lines_old) == 0 and stats_old["message_count"] == 0, str(stats_old))

    # 5. 发送安全与验真
    cfg_box["cfg"] = make_cfg()
    engine._gui = FakeGui([{"status": "失败", "message": "微信窗口不可见", "data": {}},
                           {"status": "成功", "message": "ok", "data": {}}])
    send_seq = [
        (False, False),
        (True, False),
    ]
    send_calls = []

    def fake_send_fn(target, text):
        send_calls.append((target.canonical, text))
        return send_seq.pop(0)

    engine._send_fn = fake_send_fn
    info = engine.targets["wxid_friend"]
    ok, uncertain = engine.send_reply(info, "你好")
    check("发送失败后重试一次并成功", ok and len(send_calls) == 2, str(send_calls))

    send_calls.clear()
    engine._send_fn = lambda target, text: (send_calls.append((target.canonical, text)) or (False, True))
    ok2, uncertain2 = engine.send_reply(info, "你好")
    check("发送结果未确认标记为 uncertain", (not ok2) and uncertain2 and len(send_calls) == 1, str(send_calls))

    other = de.TargetInfo(
        username="wxid_not_allowed", canonical="陌生人", display_name="陌生人",
        send_name="陌生人", is_group=False,
    )
    send_calls.clear()
    engine._send_fn = lambda target, text: (send_calls.append((target.canonical, text)) or True)
    ok3, unc3 = engine.send_reply(other, "不应发出")
    check("非白名单目标发送被拦截", (not ok3) and (not unc3) and not send_calls, str(send_calls))

    # 6. generate_ai_reply 注入真实上下文（mock requests.post）
    captured = {}

    class FakeResp:
        status_code = 200
        text = ""

        def json(self):
            return {"choices": [{"message": {"content": "好的"}}]}

    def fake_post(url, headers=None, json=None, timeout=None):
        captured["payload"] = json
        return FakeResp()

    old_load = bot.load_config
    old_post = bot.requests.post
    old_skills = bot.skills_engine
    old_kb = bot.kb_engine
    try:
        bot.load_config = lambda: {
            "system_prompt": "你是本人",
            "default_persona": "默认",
            "chat_analyze_prompt": "",
            "knowledge_base": {"enabled": False},
            "openai_api": {"api_key": "k", "api_base": "http://x/v1", "model": "m", "temperature": 0.7},
        }
        bot.skills_engine = None
        bot.kb_engine = None
        bot.requests.post = fake_post
        hist = "【最近真实聊天记录】\n[10:00] 对方: 周末爬山吗"
        out = bot.generate_ai_reply("好友A", "在吗", images=None, chat_history_text=hist)
        check("generate_ai_reply 正常返回", out == "好的", out)
        msgs = captured.get("payload", {}).get("messages", [])
        check("真实上下文注入 system prompt", bool(msgs) and hist in msgs[0]["content"], str(msgs[:1]))
        check("不再追加内存历史（messages 仅 system+user）", len(msgs) == 2 and msgs[1]["content"] == "在吗", str(msgs))
    finally:
        bot.load_config = old_load
        bot.requests.post = old_post
        bot.skills_engine = old_skills
        bot.kb_engine = old_kb

    engine.stop()
    check("停止时关闭监听器", engine._listener.stopped)

    print()
    if fails:
        print(f"❌ DB 引擎回归失败 {len(fails)} 项: {fails}")
        sys.exit(1)
    print("✅ 全部 DB 引擎与上下文用例 PASS")


if __name__ == "__main__":
    run()
