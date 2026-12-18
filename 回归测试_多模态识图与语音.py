# -*- coding: utf-8 -*-
"""多模态图片编码与请求构造回归测试（数据库直读链路保留的工具函数）。"""
import os
import sys
import tempfile

if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")

BASE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, BASE)

from PIL import Image
import media_vision as mv


def run_all_tests():
    # 1. PIL 图片编码 + 感知哈希
    img = Image.new("RGBA", (1200, 600), (30, 120, 220, 180))
    data_url, img_hash = mv.encode_pil_to_data_url(img, max_side=768, quality=85)
    assert data_url.startswith("data:image/jpeg;base64,"), "data_url 格式错误"
    assert len(img_hash) == 12, f"感知哈希长度异常: {img_hash}"
    data_url2, img_hash2 = mv.encode_pil_to_data_url(img)
    assert img_hash == img_hash2, "相同图片哈希应一致"
    print(f"[PASS] 1. PIL 图片转 data_url 与感知哈希校验通过 (hash={img_hash})")

    # 2. 本地图片文件转 data_url（供 GUI 沙盒/媒体下载后编码）
    with tempfile.TemporaryDirectory() as td:
        p = os.path.join(td, "demo.png")
        img.convert("RGB").resize((320, 200)).save(p)
        url_f, hash_f = mv.encode_image_file_to_data_url(p)
        assert url_f.startswith("data:image/jpeg;base64,") and len(hash_f) == 12
        try:
            mv.encode_image_file_to_data_url(os.path.join(td, "not_found.png"))
            raise AssertionError("不存在的文件应抛异常")
        except FileNotFoundError:
            pass
    print("[PASS] 2. 本地图片文件编码与缺失文件异常校验通过")

    # 3. 多模态 Vision content 构造
    imgs = [{"data_url": data_url, "img_hash": img_hash}]
    assert mv.build_multimodal_user_content("你好", []) == "你好"
    c_img_only = mv.build_multimodal_user_content("", imgs)
    assert isinstance(c_img_only, list) and len(c_img_only) == 2 and c_img_only[1]["type"] == "image_url"
    c_mixed = mv.build_multimodal_user_content("这个好吃吗", imgs)
    assert isinstance(c_mixed, list) and "这个好吃吗" in c_mixed[0]["text"]
    assert c_mixed[1]["image_url"]["url"] == data_url
    print("[PASS] 3. OpenAI Vision 多模态请求结构（纯文/纯图/图文）校验通过")

    print("\n✅ 全部多模态图片编码自动化测试 PASS，零缺陷！")


if __name__ == "__main__":
    run_all_tests()
