# -*- coding: utf-8 -*-
"""好友专属内置 Skills 加载器：按白名单联系人把本地 SKILL.md 注入系统提示词。"""
import os
import re

BASE_DIR = os.path.dirname(os.path.abspath(__file__))
SKILL_SEARCH_DIRS = [
    os.path.join(BASE_DIR, "skills"),
    os.path.join(os.path.expanduser("~"), ".agents", "skills"),
]
MAX_SKILL_CHARS = 12000
_SKILL_NAME_RE = re.compile(r"^[A-Za-z0-9_\-. \u4e00-\u9fff]+$")
_CACHE = {}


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


def sanitize_friend_skills(raw):
    if not isinstance(raw, dict):
        return {}
    out = {}
    for k, v in raw.items():
        if not isinstance(k, str):
            continue
        key = k.strip()
        if not key:
            continue
        names = _split_names(v)
        if names:
            out[key] = names
    return out


def resolve_friend_skills(cfg, sender):
    fs = sanitize_friend_skills((cfg or {}).get("friend_skills"))
    if not fs:
        return [], None
    target = str(sender or "").strip()
    if target:
        if target in fs:
            return fs[target], target
        for k, v in fs.items():
            if k.strip() == target:
                return v, k
        target_low = target.lower()
        for k, v in fs.items():
            if k.strip().lower() == target_low:
                return v, k
    if "默认" in fs:
        return fs["默认"], "默认"
    return [], None


def _skill_file(name):
    n = str(name or "").strip()
    if not n or n in (".", "..") or not _SKILL_NAME_RE.match(n):
        return None
    for base in SKILL_SEARCH_DIRS:
        if not os.path.isdir(base):
            continue
        base_real = os.path.realpath(base)
        cand = os.path.realpath(os.path.join(base, n, "SKILL.md"))
        if cand.startswith(base_real + os.sep) and os.path.isfile(cand):
            return cand
    return None


def _split_frontmatter(text):
    desc = ""
    if text.startswith("\ufeff"):
        text = text.lstrip("\ufeff")
    lines = text.splitlines()
    if lines and lines[0].strip() == "---":
        end = None
        for i in range(1, min(len(lines), 200)):
            if lines[i].strip() == "---":
                end = i
                break
        if end is not None:
            fm = lines[1:end]
            for i, ln in enumerate(fm):
                m = re.match(r"^\s*description\s*:\s*(.*)$", ln)
                if m:
                    val = m.group(1).strip()
                    if val in (">", "|", ">-", "|-"):
                        extra = []
                        j = i + 1
                        while j < len(fm) and (fm[j].startswith(" ") or fm[j].startswith("\t")):
                            extra.append(fm[j].strip())
                            j += 1
                        val = " ".join(extra)
                    desc = val.strip().strip('"').strip("'")
            text = "\n".join(lines[end + 1:]).strip()
    return text, desc


def load_skill(name):
    path = _skill_file(name)
    if not path:
        return None
    try:
        st = os.stat(path)
        sig = (path, st.st_mtime_ns, st.st_size)
        cached = _CACHE.get(path)
        if cached and cached[0] == sig:
            return cached[1]
        with open(path, "r", encoding="utf-8", errors="replace") as f:
            raw = f.read()
        body, desc = _split_frontmatter(raw)
        if len(body) > MAX_SKILL_CHARS:
            body = body[:MAX_SKILL_CHARS] + "\n...(技能内容过长，已截断)"
        info = {"name": str(name).strip(), "description": desc, "body": body.strip()}
        _CACHE[path] = (sig, info)
        return info
    except Exception:
        return None


def list_builtin_skills():
    names = set()
    for base in SKILL_SEARCH_DIRS:
        if not os.path.isdir(base):
            continue
        try:
            for entry in os.listdir(base):
                if os.path.isfile(os.path.join(base, entry, "SKILL.md")):
                    names.add(entry)
        except Exception:
            pass
    return sorted(names)


def build_skills_prompt_for_names(cfg, sender, names):
    """按显式指定的技能名列表返回 (注入文本, 已加载技能, 缺失技能)"""
    clean_names = _split_names(names)
    if not clean_names:
        return "", [], []
    blocks, loaded, missing = [], [], []
    for n in clean_names:
        info = load_skill(n)
        if not info or not info["body"]:
            missing.append(n)
            continue
        loaded.append(n)
        head = f"──── 技能：{n} ────"
        if info["description"]:
            head += f"\n技能说明：{info['description']}"
        blocks.append(head + "\n" + info["body"])
    if not blocks:
        return "", [], missing
    prompt = (
        f"【当前好友专属内置技能】\n"
        f"以下技能指令专门绑定给好友【{sender}】，仅用于你内部推理与话术设计："
        f"若与通用人设冲突，以专属技能为准；但最终仍只输出一段可直接发送的自然微信口语，"
        f"禁止输出分析过程、标题、分点或 Markdown。\n\n"
        + "\n\n".join(blocks)
    )
    return prompt, loaded, missing


def build_skills_prompt(cfg, sender):
    """返回 (注入文本, 已加载技能, 缺失技能)"""
    names, _ = resolve_friend_skills(cfg, sender)
    if not names:
        return "", [], []
    return build_skills_prompt_for_names(cfg, sender, names)
