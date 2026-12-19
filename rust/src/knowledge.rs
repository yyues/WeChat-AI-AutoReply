//! Lightweight personal knowledge base: multi-format parsing, chunking, BM25 /
//! direct-mode retrieval, managed profile documents, and custom reply rules.
//! Storage format is compatible with the Python `knowledge_base/kb_index.json`.

use crate::paths;
use crate::prompts;
use crate::util::{now_unix, round_to, write_json_atomic};
use chrono::Local;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

pub const SUPPORTED_EXTS: [&str; 5] = [".txt", ".md", ".csv", ".docx", ".pdf"];
pub const MANAGED_SELF_PROFILE: &str = "self_profile";
pub const MANAGED_CONTACT_PROFILE: &str = "contact_profile";
pub const MANAGED_CUSTOM_REPLY: &str = "custom_reply";
pub const MANAGED_INTERNAL_KINDS: [&str; 3] = [MANAGED_SELF_PROFILE, MANAGED_CONTACT_PROFILE, MANAGED_CUSTOM_REPLY];

const DEFAULT_CHUNK_SIZE: usize = 360;
const DEFAULT_CHUNK_OVERLAP: usize = 60;
const DEFAULT_MAX_CHARS: usize = 1800;
const DEFAULT_DIRECT_THRESHOLD: usize = 3000;
const DEFAULT_TOP_K: usize = 3;
const DEFAULT_MIN_SCORE: f64 = 0.35;

static STOPWORDS: Lazy<HashSet<&'static str>> = Lazy::new(|| {
    let mut set = HashSet::new();
    for w in "可以 什么 怎么 如何 为什么 请问 一下 帮我 想问 知道 有没有 能不能 the a an and or is are was were be to of in for on at with by from as".split_whitespace() {
        set.insert(w);
    }
    for ch in "的了呢啊吧吗哦嗯嘛呀哈在是我你他她它这那和与及就都也还很有个一不人会要么能".chars() {
        let s = match ch {
            '的' => "的", '了' => "了", '呢' => "呢", '啊' => "啊", '吧' => "吧", '吗' => "吗",
            '哦' => "哦", '嗯' => "嗯", '嘛' => "嘛", '呀' => "呀", '哈' => "哈", '在' => "在",
            '是' => "是", '我' => "我", '你' => "你", '他' => "他", '她' => "她", '它' => "它",
            '这' => "这", '那' => "那", '和' => "和", '与' => "与", '及' => "及", '就' => "就",
            '都' => "都", '也' => "也", '还' => "还", '很' => "很", '有' => "有", '个' => "个",
            '一' => "一", '不' => "不", '人' => "人", '会' => "会", '要' => "要", '么' => "么",
            '能' => "能",
            _ => "",
        };
        if !s.is_empty() {
            set.insert(s);
        }
    }
    set
});

fn local_now_str() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

fn unique_id() -> String {
    let hex = uuid::Uuid::new_v4().simple().to_string();
    format!("kb_{}_{}", now_unix() as i64, &hex[..6])
}

fn friend_matches(doc_friend: &str, sender: &str) -> bool {
    let a = doc_friend.trim();
    let b = sender.trim();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a == b || a.to_lowercase() == b.to_lowercase()
}

fn key_equal(a: Option<&Value>, b: &str) -> bool {
    let sa = a.and_then(|v| v.as_str()).unwrap_or("").trim();
    let sb = b.trim();
    !sa.is_empty() && !sb.is_empty() && (sa == sb || sa.to_lowercase() == sb.to_lowercase())
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

fn decode_bytes_smart(raw: &[u8]) -> String {
    if raw.is_empty() {
        return String::new();
    }
    if raw.starts_with(&[0xFF, 0xFE]) {
        let (text, _, _) = encoding_rs::UTF_16LE.decode(&raw[2..]);
        return text.to_string();
    }
    if raw.starts_with(&[0xFE, 0xFF]) {
        let (text, _, _) = encoding_rs::UTF_16BE.decode(&raw[2..]);
        return text.to_string();
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.strip_prefix('\u{feff}').unwrap_or(s).to_string();
    }
    for enc in [encoding_rs::GB18030, encoding_rs::GBK, encoding_rs::UTF_16LE] {
        let (text, _, had_errors) = enc.decode(raw);
        if !had_errors {
            return text.to_string();
        }
    }
    String::from_utf8_lossy(raw).to_string()
}

fn parse_csv_text(text: &str) -> String {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cell.push(c);
            }
            continue;
        }
        match c {
            '"' if cell.is_empty() => in_quotes = true,
            ',' => {
                row.push(cell.trim().to_string());
                cell.clear();
            }
            '\n' => {
                row.push(cell.trim().to_string());
                cell.clear();
                if row.iter().any(|c| !c.is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            '\r' => {}
            _ => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell.trim().to_string());
        if row.iter().any(|c| !c.is_empty()) {
            rows.push(row);
        }
    }
    if rows.is_empty() {
        return String::new();
    }
    let header = rows[0].clone();
    let use_header = rows.len() >= 2 && header.len() >= 2 && header.iter().all(|h| h.chars().count() <= 30);
    let mut out = Vec::new();
    if use_header {
        for r in rows.iter().skip(1) {
            let mut pairs = Vec::new();
            for (idx, val) in r.iter().enumerate() {
                if val.is_empty() {
                    continue;
                }
                let col = header
                    .get(idx)
                    .filter(|h| !h.is_empty())
                    .cloned()
                    .unwrap_or_else(|| format!("列{}", idx + 1));
                pairs.push(format!("{}: {}", col, val));
            }
            if !pairs.is_empty() {
                out.push(pairs.join(" | "));
            }
        }
    } else {
        for r in &rows {
            let line = r.iter().filter(|c| !c.is_empty()).cloned().collect::<Vec<_>>().join(" | ");
            if !line.is_empty() {
                out.push(line);
            }
        }
    }
    out.join("\n")
}

fn local_name(name: &[u8]) -> String {
    let s = String::from_utf8_lossy(name);
    match s.rsplit(':').next() {
        Some(x) => x.to_string(),
        None => s.to_string(),
    }
}

