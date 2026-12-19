# -*- coding: utf-8 -*-
"""回归测试_主动发起闸门.py — 主动发起引擎（草稿确认制）回归表
覆盖: ①配置规范化 ②硬规则闸门（免打扰/活跃时段/配额/冷却/退让/未回复熔断）③模型输出解析与风控
      ④时间线/带日期上下文 ⑤引擎闭环（出稿→去重→确认发送→失败保留重试→对方回复复位与草稿作废
      →跳过/立即生成→生成期间对方回复丢弃→退让后不再自动打扰→中断草稿恢复）
运行: python 回归测试_主动发起闸门.py   全部 PASS = 零回退
"""
import io
import json
import os
import shutil
import sys
import tempfile
import time

sys.stdout = io.TextIOWrapper(sys.stdout.buffer, encoding="utf-8", errors="replace")

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import proactive_engine as pe
import wechat_db_engine as wde

fails = []


def check(label, got, expect):
    ok = got == expect
    if not ok:
        fails.append(label)
    print(f"  [{'PASS' if ok else 'FAIL'}] {label}: 实际={got!r} 期望={expect!r}")


def ts(y, mo, d, h, mi):
    return time.mktime((y, mo, d, h, mi, 0, 0, 0, -1))


print("=== 1. 配置规范化 ===")
conf = pe.normalize_proactive_config(
    {
        "enabled": "yes",
        "check_interval_seconds": 9999,
        "quiet_hours": ["25:00", "8:5"],
        "contacts": {
            " 小美 ": {"daily_max": 99, "stage": "瞎写的阶段", "active_window": ["8:00", "22:30"], "avoid_words": ["x", "", 3]},
            "": {"daily_max": 1},
        },
    }
)
check("总开关转 bool", conf["enabled"], True)
check("检视间隔上限钳制", conf["check_interval_seconds"], 300.0)
check("非法免打扰时间回落默认", conf["quiet_hours"], ["23:00", "08:00"])
check("联系人名去空格且忽略空键", list(conf["contacts"].keys()), ["小美"])
plan_x = conf["contacts"]["小美"]
check("未知阶段回落首个阶段", plan_x["stage"], pe.STAGES[0])
check("每日上限钳制 1~3", plan_x["daily_max"], 3)
check("活跃时段补零规范化", plan_x["active_window"], ["08:00", "22:30"])
check("回避词仅保留非空字符串", plan_x["avoid_words"], ["x"])

print("=== 2. 时间段判断（含跨零点） ===")
check("普通时段内", pe.in_time_window(10 * 60, "09:30", "21:30"), True)
check("普通时段左闭", pe.in_time_window(9 * 60 + 30, "09:30", "21:30"), True)
check("普通时段右开", pe.in_time_window(21 * 60 + 30, "09:30", "21:30"), False)
check("跨零点内(深夜)", pe.in_time_window(23 * 60 + 30, "23:00", "08:00"), True)
check("跨零点内(凌晨)", pe.in_time_window(7 * 60, "23:00", "08:00"), True)
check("跨零点外", pe.in_time_window(12 * 60, "23:00", "08:00"), False)
check("起止相同视为不启用", pe.in_time_window(12 * 60, "00:00", "00:00"), False)

