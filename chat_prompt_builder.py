# -*- coding: utf-8 -*-
"""聊天 Prompt 构建器：我的档案 + 联系人档案 + 关键事件脉络统一拼装与解析。"""
import json
import re

DEFAULT_SELF_PROMPT = (
    "你就是微信账号主人本人，正在用手机随手回好友微信。"
    "请用第一人称自然口语回复，像平时和熟人发微信一样轻松接地气，"
    "通常 1~2 句短话，顺着对方话茬接下去，有来有回不敷衍。"
)

OUTPUT_RULE = (
    "【微信输出底线】：只输出最终发给对方的一段自然微信口语；"
    "禁止括号心理或动作描写，禁止 Markdown 符号与分点列表，禁止透露 AI 或机器人身份。"
)


def _clean_text(val):
    return str(val or "").strip()


def _split_names(val):
    if isinstance(val, str):
        parts = re.split(r"[,，、;；\s]+", val)
    elif isinstance(val, (list, tuple, set)):
        parts = []
        for item in val:
            if isinstance(item, str):
                parts.extend(re.split(r"[,，、;；\s]+", item))
    else:
        return []
    out, seen = [], set()
    for p in parts:
        name = str(p).strip()
        if name and name not in seen:
            seen.add(name)
            out.append(name)
    return out


def normalize_chat_prompt_config(cfg):
    """清洗聊天 Prompt 相关的轻量配置字段，返回同一个 dict。"""
    if not isinstance(cfg, dict):
        return {}
    cfg["default_persona"] = _clean_text(cfg.get("default_persona")) or "默认"
    cfg["system_prompt"] = _clean_text(cfg.get("system_prompt"))
    if "chat_analyze_prompt" in cfg:
        cfg["chat_analyze_prompt"] = _clean_text(cfg.get("chat_analyze_prompt"))
    return cfg


def sanitize_events(raw):
    if not isinstance(raw, (list, tuple)):
        return []
    out = []
    for item in raw:
        if isinstance(item, dict):
            time_txt = _clean_text(item.get("time")) or "未注明"
            event_txt = _clean_text(item.get("event") or item.get("content"))
        elif isinstance(item, str):
            time_txt = "未注明"
            event_txt = _clean_text(item)
        else:
            continue
        if event_txt:
            out.append({"time": time_txt, "event": event_txt})
    return out


def sanitize_self_profile(raw):
    src = raw if isinstance(raw, dict) else {}
    return {
        "prompt": _clean_text(src.get("prompt")),
        "basic_info": _clean_text(src.get("basic_info")),
        "cautions": _clean_text(src.get("cautions")),
    }


# 联系人档案正文：自由 Markdown 文档，用一/二级小标题组织内容。
# 以下小标题为约定俗成的标准小节（AI 总结与旧版结构化字段都按此对齐），用户可自由增删小节。
CONTACT_SECTION_TITLES = (
    ("persona", "专属人设 / 关系定位"),
    ("basic_info", "对方基本信息"),
    ("cautions", "注意事项"),
    ("events", "关键事件节点"),
)


def _normalize_markdown(val):
    text = str(val or "").replace("\r\n", "\n").replace("\r", "\n")
    return text.strip()


def _match_section_key(title):
    t = re.sub(r"\s+", "", str(title or ""))
    if not t:
        return None
    if "人设" in t or "关系定位" in t or "说话方式" in t:
        return "persona"
    if "基本信息" in t or "基本资料" in t:
        return "basic_info"
    if "注意" in t or "雷区" in t or "禁忌" in t:
        return "cautions"
    if "事件" in t:
        return "events"
    return None


def _parse_markdown_sections(content):
    """按一/二级标题拆分 Markdown 正文，返回 (preamble_lines, sections)。

    每个 section 形如 {"title", "heading_line", "key", "body_lines"}；
    三级及更深标题保留在所属小节的正文内。
    """
    preamble = []
    sections = []
    cur = None
    for line in str(content or "").replace("\r\n", "\n").split("\n"):
        m = re.match(r"^(#{1,2})\s+(.*?)\s*#*\s*$", line)
        if m:
            title = m.group(2).strip()
            cur = {
                "title": title,
                "heading_line": line.rstrip(),
                "key": _match_section_key(title),
                "body_lines": [],
            }
            sections.append(cur)
        elif cur is None:
            preamble.append(line)
        else:
            cur["body_lines"].append(line)
    return preamble, sections