fn parse_docx(path: &Path) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|e| format!("打开 docx 失败: {}", e))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|_| "该 .docx 文件已损坏、受密码保护或并非标准 Word 2007+ (.docx) 格式".to_string())?;
    let mut xml = String::new();
    {
        let mut entry = zip
            .by_name("word/document.xml")
            .map_err(|_| "docx 结构缺少 word/document.xml，无法提取文本".to_string())?;
        entry
            .read_to_string(&mut xml)
            .map_err(|e| format!("读取 word/document.xml 失败: {}", e))?;
    }
    let mut reader = Reader::from_str(&xml);
    reader.config_mut().trim_text(false);
    let mut lines: Vec<String> = Vec::new();
    let mut p_buf = String::new();
    let mut cell_buf = String::new();
    let mut row_cells: Vec<String> = Vec::new();
    let mut in_text = false;
    let mut table_depth = 0usize;
    let mut in_para_inside_table = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = local_name(e.name().as_ref());
                match name.as_str() {
                    "tbl" => table_depth += 1,
                    "p" => {
                        p_buf.clear();
                        in_para_inside_table = table_depth > 0;
                    }
                    "t" => in_text = true,
                    "tab" => p_buf.push('\t'),
                    "br" | "cr" => p_buf.push('\n'),
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let name = local_name(e.name().as_ref());
                if name == "tab" {
                    p_buf.push('\t');
                } else if name == "br" || name == "cr" {
                    p_buf.push('\n');
                }
            }
            Ok(Event::Text(e)) => {
                if in_text {
                    if let Ok(t) = e.unescape() {
                        p_buf.push_str(&t);
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = local_name(e.name().as_ref());
                match name.as_str() {
                    "t" => in_text = false,
                    "p" => {
                        let t = p_buf.trim().to_string();
                        p_buf.clear();
                        if in_para_inside_table {
                            if !t.is_empty() {
                                if !cell_buf.is_empty() {
                                    cell_buf.push(' ');
                                }
                                cell_buf.push_str(&t);
                            }
                        } else if !t.is_empty() {
                            lines.push(t);
                        }
                    }
                    "tc" => {
                        let t = cell_buf.trim().to_string();
                        cell_buf.clear();
                        if !t.is_empty() {
                            row_cells.push(t);
                        }
                    }
                    "tr" => {
                        if !row_cells.is_empty() {
                            lines.push(row_cells.join(" | "));
                            row_cells.clear();
                        }
                    }
                    "tbl" => {
                        table_depth = table_depth.saturating_sub(1);
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("docx 解析失败: {}", e)),
            _ => {}
        }
    }
    Ok(lines.join("\n"))
}

pub fn is_pdf_supported() -> bool {
    true
}

fn parse_pdf(path: &Path) -> Result<String, String> {
    let text = pdf_extract::extract_text(path).map_err(|e| format!("PDF 解析失败: {}", e))?;
    let full = text.trim().to_string();
    let alnum: String = full.chars().filter(|c| c.is_alphanumeric()).collect();
    if alnum.chars().count() < 10 {
        return Err("未从该 PDF 提取到有效文字（可能是纯图片扫描件），请先转为可复制文字的版本或 TXT/Word 后再导入。".into());
    }
    Ok(full)
}

pub fn normalize_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let re_spaces = Regex::new(r"[ \t]+\n").unwrap();
    let text = re_spaces.replace_all(&text, "\n");
    let re_newlines = Regex::new(r"\n{3,}").unwrap();
    re_newlines.replace_all(&text, "\n\n").trim().to_string()
}

pub fn extract_text_from_file(path: &Path) -> Result<String, String> {
    if !path.exists() {
        return Err(format!("找不到文件: {}", path.display()));
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!(".{}", s.to_lowercase()))
        .unwrap_or_default();
    if !SUPPORTED_EXTS.contains(&ext.as_str()) {
        return Err(format!("暂不支持的文件格式: {}（目前支持: {}, {}）", ext, SUPPORTED_EXTS.join(", "), ""));
    }
    let raw = match ext.as_str() {
        ".txt" | ".md" => {
            let bytes = fs::read(path).map_err(|e| format!("读取文件失败: {}", e))?;
            decode_bytes_smart(&bytes)
        }
        ".csv" => {
            let bytes = fs::read(path).map_err(|e| format!("读取文件失败: {}", e))?;
            parse_csv_text(&decode_bytes_smart(&bytes))
        }
        ".docx" => parse_docx(path)?,
        ".pdf" => parse_pdf(path)?,
        _ => String::new(),
    };
    Ok(normalize_text(&raw))
}

// ---------------------------------------------------------------------------
// Chunking
// ---------------------------------------------------------------------------

fn char_slice(s: &str, start: usize, end: usize) -> String {
    s.chars().skip(start).take(end.saturating_sub(start)).collect()
}

fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        cur.push(ch);
        if matches!(ch, '。' | '！' | '？' | '；' | '.' | '!' | '?' | ';') {
            let t = cur.trim();
            if !t.is_empty() {
                out.push(t.to_string());
            }
            cur.clear();
        }
    }
    let t = cur.trim();
    if !t.is_empty() {
        out.push(t.to_string());
    }
    out
}

