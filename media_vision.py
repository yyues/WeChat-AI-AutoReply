# -*- coding: utf-8 -*-
"""图片压缩编码与多模态请求构造工具（供数据库消息引擎、GUI 沙盒共用）。"""
import base64
import hashlib
import io
import os

import numpy as np
from PIL import Image


def compute_image_perceptual_hash(pil_img):
    """16x16 灰度降采样块均值哈希，用于图片消息去重签名。"""
    if pil_img is None:
        return ""
    small = pil_img.convert("L").resize((16, 16), Image.Resampling.BILINEAR)
    arr = np.array(small, dtype=np.float32)
    quant = (arr // 16).astype(np.uint8).tobytes()
    return hashlib.md5(quant).hexdigest()[:12]


def encode_pil_to_data_url(pil_img, max_side=768, quality=85):
    """将 PIL 图像等比缩放并压缩为 data:image/jpeg;base64,... 字符串。"""
    if pil_img is None:
        return "", ""
    if pil_img.mode in ("RGBA", "LA") or (pil_img.mode == "P" and "transparency" in pil_img.info):
        rgba = pil_img.convert("RGBA")
        bg = Image.new("RGB", rgba.size, (255, 255, 255))
        bg.paste(rgba, mask=rgba.split()[3])
        img = bg
    else:
        img = pil_img.convert("RGB")
    w, h = img.size
    if max(w, h) > max_side:
        ratio = max_side / float(max(w, h))
        img = img.resize((max(1, int(w * ratio)), max(1, int(h * ratio))), Image.Resampling.LANCZOS)
    buf = io.BytesIO()
    img.save(buf, format="JPEG", quality=quality, optimize=True)
    b64 = base64.b64encode(buf.getvalue()).decode("ascii")
    img_hash = compute_image_perceptual_hash(img)
    return f"data:image/jpeg;base64,{b64}", img_hash


def encode_image_file_to_data_url(file_path, max_side=768, quality=85):
    """读取本地图片文件转为 OpenAI Vision 可用的 data_url。"""
    if not os.path.exists(file_path):
        raise FileNotFoundError(f"找不到图片文件: {file_path}")
    with Image.open(file_path) as im:
        return encode_pil_to_data_url(im, max_side=max_side, quality=quality)


def build_multimodal_user_content(text_msg, images):
    """构造 OpenAI Chat Completions 多模态 user content。"""
    clean_text = (text_msg or "").strip()
    valid_imgs = [im for im in (images or []) if isinstance(im, dict) and im.get("data_url")]
    if not valid_imgs:
        return clean_text

    if clean_text:
        prompt_text = (
            f"{clean_text}\n"
            f"（以上是好友同时发来的文字，下方附带好友发来的 {len(valid_imgs)} 张图片/表情包，请结合画面内容用自然日常口语一并回复）"
        )
    else:
        prompt_text = (
            f"（好友刚给你发来了 {len(valid_imgs)} 张图片/表情包，未附带文字。"
            f"请仔细看图，结合画面里的场景、人物、文字或表情包情绪，以主人本人的日常口语自然回复一句）"
        )

    parts = [{"type": "text", "text": prompt_text}]
    for im in valid_imgs:
        parts.append({"type": "image_url", "image_url": {"url": im["data_url"]}})
    return parts