def _strip_blank_edges(lines):
    out = list(lines)
    while out and not out[0].strip():
        out = out[1:]
    while out and not out[-1].strip():
        out = out[:-1]
    return out


def _render_markdown_sections(preamble, sections):
    blocks = []
    pre = _strip_blank_edges(preamble)
    if pre:
        blocks.append("\n".join(pre))
    for sec in sections:
        body = _strip_blank_edges(sec["body_lines"])
        block = sec["heading_line"]
        if body:
            block = block + "\n" + "\n".join(body)
        blocks.append(block)
    return "\n\n".join(blocks).strip()


def _parse_event_lines(lines):
    """从关键事件小节正文中解析 `- [时间] 事件` 列表。"""
    out = []
    for raw in lines or []:
        m = re.match(r"^\s*[-*+]\s+(.*)$", str(raw or ""))
        if not m:
            continue
        item = m.group(1).strip()
        if not item:
            continue
        tm = re.match(r"^[\[【]\s*([^\]】]*?)\s*[\]】]\s*(.*)$", item)
        if tm:
            time_txt = tm.group(1).strip() or "未注明"
            event_txt = tm.group(2).strip()
        else:
            time_txt, event_txt = "未注明", item
        if event_txt:
            out.append({"time": time_txt, "event": event_txt})
    return out


def contact_fields_from_content(content):
    """从 Markdown 正文解析出标准小节对应字段（用于兼容旧字段与统计）。"""
    _, sections = _parse_markdown_sections(content)
    fields = {"persona": "", "basic_info": "", "cautions": "", "events": []}
    for sec in sections:
        key = sec.get("key")
        if not key:
            continue
        if key == "events":
            fields["events"] = _parse_event_lines(sec.get("body_lines") or [])
        elif not fields[key]:
            fields[key] = "\n".join(_strip_blank_edges(sec.get("body_lines") or [])).strip()
    return fields


def contact_content_from_fields(raw):
    """旧版结构化字段（persona/basic_info/cautions/events）转成 Markdown 正文。"""
    src = raw if isinstance(raw, dict) else {}
    parts = []
    persona = _clean_text(src.get("persona"))
    basic_info = _clean_text(src.get("basic_info"))
    cautions = _clean_text(src.get("cautions"))
    events = sanitize_events(src.get("events"))
    if persona:
        parts.extend(["## 专属人设 / 关系定位", persona, ""])
    if basic_info:
        parts.extend(["## 对方基本信息", basic_info, ""])
    if cautions:
        parts.extend(["## 注意事项", cautions, ""])
    if events:
        parts.append("## 关键事件节点")
        parts.extend(f"- [{ev['time']}] {ev['event']}" for ev in events)
    return "\n".join(parts).strip()


def sanitize_contact_profile(raw):
    src = raw if isinstance(raw, dict) else {}
    content = _normalize_markdown(src.get("content"))
    if not content:
        content = contact_content_from_fields(src)
    fields = contact_fields_from_content(content)
    return {
        "content": content,
        "my_persona": _clean_text(src.get("my_persona")),
        "skills": _split_names(src.get("skills")),
        # 兼容字段：由 Markdown 正文的标准小节推导，供旧版界面与日志使用
        "persona": fields["persona"],
        "basic_info": fields["basic_info"],
        "cautions": fields["cautions"],
        "events": fields["events"],
    }


def self_profile_to_markdown(name, profile):
    p = sanitize_self_profile(profile)
    lines = [f"# 我的档案：{_clean_text(name) or '默认'}", ""]
    lines.append("## 我的角色 / 人设 Prompt")
    lines.append(p["prompt"] or "（未填写）")
    if p["basic_info"]:
        lines.extend(["", "## 该场景下我的基本信息", p["basic_info"]])
    if p["cautions"]:
        lines.extend(["", "## 该场景下我的注意事项", p["cautions"]])
    return "\n".join(lines).strip() + "\n"