pub fn split_text_to_chunks(text: &str, chunk_size: usize, overlap: usize) -> Vec<Value> {
    let text = normalize_text(text);
    if text.is_empty() {
        return Vec::new();
    }
    let chunk_size = chunk_size.max(120);
    let overlap = overlap.min(chunk_size / 3);
    if text.chars().count() <= chunk_size {
        return vec![json!({"idx": 0, "text": text, "char_count": text.chars().count()})];
    }
    let para_re = Regex::new(r"\n{2,}").unwrap();
    let raw_paras: Vec<String> = para_re
        .split(&text)
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    let mut units: Vec<String> = Vec::new();
    for p in raw_paras {
        if p.chars().count() <= chunk_size {
            units.push(p);
        } else {
            for ln in p.split('\n').map(|x| x.trim()).filter(|x| !x.is_empty()) {
                if ln.chars().count() <= chunk_size {
                    units.push(ln.to_string());
                } else {
                    let mut cur = String::new();
                    for s in split_sentences(ln) {
                        if s.is_empty() {
                            continue;
                        }
                        let cur_len = cur.chars().count();
                        let s_len = s.chars().count();
                        if cur_len + s_len <= chunk_size {
                            cur.push_str(&s);
                        } else {
                            if !cur.is_empty() {
                                units.push(cur.trim().to_string());
                                cur.clear();
                            }
                            let mut rest = s;
                            while rest.chars().count() > chunk_size {
                                units.push(char_slice(&rest, 0, chunk_size).trim().to_string());
                                let drop = chunk_size - overlap;
                                rest = rest.chars().skip(drop).collect::<String>();
                            }
                            cur = rest;
                        }
                    }
                    if !cur.trim().is_empty() {
                        units.push(cur.trim().to_string());
                    }
                }
            }
        }
    }
    let mut chunks: Vec<String> = Vec::new();
    let mut buf = String::new();
    for u in units {
        let sep_len = if buf.is_empty() { 0 } else { 1 };
        if buf.chars().count() + sep_len + u.chars().count() <= chunk_size {
            if !buf.is_empty() {
                buf.push('\n');
            }
            buf.push_str(&u);
        } else if !buf.is_empty() {
            chunks.push(buf.trim().to_string());
            let tail: String = if overlap > 0 {
                buf.chars()
                    .rev()
                    .take(overlap)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<String>()
                    .trim()
                    .to_string()
            } else {
                String::new()
            };
            if !tail.is_empty() && tail.chars().count() + 1 + u.chars().count() <= chunk_size {
                buf = format!("{}\n{}", tail, u);
            } else {
                buf = u;
            }
        } else {
            buf = u;
        }
    }
    if !buf.trim().is_empty() {
        chunks.push(buf.trim().to_string());
    }
    chunks
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            let n = c.chars().count();
            json!({"idx": i, "text": c, "char_count": n})
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Tokenizer & BM25
// ---------------------------------------------------------------------------

pub fn tokenize_mixed(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let lower = text.to_lowercase();
    let re = Regex::new(r"[a-z0-9_.\-]+|[\u{4e00}-\u{9fff}]+").unwrap();
    let mut tokens = Vec::new();
    for span in re.find_iter(&lower).map(|m| m.as_str()) {
        if span.is_ascii() {
            if span.chars().count() >= 2 || span.chars().all(|c| c.is_ascii_digit()) {
                if !STOPWORDS.contains(span) {
                    tokens.push(span.to_string());
                }
            }
        } else {
            let chars: Vec<char> = span.chars().collect();
            let n = chars.len();
            for i in 0..n.saturating_sub(1) {
                let bg: String = chars[i..i + 2].iter().collect();
                tokens.push(bg);
            }
            for ch in &chars {
                let s = ch.to_string();
                if !STOPWORDS.contains(s.as_str()) {
                    tokens.push(s);
                }
            }
        }
    }
    tokens
}

struct Bm25Chunk {
    doc_id: String,
    doc_name: String,
    idx: i64,
    text: String,
    tf: HashMap<String, usize>,
    len: usize,
}

struct Bm25Index {
    revision: u64,
    chunks: Vec<Bm25Chunk>,
    df: HashMap<String, usize>,
}

struct DocTextCache {
    mtime: u128,
    text: String,
}

struct ManagerState {
    data: Value,
    signature: (u128, u64),
    revision: u64,
    bm25: Option<Bm25Index>,
    doc_texts: HashMap<String, DocTextCache>,
}

pub struct KnowledgeBaseManager {
    state: Mutex<ManagerState>,
}

fn index_signature(path: &Path) -> (u128, u64) {
    match fs::metadata(path) {
        Ok(meta) => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            (mtime, meta.len())
        }
        Err(_) => (0, 0),
    }
}

fn empty_index() -> Value {
    json!({"version": 1, "updated_at": now_unix(), "documents": []})
}

impl KnowledgeBaseManager {
    fn new() -> Self {
        let path = paths::knowledge_base_index_file();
        let sig = index_signature(&path);
        let data = if path.exists() {
            fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .filter(|v| v.is_object())
                .unwrap_or_else(empty_index)
        } else {
            empty_index()
        };
        KnowledgeBaseManager {
            state: Mutex::new(ManagerState {
                data,
                signature: sig,
                revision: 1,
                bm25: None,
                doc_texts: HashMap::new(),
            }),
        }
    }

    fn ensure_dirs(&self) {
        let _ = fs::create_dir_all(paths::knowledge_base_files_dir());
    }

    fn load_if_needed(&self, st: &mut ManagerState) {
        let path = paths::knowledge_base_index_file();
        let sig = index_signature(&path);
        if sig != st.signature {
            if let Some(data) = fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .filter(|v| v.is_object())
            {
                st.data = data;
                st.signature = sig;
                st.revision += 1;
                st.bm25 = None;
                st.doc_texts.clear();
            }
        }
    }

    fn save_atomic(&self, st: &mut ManagerState) -> Result<(), String> {
        let path = paths::knowledge_base_index_file();
        self.ensure_dirs();
        st.data["version"] = json!(1);
        st.data["updated_at"] = json!(now_unix());
        let docs = st.data.get("documents").cloned().unwrap_or_else(|| json!([]));
        st.data["documents"] = docs;
        write_json_atomic(&path, &st.data)?;
        st.signature = index_signature(&path);
        st.revision += 1;
        st.bm25 = None;
        st.doc_texts.clear();
        Ok(())
    }

    fn resolve_safe_stored_path(&self, stored_path: &str) -> Option<PathBuf> {
        if stored_path.trim().is_empty() {
            return None;
        }
        let kb_dir = paths::knowledge_base_dir();
        let files_dir = paths::knowledge_base_files_dir();
        let files_real = fs::canonicalize(&files_dir).unwrap_or(files_dir.clone());
        let rel = Path::new(stored_path);
        if rel.is_absolute() || rel.components().any(|c| matches!(c, Component::ParentDir)) {
            return None;
        }
        let joined = kb_dir.join(rel);
        if joined.exists() {
            let real = fs::canonicalize(&joined).ok()?;
            if real == files_real || !real.starts_with(&files_real) {
                return None;
            }
            Some(real)
        } else {
            Some(joined)
        }
    }