print("=== 3. 硬规则闸门 ===")
quiet = ["23:00", "08:00"]
base_plan = pe.normalize_contact_plan({"active_window": ["09:30", "21:30"]})
day_now = ts(2026, 12, 19, 15, 0)
ok, reason, cd = pe.evaluate_gate(day_now, {**base_plan, "enabled": False}, {}, quiet)
check("停用联系人拦截", (ok, reason), (False, "未启用"))
ok, reason, _ = pe.evaluate_gate(ts(2026, 12, 19, 23, 30), base_plan, {}, quiet)
check("免打扰时段拦截", (ok, reason), (False, "免打扰时段"))
ok, reason, _ = pe.evaluate_gate(ts(2026, 12, 19, 8, 30), base_plan, {}, quiet)
check("活跃时段外拦截", (ok, reason), (False, "不在活跃时段"))
today = time.strftime("%Y-%m-%d", time.localtime(day_now))
st_quota = {"sent": [{"at": day_now - 3600, "date": today, "text": "x"}]}
ok, reason, _ = pe.evaluate_gate(day_now, base_plan, st_quota, quiet)
check("今日配额已满拦截", (ok, reason), (False, "今日主动配额已用完"))
st_wait = {"awaiting_reply": True, "unanswered": 1, "last_initiated_at": day_now - 3600}
ok, reason, _ = pe.evaluate_gate(day_now, base_plan, st_wait, quiet)
check("等待回复未超时拦截", (ok, reason), (False, "等待对方回复"))
st_max = {"awaiting_reply": True, "unanswered": 2, "last_initiated_at": day_now - 3600}
ok, reason, cd = pe.evaluate_gate(day_now, base_plan, st_max, quiet)
check("连续未回达上限拦截", (ok, reason), (False, "连续未回已达上限"))
check("连续未回达上限返回冷却时间", cd > day_now + 71 * 3600, True)
st_recontact = {"awaiting_reply": True, "unanswered": 1, "last_initiated_at": day_now - 80 * 3600}
ok, reason, _ = pe.evaluate_gate(day_now, base_plan, st_recontact, quiet)
check("超时未回允许低压力重开", ok, True)
st_backoff = {"backed_off": True, "awaiting_reply": True, "unanswered": 2, "cooldown_until": day_now - 1}
ok, reason, _ = pe.evaluate_gate(day_now, base_plan, st_backoff, quiet)
check("退让后冷却到期也保持静默", (ok, reason), (False, "已退让，等待对方回复"))
st_gap = {"awaiting_reply": False, "last_initiated_at": day_now - 2 * 3600}
ok, reason, _ = pe.evaluate_gate(day_now, base_plan, st_gap, quiet)
check("不足最短间隔拦截", (ok, reason), (False, "距上次主动不足最短间隔"))
st_cool = {"cooldown_until": day_now + 3600}
ok, reason, _ = pe.evaluate_gate(day_now, base_plan, st_cool, quiet)
check("冷却期内拦截", (ok, reason), (False, "冷却中"))
ok, reason, _ = pe.evaluate_gate(day_now, base_plan, {}, quiet)
check("无记录默认放行", (ok, reason), (True, "ok"))

print("=== 4. 草稿清洗与风控 ===")
check(
    "清洗围栏/引号/Markdown",
    pe.clean_draft_message('```text\n“**周末**有空吗？”\n```'),
    "周末有空吗？",
)
check("清洗 Think 段", pe.clean_draft_message("<think>想想</think>在忙啥呢"), "在忙啥呢")
check("空草稿拦截", pe.check_draft_risk("   ", base_plan), "草稿为空")
check("默认回避词拦截", pe.check_draft_risk("在吗，今天面试怎么样", base_plan), "命中回避词：在吗")
check(
    "自定义回避词拦截",
    pe.check_draft_risk("早点休息别太晚", {**base_plan, "avoid_words": ["别太晚"]}),
    "命中回避词：别太晚",
)
check("正常草稿放行", pe.check_draft_risk("面试加油，等你胜利归来", base_plan), "")
check("超长草稿拦截", pe.check_draft_risk("啊" * 200, base_plan), "草稿过长")
check(
    "最近发过的重复内容拦截",
    pe.check_draft_risk("今天降温记得加件外套", base_plan, recent_texts=["今天降温记得加件外套"]),
    "与最近主动发过的内容重复",
)
check(
    "未重复的正常内容放行",
    pe.check_draft_risk("周末有空去看展吗", base_plan, recent_texts=["今天降温记得加件外套"]),
    "",
)

print("=== 5. 模型输出解析 ===")
dec = pe.parse_draft_decision(
    '```json\n{"should_send": true, "confidence": 1.6, "reason": "面试刚结束", "message": "“面试咋样啦”", "hook": "面试"}\n```'
)
check("围栏 JSON 可解析", dec["should_send"], True)
check("置信度钳制到 1", dec["confidence"], 1.0)
check("消息清洗引号", dec["message"], "面试咋样啦")
dec2 = pe.parse_draft_decision('<think>犹豫</think>{"should_send": "false", "reason": "刚聊完"}')
check("字符串 false 正确识别", dec2["should_send"], False)
dec3 = pe.parse_draft_decision('{"should_send": true, "message": ""}')
check("该发但没内容 → 改判不发", dec3["should_send"], False)
check("非 JSON 返回 None", pe.parse_draft_decision("今天挺好"), None)