def contact_profile_to_markdown(contact, profile):
    p = sanitize_contact_profile(profile)
    lines = [f"# 联系人档案：{_clean_text(contact)}", ""]
    lines.append(p["content"] or "（未填写）")
    if p["my_persona"]:
        lines.extend(["", "## 绑定的我的档案", p["my_persona"]])
    if p["skills"]:
        lines.extend(["", "## 绑定 Skill", ", ".join(p["skills"])])
    return "\n".join(lines).strip() + "\n"


def _lookup_profile(profiles, name):
    if not isinstance(profiles, dict):
        return None, None
    target = _clean_text(name)
    if not target:
        return None, None
    if target in profiles:
        return profiles[target], target
    for k, v in profiles.items():
        if _clean_text(k) == target:
            return v, _clean_text(k)
    target_low = target.lower()
    for k, v in profiles.items():
        if _clean_text(k).lower() == target_low:
            return v, _clean_text(k)
    return None, None


def resolve_contact_profile(profiles_map, sender):
    """解析联系人有效档案：默认档案为基底，精确联系人非空字段覆盖。"""
    clean_map = {}
    if isinstance(profiles_map, dict):
        for k, v in profiles_map.items():
            key = _clean_text(k)
            if key:
                clean_map[key] = sanitize_contact_profile(v)

    base_raw, _ = _lookup_profile(clean_map, "默认")
    base = sanitize_contact_profile(base_raw) if base_raw else sanitize_contact_profile({})

    exact_raw, exact_key = _lookup_profile(clean_map, sender)
    exact = sanitize_contact_profile(exact_raw) if exact_raw else None

    merged = dict(base)
    merged["skills"] = list(base["skills"])
    if exact:
        if exact["content"]:
            merged["content"] = exact["content"]
        if exact["my_persona"]:
            merged["my_persona"] = exact["my_persona"]
        if exact["skills"]:
            merged["skills"] = list(exact["skills"])
    fields = contact_fields_from_content(merged.get("content") or "")
    merged.update(fields)

    matched_key = exact_key
    is_default_fallback = exact is None and bool(base_raw)
    if exact_key == "默认" and exact is not None:
        is_default_fallback = True
    meta = {
        "matched_key": matched_key or ("默认" if base_raw else None),
        "profile_key": matched_key or ("默认" if base_raw else None),
        "is_default_profile": is_default_fallback,
        "has_profile": bool(exact or base_raw),
        "event_count": len(merged.get("events") or []),
    }
    return merged, meta


def resolve_self_profile(cfg, self_profiles_map, contact_profile, fallback_prompt=""):
    """按联系人绑定的 my_persona 取我的档案，缺失时回落默认档案。"""
    clean_map = {}
    if isinstance(self_profiles_map, dict):
        for k, v in self_profiles_map.items():
            key = _clean_text(k)
            if key:
                clean_map[key] = sanitize_self_profile(v)

    contact_profile = contact_profile if isinstance(contact_profile, dict) else {}
    binding = _clean_text(contact_profile.get("my_persona"))
    missing_binding = ""
    if binding:
        prof, matched_key = _lookup_profile(clean_map, binding)
        if prof is not None:
            return prof, {
                "name": matched_key,
                "self_profile_name": matched_key,
                "self_fallback": False,
                "missing_binding": "",
                "is_default": matched_key == _clean_text((cfg or {}).get("default_persona")),
            }
        missing_binding = binding

    default_name = _clean_text((cfg or {}).get("default_persona")) or "默认"
    prof, matched_key = _lookup_profile(clean_map, default_name)
    if prof is None and clean_map:
        matched_key = next(iter(clean_map.keys()))
        prof = clean_map[matched_key]
    if prof is not None:
        return prof, {
            "name": matched_key,
            "self_profile_name": matched_key,
            "self_fallback": True,
            "missing_binding": missing_binding,
            "is_default": True,
        }

    prompt = _clean_text(fallback_prompt) or _clean_text((cfg or {}).get("system_prompt")) or DEFAULT_SELF_PROMPT
    return {"prompt": prompt, "basic_info": "", "cautions": ""}, {
        "name": default_name,
        "self_profile_name": default_name,
        "self_fallback": True,
        "missing_binding": missing_binding,
        "is_default": True,
    }