    fn sanitize_title(prefix: &str, name: &str, ext: &str) -> String {
        let re = Regex::new(r#"[\\/:*?"<>|]+"#).unwrap();
        let raw = name.trim();
        let safe = if raw.is_empty() { "未命名".to_string() } else { re.replace_all(raw, "_").to_string() };
        format!("{}-{}{}", prefix, safe, ext)
    }

    fn docs(&self, st: &ManagerState) -> Vec<Value> {
        st.data
            .get("documents")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
    }

    pub fn list_documents(&self) -> Vec<Value> {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        let mut out = Vec::new();
        for d in self.docs(&st) {
            out.push(json!({
                "id": d.get("id").cloned().unwrap_or(json!("")),
                "name": d.get("name").cloned().unwrap_or(json!("")),
                "ext": d.get("ext").cloned().unwrap_or(json!("")),
                "enabled": d.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
                "char_count": d.get("char_count").cloned().unwrap_or(json!(0)),
                "chunk_count": d.get("chunk_count").cloned().unwrap_or(json!(0)),
                "added_at": d.get("added_at").cloned().unwrap_or(json!("")),
                "friend": d.get("friend").cloned().unwrap_or(json!("")),
                "managed_kind": d.get("managed_kind").cloned().unwrap_or(json!("")),
            }));
        }
        out
    }

    pub fn get_document(&self, doc_id: &str) -> Option<Value> {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        self.docs(&st)
            .into_iter()
            .find(|d| d.get("id").and_then(|v| v.as_str()) == Some(doc_id))
    }

    pub fn get_stats(&self, direct_threshold: Option<usize>) -> Value {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        let threshold = direct_threshold.unwrap_or(DEFAULT_DIRECT_THRESHOLD);
        let mut total_docs = 0usize;
        let mut enabled_docs = 0usize;
        let mut enabled_chars = 0usize;
        let mut enabled_chunks = 0usize;
        let mut managed_docs = 0usize;
        for d in self.docs(&st) {
            let kind = d.get("managed_kind").and_then(|v| v.as_str()).unwrap_or("");
            if MANAGED_INTERNAL_KINDS.contains(&kind) {
                managed_docs += 1;
                continue;
            }
            total_docs += 1;
            if d.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true) {
                enabled_docs += 1;
                enabled_chars += d.get("char_count").and_then(|v| v.as_i64()).unwrap_or(0) as usize;
                enabled_chunks += d.get("chunk_count").and_then(|v| v.as_i64()).unwrap_or(0) as usize;
            }
        }
        let mode = if enabled_docs == 0 {
            "empty"
        } else if enabled_chars <= threshold {
            "direct"
        } else {
            "bm25"
        };
        json!({
            "total_docs": total_docs,
            "enabled_docs": enabled_docs,
            "enabled_chars": enabled_chars,
            "enabled_chunks": enabled_chunks,
            "mode": mode,
            "direct_threshold": threshold,
            "managed_docs": managed_docs,
        })
    }