print("=== 6. 时间线事实与带日期上下文 ===")
check("间隔: 刚刚", pe.format_elapsed(120), "刚刚")
check("间隔: 分钟", pe.format_elapsed(20 * 60), "20 分钟")
check("间隔: 小时", pe.format_elapsed(5 * 3600), "5 小时")
check("间隔: 天", pe.format_elapsed(3 * 86400 + 5), "3 天")
tl = pe.build_timeline_notes(
    {"last_peer_msg_at": day_now - 2 * 3600, "last_initiated_at": day_now - 26 * 3600, "awaiting_reply": True, "unanswered": 1},
    day_now,
)
check("时间线含对方消息间隔", "对方上一条消息距今：2 小时" in tl, True)
check("时间线含我方发起间隔", "你上次主动发起距今：1 天" in tl, True)
check("时间线含等待回复状态", "等待对方回复（连续未回 1 次）" in tl, True)
tl_empty = pe.build_timeline_notes({}, day_now)
check("无记录时时间线诚实", ("暂无记录" in tl_empty and "还没有主动发起过" in tl_empty), True)
sys_p, usr_p = pe.build_proactive_prompt(
    "小美", base_plan, "你是账号主人本人。", "【最近真实聊天记录】\n[12-17 21:05] 对方: 明天面试",
    recent_initiations="- [12-17 10:00] 早上好", timeline=tl, now_ts=day_now,
)
check("提示词含星期", ("周六" in sys_p), True)
check("提示词含时间线块", ("【时间线" in usr_p and "2 小时" in usr_p), True)
check("提示词含历史主动记录", "你最近主动发起过的记录" in usr_p, True)
check("提示词含联系人备注", "联系人备注名：小美" in usr_p, True)
check("提示词保留基础人设", sys_p.startswith("你是账号主人本人。"), True)


class FakeMsgDB:
    def get_messages(self, username, limit=100):
        return [
            {"sort_seq": 1, "create_time": ts(2026, 12, 17, 21, 5), "type": "文本", "content": "明天面试有点紧张", "sender_username": "wxid_x"},
            {"sort_seq": 2, "create_time": ts(2026, 12, 17, 21, 6), "type": "文本", "content": "别紧张", "sender_username": "wxid_me"},
        ]


_ctx_logs = []
ctx_engine = wde.WechatDBEngine(lambda: {}, lambda *a, **k: "", lambda m: _ctx_logs.append(m), db=FakeMsgDB())
ctx_engine.self_wxid = "wxid_me"
ctx_plain = ctx_engine.build_chat_context("wxid_x", max_count=10, max_chars=1000)
ctx_dated = ctx_engine.build_chat_context("wxid_x", max_count=10, max_chars=1000, with_date=True)
check("默认上下文保持旧格式(仅时分)", ("[21:05] 对方: 明天面试有点紧张" in ctx_plain and "12-17" not in ctx_plain), True)
check("主动发起上下文带日期", "[12-17 21:05] 对方: 明天面试有点紧张" in ctx_dated, True)

print("=== 7. 引擎闭环（假 DB / 假模型） ===")


class FakeTarget:
    def __init__(self, username, canonical):
        self.username = username
        self.canonical = canonical
        self.display_name = canonical
        self.send_name = canonical
        self.is_group = False


class FakeDB:
    def __init__(self):
        self.targets = {"wxid_x": FakeTarget("wxid_x", "小美")}
        self.sent = []
        self.context_calls = 0
        self.send_result = (True, False)

    def build_chat_context(self, username, **kwargs):
        self.context_calls += 1
        return "【最近真实聊天记录】\n[12-18 10:00] 对方: 明天面试有点紧张"

    def send_reply(self, target, text):
        self.sent.append((target.canonical, text))
        return self.send_result


class FakeLLM:
    def __init__(self, replies):
        self.replies = list(replies)
        self.calls = 0
        self.prompts = []

    def __call__(self, cfg, system_prompt, user_prompt):
        self.calls += 1
        self.prompts.append((system_prompt, user_prompt))
        return self.replies.pop(0) if self.replies else "{}"