def build_chat_prompt(cfg, sender, now_time, contact_profiles_map=None, self_profiles_map=None):
    """返回 (system_prompt, meta) 供后台与沙盒共用。"""
    cfg = cfg if isinstance(cfg, dict) else {}
    contact_profile, cmeta = resolve_contact_profile(contact_profiles_map or {}, sender)
    self_profile, smeta = resolve_self_profile(cfg, self_profiles_map or {}, contact_profile)

    self_name = smeta.get("self_profile_name") or "默认"
    self_prompt_text = self_profile.get("prompt") or DEFAULT_SELF_PROMPT
    parts = [f"【我的档案（{self_name}）】\n{self_prompt_text}"]
    if self_profile.get("basic_info"):
        parts.append(f"【该场景下我的基本信息】：{self_profile['basic_info']}")
    if self_profile.get("cautions"):
        parts.append(f"【该场景下我的注意事项】：{self_profile['cautions']}")
    parts.append(f"【当前聊天对象】：【{sender}】，当前时间{now_time}。")

    has_contact_content = bool(contact_profile.get("content"))
    if has_contact_content:
        block = ["【联系人档案（事实参考，按 Markdown 小标题组织）】"]
        block.append(contact_profile["content"])
        parts.append("\n".join(block))
        parts.append(
            "【优先级规则】：联系人档案中的事实与注意事项优先于通用风格；"
            "档案内「专属人设 / 关系定位」「注意事项」等小标题的要求优先级最高，"
            "若与前文我的档案冲突，以联系人档案为准，仅继承通用去AI味与防暴露底线。"
            "我的档案用于把握自己的身份与场景边界，不主动全盘介绍自己。"
            "关键事件脉络只在自然相关时引用，不逐条复述；档案没写的事不编造，不确定就顺口打太极或说稍后确认。"
        )
    else:
        parts.append(
            "【事实规则】：档案没写的事不编造，不确定就顺口打太极或说稍后确认；关键事件只在自然相关时提及，不强行回忆。"
        )
    parts.append(OUTPUT_RULE)

    meta = {
        "self_profile_name": smeta.get("self_profile_name"),
        "my_persona_name": smeta.get("self_profile_name"),
        "self_fallback": bool(smeta.get("self_fallback")),
        "missing_binding": smeta.get("missing_binding") or "",
        "profile_key": cmeta.get("profile_key"),
        "matched_key": cmeta.get("matched_key"),
        "is_default_profile": bool(cmeta.get("is_default_profile")),
        "has_profile": bool(cmeta.get("has_profile")),
        "event_count": int(cmeta.get("event_count") or 0),
        "skills": list(contact_profile.get("skills") or []),
    }
    return "\n".join(parts), meta


def parse_profile_analysis(raw):
    """解析 AI 返回的联系人档案 JSON，失败抛出中文 ValueError。"""
    text = str(raw or "")
    text = re.sub(r"<think>.*?</think>", "", text, flags=re.DOTALL | re.IGNORECASE)
    text = re.sub(r"<think>.*$", "", text, flags=re.DOTALL | re.IGNORECASE)
    text = text.strip()
    if text.startswith("```"):
        text = re.sub(r"^```[a-zA-Z0-9_-]*\s*", "", text)
        text = re.sub(r"\s*```$", "", text)
    start = text.find("{")
    end = text.rfind("}")
    if start < 0 or end <= start:
        raise ValueError("AI 未返回有效的 JSON 联系人档案。")
    obj_text = text[start : end + 1]
    try:
        data = json.loads(obj_text)
    except Exception as e:
        raise ValueError(f"AI 返回的联系人档案 JSON 解析失败：{e}") from e
    if not isinstance(data, dict):
        raise ValueError("AI 返回的联系人档案不是 JSON 对象。")

    profile = {
        "persona": _clean_text(data.get("persona")),
        "basic_info": _clean_text(data.get("basic_info")),
        "cautions": _clean_text(data.get("cautions")),
        "events": sanitize_events(data.get("events")),
    }
    if not (profile["persona"] or profile["basic_info"] or profile["cautions"] or profile["events"]):
        raise ValueError("AI 返回的联系人档案内容为空，未做修改。")
    return profile