    pub fn add_file(
        &self,
        src_path: &Path,
        chunk_size: Option<usize>,
        chunk_overlap: Option<usize>,
        friend: &str,
    ) -> Result<Value, String> {
        let text = extract_text_from_file(src_path)?;
        if text.is_empty() {
            return Err("文件内容为空，未提取到任何有效文字。".into());
        }
        let orig_name = src_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_string();
        let ext = src_path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| format!(".{}", s.to_lowercase()))
            .unwrap_or_default();
        let doc_id = unique_id();
        let cs = chunk_size.unwrap_or(DEFAULT_CHUNK_SIZE);
        let co = chunk_overlap.unwrap_or(DEFAULT_CHUNK_OVERLAP);
        let chunks = split_text_to_chunks(&text, cs, co);
        let stored_rel = Path::new("files").join(format!("{}{}", doc_id, ext));
        let stored_rel_str = stored_rel.to_string_lossy().replace('/', "\\");
        let stored_abs = paths::knowledge_base_files_dir().join(format!("{}{}", doc_id, ext));
        self.ensure_dirs();
        fs::copy(src_path, &stored_abs).map_err(|e| format!("保存文件失败: {}", e))?;
        let doc_obj = json!({
            "id": doc_id,
            "name": orig_name,
            "ext": ext,
            "stored_path": stored_rel_str,
            "enabled": true,
            "char_count": text.chars().count(),
            "chunk_count": chunks.len(),
            "added_at": local_now_str(),
            "friend": friend.trim(),
            "chunks": chunks,
        });
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        if !st.data.get("documents").map(|v| v.is_array()).unwrap_or(false) {
            st.data["documents"] = json!([]);
        }
        st.data["documents"].as_array_mut().unwrap().push(doc_obj.clone());
        if let Err(e) = self.save_atomic(&mut st) {
            if let Some(arr) = st.data["documents"].as_array_mut() {
                arr.retain(|d| d.get("id") != doc_obj.get("id"));
            }
            let _ = fs::remove_file(&stored_abs);
            return Err(e);
        }
        Ok(doc_obj)
    }

    pub fn add_text_note(
        &self,
        title: &str,
        content: &str,
        chunk_size: Option<usize>,
        chunk_overlap: Option<usize>,
        friend: &str,
    ) -> Result<Value, String> {
        let raw_title = title.trim();
        let title_val = if raw_title.is_empty() {
            format!("自定义笔记_{}", Local::now().format("%m%d_%H%M"))
        } else {
            raw_title.to_string()
        };
        let re = Regex::new(r#"[\\/:*?"<>|]+"#).unwrap();
        let mut safe_title = re.replace_all(&title_val, "_").to_string();
        if !safe_title.to_lowercase().ends_with(".txt") && !safe_title.to_lowercase().ends_with(".md") {
            safe_title.push_str(".txt");
        }
        let text = normalize_text(content);
        if text.is_empty() {
            return Err("笔记内容不能为空。".into());
        }
        let doc_id = unique_id();
        let cs = chunk_size.unwrap_or(DEFAULT_CHUNK_SIZE);
        let co = chunk_overlap.unwrap_or(DEFAULT_CHUNK_OVERLAP);
        let chunks = split_text_to_chunks(&text, cs, co);
        let stored_rel_str = format!("files\\{}.txt", doc_id);
        let stored_abs = paths::knowledge_base_files_dir().join(format!("{}.txt", doc_id));
        self.ensure_dirs();
        fs::write(&stored_abs, &text).map_err(|e| format!("保存笔记失败: {}", e))?;
        let doc_obj = json!({
            "id": doc_id,
            "name": safe_title,
            "ext": ".txt",
            "stored_path": stored_rel_str,
            "enabled": true,
            "char_count": text.chars().count(),
            "chunk_count": chunks.len(),
            "added_at": local_now_str(),
            "friend": friend.trim(),
            "chunks": chunks,
        });
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        if !st.data.get("documents").map(|v| v.is_array()).unwrap_or(false) {
            st.data["documents"] = json!([]);
        }
        st.data["documents"].as_array_mut().unwrap().push(doc_obj.clone());
        if let Err(e) = self.save_atomic(&mut st) {
            if let Some(arr) = st.data["documents"].as_array_mut() {
                arr.retain(|d| d.get("id") != doc_obj.get("id"));
            }
            let _ = fs::remove_file(&stored_abs);
            return Err(e);
        }
        Ok(doc_obj)
    }

    pub fn toggle_document(&self, doc_id: &str, enabled: Option<bool>) -> Result<Option<bool>, String> {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        let docs = st.data.get_mut("documents").and_then(|v| v.as_array_mut());
        if let Some(docs) = docs {
            for d in docs.iter_mut() {
                if d.get("id").and_then(|v| v.as_str()) == Some(doc_id) {
                    let old = d.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                    let new_state = enabled.unwrap_or(!old);
                    d["enabled"] = json!(new_state);
                    if let Err(e) = self.save_atomic(&mut st) {
                        // Roll back.
                        if let Some(docs) = st.data.get_mut("documents").and_then(|v| v.as_array_mut()) {
                            for dd in docs.iter_mut() {
                                if dd.get("id").and_then(|v| v.as_str()) == Some(doc_id) {
                                    dd["enabled"] = json!(old);
                                }
                            }
                        }
                        return Err(e);
                    }
                    return Ok(Some(new_state));
                }
            }
        }
        Ok(None)
    }

    pub fn delete_document(&self, doc_id: &str) -> Result<bool, String> {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        let docs = self.docs(&st);
        let Some(target) = docs.iter().find(|d| d.get("id").and_then(|v| v.as_str()) == Some(doc_id)).cloned() else {
            return Ok(false);
        };
        let remain: Vec<Value> = docs
            .into_iter()
            .filter(|d| d.get("id").and_then(|v| v.as_str()) != Some(doc_id))
            .collect();
        let old_docs = st.data.get("documents").cloned();
        st.data["documents"] = json!(remain);
        if let Err(e) = self.save_atomic(&mut st) {
            if let Some(old) = old_docs {
                st.data["documents"] = old;
            }
            return Err(e);
        }
        if let Some(abs) = self.resolve_safe_stored_path(target.get("stored_path").and_then(|v| v.as_str()).unwrap_or("")) {
            let _ = fs::remove_file(abs);
        }
        Ok(true)
    }

    fn upsert_managed(
        &self,
        kind: &str,
        title_prefix: &str,
        key_field: &str,
        key_value: &str,
        profile: Value,
        body: &str,
        friend: &str,
        ext: &str,
        enabled: Option<bool>,
    ) -> Result<Value, String> {
        let key_value = key_value.trim();
        if key_value.is_empty() {
            return Err("档案名称不能为空。".into());
        }
        let text = normalize_text(body);
        if text.is_empty() {
            return Err("档案正文不能为空。".into());
        }
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        self.ensure_dirs();
        let now_str = local_now_str();
        let chunks = split_text_to_chunks(&text, DEFAULT_CHUNK_SIZE, DEFAULT_CHUNK_OVERLAP);
        let mut docs = self.docs(&st);
        let target_idx = docs
            .iter()
            .position(|d| d.get("managed_kind").and_then(|v| v.as_str()) == Some(kind) && key_equal(d.get(key_field), key_value));
        if let Some(i) = target_idx {
            let old = docs[i].clone();
            let id = old.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let mut stored_rel = old.get("stored_path").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if self.resolve_safe_stored_path(&stored_rel).is_none() {
                stored_rel = format!("files\\{}.txt", if id.is_empty() { format!("kb_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]) } else { id });
            }
            let abs_p = self.resolve_safe_stored_path(&stored_rel);
            let old_file_text = abs_p.as_ref().and_then(|p| fs::read_to_string(p).ok());
            if let Some(p) = &abs_p {
                if let Some(parent) = p.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                fs::write(p, &text).map_err(|e| format!("写入档案文件失败: {}", e))?;
            }
            let new_enabled = enabled.unwrap_or_else(|| old.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true));
            docs[i] = json!({
                "id": old.get("id").cloned().unwrap_or(json!(unique_id())),
                "name": Self::sanitize_title(title_prefix, key_value, ext),
                "ext": ext,
                "stored_path": stored_rel,
                "enabled": new_enabled,
                "char_count": text.chars().count(),
                "chunk_count": chunks.len(),
                "added_at": old.get("added_at").cloned().unwrap_or(json!(now_str)),
                "updated_at": now_str,
                "friend": friend.trim(),
                "managed_kind": kind,
                key_field: key_value,
                "profile": profile,
                "chunks": chunks,
            });
            st.data["documents"] = json!(docs);
            if let Err(e) = self.save_atomic(&mut st) {
                st.data["documents"] = json!(
                    self.docs(&st)
                        .into_iter()
                        .map(|d| if d.get("id") == old.get("id") { old.clone() } else { d })
                        .collect::<Vec<_>>()
                );
                if let (Some(p), Some(txt)) = (&abs_p, &old_file_text) {
                    let _ = fs::write(p, txt);
                }
                return Err(e);
            }
            return Ok(docs[i].clone());
        }
        let doc_id = unique_id();
        let stored_rel = format!("files\\{}{}", doc_id, ext);
        let stored_abs = paths::knowledge_base_files_dir().join(format!("{}{}", doc_id, ext));
        fs::write(&stored_abs, &text).map_err(|e| format!("写入档案文件失败: {}", e))?;
        let doc_obj = json!({
            "id": doc_id,
            "name": Self::sanitize_title(title_prefix, key_value, ext),
            "ext": ext,
            "stored_path": stored_rel,
            "enabled": enabled.unwrap_or(true),
            "char_count": text.chars().count(),
            "chunk_count": chunks.len(),
            "added_at": now_str,
            "updated_at": now_str,
            "friend": friend.trim(),
            "managed_kind": kind,
            key_field: key_value,
            "profile": profile,
            "chunks": chunks,
        });
        docs.push(doc_obj.clone());
        st.data["documents"] = json!(docs);
        if let Err(e) = self.save_atomic(&mut st) {
            if let Some(arr) = st.data["documents"].as_array_mut() {
                arr.retain(|d| d.get("id") != doc_obj.get("id"));
            }
            let _ = fs::remove_file(&stored_abs);
            return Err(e);
        }
        Ok(doc_obj)
    }

    pub fn upsert_self_profile(&self, name: &str, profile: &Value) -> Result<Value, String> {
        let clean = prompts::sanitize_self_profile(Some(profile));
        if clean.get("prompt").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() {
            return Err("我的档案 Prompt 不能为空。".into());
        }
        let body = prompts::self_profile_to_markdown(name, &clean);
        self.upsert_managed(MANAGED_SELF_PROFILE, "我的档案", "profile_name", name, clean, &body, "", ".txt", None)
    }

    pub fn list_self_profiles(&self) -> Map<String, Value> {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        let mut out = Map::new();
        for d in self.docs(&st) {
            if d.get("managed_kind").and_then(|v| v.as_str()) != Some(MANAGED_SELF_PROFILE) {
                continue;
            }
            let name = d.get("profile_name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if name.is_empty() {
                continue;
            }
            out.insert(name, prompts::sanitize_self_profile(d.get("profile")));
        }
        out
    }

    pub fn delete_self_profile(&self, name: &str) -> Result<bool, String> {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        let target = self
            .docs(&st)
            .into_iter()
            .find(|d| {
                d.get("managed_kind").and_then(|v| v.as_str()) == Some(MANAGED_SELF_PROFILE)
                    && key_equal(d.get("profile_name"), name)
            })
            .and_then(|d| d.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()));
        drop(st);
        match target {
            Some(id) => self.delete_document(&id),
            None => Ok(false),
        }
    }

    pub fn upsert_contact_profile(&self, contact: &str, profile: &Value) -> Result<Value, String> {
        let clean = prompts::sanitize_contact_profile(Some(profile));
        let body = prompts::contact_profile_to_markdown(contact, &clean);
        self.upsert_managed(
            MANAGED_CONTACT_PROFILE,
            "联系人档案",
            "profile_contact",
            contact,
            clean,
            &body,
            contact,
            ".txt",
            None,
        )
    }

    pub fn list_contact_profiles(&self) -> Map<String, Value> {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        let mut out = Map::new();
        for d in self.docs(&st) {
            if d.get("managed_kind").and_then(|v| v.as_str()) != Some(MANAGED_CONTACT_PROFILE) {
                continue;
            }
            let contact = d.get("profile_contact").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if contact.is_empty() {
                continue;
            }
            out.insert(contact, prompts::sanitize_contact_profile(d.get("profile")));
        }
        out
    }

    pub fn delete_contact_profile(&self, contact: &str) -> Result<bool, String> {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        let target = self
            .docs(&st)
            .into_iter()
            .find(|d| {
                d.get("managed_kind").and_then(|v| v.as_str()) == Some(MANAGED_CONTACT_PROFILE)
                    && key_equal(d.get("profile_contact"), contact)
            })
            .and_then(|d| d.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()));
        drop(st);
        match target {
            Some(id) => self.delete_document(&id),
            None => Ok(false),
        }
    }

    pub fn upsert_custom_reply(&self, name: &str, rule: &Value, enabled: Option<bool>) -> Result<Value, String> {
        let clean = prompts::sanitize_custom_reply(rule);
        let content = clean.get("content").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if content.is_empty() {
            return Err("自定义回复规则内容不能为空。".into());
        }
        let enabled_val = enabled.or_else(|| rule.get("enabled").and_then(|v| v.as_bool()));
        self.upsert_managed(
            MANAGED_CUSTOM_REPLY,
            "自定义回复",
            "rule_name",
            name,
            clean,
            &content,
            "",
            ".md",
            enabled_val,
        )
    }

    pub fn list_custom_replies(&self) -> Map<String, Value> {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        let mut out = Map::new();
        for d in self.docs(&st) {
            if d.get("managed_kind").and_then(|v| v.as_str()) != Some(MANAGED_CUSTOM_REPLY) {
                continue;
            }
            let name = d.get("rule_name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if name.is_empty() {
                continue;
            }
            let content = d
                .get("profile")
                .and_then(|p| p.get("content"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let content = if content.is_empty() {
                self.reconstruct_doc_text_locked(&mut st, &d)
            } else {
                content
            };
            out.insert(
                name.clone(),
                json!({
                    "id": d.get("id").cloned().unwrap_or(json!("")),
                    "name": name,
                    "content": content,
                    "enabled": d.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
                    "updated_at": d.get("updated_at").cloned().unwrap_or_else(|| d.get("added_at").cloned().unwrap_or(json!(""))),
                    "added_at": d.get("added_at").cloned().unwrap_or(json!("")),
                }),
            );
        }
        out
    }

    pub fn delete_custom_reply(&self, name: &str) -> Result<bool, String> {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        let target = self
            .docs(&st)
            .into_iter()
            .find(|d| {
                d.get("managed_kind").and_then(|v| v.as_str()) == Some(MANAGED_CUSTOM_REPLY)
                    && key_equal(d.get("rule_name"), name)
            })
            .and_then(|d| d.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()));
        if target.is_none() {
            return Ok(false);
        }
        drop(st);
        self.delete_document(&target.unwrap())
    }

    pub fn set_custom_reply_enabled(&self, name: &str, enabled: bool) -> Result<Option<bool>, String> {
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);
        let target = self
            .docs(&st)
            .into_iter()
            .find(|d| {
                d.get("managed_kind").and_then(|v| v.as_str()) == Some(MANAGED_CUSTOM_REPLY)
                    && key_equal(d.get("rule_name"), name)
            })
            .and_then(|d| d.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()));
        drop(st);
        match target {
            Some(id) => self.toggle_document(&id, Some(enabled)),
            None => Ok(None),
        }
    }

    fn reconstruct_doc_text_locked(&self, st: &mut ManagerState, doc: &Value) -> String {
        let doc_id = doc.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let abs = self.resolve_safe_stored_path(doc.get("stored_path").and_then(|v| v.as_str()).unwrap_or(""));
        if let Some(p) = &abs {
            let mtime = fs::metadata(p)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            if let Some(cache) = st.doc_texts.get(&doc_id) {
                if cache.mtime == mtime && !cache.text.is_empty() {
                    return cache.text.clone();
                }
            }
            let text = extract_text_from_file(p).unwrap_or_default();
            if !text.is_empty() {
                st.doc_texts.insert(doc_id, DocTextCache { mtime, text: text.clone() });
                return text;
            }
        }
        let joined = doc
            .get("chunks")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|ch| ch.get("text").and_then(|v| v.as_str()).filter(|s| !s.is_empty()))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        joined
    }

    fn build_bm25(&self, st: &mut ManagerState) {
        let rev = st.revision;
        if let Some(idx) = &st.bm25 {
            if idx.revision == rev {
                return;
            }
        }
        let mut chunks = Vec::new();
        let mut df: HashMap<String, usize> = HashMap::new();
        for d in self.docs(st) {
            if !d.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true) {
                continue;
            }
            let kind = d.get("managed_kind").and_then(|v| v.as_str()).unwrap_or("");
            if MANAGED_INTERNAL_KINDS.contains(&kind) {
                continue;
            }
            let doc_id = d.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let doc_name = d.get("name").and_then(|v| v.as_str()).unwrap_or("知识库").to_string();
            let Some(chunk_arr) = d.get("chunks").and_then(|v| v.as_array()) else {
                continue;
            };
            for ch in chunk_arr {
                let text = ch.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let idx = ch.get("idx").and_then(|v| v.as_i64()).unwrap_or(0);
                let combined = format!("{}\n{}", doc_name, text);
                let tokens = tokenize_mixed(&combined);
                let len = tokens.len();
                let mut tf: HashMap<String, usize> = HashMap::new();
                for t in tokens {
                    *tf.entry(t).or_insert(0) += 1;
                }
                for term in tf.keys() {
                    *df.entry(term.clone()).or_insert(0) += 1;
                }
                chunks.push(Bm25Chunk { doc_id: doc_id.clone(), doc_name: doc_name.clone(), idx, text, tf, len });
            }
        }
        st.bm25 = Some(Bm25Index { revision: rev, chunks, df });
    }

    pub fn retrieve(&self, query: &str, cfg: &Value, sender: &str) -> Value {
        let t0 = Instant::now();
        let mut st = self.state.lock();
        self.load_if_needed(&mut st);

        let enabled_cfg = cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
        if !enabled_cfg {
            return json!({
                "mode": "disabled", "context": "", "hits": [],
                "total_enabled_docs": 0, "total_enabled_chars": 0, "elapsed_ms": 0.0
            });
        }
        let direct_threshold = cfg
            .get("direct_threshold")
            .and_then(|v| v.as_i64())
            .map(|v| v.max(200) as usize)
            .unwrap_or(DEFAULT_DIRECT_THRESHOLD);
        let top_k = cfg
            .get("top_k")
            .and_then(|v| v.as_i64())
            .map(|v| v.clamp(1, 10) as usize)
            .unwrap_or(DEFAULT_TOP_K);
        let max_chars = cfg
            .get("max_context_chars")
            .and_then(|v| v.as_i64())
            .map(|v| v.max(300) as usize)
            .unwrap_or(DEFAULT_MAX_CHARS);
        let min_score = cfg.get("min_score").and_then(|v| v.as_f64()).unwrap_or(DEFAULT_MIN_SCORE);

        let sender_norm = sender.trim();
        let enabled_docs: Vec<Value> = self
            .docs(&st)
            .into_iter()
            .filter(|d| {
                if !d.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true) {
                    return false;
                }
                let kind = d.get("managed_kind").and_then(|v| v.as_str()).unwrap_or("");
                if MANAGED_INTERNAL_KINDS.contains(&kind) {
                    return false;
                }
                let f = d.get("friend").and_then(|v| v.as_str()).unwrap_or("").trim();
                !(!sender_norm.is_empty() && !f.is_empty() && !friend_matches(f, sender_norm))
            })
            .collect();
        if enabled_docs.is_empty() {
            return json!({
                "mode": "empty", "context": "", "hits": [],
                "total_enabled_docs": 0, "total_enabled_chars": 0,
                "elapsed_ms": round_to(t0.elapsed().as_secs_f64() * 1000.0, 2)
            });
        }
        let total_chars: usize = enabled_docs
            .iter()
            .map(|d| d.get("char_count").and_then(|v| v.as_u64()).unwrap_or(0) as usize)
            .sum();

        if total_chars <= direct_threshold {
            let mut blocks = Vec::new();
            let mut hits = Vec::new();
            for d in &enabled_docs {
                let d_name = d.get("name").and_then(|v| v.as_str()).unwrap_or("知识库");
                let full_txt = self.reconstruct_doc_text_locked(&mut st, d);
                if !full_txt.is_empty() {
                    blocks.push(format!("【文档：{}】\n{}", d_name, full_txt));
                    let preview = if full_txt.chars().count() > 200 {
                        format!("{}...", full_txt.chars().take(200).collect::<String>())
                    } else {
                        full_txt.clone()
                    };
                    hits.push(json!({"doc_name": d_name, "chunk_idx": -1, "score": 100.0, "text": preview}));
                }
            }
            let mut ctx = blocks.join("\n\n");
            let hard_cap = (direct_threshold + 400).max(max_chars);
            if ctx.chars().count() > hard_cap {
                ctx = format!("{}...", ctx.chars().take(hard_cap).collect::<String>());
            }
            return json!({
                "mode": "direct", "context": ctx, "hits": hits,
                "total_enabled_docs": enabled_docs.len(),
                "total_enabled_chars": total_chars,
                "elapsed_ms": round_to(t0.elapsed().as_secs_f64() * 1000.0, 2)
            });
        }

        let q_tokens = tokenize_mixed(query.trim());
        if q_tokens.is_empty() {
            return json!({
                "mode": "no_match", "context": "", "hits": [],
                "total_enabled_docs": enabled_docs.len(),
                "total_enabled_chars": total_chars,
                "elapsed_ms": round_to(t0.elapsed().as_secs_f64() * 1000.0, 2)
            });
        }
        self.build_bm25(&mut st);
        let allowed_ids: HashSet<String> = enabled_docs
            .iter()
            .filter_map(|d| d.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .collect();
        let bm25 = st.bm25.as_ref().unwrap();
        let cand: Vec<&Bm25Chunk> = bm25
            .chunks
            .iter()
            .filter(|ch| sender_norm.is_empty() || allowed_ids.contains(&ch.doc_id))
            .collect();
        let n = cand.len();
        if n == 0 {
            return json!({
                "mode": "empty", "context": "", "hits": [],
                "total_enabled_docs": enabled_docs.len(),
                "total_enabled_chars": total_chars,
                "elapsed_ms": round_to(t0.elapsed().as_secs_f64() * 1000.0, 2)
            });
        }
        let avgdl = cand.iter().map(|c| c.len).sum::<usize>() as f64 / n as f64;
        let mut q_unique = Vec::new();
        let mut seen = HashSet::new();
        for t in &q_tokens {
            if seen.insert(t.clone()) {
                q_unique.push(t.clone());
            }
        }
        let exact_terms: Vec<String> = q_unique.iter().filter(|t| t.chars().count() >= 2).cloned().collect();
        let k1 = 1.5f64;
        let b = 0.75f64;
        let mut scored: Vec<(f64, &Bm25Chunk)> = Vec::new();
        for ch in &cand {
            let mut score = 0.0f64;
            let mut matched_terms = 0usize;
            for term in &q_unique {
                let f = *ch.tf.get(term).unwrap_or(&0) as f64;
                if f <= 0.0 {
                    continue;
                }
                matched_terms += 1;
                let df_t = *bm25.df.get(term).unwrap_or(&0) as f64;
                let idf = ((n as f64 - df_t + 0.5) / (df_t + 0.5) + 1.0).ln();
                let weight = if term.chars().count() >= 2 { 1.35 } else { 0.65 };
                let dl = ch.len as f64;
                let denom = f + k1 * (1.0 - b + b * (dl / avgdl));
                score += weight * idf * (f * (k1 + 1.0)) / denom;
            }
            if score <= 0.0 {
                continue;
            }
            let lower_txt = ch.text.to_lowercase();
            for et in &exact_terms {
                if lower_txt.contains(et) {
                    score += 0.35;
                }
            }
            if score >= min_score && matched_terms >= 1 {
                scored.push((score, *ch));
            }
        }
        if scored.is_empty() {
            return json!({
                "mode": "no_match", "context": "", "hits": [],
                "total_enabled_docs": enabled_docs.len(),
                "total_enabled_chars": total_chars,
                "elapsed_ms": round_to(t0.elapsed().as_secs_f64() * 1000.0, 2)
            });
        }
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let selected: Vec<&(f64, &Bm25Chunk)> = scored.iter().take(top_k).collect();
        let mut blocks = Vec::new();
        let mut hits = Vec::new();
        let mut used_chars = 0usize;
        for (sc, ch) in selected {
            let block = format!("【参考片段 - {}】\n{}", ch.doc_name, ch.text);
            let block_len = block.chars().count();
            if used_chars + block_len > max_chars {
                let remain = max_chars.saturating_sub(used_chars);
                if remain > 100 {
                    blocks.push(format!("{}...", block.chars().take(remain).collect::<String>()));
                    let preview = if ch.text.chars().count() > 200 {
                        format!("{}...", ch.text.chars().take(200).collect::<String>())
                    } else {
                        ch.text.clone()
                    };
                    hits.push(json!({
                        "doc_name": ch.doc_name,
                        "chunk_idx": ch.idx,
                        "score": round_to(*sc, 2),
                        "text": preview
                    }));
                }
                break;
            }
            blocks.push(block);
            used_chars += block_len + 2;
            hits.push(json!({
                "doc_name": ch.doc_name,
                "chunk_idx": ch.idx,
                "score": round_to(*sc, 2),
                "text": ch.text
            }));
        }
        json!({
            "mode": "bm25", "context": blocks.join("\n\n"), "hits": hits,
            "total_enabled_docs": enabled_docs.len(),
            "total_enabled_chars": total_chars,
            "elapsed_ms": round_to(t0.elapsed().as_secs_f64() * 1000.0, 2)
        })
    }
}