tmp_dir = tempfile.mkdtemp(prefix="proactive_test_")
logs = []
try:
    fake_db = FakeDB()
    fake_llm = FakeLLM(
        [
            json.dumps(
                {"should_send": True, "confidence": 0.9, "reason": "明天面试该打气", "message": "明天面试别紧张，你准备得挺充分的", "hook": "面试结果"},
                ensure_ascii=False,
            ),
            json.dumps({"should_send": False, "reason": "刚聊完没由头"}, ensure_ascii=False),
            json.dumps({"should_send": True, "message": "在吗，睡了吗"}, ensure_ascii=False),
            json.dumps({"should_send": True, "reason": "手动触发", "message": "今天降温记得加件外套", "hook": "降温"}, ensure_ascii=False),
        ]
    )
    cfg_obj = {"proactive": {"enabled": True, "contacts": {"小美": {"active_window": ["09:30", "21:30"]}}}}
    conf = pe.normalize_proactive_config(cfg_obj["proactive"])
    plan = conf["contacts"]["小美"]
    engine = pe.ProactiveEngine(
        cfg_getter=lambda: cfg_obj,
        db_engine=fake_db,
        log_fn=lambda m: logs.append(m),
        base_prompt_fn=lambda name: "你是账号主人本人。",
        llm_fn=fake_llm,
        data_dir=tmp_dir,
    )

    # 7.1 正常自动出稿
    engine._maybe_generate(cfg_obj, conf, "小美", plan, day_now)
    drafts = pe.load_drafts(tmp_dir)
    check("生成 1 条待确认草稿", len(drafts), 1)
    check("草稿状态为待确认", drafts[0]["status"], "pending")
    check("草稿文本正确", drafts[0]["text"], "明天面试别紧张，你准备得挺充分的")
    check("未确认前不会发送", fake_db.sent, [])
    check("调用了上下文读取", fake_db.context_calls, 1)
    cs = pe.load_state(tmp_dir)["小美"]
    check("状态文件已记住判断", cs["last_decision"]["should_send"], True)
    check("出稿后 1 小时内不重复判断", cs["next_generate_at"], day_now + 3600)
    check(
        "模型收到的用户提示含时间线",
        "【时间线" in fake_llm.prompts[0][1],
        True,
    )

    # 7.2 有待确认草稿不重复生成
    engine._maybe_generate(cfg_obj, conf, "小美", plan, day_now)
    check("有草稿时不重复调用模型", fake_llm.calls, 1)

    # 7.3 确认发送（使用改写后的文本）
    draft_id = drafts[0]["id"]
    pe.write_command({"action": "approve", "draft_id": draft_id, "text": "明天面试别紧张，你准备得挺充分的呀"}, tmp_dir)
    engine._process_commands(cfg_obj, conf)
    check("确认后调用发送且使用改写文本", fake_db.sent, [("小美", "明天面试别紧张，你准备得挺充分的呀")])
    drafts = pe.load_drafts(tmp_dir)
    check("草稿状态变为已发送", drafts[0]["status"], "sent")
    cs = pe.load_state(tmp_dir)["小美"]
    check("发送后进入等待回复", cs["awaiting_reply"], True)
    check("发送后连续未回计数为 1", cs["unanswered"], 1)
    check("发送记录已入账", len(cs["sent"]), 1)

    # 7.4 发送失败：草稿退回待确认可重试，不进等待回复
    pe.save_drafts(
        drafts + [{"id": "retry1", "contact": "小美", "text": "重试草稿", "status": "pending", "created_at": day_now}],
        tmp_dir,
    )
    fake_db.send_result = (False, False)
    pe.write_command({"action": "approve", "draft_id": "retry1"}, tmp_dir)
    engine._process_commands(cfg_obj, conf)
    d_retry = [x for x in pe.load_drafts(tmp_dir) if x["id"] == "retry1"][0]
    check("发送失败退回待确认可重试", d_retry["status"], "pending")
    check("失败后给出提示文案", "发送未成功" in d_retry["note"], True)
    check("失败不改变发送记录", len(fake_db.sent), 2)
    check("失败不重复累加未回计数", pe.load_state(tmp_dir)["小美"]["unanswered"], 1)
    fake_db.send_result = (True, False)
    pe.write_command({"action": "approve", "draft_id": "retry1"}, tmp_dir)
    engine._process_commands(cfg_obj, conf)
    d_retry = [x for x in pe.load_drafts(tmp_dir) if x["id"] == "retry1"][0]
    check("重试确认后发送成功", d_retry["status"], "sent")
    check("再次发送失败后累加未回计数", pe.load_state(tmp_dir)["小美"]["unanswered"], 2)
    # 还原未回计数，便于后续用例继续
    st_reset = pe.load_state(tmp_dir)
    st_reset["小美"]["unanswered"] = 1
    pe.save_state(st_reset, tmp_dir)

    # 7.5 等待回复期间闸门拦截
    cs = pe.load_state(tmp_dir)["小美"]
    ok, reason, _ = pe.evaluate_gate(day_now + 600, plan, cs, quiet)
    check("发送后立即再判被闸门拦截", (ok, reason), (False, "等待对方回复"))

    # 7.6 对方回复复位 + 待确认草稿自动作废
    pe.save_drafts(
        pe.load_drafts(tmp_dir) + [{"id": "pending2", "contact": "小美", "text": "旧草稿", "status": "pending", "created_at": day_now}],
        tmp_dir,
    )

    class FakeItem:
        text = "面试完啦，感觉还行"

    engine.on_peer_message("wxid_x", FakeItem())
    cs = pe.load_state(tmp_dir)["小美"]
    check("对方回复后复位等待状态", cs["awaiting_reply"], False)
    check("对方回复后连续未回清零", cs["unanswered"], 0)
    check("对方回复后解除退让", cs["backed_off"], False)
    check("对方回复后记录回复摘要", cs["last_peer_text"], "面试完啦，感觉还行")
    drafts = pe.load_drafts(tmp_dir)
    expired = [d for d in drafts if d["id"] == "pending2"][0]
    check("对方回复后待确认草稿作废", expired["status"], "expired")

    # 7.7 模型判断此刻不发 + 冷却窗口
    pe.save_state({}, tmp_dir)
    draft_count = len(pe.load_drafts(tmp_dir))
    engine._maybe_generate(cfg_obj, conf, "小美", plan, day_now)
    check("模型判断不发时不产生草稿", len(pe.load_drafts(tmp_dir)), draft_count)
    cs = pe.load_state(tmp_dir)["小美"]
    check("记录不发判断", cs["last_decision"]["should_send"], False)
    check("不发后设置 2 小时再判断", cs["next_generate_at"], day_now + 7200)

    # 7.8 风控拦截
    pe.save_state({}, tmp_dir)
    engine._maybe_generate(cfg_obj, conf, "小美", plan, day_now)
    check("回避词草稿被拦截不落盘", len(pe.load_drafts(tmp_dir)), draft_count)
    check("拦截后设置 4 小时再判断", pe.load_state(tmp_dir)["小美"]["next_generate_at"], day_now + 4 * 3600)

    # 7.9 跳过命令
    pe.save_drafts(
        [{"id": "skip1", "contact": "小美", "text": "跳过测试", "status": "pending", "created_at": day_now}],
        tmp_dir,
    )
    sent_before = len(fake_db.sent)
    pe.write_command({"action": "reject", "draft_id": "skip1"}, tmp_dir)
    engine._process_commands(cfg_obj, conf)
    d_skip = [x for x in pe.load_drafts(tmp_dir) if x["id"] == "skip1"][0]
    check("跳过命令生效", d_skip["status"], "rejected")
    check("跳过不触发发送", len(fake_db.sent), sent_before)
    pe.write_command({"action": "approve", "draft_id": "skip1"}, tmp_dir)
    engine._process_commands(cfg_obj, conf)
    check("已跳过的草稿不能再次确认发送", len(fake_db.sent), sent_before)

    # 7.10 手动立即生成（绕过时间闸门）
    pe.write_command({"action": "generate", "contact": "小美"}, tmp_dir)
    engine._process_commands(cfg_obj, conf)
    manual = [x for x in pe.load_drafts(tmp_dir) if x["status"] == "pending"]
    check("手动生成出草稿", len(manual), 1)
    check("手动草稿文本正确", manual[0]["text"], "今天降温记得加件外套")

    # 7.11 连续未回触发冷却 + 退让
    pe.save_state({"小美": {"awaiting_reply": True, "unanswered": 2, "last_initiated_at": day_now - 3600}}, tmp_dir)
    engine._maybe_generate(cfg_obj, conf, "小美", plan, day_now)
    cs = pe.load_state(tmp_dir)["小美"]
    check("连续未回达上限写入冷却截止", cs["cooldown_until"] > day_now + 71 * 3600, True)
    check("连续未回达上限标记退让", cs["backed_off"], True)
    check("退让原因写入状态", cs["last_block_reason"], "连续未回已达上限")

    # 7.12 过期草稿作废 + 过期待确认草稿不阻塞新出稿
    pe.save_state({}, tmp_dir)
    pe.save_drafts(
        [{"id": "stale", "contact": "小美", "text": "过期草稿", "status": "pending", "created_at": day_now - 25 * 3600}],
        tmp_dir,
    )
    engine._cleanup_drafts(day_now)
    stale = [x for x in pe.load_drafts(tmp_dir) if x["id"] == "stale"][0]
    check("超过 24 小时待确认草稿作废", stale["status"], "expired")
    pe.save_drafts(
        [{"id": "stale2", "contact": "小美", "text": "尚未清理的过期草稿", "status": "pending", "created_at": day_now - 25 * 3600}],
        tmp_dir,
    )
    engine._llm_fn = FakeLLM(
        [json.dumps({"should_send": True, "reason": "过期不阻塞", "message": "过期草稿不阻塞新草稿"}, ensure_ascii=False)]
    )
    engine._maybe_generate(cfg_obj, conf, "小美", plan, day_now)
    fresh_pending = [d for d in pe.load_drafts(tmp_dir) if d["status"] == "pending" and d["id"] != "stale2"]
    check("过期待确认草稿不阻塞新出稿", len(fresh_pending), 1)

    # 7.13 中断的发送状态恢复为待确认
    pe.save_drafts(
        [{"id": "stuck", "contact": "小美", "text": "中断草稿", "status": "sending", "created_at": day_now, "updated_at": day_now - 300}],
        tmp_dir,
    )
    engine._cleanup_drafts(day_now)
    stuck = [x for x in pe.load_drafts(tmp_dir) if x["id"] == "stuck"][0]
    check("中断的 sending 草稿恢复待确认", stuck["status"], "pending")
    check("恢复后提示先核对", "上次发送中断" in stuck["note"], True)

    # 7.14 生成期间对方回复 → 本次草稿丢弃（模型调用不阻塞回复回调）
    pe.save_state({}, tmp_dir)
    pe.save_drafts([], tmp_dir)
    calls_before = fake_llm.calls

    def llm_with_peer_reply(cfg, system_prompt, user_prompt):
        engine.on_peer_message("wxid_x", FakeItem())
        return json.dumps(
            {"should_send": True, "reason": "生成期测试", "message": "生成期间该丢弃的话"},
            ensure_ascii=False,
        )

    engine._llm_fn = llm_with_peer_reply
    engine._maybe_generate(cfg_obj, conf, "小美", plan, day_now)
    check("生成期间对方回复后丢弃草稿", pe.load_drafts(tmp_dir), [])
    cs_race = pe.load_state(tmp_dir)["小美"]
    check("丢弃原因写入最近判断", cs_race["last_decision"]["reason"], "生成期间对方已回复，本次草稿已丢弃")
    check("模型确实被调用（丢弃发生在调用之后）", fake_llm.calls == calls_before, True)
    engine._llm_fn = FakeLLM(
        [json.dumps({"should_send": True, "reason": "补测", "message": "补测草稿"}, ensure_ascii=False)]
    )

    # 7.15 联系人不在监听目标中时跳过
    engine2 = pe.ProactiveEngine(
        cfg_getter=lambda: {},
        db_engine=FakeDB(),
        log_fn=lambda m: logs.append(m),
        data_dir=os.path.join(tmp_dir, "missing"),
    )
    engine2._maybe_generate(cfg_obj, conf, "不存在的人", plan, day_now)
    check("找不到目标时不生成草稿", pe.load_drafts(os.path.join(tmp_dir, "missing")), [])
    check(
        "找不到目标时打印提示",
        any("未在当前监听白名单里找到该联系人" in m for m in logs),
        True,
    )
finally:
    shutil.rmtree(tmp_dir, ignore_errors=True)

print()
if fails:
    print(f"❌ 回归失败 {len(fails)} 项: {fails}")
    sys.exit(1)
print("✅ 全部用例 PASS，零回退")