def _event_norm_key(ev):
    return (
        re.sub(r"\s+", " ", str(ev.get("time") or "未注明")).strip().lower(),
        re.sub(r"\s+", " ", str(ev.get("event") or "")).strip().lower(),
    )


def _merge_ai_into_content(content, ai_persona, ai_basic, ai_cautions, ai_events):
    """把 AI 提取字段合并进已有 Markdown 正文：只更新标准小节，其余自定义小节原样保留。"""
    preamble, sections = _parse_markdown_sections(content)

    titles = dict(CONTACT_SECTION_TITLES)

    def _upsert_section(key, body_text):
        body_text = _clean_line_spans(body_text)
        if not body_text:
            return
        new_body_lines = body_text.split("\n") + [""]
        for sec in sections:
            if sec.get("key") == key:
                sec["body_lines"] = list(new_body_lines)
                return
        heading = titles[key]
        sections.append({
            "title": heading,
            "heading_line": f"## {heading}",
            "key": key,
            "body_lines": list(new_body_lines),
        })

    _upsert_section("persona", ai_persona)
    _upsert_section("basic_info", ai_basic)
    _upsert_section("cautions", ai_cautions)

    ai_events = sanitize_events(ai_events)
    if ai_events:
        event_sec = next((s for s in sections if s.get("key") == "events"), None)
        existing_events = []
        keep_lines = []
        if event_sec is not None:
            for raw in event_sec.get("body_lines") or []:
                if re.match(r"^\s*[-*+]\s+", str(raw or "")):
                    continue
                if str(raw or "").strip():
                    keep_lines.append(str(raw).rstrip())
            existing_events = _parse_event_lines(event_sec.get("body_lines") or [])
        seen = {_event_norm_key(ev) for ev in existing_events}
        merged_events = list(existing_events)
        for ev in ai_events:
            key = _event_norm_key(ev)
            if key not in seen:
                seen.add(key)
                merged_events.append(ev)
        bullets = [f"- [{ev['time']}] {ev['event']}" for ev in merged_events]
        new_lines = keep_lines + ([""] if keep_lines else []) + bullets + [""]
        if event_sec is not None:
            event_sec["body_lines"] = new_lines
        else:
            heading = titles["events"]
            sections.append({
                "title": heading,
                "heading_line": f"## {heading}",
                "key": "events",
                "body_lines": new_lines,
            })

    return _render_markdown_sections(preamble, sections)


def _clean_line_spans(text):
    return "\n".join(ln.rstrip() for ln in str(text or "").replace("\r\n", "\n").split("\n")).strip()


def merge_profile_analysis(existing, ai_data):
    """保留绑定与已有微调，按 Markdown 标准小节合并 AI 结果；返回 (merged, added_event_count, updated)。"""
    old = sanitize_contact_profile(existing)
    ai = ai_data if isinstance(ai_data, dict) else {}

    ai_persona = _clean_text(ai.get("persona"))
    ai_basic = _clean_text(ai.get("basic_info"))
    ai_cautions = _clean_text(ai.get("cautions"))
    ai_events = sanitize_events(ai.get("events"))

    content = old["content"]
    if not content:
        content = contact_content_from_fields({
            "persona": ai_persona,
            "basic_info": ai_basic,
            "cautions": ai_cautions,
            "events": ai_events,
        })
    elif any([ai_persona, ai_basic, ai_cautions, ai_events]):
        content = _merge_ai_into_content(content, ai_persona, ai_basic, ai_cautions, ai_events)

    merged = sanitize_contact_profile({
        "content": content,
        "my_persona": old["my_persona"],
        "skills": old["skills"],
    })
    old_keys = {_event_norm_key(ev) for ev in old["events"]}
    added = sum(1 for ev in merged["events"] if _event_norm_key(ev) not in old_keys)
    updated = merged != old
    return merged, added, updated