static DEFAULT_MANAGER: Lazy<KnowledgeBaseManager> = Lazy::new(KnowledgeBaseManager::new);

pub fn manager() -> &'static KnowledgeBaseManager {
    &DEFAULT_MANAGER
}

pub fn retrieve_for_query(query: &str, cfg: &Value, sender: &str) -> Value {
    manager().retrieve(query, cfg, sender)
}

pub fn build_kb_prompt_block(kb_result: &Value) -> String {
    let ctx = kb_result.get("context").and_then(|v| v.as_str()).unwrap_or("").trim();
    if ctx.is_empty() {
        return String::new();
    }
    format!(
        "\n【主人备忘与个人资料（仅供参考）】：\n{}\n【资料使用铁律】：以上内容是你（号主本人）自己记住的真实信息。如果好友当前的问题与上述信息有关，请自然融入你的人设与日常口语直接回答，价格/时间/规则等关键事实必须以资料为准；如果与当前聊天无关（如普通寒暄、闲聊），请完全忽略上述资料正常聊天。严禁说出“根据资料/根据知识库/文档显示”等暴露机器人或客服身份的字眼。",
        ctx
    )
}

/// Human-readable summary for `POST /api/kb/search`.
pub fn format_kb_search_result(query: &str, result: &Value) -> String {
    let mode = result.get("mode").and_then(|v| v.as_str()).unwrap_or("no_match");
    match mode {
        "disabled" => "知识库功能未启用。".to_string(),
        "empty" => "知识库暂无已启用的文档。".to_string(),
        "no_match" => format!("未在知识库中检索到与「{}」相关的内容。", query),
        "direct" => {
            let hits = result.get("hits").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let names: Vec<String> = hits
                .iter()
                .filter_map(|h| h.get("doc_name").and_then(|v| v.as_str()).map(|s| s.to_string()))
                .collect();
            format!("小文档直通模式：已全量挂载 {} 份文档（{}）", names.len(), names.join("、"))
        }
        "bm25" => {
            let hits = result.get("hits").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let mut lines = vec![format!("BM25 检索到 {} 条相关片段：", hits.len())];
            for (i, h) in hits.iter().enumerate() {
                let doc_name = h.get("doc_name").and_then(|v| v.as_str()).unwrap_or("");
                let score = h.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let text = h.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let snippet: String = text.chars().take(95).collect();
                let snippet = if text.chars().count() > 95 { format!("{}...", snippet) } else { snippet };
                lines.push(format!("{}. 【{}】（分值 {:.2}）\n{}", i + 1, doc_name, score, snippet));
            }
            lines.join("\n")
        }
        _ => format!("未在知识库中检索到与「{}」相关的内容。", query),
    }
}

pub fn _unused_write(_: &mut dyn Write) {}
