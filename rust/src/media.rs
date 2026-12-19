//! Image compression / perceptual hashing and OpenAI multimodal payload helpers.

use base64::Engine;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, RgbImage, RgbaImage};
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::io::Cursor;
use std::path::Path;

fn flatten_to_rgb(img: &DynamicImage) -> RgbImage {
    match img {
        DynamicImage::ImageRgba8(rgba) => flatten_rgba(rgba),
        DynamicImage::ImageLumaA8(la) => {
            let rgba = DynamicImage::ImageLumaA8(la.clone()).to_rgba8();
            flatten_rgba(&rgba)
        }
        _ => img.to_rgb8(),
    }
}

fn flatten_rgba(rgba: &RgbaImage) -> RgbImage {
    let (w, h) = rgba.dimensions();
    let mut out = RgbImage::new(w, h);
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = px[3] as f32 / 255.0;
        let blend = |c: u8| -> u8 { (c as f32 * a + 255.0 * (1.0 - a)).round().clamp(0.0, 255.0) as u8 };
        out.put_pixel(x, y, image::Rgb([blend(px[0]), blend(px[1]), blend(px[2])]));
    }
    out
}

pub fn compute_image_perceptual_hash(img: &DynamicImage) -> String {
    let small = img.grayscale().resize_exact(16, 16, FilterType::Triangle);
    let gray = small.to_luma8();
    let quant: Vec<u8> = gray.pixels().map(|p| p.0[0] / 16).collect();
    let digest = Md5::digest(&quant);
    hex::encode(digest)[..12].to_string()
}

pub fn encode_dynamic_image_to_data_url(
    img: &DynamicImage,
    max_side: u32,
    quality: u8,
) -> Result<(String, String), String> {
    let rgb = flatten_to_rgb(img);
    let (w, h) = rgb.dimensions();
    let mut processed = DynamicImage::ImageRgb8(rgb);
    if w.max(h) > max_side {
        let ratio = max_side as f64 / w.max(h) as f64;
        let nw = ((w as f64 * ratio) as u32).max(1);
        let nh = ((h as f64 * ratio) as u32).max(1);
        processed = processed.resize_exact(nw, nh, FilterType::Lanczos3);
    }
    let hash = compute_image_perceptual_hash(&processed);
    let rgb_final = processed.to_rgb8();
    let mut buf = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    encoder
        .encode_image(&DynamicImage::ImageRgb8(rgb_final))
        .map_err(|e| format!("图片压缩失败: {}", e))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&buf);
    Ok((format!("data:image/jpeg;base64,{}", b64), hash))
}

pub fn encode_image_bytes_to_data_url(
    bytes: &[u8],
    max_side: u32,
    quality: u8,
) -> Result<(String, String), String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("图片解码失败: {}", e))?;
    encode_dynamic_image_to_data_url(&img, max_side, quality)
}

pub fn encode_image_file_to_data_url(file_path: &Path) -> Result<(String, String), String> {
    if !file_path.exists() {
        return Err(format!("找不到图片文件: {}", file_path.display()));
    }
    let img = image::open(file_path).map_err(|e| format!("图片读取失败: {}", e))?;
    encode_dynamic_image_to_data_url(&img, 768, 85)
}

pub fn build_multimodal_user_content(text_msg: &str, images: &[(String, String)]) -> Value {
    let clean_text = text_msg.trim();
    let valid: Vec<&(String, String)> = images.iter().filter(|(data_url, _)| !data_url.is_empty()).collect();
    if valid.is_empty() {
        return json!(clean_text);
    }
    let prompt_text = if !clean_text.is_empty() {
        format!(
            "{}\n（以上是好友同时发来的文字，下方附带好友发来的 {} 张图片/表情包，请结合画面内容用自然日常口语一并回复）",
            clean_text,
            valid.len()
        )
    } else {
        format!(
            "（好友刚给你发来了 {} 张图片/表情包，未附带文字。请仔细看图，结合画面里的场景、人物、文字或表情包情绪，以主人本人的日常口语自然回复一句）",
            valid.len()
        )
    };
    let mut parts = vec![json!({"type": "text", "text": prompt_text})];
    for (data_url, _) in valid {
        parts.push(json!({"type": "image_url", "image_url": {"url": data_url}}));
    }
    Value::Array(parts)
}

#[allow(dead_code)]
fn _unused(_: &mut Cursor<Vec<u8>>) {}
