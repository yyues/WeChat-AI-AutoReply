//! WeChat 4.x local database reader: SQLCipher key cache/extraction, page
//! decryption, WAL merge, message queries, and encrypted image (`*.dat`) decryption.
//! Ported from `wechatauto-replica` (db.py / media.py).

use crate::util::{read_json_file, write_json_atomic};
use aes::cipher::{BlockDecrypt, KeyInit};
use aes::{Aes128, Aes256};
use base64::Engine;
use cbc::cipher::block_padding::NoPadding;
use cbc::cipher::{BlockDecryptMut, KeyIvInit};
use hmac::{Hmac, Mac};
use md5::{Digest, Md5};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use pbkdf2::pbkdf2_hmac_array;
use regex::bytes::Regex as BytesRegex;
use serde_json::{json, Map, Value};
use sha2::Sha512;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Security::Cryptography::{
    CryptUnprotectData, CRYPT_INTEGER_BLOB,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, Process32FirstW, Process32NextW,
    MODULEENTRY32W, PROCESSENTRY32W, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Memory::{VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
};

const PAGE_SZ: usize = 4096;
const RESERVE_SZ: usize = 80;
const STAMP_VERSION: i32 = 3;
const CONFIG_CIPHER_NAME: &[u8] = b"com.Tencent.WCDB.Config.Cipher";
const KDF_ITER: u32 = 256000;
const MGR_SINGLETON_RVA: u64 = 0xBB6B788;
const CFG_SINGLETON_RVA: u64 = 0xbcfbce8;
const CFG_SING_OFF: u64 = 0x068;
const WAL_HEADER_SZ: usize = 32;
const WAL_FRAME_SZ: usize = 4120;
const V2_MAGIC: &[u8; 6] = b"\x07\x08\x56\x32\x08\x07";
const V1_MAGIC: &[u8; 6] = b"\x07\x08\x05\x56\x02\x05";

const fn hex_val(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

fn decode_hex(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len() / 2);
    let mut i = 0;
    while i + 1 < b.len() {
        out.push((hex_val(b[i]) << 4) | hex_val(b[i + 1]));
        i += 2;
    }
    out
}

// `hex_literal` above cannot allocate in const context; keep static decoders instead.
static CONFIG_XOR_MASK_BYTES: Lazy<Vec<u8>> = Lazy::new(|| {
    decode_hex("d2c7442458020000004889442450488b450048844c2448488944254048584c24")
});
static MASTER_DLL_PATTERN_BYTES: Lazy<Vec<u8>> = Lazy::new(|| {
    decode_hex("83ec404889d64889cb0f57c00f1142100f11024c8bb1c80200004883b9d0020000107209488b9bb8020000eb074881c3b80200004d85f60f880a0200004983fe10736d4c89761048c746180f0000000f10030f110648b8")
});
static MASTER_XOR_CORE_BYTES: Lazy<Vec<u8>> = Lazy::new(|| decode_hex("0fb64c0c2030"));
static HEX_LITERAL_RE: Lazy<BytesRegex> = Lazy::new(|| BytesRegex::new(r"[xX]'([0-9a-fA-F]{64,192})'").unwrap());

pub const MSG_TYPE_NAMES: &[(i64, &str)] = &[
    (1, "文本"),
    (3, "图片"),
    (34, "语音"),
    (43, "视频"),
    (47, "动画表情"),
    (48, "位置"),
    (49, "文件/链接/卡片"),
    (50, "音视频通话"),
    (10000, "系统消息"),
    (11000, "动画表情"),
    (8594229559345, "红包"),
];

pub fn msg_type_name(t: i64) -> String {
    for (code, name) in MSG_TYPE_NAMES {
        if *code == t {
            return (*name).to_string();
        }
    }
    if t > 0xFFFF {
        let base = t & 0xFFFFFFFF;
        for (code, name) in MSG_TYPE_NAMES {
            if *code == base {
                return (*name).to_string();
            }
        }
        let low = base & 0xFF;
        for (code, name) in MSG_TYPE_NAMES {
            if *code == low {
                return (*name).to_string();
            }
        }
    }
    t.to_string()
}

fn md5_hex(data: &[u8]) -> String {
    hex::encode(Md5::digest(data))
}

fn pbkdf2_256k(passwd: &[u8], salt: &[u8]) -> [u8; 32] {
    pbkdf2_hmac_array::<Sha512, 32>(passwd, salt, KDF_ITER)
}

fn aes_cbc_decrypt(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    type Aes256CbcDec = cbc::Decryptor<Aes256>;
    let mut buf = data.to_vec();
    let dec = Aes256CbcDec::new_from_slices(key, iv).map_err(|e| format!("AES 初始化失败: {}", e))?;
    let out = dec
        .decrypt_padded_mut::<NoPadding>(&mut buf)
        .map_err(|e| format!("AES 解密失败: {}", e))?;
    Ok(out.to_vec())
}

fn aes_ecb_decrypt(key: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = Aes128::new_from_slice(key).map_err(|e| format!("AES 初始化失败: {}", e))?;
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks_exact(16) {
        let mut block = aes::Block::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        out.extend_from_slice(&block);
    }
    Ok(out)
}

fn verify_enc_key(enc_key: &[u8], page1: &[u8], salt: Option<&[u8]>) -> bool {
    if page1.len() < PAGE_SZ {
        return false;
    }
    let (key32, salt_bytes) = if enc_key.len() == 48 && salt.is_none() {
        (&enc_key[..32], &enc_key[32..48])
    } else if enc_key.len() == 32 {
        match salt {
            Some(s) if s.len() == 16 => (&enc_key[..32], s),
            Some(_) => return false,
            None => (&enc_key[..32], &page1[..16]),
        }
    } else {
        return false;
    };
    let mac_salt: Vec<u8> = salt_bytes.iter().map(|b| b ^ 0x3A).collect();
    let mac_key = pbkdf2_n(key32, &mac_salt, 2);
    let hmac_data = &page1[16..PAGE_SZ - RESERVE_SZ + 16];
    let stored = &page1[PAGE_SZ - 64..PAGE_SZ];
    let Ok(mut mac) = <Hmac<Sha512> as Mac>::new_from_slice(&mac_key) else {
        return false;
    };
    mac.update(hmac_data);
    mac.update(&1u32.to_le_bytes());
    mac.verify_slice(stored).is_ok()
}

fn pbkdf2_n(passwd: &[u8], salt: &[u8], iters: u32) -> [u8; 32] {
    pbkdf2_hmac_array::<Sha512, 32>(passwd, salt, iters)
}

fn decrypt_page(enc_key: &[u8], page: &[u8], pgno: usize) -> Result<Vec<u8>, String> {
    let mut page_buf = page.to_vec();
    if page_buf.len() < PAGE_SZ {
        page_buf.resize(PAGE_SZ, 0);
    }
    let iv = &page_buf[PAGE_SZ - RESERVE_SZ..PAGE_SZ - RESERVE_SZ + 16];
    if pgno == 1 {
        let enc = &page_buf[16..PAGE_SZ - RESERVE_SZ];
        let dec = if enc_key.len() == 48 {
            aes_cbc_decrypt(&enc_key[..32], iv, enc)?
        } else {
            aes_cbc_decrypt(enc_key, iv, enc)?
        };
        let mut out = Vec::with_capacity(PAGE_SZ);
        if enc_key.len() == 48 {
            out.extend_from_slice(&page_buf[..16]);
        } else {
            out.extend_from_slice(b"SQLite format 3\0");
        }
        out.extend_from_slice(&dec);
        out.extend(std::iter::repeat(0u8).take(RESERVE_SZ));
        Ok(out)
    } else {
        let enc = &page_buf[..PAGE_SZ - RESERVE_SZ];
        let key = if enc_key.len() == 48 { &enc_key[..32] } else { enc_key };
        let dec = aes_cbc_decrypt(key, iv, enc)?;
        let mut out = dec;
        out.extend(std::iter::repeat(0u8).take(RESERVE_SZ));
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// DPAPI key cache
// ---------------------------------------------------------------------------

const KEY_CACHE_PREFIX: &[u8] = b"dpapi1:";

fn unprotect_key_cache(raw: &[u8]) -> Vec<u8> {
    if !raw.starts_with(KEY_CACHE_PREFIX) {
        return raw.to_vec();
    }
    let Ok(blob) = base64::engine::general_purpose::STANDARD.decode(&raw[KEY_CACHE_PREFIX.len()..]) else {
        return Vec::new();
    };
    match dpapi_unprotect(&blob) {
        Some(out) => out,
        None => Vec::new(),
    }
}

fn dpapi_unprotect(blob: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: blob.len() as u32,
            pbData: blob.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        let ok = CryptUnprotectData(&input, None, None, None, None, 0, &mut output);
        if ok.is_err() || output.pbData.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = windows::Win32::Foundation::LocalFree(windows::Win32::Foundation::HLOCAL(output.pbData as *mut core::ffi::c_void));
        Some(out)
    }
}

fn load_key_cache(path: &Path) -> HashMap<String, Vec<u8>> {
    let mut out = HashMap::new();
    let Ok(raw) = fs::read(path) else {
        return out;
    };
    let plain = unprotect_key_cache(&raw);
    let Ok(text) = String::from_utf8(plain) else {
        return out;
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) else {
        return out;
    };
    for (rel, v) in map {
        if let Some(h) = v.as_str() {
            if let Ok(bytes) = hex::decode(h.trim()) {
                out.insert(rel, bytes);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Data directory detection
// ---------------------------------------------------------------------------

fn locate_account_root(root: &str) -> Option<PathBuf> {
    let trimmed = root.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut root_path = PathBuf::from(trimmed);
    if !root_path.is_dir() {
        return None;
    }
    // "d:" style drive-relative path -> "d:\" (but leave "E:\Document" untouched).
    let bytes = trimmed.as_bytes();
    if trimmed.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        root_path = PathBuf::from(format!("{}\\", trimmed));
    }
    let mut candidates = vec![root_path.clone()];
    for name in ["xwechat_files", "WeChat Files", "xwechat_files_data"] {
        candidates.push(root_path.join(name));
    }
    for cand in candidates {
        if !cand.is_dir() {
            continue;
        }
        if let Ok(entries) = fs::read_dir(&cand) {
            for e in entries.flatten() {
                if e.path().join("db_storage").is_dir() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

fn extract_path_from_config(content: &str) -> Option<String> {
    let content = content.trim().trim_start_matches('\u{feff}');
    if content.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(content) {
        match v {
            Value::Object(map) => {
                for key in ["dataDir", "data_dir", "fileSavePath", "savePath", "path", "defaultFileSavePath"] {
                    if let Some(s) = map.get(key).and_then(|x| x.as_str()) {
                        if !s.trim().is_empty() {
                            return Some(s.trim().to_string());
                        }
                    }
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        let b = s.as_bytes();
                        if s.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
                            return Some(s.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let bytes = content.as_bytes();
    if bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
        return Some(content.to_string());
    }
    let re = regex::Regex::new(r#"[A-Za-z]:[\\/][^\s\x00-\x1f"']+"#).unwrap();
    re.find(content).map(|m| m.as_str().to_string())
}

fn config_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for env in ["APPDATA", "LOCALAPPDATA"] {
        if let Ok(base) = std::env::var(env) {
            let b = PathBuf::from(base).join("Tencent");
            out.push(b.join("xwechat"));
            out.push(b.join("xwechat").join("config"));
            out.push(b.join("WeChat"));
        }
    }
    out
}

fn registry_data_dirs() -> Vec<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
    };
    let mut out = Vec::new();
    let subs = [
        r"Software\Tencent\xwechat",
        r"Software\Tencent\xwechat\config",
        r"Software\Tencent\WeChat",
    ];
    for sub in subs {
        let wide: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
        let mut key = HKEY::default();
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(wide.as_ptr()), 0, KEY_READ, &mut key) };
        if rc.is_err() {
            continue;
        }
        let mut index = 0u32;
        loop {
            let mut name_buf = [0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let mut value_type = 0u32;
            let mut data_buf = [0u16; 1024];
            let mut data_len = (data_buf.len() * 2) as u32;
            let rc = unsafe {
                RegEnumValueW(
                    key,
                    index,
                    windows::core::PWSTR(name_buf.as_mut_ptr()),
                    &mut name_len,
                    None,
                    Some(&mut value_type),
                    Some(data_buf.as_mut_ptr() as *mut u8),
                    Some(&mut data_len),
                )
            };
            if rc.is_err() {
                break;
            }
            index += 1;
            if value_type != REG_SZ.0 {
                continue;
            }
            let chars = (data_len as usize / 2).min(data_buf.len());
            let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let low = name.to_lowercase();
            if !(low.contains("path") || low.contains("dir") || low.contains("save")) {
                continue;
            }
            let mut s = String::from_utf16_lossy(&data_buf[..chars]);
            s = s.trim_matches('\0').trim().to_string();
            if !s.is_empty() {
                out.push(s);
            }
        }
        unsafe {
            let _ = RegCloseKey(key);
        }
    }
    out
}

fn documents_dir() -> Option<PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegQueryValueExW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_EXPAND_SZ,
        REG_SZ, REG_VALUE_TYPE,
    };
    let sub = r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders";
    let wide: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
    let mut key = HKEY::default();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(wide.as_ptr()), 0, KEY_READ, &mut key) };
    if rc.is_err() {
        return None;
    }
    let name: Vec<u16> = "Personal".encode_utf16().chain(std::iter::once(0)).collect();
    let mut value_type = REG_VALUE_TYPE(0);
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut len),
        )
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    if rc.is_err() || (value_type != REG_SZ && value_type != REG_EXPAND_SZ) {
        return None;
    }
    let chars = (len as usize / 2).min(buf.len());
    let mut s = String::from_utf16_lossy(&buf[..chars]);
    s = s.trim_matches('\0').trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

pub fn auto_detect_db_dir() -> Option<PathBuf> {
    for cfg_dir in config_candidates() {
        if !cfg_dir.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&cfg_dir) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                continue;
            }
            let Ok(raw) = fs::read(&p) else { continue };
            let text = crate::knowledge::normalize_text(&String::from_utf8_lossy(&raw[..raw.len().min(8192)]));
            if let Some(path) = extract_path_from_config(&text) {
                if let Some(hit) = locate_account_root(&path) {
                    return Some(hit);
                }
            }
        }
    }
    for p in registry_data_dirs() {
        if let Some(hit) = locate_account_root(&p) {
            return Some(hit);
        }
    }
    let userprofile = std::env::var("USERPROFILE").unwrap_or_default();
    let docs = documents_dir().unwrap_or_else(|| PathBuf::from(&userprofile).join("Documents"));
    for base in [docs, PathBuf::from(&userprofile).join("Documents"), PathBuf::from(&userprofile)] {
        if let Some(hit) = locate_account_root(&base.to_string_lossy()) {
            return Some(hit);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Windows process memory helpers
// ---------------------------------------------------------------------------

fn find_weixin_pids() -> Vec<u32> {
    let mut pids = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return pids;
        };
        if snap == INVALID_HANDLE_VALUE {
            return pids;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let name = String::from_utf16_lossy(
                    &entry.szExeFile[..entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len())],
                );
                if name.eq_ignore_ascii_case("Weixin.exe") {
                    pids.push(entry.th32ProcessID);
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    pids
}

fn open_process(pid: u32) -> Option<HANDLE> {
    unsafe {
        OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid).ok()
    }
}

fn read_process_memory(h: HANDLE, addr: u64, n: usize) -> Option<Vec<u8>> {
    if n == 0 {
        return None;
    }
    let mut buf = vec![0u8; n];
    let mut read: usize = 0;
    let ok = unsafe {
        ReadProcessMemory(
            h,
            addr as *const core::ffi::c_void,
            buf.as_mut_ptr() as *mut core::ffi::c_void,
            n,
            Some(&mut read),
        )
    };
    if ok.is_ok() && read > 0 {
        buf.truncate(read);
        Some(buf)
    } else {
        None
    }
}

fn find_weixin_module(pid: u32) -> Option<(u64, u64, String)> {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) else {
            return None;
        };
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: MODULEENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
        let mut found = None;
        if Module32FirstW(snap, &mut entry).is_ok() {
            loop {
                let name = String::from_utf16_lossy(
                    &entry.szModule[..entry.szModule.iter().position(|&c| c == 0).unwrap_or(entry.szModule.len())],
                );
                if name.eq_ignore_ascii_case("weixin.dll") {
                    let path = String::from_utf16_lossy(
                        &entry.szExePath[..entry.szExePath.iter().position(|&c| c == 0).unwrap_or(entry.szExePath.len())],
                    );
                    found = Some((entry.modBaseAddr as u64, entry.modBaseSize as u64, path));
                    break;
                }
                if Module32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

fn find_bytes(h: HANDLE, needle: &[u8]) -> Vec<u64> {
    let mut hits = Vec::new();
    if needle.is_empty() {
        return hits;
    }
    let mut addr: u64 = 0;
    let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    loop {
        let r = unsafe {
            VirtualQueryEx(
                h,
                Some(addr as *const core::ffi::c_void),
                &mut mbi,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if r == 0 {
            break;
        }
        let base = mbi.BaseAddress as u64;
        let size = mbi.RegionSize;
        let prot = mbi.Protect.0;
        let readable = mbi.State == MEM_COMMIT
            && (prot & 0xFF) & 0xE6 != 0
            && (prot & 0x100) == 0
            && size > 0
            && size < 0x10000000;
        if readable {
            if let Some(buf) = read_process_memory(h, base, size) {
                let mut pos = 0usize;
                while pos + needle.len() <= buf.len() {
                    if &buf[pos..pos + needle.len()] == needle {
                        hits.push(base + pos as u64);
                        pos += 1;
                        if hits.len() >= 20000 {
                            return hits;
                        }
                    } else {
                        pos += 1;
                    }
                }
            }
        }
        addr = base + size as u64;
    }
    hits
}

fn probable_key(b: &[u8]) -> bool {
    if b.len() != 32 {
        return false;
    }
    let uniq: HashSet<u8> = b.iter().copied().collect();
    uniq.len() >= 15 && !b.iter().all(|&x| x == 0) && !b.iter().all(|&x| x == 0xFF)
}

fn collect_key_candidates_from_pid(pid: u32, seen: &mut HashSet<Vec<u8>>) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
    let mut out: Vec<(Vec<u8>, Option<Vec<u8>>)> = Vec::new();
    let Some(h) = open_process(pid) else { return out };
    let needles = find_bytes(h, CONFIG_CIPHER_NAME);
    let mut pairs: Vec<Vec<u8>> = Vec::new();
    for addr in &needles {
        let mut pair = Vec::with_capacity(16);
        pair.extend_from_slice(&addr.to_le_bytes());
        pair.extend_from_slice(&(CONFIG_CIPHER_NAME.len() as u64).to_le_bytes());
        pairs.push(pair);
    }
    for pair in &pairs {
        for qaddr in find_bytes(h, pair) {
            if qaddr < 0x10 {
                continue;
            }
            let Some(node) = read_process_memory(h, qaddr - 0x10, 0x50) else { continue };
            if node.len() < 0x40 {
                continue;
            }
            let u64_at = |buf: &[u8], off: usize| -> u64 {
                let mut a = [0u8; 8];
                a.copy_from_slice(&buf[off..off + 8]);
                u64::from_le_bytes(a)
            };
            if !needles.contains(&u64_at(&node, 0x10)) {
                continue;
            }
            if u64_at(&node, 0x18) != CONFIG_CIPHER_NAME.len() as u64 {
                continue;
            }
            let config_ptr = u64_at(&node, 0x28);
            if !(0x10000..0x800000000000).contains(&config_ptr) {
                continue;
            }
            let Some(obj) = read_process_memory(h, config_ptr + 0x88, 0x28) else { continue };
            if obj.len() < 0x18 {
                continue;
            }
            let data_ptr = u64_at(&obj, 0x8);
            let data_len = u64_at(&obj, 0x10);
            if !(data_len > 0 && data_len <= 1024 && (0x10000..0x800000000000).contains(&data_ptr)) {
                continue;
            }
            let Some(blob) = read_process_memory(h, data_ptr, data_len as usize) else { continue };
            if blob.len() != data_len as usize {
                continue;
            }
            let mask = &*CONFIG_XOR_MASK_BYTES;
            let decoded: Vec<u8> = blob
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ mask[i % mask.len()])
                .collect();
            for caps in HEX_LITERAL_RE.captures_iter(&decoded) {
                let run = String::from_utf8_lossy(&caps[1]).to_lowercase();
                let run_bytes = run.as_bytes();
                let run_len = run.len();
                let mut starts = vec![0usize];
                if run_len > 96 {
                    let mut s = 0usize;
                    while s + 64 < run_len {
                        starts.push(s);
                        s += 32;
                    }
                    starts.push(run_len - 64);
                }
                let mut uniq_starts = Vec::new();
                for s in starts {
                    if !uniq_starts.contains(&s) {
                        uniq_starts.push(s);
                    }
                }
                for s in uniq_starts {
                    if s + 64 > run_len {
                        continue;
                    }
                    let Ok(cand) = hex::decode(&run[s..s + 64]) else { continue };
                    if !probable_key(&cand) || seen.contains(&cand) {
                        continue;
                    }
                    seen.insert(cand.clone());
                    let explicit = if s + 96 <= run_len {
                        hex::decode(&run[s + 64..s + 96]).ok()
                    } else {
                        None
                    };
                    out.push((cand, explicit));
                }
                let _ = run_bytes;
            }
        }
    }
    unsafe {
        let _ = CloseHandle(h);
    }
    out
}

fn extract_master_key_candidates_from_dll(data: &[u8]) -> Vec<u8> {
    const MASTER_DLL_VERIFY: [&[u8]; 3] = [b"488944242048b8", b"488944242848b8", b"488944243048b8"];
    let mut out = Vec::new();
    let Some(hit) = find_subslice(data, &MASTER_DLL_PATTERN_BYTES) else { return out };
    let take = (data.len() - hit).min(200);
    let slice = &data[hit..hit + take];
    let hex_txt = hex::encode(slice);
    let mut rest = &hex_txt[(MASTER_DLL_PATTERN_BYTES.len() * 2).min(hex_txt.len())..];
    let mut key = String::new();
    for vf in MASTER_DLL_VERIFY {
        let vf_hex = std::str::from_utf8(vf).unwrap_or("");
        if rest.len() < 30 || &rest[16..30] != vf_hex {
            return Vec::new();
        }
        key.push_str(&rest[0..16]);
        rest = &rest[30..];
    }
    if rest.len() < 16 {
        return Vec::new();
    }
    key.push_str(&rest[0..16]);
    hex::decode(&key).unwrap_or_default()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[allow(dead_code)]
fn extract_movabs_used(_: &[u8]) {}

fn read_u64(bytes: &[u8], off: usize) -> Option<u64> {
    if off + 8 > bytes.len() {
        return None;
    }
    let mut a = [0u8; 8];
    a.copy_from_slice(&bytes[off..off + 8]);
    Some(u64::from_le_bytes(a))
}

fn read_u32(bytes: &[u8], off: usize) -> Option<u32> {
    if off + 4 > bytes.len() {
        return None;
    }
    let mut a = [0u8; 4];
    a.copy_from_slice(&bytes[off..off + 4]);
    Some(u32::from_le_bytes(a))
}

/// Read cfg_dword + optional MD5 digest from Weixin memory (best effort).
fn extract_image_key_seed(pid: u32) -> Option<(u32, Option<String>)> {
    let h = open_process(pid)?;
    let (dll_base, _dll_size, dll_path) = find_weixin_module(pid)?;
    let read_q = |addr: u64| -> Option<u64> { read_u64(&read_process_memory(h, addr, 8)?, 0) };
    let mut cfg_dword: Option<u32> = None;
    let mut digest_hex: Option<String> = None;

    let xor_mat: Option<Vec<u8>> = fs::read(&dll_path)
        .ok()
        .map(|data| extract_master_key_candidates_from_dll(&data))
        .filter(|v| v.len() == 32);

    let extract_digest = |cfg: u64| -> Option<String> {
        let sb = read_process_memory(h, cfg + 0x2B8, 48)?;
        let sptr = read_u64(&sb, 0)?;
        let slen = read_u64(&sb, 16)?;
        if sptr == 0 || slen == 0 || slen > 256 {
            return None;
        }
        let masked = read_process_memory(h, sptr, (slen.min(64)) as usize)?;
        let mat = xor_mat.as_ref()?;
        let decoded: Vec<u8> = masked
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mat[i % 32])
            .collect();
        let s = String::from_utf8_lossy(&decoded).to_string();
        if s.len() == 32 && s.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
            Some(s)
        } else {
            None
        }
    };

    // New chain (4.2.0.53)
    if let Some(mgr) = read_q(dll_base + MGR_SINGLETON_RVA) {
        if (0x10000..0x7FFFFFFFFFFF).contains(&mgr) {
            if let Some(account) = read_q(mgr + 0x68) {
                if (0x10000..0x7FFFFFFFFFFF).contains(&account) {
                    if let Some(n) = read_q(account + 0x40) {
                        if n > 0 && n < 0xFFFFFFFF {
                            cfg_dword = Some(n as u32);
                        }
                    }
                    digest_hex = extract_digest(account);
                }
            }
        }
    }
    // 4.2.1.11 singleton chain
    if cfg_dword.is_none() {
        if let Some(singleton) = read_q(dll_base + CFG_SINGLETON_RVA) {
            if (0x10000..0x7FFFFFFFFFFF).contains(&singleton) {
                if let Some(cfg) = read_q(singleton + CFG_SING_OFF) {
                    if (0x10000..0x7FFFFFFFFFFF).contains(&cfg) {
                        if let Some(n) = read_q(cfg + 0x40) {
                            if n > 0 && n < 0xFFFFFFFF {
                                cfg_dword = Some(n as u32);
                            }
                        }
                        digest_hex = extract_digest(cfg);
                    }
                }
            }
        }
    }
    unsafe {
        let _ = CloseHandle(h);
    }
    cfg_dword.map(|d| (d, digest_hex))
}

// ---------------------------------------------------------------------------
// WeChatDb
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct DbFileInfo {
    pub rel: String,
    pub path: PathBuf,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct MessageRow {
    pub local_id: i64,
    pub local_type: i64,
    pub real_sender_id: i64,
    pub create_time: i64,
    pub content: String,
    pub packed_info_data: Vec<u8>,
    pub compress_content: Vec<u8>,
    pub sort_seq: i64,
    pub shard: String,
    pub sender_username: String,
    pub msg_type: String,
}

impl MessageRow {
    pub fn to_json(&self) -> Value {
        json!({
            "local_id": self.local_id,
            "type": self.msg_type,
            "type_code": self.local_type,
            "sender_id": self.real_sender_id,
            "sender_username": self.sender_username,
            "create_time": self.create_time,
            "content": self.content,
            "sort_seq": self.sort_seq,
            "shard": self.shard,
        })
    }
}

pub struct WeChatDb {
    pub db_dir: PathBuf,
    pub account: String,
    pub account_dir: PathBuf,
    pub workdir: PathBuf,
    pub keys_file: PathBuf,
    pub wxid: String,
    pub cfg_dword: Option<u32>,
    pub image_digest: Option<String>,
    pub db_files: Vec<DbFileInfo>,
    keys: HashMap<String, Vec<u8>>,
    open_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    image_aes_key: Mutex<Option<String>>,
    image_xor_key: Mutex<Option<u8>>,
}

fn find_account_dirs(db_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(db_dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.join("db_storage").is_dir() {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn collect_db_files(account_dir: &Path) -> Vec<DbFileInfo> {
    let base = account_dir.join("db_storage");
    let mut out = Vec::new();
    fn walk(base: &Path, dir: &Path, out: &mut Vec<DbFileInfo>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                let rel = p.strip_prefix(base).unwrap_or(&p).to_string_lossy().to_lowercase();
                if rel.starts_with("migrate") {
                    continue;
                }
                walk(base, &p, out);
            } else if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                if name.ends_with(".db") && !name.ends_with("-wal") && !name.ends_with("-shm") {
                    let rel = p.strip_prefix(base).unwrap_or(&p).to_string_lossy().replace('/', "\\");
                    let size = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                    out.push(DbFileInfo { rel, path: p, size });
                }
            }
        }
    }
    walk(&base, &base, &mut out);
    out
}

fn pick_account(db_dir: &Path) -> Result<String, String> {
    let mut candidates: Vec<(u128, String)> = Vec::new();
    for dir in find_account_dirs(db_dir) {
        let mut recent: u128 = 0;
        let storage = dir.join("db_storage");
        fn walk_max(dir: &Path, recent: &mut u128) {
            let Ok(entries) = fs::read_dir(dir) else { return };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk_max(&p, recent);
                } else if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if name.ends_with(".db") && !name.ends_with("-wal") {
                        if let Ok(meta) = fs::metadata(&p) {
                            if let Ok(mt) = meta.modified() {
                                if let Ok(d) = mt.duration_since(std::time::UNIX_EPOCH) {
                                    *recent = (*recent).max(d.as_nanos());
                                }
                            }
                        }
                    }
                }
            }
        }
        walk_max(&storage, &mut recent);
        if let Some(name) = dir.file_name().and_then(|s| s.to_str()) {
            candidates.push((recent, name.to_string()));
        }
    }
    if candidates.is_empty() {
        return Err("未找到任何已登录账号的数据库".into());
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    Ok(candidates[0].1.clone())
}

fn stable_key_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(env) = std::env::var("WECHATAUTO_KEYS_DIR") {
        if !env.trim().is_empty() {
            dirs.push(PathBuf::from(env));
        }
    }
    if let Ok(base) = std::env::var("LOCALAPPDATA").or_else(|_| std::env::var("USERPROFILE")) {
        dirs.push(PathBuf::from(base).join("wechatauto_keys"));
    }
    dirs
}

fn temp_root() -> PathBuf {
    std::env::temp_dir().join("wechatauto_db")
}

fn key_works_for(db_files: &[DbFileInfo], keys: &HashMap<String, Vec<u8>>, rel: &str) -> bool {
    let Some(key) = keys.get(rel) else { return false };
    let Some(f) = db_files.iter().find(|f| f.rel == rel) else { return false };
    let Ok(mut file) = fs::File::open(&f.path) else { return false };
    let mut page1 = vec![0u8; PAGE_SZ];
    if file.read_exact(&mut page1).is_err() {
        return false;
    }
    verify_enc_key(key, &page1, None)
}

fn read_page1(path: &Path) -> Option<Vec<u8>> {
    let mut file = fs::File::open(path).ok()?;
    let mut page1 = vec![0u8; PAGE_SZ];
    file.read_exact(&mut page1).ok()?;
    Some(page1)
}

impl WeChatDb {
    pub fn open(cfg: &Value) -> Result<WeChatDb, String> {
        let db_dir_cfg = cfg.get("wechat_data_dir").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let db_dir = if !db_dir_cfg.is_empty() {
            PathBuf::from(db_dir_cfg)
        } else {
            auto_detect_db_dir().ok_or_else(|| "未找到微信数据库目录，请手动指定数据目录".to_string())?
        };
        let account_cfg = cfg.get("wechat_account").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let account = if !account_cfg.is_empty() {
            account_cfg
        } else {
            pick_account(&db_dir)?
        };
        let account_dir = db_dir.join(&account);
        let wxid = regex::Regex::new(r"_\w{4}$")
            .unwrap()
            .replace(&account, "")
            .to_string();
        let workdir = temp_root().join(&account);
        let keys_file = workdir.join("keys.json");
        let db_files = collect_db_files(&account_dir);
        if db_files.is_empty() {
            return Err("未找到微信数据库文件，请确认账号目录正确".into());
        }
        let stable_keys_file = stable_key_dirs().first().map(|d| d.join(format!("{}.json", account)));
        let mut db = WeChatDb {
            db_dir,
            account,
            account_dir,
            workdir,
            keys_file,
            wxid,
            cfg_dword: None,
            image_digest: None,
            db_files,
            keys: HashMap::new(),
            open_locks: Mutex::new(HashMap::new()),
            image_aes_key: Mutex::new(None),
            image_xor_key: Mutex::new(None),
        };
        db.load_or_extract_keys(stable_keys_file.as_deref());
        Ok(db)
    }

    fn save_keys(&self) {
        if self.keys.is_empty() {
            return;
        }
        let mut map = Map::new();
        for (k, v) in &self.keys {
            map.insert(k.clone(), json!(hex::encode(v)));
        }
        let payload = serde_json::to_string(&Value::Object(map)).unwrap_or_default();
        let _ = fs::create_dir_all(&self.workdir);
        let tmp = self.keys_file.with_extension("json.tmp");
        if fs::write(&tmp, payload.as_bytes()).is_ok() {
            if self.keys_file.exists() {
                let _ = fs::copy(&self.keys_file, self.keys_file.with_extension("json.bak"));
            }
            let _ = fs::rename(&tmp, &self.keys_file);
        }
        if let Some(dir) = stable_key_dirs().first() {
            let _ = fs::create_dir_all(dir);
            let _ = fs::write(dir.join(format!("{}.json", self.account)), payload.as_bytes());
        }
    }

    fn load_or_extract_keys(&mut self, stable_keys_file: Option<&Path>) {
        let mut cache_paths: Vec<PathBuf> = Vec::new();
        if let Some(p) = stable_keys_file {
            cache_paths.push(p.to_path_buf());
        }
        cache_paths.push(self.keys_file.clone());
        cache_paths.push(self.keys_file.with_extension("json.bak"));
        if let Ok(accounts) = fs::read_dir(&self.db_dir) {
            for e in accounts.flatten() {
                if let Some(name) = e.file_name().to_str() {
                    if name != self.account {
                        let p = temp_root().join(name).join("keys.json");
                        cache_paths.push(p);
                    }
                }
            }
        }
        let mut merged: HashMap<String, Vec<u8>> = HashMap::new();
        for cp in cache_paths {
            for (rel, key) in load_key_cache(&cp) {
                merged.entry(rel).or_insert(key);
            }
        }
        let mut valid: HashMap<String, Vec<u8>> = HashMap::new();
        for (rel, key) in merged {
            if self.db_files.iter().any(|f| f.rel == rel) && key_works_for(&self.db_files, &HashMap::from([(rel.clone(), key.clone())]), &rel) {
                // Normalize 48-byte key+salt to 32-byte key when standard header salt verifies.
                let normalized = if key.len() == 48 {
                    if let Some(f) = self.db_files.iter().find(|f| f.rel == rel) {
                        if let Some(page1) = read_page1(&f.path) {
                            if verify_enc_key(&key[..32], &page1, None) {
                                key[..32].to_vec()
                            } else {
                                key
                            }
                        } else {
                            key
                        }
                    } else {
                        key
                    }
                } else {
                    key
                };
                valid.insert(rel, normalized);
            }
        }
        self.keys = valid;
        let missing: Vec<String> = self
            .db_files
            .iter()
            .filter(|f| !self.keys.contains_key(&f.rel) || !key_works_for(&self.db_files, &self.keys, &f.rel))
            .map(|f| f.rel.clone())
            .collect();
        if !missing.is_empty() {
            let mut seen: HashSet<Vec<u8>> = HashSet::new();
            let mut candidates: Vec<(Vec<u8>, Option<Vec<u8>>)> = Vec::new();
            for pid in find_weixin_pids() {
                candidates.extend(collect_key_candidates_from_pid(pid, &mut seen));
            }
            self.apply_candidates(&candidates);
            if !self.keys.is_empty() {
                self.save_keys();
            }
        }
        // Try to obtain cfg_dword (image key seed) from Weixin memory.
        if self.cfg_dword.is_none() {
            for pid in find_weixin_pids() {
                if let Some((dword, digest)) = extract_image_key_seed(pid) {
                    self.cfg_dword = Some(dword);
                    self.image_digest = digest;
                    break;
                }
            }
        }
    }

    fn apply_candidates(&mut self, candidates: &[(Vec<u8>, Option<Vec<u8>>)]) {
        for (cand, salt) in candidates {
            for f in &self.db_files {
                if self.keys.contains_key(&f.rel) {
                    continue;
                }
                let Some(page1) = read_page1(&f.path) else { continue };
                if verify_enc_key(cand, &page1, None) {
                    self.keys.insert(f.rel.clone(), cand.clone());
                } else if let Some(s) = salt {
                    if verify_enc_key(cand, &page1, Some(s)) {
                        let mut combined = cand.clone();
                        combined.extend_from_slice(s);
                        self.keys.insert(f.rel.clone(), combined);
                    }
                }
            }
        }
    }

    pub fn get_self_info(&self) -> Value {
        for f in &self.db_files {
            if f.path.file_name().and_then(|s| s.to_str()) == Some("contact.db") {
                if let Ok(conn) = self.open_db(&f.rel) {
                    let mut stmt = conn
                        .prepare("SELECT username, nick_name, remark FROM contact WHERE username=? LIMIT 1")
                        .ok();
                    if let Some(stmt) = stmt.as_mut() {
                        let row = stmt
                            .query_row([&self.wxid], |r| {
                                Ok((
                                    r.get::<_, Option<String>>(0).unwrap_or_default(),
                                    r.get::<_, Option<String>>(1).unwrap_or_default(),
                                    r.get::<_, Option<String>>(2).unwrap_or_default(),
                                ))
                            })
                            .ok();
                        if let Some((u, n, r)) = row {
                            return json!({"username": u.unwrap_or_default(), "nick_name": n.unwrap_or_default(), "remark": r.unwrap_or_default()});
                        }
                    }
                }
            }
        }
        json!({"username": self.wxid, "nick_name": "", "remark": ""})
    }

    fn lock_for(&self, rel: &str) -> Arc<Mutex<()>> {
        let mut map = self.open_locks.lock();
        map.entry(rel.to_string()).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
    }

    fn db_path(&self, rel: &str) -> Option<&Path> {
        self.db_files.iter().find(|f| f.rel == rel).map(|f| f.path.as_path())
    }

    fn dst_path(&self, rel: &str) -> PathBuf {
        self.workdir.join(rel.replace('\\', "__").replace('/', "__"))
    }

    pub fn open_db(&self, rel: &str) -> Result<rusqlite::Connection, String> {
        let lock = self.lock_for(rel);
        let _guard = lock.lock();
        let src = self.db_path(rel).ok_or_else(|| format!("找不到数据库文件: {}", rel))?.to_path_buf();
        let dst = self.dst_path(rel);
        let mut key = self.keys.get(rel).cloned().ok_or_else(|| {
            format!("数据库无可用密钥: {}。请确认微信已登录且保持窗口打开。", rel)
        })?;
        // Normalize 48-byte keys when standard page1 verification passes.
        if key.len() == 48 {
            if let Some(page1) = read_page1(&src) {
                if verify_enc_key(&key[..32], &page1, None) {
                    key = key[..32].to_vec();
                }
            }
        }
        let src_meta = fs::metadata(&src).map_err(|e| e.to_string())?;
        let src_mtime = src_meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let src_size = src_meta.len();
        let wal_path = PathBuf::from(format!("{}-wal", src.display()));
        let (wal_mtime, wal_size) = if wal_path.exists() {
            let m = fs::metadata(&wal_path).ok();
            (
                m.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0),
                m.map(|m| m.len()).unwrap_or(0),
            )
        } else {
            (0.0, 0)
        };
        let stamp_path = dst.with_extension(format!("{}stamp", dst.extension().and_then(|s| s.to_str()).map(|s| format!("{}.", s)).unwrap_or_default()));
        let stamp_path = PathBuf::from(format!("{}.stamp", dst.display()));
        let mut build = true;
        if let Ok(text) = fs::read_to_string(&stamp_path) {
            let parts: Vec<&str> = text.split(',').collect();
            if parts.len() >= 6 {
                if let (Ok(ver), Ok(mtime), Ok(size), Ok(wm), Ok(ws)) = (
                    parts[0].parse::<i32>(),
                    parts[1].parse::<f64>(),
                    parts[2].parse::<u64>(),
                    parts[3].parse::<f64>(),
                    parts[4].parse::<u64>(),
                ) {
                    if ver == STAMP_VERSION && mtime == src_mtime && size == src_size && wm == wal_mtime && ws == wal_size {
                        build = false;
                    }
                }
            }
        }
        if build {
            fs::create_dir_all(&self.workdir).map_err(|e| e.to_string())?;
            let tmp = PathBuf::from(format!("{}.{}.{:x}.tmp", dst.display(), std::process::id(), uuid::Uuid::new_v4().as_u128() & 0xffff_ffff));
            let mut best: Option<PathBuf> = None;
            for _ in 0..4 {
                if decrypt_file(&src, &tmp, &key, false).is_ok() && check_sqlite_ok(&tmp) {
                    best = Some(tmp.clone());
                    break;
                }
                std::thread::sleep(Duration::from_millis(350));
            }
            let best_path = match best {
                Some(p) => p,
                None => {
                    if dst.exists() && check_sqlite_ok(&dst) {
                        build = false;
                        PathBuf::new()
                    } else {
                        let _ = fs::remove_file(&tmp);
                        return Err(format!("数据库解密结果校验失败(微信正在 checkpoint): {}", rel));
                    }
                }
            };
            if build {
                let mut applied: i64 = 0;
                if wal_path.exists() && wal_size > WAL_HEADER_SZ as u64 {
                    let merged = PathBuf::from(format!("{}.wal.tmp", best_path.display()));
                    let mut ok_wal = false;
                    for _ in 0..3 {
                        let _ = fs::remove_file(&merged);
                        if fs::copy(&best_path, &merged).is_ok() {
                            match merge_wal(&merged, &wal_path, &key, 0) {
                                Ok(got) if check_sqlite_ok(&merged) => {
                                    let _ = fs::rename(&merged, &best_path);
                                    applied = got;
                                    ok_wal = true;
                                    break;
                                }
                                _ => {}
                            }
                        }
                        std::thread::sleep(Duration::from_millis(300));
                    }
                    if !ok_wal {
                        applied = -1;
                        let _ = fs::remove_file(&merged);
                    }
                }
                let _ = fs::rename(&best_path, &dst);
                let stamp = format!("{},{},{},{},{},{}", STAMP_VERSION, src_mtime, src_size, wal_mtime, wal_size, applied);
                let _ = fs::write(&stamp_path, stamp);
            }
        }
        rusqlite::Connection::open_with_flags(&dst, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("打开解密库失败: {}", e))
    }

    fn open_decrypted(&self, rel: &str) -> Result<rusqlite::Connection, String> {
        self.open_db(rel)
    }

    fn contact_rel(&self) -> Option<String> {
        self.db_files
            .iter()
            .find(|f| f.path.file_name().and_then(|s| s.to_str()) == Some("contact.db"))
            .map(|f| f.rel.clone())
    }

    fn session_rel(&self) -> Option<String> {
        self.db_files
            .iter()
            .find(|f| f.path.file_name().and_then(|s| s.to_str()) == Some("session.db"))
            .map(|f| f.rel.clone())
    }

    pub fn get_sessions(&self, limit: usize) -> Vec<Value> {
        let mut out = Vec::new();
        let Some(rel) = self.session_rel() else { return out };
        let Ok(conn) = self.open_decrypted(&rel) else { return out };
        let Ok(mut stmt) = conn.prepare(
            "SELECT username, unread_count, summary, last_timestamp, last_msg_sender, last_sender_display_name FROM SessionTable WHERE is_hidden=0 ORDER BY sort_timestamp DESC LIMIT ?1",
        ) else {
            return out;
        };
        let rows = stmt.query_map([limit as i64], |r| {
            let username: Option<String> = r.get(0).ok();
            let unread: Option<i64> = r.get(1).ok();
            let summary: Option<String> = r.get(2).ok();
            let last_time: Option<i64> = r.get(3).ok();
            let last_msg_sender: Option<String> = r.get(4).ok();
            let last_sender_display: Option<String> = r.get(5).ok();
            Ok(json!({
                "username": username.unwrap_or_default(),
                "unread": unread.unwrap_or(0),
                "summary": summary.unwrap_or_default(),
                "last_time": last_time.unwrap_or(0),
                "last_sender": last_sender_display.filter(|s| !s.is_empty()).or(last_msg_sender).unwrap_or_default(),
            }))
        });
        if let Ok(rows) = rows {
            out.extend(rows.flatten());
        }
        out
    }

    pub fn search_contact(&self, keyword: &str) -> Vec<Value> {
        let mut out = Vec::new();
        let Some(rel) = self.contact_rel() else { return out };
        let Ok(conn) = self.open_decrypted(&rel) else { return out };
        let Ok(mut stmt) = conn.prepare(
            "SELECT username, nick_name, remark FROM contact WHERE nick_name LIKE ?1 OR remark LIKE ?1 OR username LIKE ?1 OR alias LIKE ?1 LIMIT 50",
        ) else {
            return out;
        };
        let pattern = format!("%{}%", keyword);
        let rows = stmt.query_map([pattern], |r| {
            Ok(json!({
                "username": r.get::<_, Option<String>>(0).unwrap_or_default().unwrap_or_default(),
                "nick_name": r.get::<_, Option<String>>(1).unwrap_or_default().unwrap_or_default(),
                "remark": r.get::<_, Option<String>>(2).unwrap_or_default().unwrap_or_default(),
            }))
        });
        if let Ok(rows) = rows {
            out.extend(rows.flatten());
        }
        out
    }

    pub fn get_nickname(&self, user: &str) -> String {
        let Some(rel) = self.contact_rel() else { return user.to_string() };
        let Ok(conn) = self.open_decrypted(&rel) else { return user.to_string() };
        let Ok(mut stmt) = conn.prepare("SELECT nick_name, remark FROM contact WHERE username=?1 LIMIT 1") else {
            return user.to_string();
        };
        let row = stmt.query_row([user], |r| {
            let nickname: Option<String> = r.get(0).ok();
            let remark: Option<String> = r.get(1).ok();
            Ok((nickname, remark))
        });
        if let Ok((nick, remark)) = row {
            if let Some(rem) = remark.filter(|s| !s.is_empty()) {
                return rem;
            }
            if let Some(n) = nick.filter(|s| !s.is_empty()) {
                return n;
            }
        }
        user.to_string()
    }

    pub fn nickname_map(&self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let Some(rel) = self.contact_rel() else { return out };
        let Ok(conn) = self.open_decrypted(&rel) else { return out };
        let Ok(mut stmt) = conn.prepare("SELECT username, nick_name, remark FROM contact") else {
            return out;
        };
        let rows = stmt.query_map([], |r| {
            let u: String = r.get::<_, Option<String>>(0).unwrap_or_default().unwrap_or_default();
            let n: String = r.get::<_, Option<String>>(1).unwrap_or_default().unwrap_or_default();
            let rem: String = r.get::<_, Option<String>>(2).unwrap_or_default().unwrap_or_default();
            let disp = if !rem.is_empty() { rem } else if !n.is_empty() { n } else { u.clone() };
            Ok((u, disp))
        });
        if let Ok(rows) = rows {
            for (u, d) in rows.flatten() {
                out.insert(u, d);
            }
        }
        out
    }

    pub fn get_groups(&self) -> Vec<Value> {
        let mut out = Vec::new();
        let Some(rel) = self.contact_rel() else { return out };
        let Ok(conn) = self.open_decrypted(&rel) else { return out };
        let Ok(mut stmt) = conn.prepare("SELECT id, username, owner FROM chat_room") else {
            return out;
        };
        let mut rooms: Vec<(i64, String, String)> = Vec::new();
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0).unwrap_or(0),
                r.get::<_, Option<String>>(1).unwrap_or_default().unwrap_or_default(),
                r.get::<_, Option<String>>(2).unwrap_or_default().unwrap_or_default(),
            ))
        }) {
            rooms.extend(rows.flatten());
        }
        if rooms.is_empty() {
            return out;
        }
        let mut room_names: HashMap<String, String> = HashMap::new();
        if let Ok(mut stmt2) = conn.prepare("SELECT username, nick_name FROM contact WHERE username LIKE '%@chatroom'") {
            if let Ok(rows) = stmt2.query_map([], |r| {
                Ok((
                    r.get::<_, Option<String>>(0).unwrap_or_default().unwrap_or_default(),
                    r.get::<_, Option<String>>(1).unwrap_or_default().unwrap_or_default(),
                ))
            }) {
                for (u, n) in rows.flatten() {
                    room_names.insert(u.clone(), if n.is_empty() { u } else { n });
                }
            }
        }
        let mut members_by_room: HashMap<i64, Vec<(String, String, String)>> = HashMap::new();
        if let Ok(mut stmt3) = conn.prepare(
            "SELECT m.room_id, c.username, c.nick_name, c.remark FROM chatroom_member m LEFT JOIN contact c ON c.id = m.member_id WHERE c.username IS NOT NULL",
        ) {
            if let Ok(rows) = stmt3.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0).unwrap_or(0),
                    r.get::<_, Option<String>>(1).unwrap_or_default().unwrap_or_default(),
                    r.get::<_, Option<String>>(2).unwrap_or_default().unwrap_or_default(),
                    r.get::<_, Option<String>>(3).unwrap_or_default().unwrap_or_default(),
                ))
            }) {
                for (rid, u, n, rem) in rows.flatten() {
                    members_by_room.entry(rid).or_default().push((u, n, rem));
                }
            }
        }
        for (rid, username, owner) in rooms {
            let members: Vec<Value> = members_by_room
                .get(&rid)
                .map(|list| {
                    list.iter()
                        .map(|(u, n, rem)| json!({
                            "username": u,
                            "nick_name": n,
                            "remark": rem,
                            "is_owner": u == &owner,
                        }))
                        .collect()
                })
                .unwrap_or_default();
            out.push(json!({
                "username": username,
                "name": room_names.get(&username).cloned().unwrap_or_else(|| username.clone()),
                "owner": owner,
                "member_count": members.len(),
                "members": members,
            }));
        }
        out
    }

    pub fn get_group_members(&self, chatroom_wxid: &str) -> Vec<Value> {
        let Some(rel) = self.contact_rel() else { return Vec::new() };
        let Ok(conn) = self.open_decrypted(&rel) else { return Vec::new() };
        let room = conn.query_row(
            "SELECT id, owner FROM chat_room WHERE username=?1 LIMIT 1",
            [chatroom_wxid],
            |r| Ok((r.get::<_, i64>(0).unwrap_or(0), r.get::<_, Option<String>>(1).unwrap_or_default().unwrap_or_default())),
        );
        let Ok((room_id, owner)) = room else { return Vec::new() };
        let Ok(mut stmt) = conn.prepare(
            "SELECT c.username, c.nick_name, c.remark FROM chatroom_member m LEFT JOIN contact c ON c.id = m.member_id WHERE m.room_id=?1 AND c.username IS NOT NULL",
        ) else {
            return Vec::new();
        };
        let mut out: Vec<Value> = Vec::new();
        if let Ok(rows) = stmt.query_map([room_id], |r| {
            Ok(json!({
                "username": r.get::<_, Option<String>>(0).unwrap_or_default().unwrap_or_default(),
                "nick_name": r.get::<_, Option<String>>(1).unwrap_or_default().unwrap_or_default(),
                "remark": r.get::<_, Option<String>>(2).unwrap_or_default().unwrap_or_default(),
                "is_owner": false,
            }))
        }) {
            for mut item in rows.flatten() {
                let u = item.get("username").and_then(|v| v.as_str()).unwrap_or("").to_string();
                item["is_owner"] = json!(u == owner);
                out.push(item);
            }
        }
        out.sort_by(|a, b| {
            let ua = a.get("username").and_then(|v| v.as_str()).unwrap_or("");
            let ub = b.get("username").and_then(|v| v.as_str()).unwrap_or("");
            ua.cmp(ub)
        });
        out
    }

    fn message_rels(&self) -> Vec<String> {
        let mut rels: Vec<String> = self
            .db_files
            .iter()
            .filter(|f| {
                let norm = f.rel.replace('\\', "/");
                norm.starts_with("message/") && norm.ends_with(".db")
                    && norm.trim_start_matches("message/").starts_with("message_")
            })
            .map(|f| f.rel.clone())
            .collect();
        rels.sort();
        rels
    }

    fn find_user_tables(&self, user: &str) -> Vec<(String, String)> {
        let target = format!("Msg_{}", md5_hex(user.as_bytes()));
        let mut found = Vec::new();
        for rel in self.message_rels() {
            let Ok(conn) = self.open_decrypted(&rel) else { continue };
            let exists: bool = conn
                .query_row(
                    "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
                    [&target],
                    |_| Ok(true),
                )
                .unwrap_or(false);
            if exists {
                let shard = self
                    .dst_path(&rel)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                found.push((rel, shard));
            }
        }
        found
    }

    fn name2id_map(conn: &rusqlite::Connection) -> HashMap<i64, String> {
        let mut out = HashMap::new();
        if let Ok(mut stmt) = conn.prepare("SELECT rowid, user_name FROM Name2Id") {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0).unwrap_or(0),
                    r.get::<_, Option<String>>(1).unwrap_or_default().unwrap_or_default(),
                ))
            }) {
                for (rid, u) in rows.flatten() {
                    out.insert(rid, u);
                }
            }
        }
        out
    }

    fn blob_to_bytes(v: rusqlite::types::ValueRef) -> Vec<u8> {
        match v {
            rusqlite::types::ValueRef::Blob(b) => b.to_vec(),
            rusqlite::types::ValueRef::Text(t) => t.to_vec(),
            rusqlite::types::ValueRef::Integer(i) => i.to_string().into_bytes(),
            rusqlite::types::ValueRef::Real(f) => f.to_string().into_bytes(),
            _ => Vec::new(),
        }
    }

    fn row_from_query(row: &rusqlite::Row, shard: &str) -> rusqlite::Result<MessageRow> {
        let local_id: i64 = row.get(0).unwrap_or(0);
        let local_type: i64 = row.get(1).unwrap_or(0);
        let real_sender_id: i64 = row.get(2).unwrap_or(0);
        let create_time: i64 = row.get(3).unwrap_or(0);
        let content_raw = row.get_ref(4).map(Self::blob_to_bytes).unwrap_or_default();
        let packed = row.get_ref(7).map(Self::blob_to_bytes).unwrap_or_default();
        let compress = row.get_ref(7).map(Self::blob_to_bytes).unwrap_or_default();
        let _ = packed;
        let compress_content = row.get_ref(7).map(Self::blob_to_bytes).unwrap_or_default();
        let _ = compress_content;
        // Column indices: 0 local_id, 1 local_type, 2 real_sender_id, 3 create_time,
        // 4 message_content, 5 source, 6 packed_info_data, 7 compress_content,
        // 8 server_id, 9 sort_seq
        let packed_info_data = row.get_ref(6).map(Self::blob_to_bytes).unwrap_or_default();
        let compress_content2 = row.get_ref(7).map(Self::blob_to_bytes).unwrap_or_default();
        let sort_seq: i64 = row.get(9).unwrap_or(0);
        let msg_type = msg_type_name(local_type);
        let content = friendly_content(&content_raw, &msg_type, &compress_content2);
        let _ = compress;
        Ok(MessageRow {
            local_id,
            local_type,
            real_sender_id,
            create_time,
            content,
            packed_info_data,
            compress_content: compress_content2,
            sort_seq,
            shard: shard.to_string(),
            sender_username: String::new(),
            msg_type,
        })
    }

    pub fn get_messages(&self, user: &str, limit: usize, offset: usize) -> Result<Vec<MessageRow>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let tables = self.find_user_tables(user);
        if tables.is_empty() {
            return Ok(Vec::new());
        }
        let cap = limit + offset;
        let mut all: Vec<(MessageRow, usize)> = Vec::new();
        for (order, (rel, shard)) in tables.iter().enumerate() {
            let Ok(conn) = self.open_decrypted(rel) else { continue };
            let map = Self::name2id_map(&conn);
            let sql = format!(
                "SELECT local_id, local_type, real_sender_id, create_time, message_content, source, packed_info_data, compress_content, server_id, sort_seq FROM Msg_{} ORDER BY sort_seq DESC, local_id DESC LIMIT ?1",
                md5_hex(user.as_bytes())
            );
            let Ok(mut stmt) = conn.prepare(&sql) else { continue };
            let Ok(rows) = stmt.query_map([cap as i64], |row| Self::row_from_query(row, shard)) else {
                continue;
            };
            for mut m in rows.flatten() {
                if m.real_sender_id != 0 {
                    m.sender_username = map.get(&m.real_sender_id).cloned().unwrap_or_default();
                }
                all.push((m, order));
            }
        }
        all.sort_by(|a, b| {
            b.0.sort_seq
                .cmp(&a.0.sort_seq)
                .then(a.1.cmp(&b.1))
                .then(a.0.local_id.cmp(&b.0.local_id))
        });
        Ok(all
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|(m, _)| m)
            .collect())
    }

    pub fn get_new_messages(&self, user: &str, since_seq: i64, limit: usize) -> Result<Vec<MessageRow>, String> {
        let tables = self.find_user_tables(user);
        if tables.is_empty() {
            return Ok(Vec::new());
        }
        let mut all: Vec<(MessageRow, usize)> = Vec::new();
        for (order, (rel, shard)) in tables.iter().enumerate() {
            let Ok(conn) = self.open_decrypted(rel) else { continue };
            let map = Self::name2id_map(&conn);
            let sql = format!(
                "SELECT local_id, local_type, real_sender_id, create_time, message_content, source, packed_info_data, compress_content, server_id, sort_seq FROM Msg_{} WHERE sort_seq > ?1 ORDER BY sort_seq ASC, local_id ASC LIMIT ?2",
                md5_hex(user.as_bytes())
            );
            let Ok(mut stmt) = conn.prepare(&sql) else { continue };
            let Ok(rows) = stmt.query_map(rusqlite::params![since_seq, limit as i64], |row| Self::row_from_query(row, shard)) else {
                continue;
            };
            for mut m in rows.flatten() {
                if m.real_sender_id != 0 {
                    m.sender_username = map.get(&m.real_sender_id).cloned().unwrap_or_default();
                }
                all.push((m, order));
            }
        }
        all.sort_by(|a, b| {
            a.0.sort_seq
                .cmp(&b.0.sort_seq)
                .then(a.1.cmp(&b.1))
                .then(a.0.local_id.cmp(&b.0.local_id))
        });
        Ok(all.into_iter().take(limit).map(|(m, _)| m).collect())
    }

    /// Latest sort_seq for a user across shards (0 when none).
    pub fn latest_sort_seq(&self, user: &str) -> i64 {
        self.get_messages(user, 1, 0)
            .ok()
            .and_then(|v| v.first().map(|m| m.sort_seq))
            .unwrap_or(0)
    }

    pub fn find_message_by_id(&self, user: &str, local_id: i64, shard: Option<&str>) -> Option<MessageRow> {
        let tables = self.find_user_tables(user);
        for (rel, sh) in tables {
            if let Some(want) = shard {
                if !want.is_empty() && sh != want {
                    continue;
                }
            }
            let Ok(conn) = self.open_decrypted(&rel) else { continue };
            let map = Self::name2id_map(&conn);
            let sql = format!(
                "SELECT local_id, local_type, real_sender_id, create_time, message_content, source, packed_info_data, compress_content, server_id, sort_seq FROM Msg_{} WHERE local_id=?1 LIMIT 1",
                md5_hex(user.as_bytes())
            );
            let found = {
                match conn.prepare(&sql) {
                    Ok(mut stmt) => stmt.query_row([local_id], |row| Self::row_from_query(row, &sh)).ok(),
                    Err(_) => None,
                }
            };
            if let Some(mut m) = found {
                if m.real_sender_id != 0 {
                    m.sender_username = map.get(&m.real_sender_id).cloned().unwrap_or_default();
                }
                return Some(m);
            }
        }
        None
    }

    // ------------------------------------------------------------------
    // Images
    // ------------------------------------------------------------------

    fn image_key_file(&self) -> PathBuf {
        self.workdir.join("image_keys.json")
    }

    fn load_persisted_image_key(&self, probe: &[u8]) -> Option<String> {
        let data = read_json_file(&self.image_key_file())?;
        let entry = data.get(&self.account)?;
        let (key, xor) = if let Some(s) = entry.as_str() {
            (s.to_string(), None)
        } else if let Some(obj) = entry.as_object() {
            (
                obj.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                obj.get("xor").and_then(|v| v.as_i64()).map(|v| v as u8),
            )
        } else {
            return None;
        };
        if let Some(x) = xor {
            *self.image_xor_key.lock() = Some(x);
        }
        if !key.is_empty() && validate_image_key(&key, probe) {
            return Some(key);
        }
        None
    }

    fn persist_image_key(&self, key: &str, xor_key: Option<u8>) {
        let mut data = read_json_file(&self.image_key_file())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        if let Some(x) = xor_key {
            data.insert(self.account.clone(), json!({"key": key, "xor": x}));
        } else {
            data.insert(self.account.clone(), json!(key));
        }
        let _ = fs::create_dir_all(&self.workdir);
        let _ = write_json_atomic(&self.image_key_file(), &Value::Object(data));
    }

    fn derive_image_key_from_dword(&self, cfg_dword: u32) -> (String, u8) {
        let xor_key = (cfg_dword & 0xFF) as u8;
        let digest = md5_hex(format!("{}{}", cfg_dword, self.wxid).as_bytes());
        (digest[..16].to_string(), xor_key)
    }

    fn get_xor_key_from_templates(&self) -> Option<u8> {
        let base = self.account_dir.join("msg").join("attach");
        let mut files = Vec::new();
        fn walk(dir: &Path, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
            let Ok(entries) = fs::read_dir(dir) else { return };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if name.ends_with("_t.dat") {
                        if let Ok(m) = fs::metadata(&p) {
                            if let Ok(t) = m.modified() {
                                out.push((t, p));
                            }
                        }
                    }
                }
            }
        }
        walk(&base, &mut files);
        files.sort_by(|a, b| b.0.cmp(&a.0));
        let mut tails: HashMap<(u8, u8), usize> = HashMap::new();
        for (_, p) in files.iter().take(16) {
            if let Ok(bytes) = fs::read(p) {
                if bytes.len() >= 2 {
                    let a = bytes[bytes.len() - 2];
                    let b = bytes[bytes.len() - 1];
                    *tails.entry((a, b)).or_insert(0) += 1;
                }
            }
        }
        let mut sorted: Vec<((u8, u8), usize)> = tails.into_iter().collect();
        sorted.sort_by(|a, b| b.1.cmp(&a.1));
        for ((x, y), _) in sorted {
            let key = x ^ 0xFF;
            if y ^ 0xD9 == key {
                return Some(key);
            }
        }
        None
    }

    fn resolve_image_key(&self, probe: &[u8], dat_path: &Path) -> Result<String, String> {
        if let Some(k) = self.load_persisted_image_key(probe) {
            return Ok(k);
        }
        if let Some(dword) = self.cfg_dword {
            if let Some(digest) = &self.image_digest {
                if digest.len() == 32 && validate_image_key(&digest[..16], probe) {
                    return Ok(digest[..16].to_string());
                }
            }
            let (key, xor) = self.derive_image_key_from_dword(dword);
            if validate_image_key(&key, probe) {
                *self.image_xor_key.lock() = Some(xor);
                self.persist_image_key(&key, Some(xor));
                return Ok(key);
            }
        }
        // Try kvcomm statistic codes.
        let mut dirs = Vec::new();
        if let Ok(appdata) = std::env::var("APPDATA") {
            let base = PathBuf::from(appdata).join("Tencent").join("xwechat");
            if let Ok(entries) = fs::read_dir(&base) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        for rel in ["kvcomm", "net\\kvcomm", "ilink\\kvcomm"] {
                            dirs.push(p.join(rel));
                        }
                    }
                }
            }
            dirs.push(base.join("kvcomm"));
        }
        let mut codes: Vec<u32> = Vec::new();
        for d in dirs {
            if let Ok(entries) = fs::read_dir(&d) {
                for e in entries.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if name.starts_with("key_") && name.ends_with(".statistic") {
                            let rest = &name[4..];
                            let code_txt = rest.split('_').next().unwrap_or("");
                            if let Ok(code) = code_txt.parse::<u32>() {
                                if !codes.contains(&code) {
                                    codes.push(code);
                                }
                            }
                        }
                    }
                }
            }
        }
        for code in codes {
            let (key, xor) = self.derive_image_key_from_dword(code);
            if validate_image_key(&key, probe) {
                *self.image_xor_key.lock() = Some(xor);
                self.persist_image_key(&key, Some(xor));
                return Ok(key);
            }
        }
        // Last resort: derive xor from thumbnail tails and try brute-force AES scan is skipped.
        let _ = dat_path;
        Err("无法获取图片 AES 密钥：请保持微信登录，并先在微信聊天中打开任意一张图片后重试。".into())
    }

    fn xor_key_for(&self, dat_path: &Path, aes_key: Option<&str>) -> u8 {
        if let Some(x) = *self.image_xor_key.lock() {
            return x;
        }
        if let Some(d) = self.cfg_dword {
            let x = (d & 0xFF) as u8;
            *self.image_xor_key.lock() = Some(x);
            return x;
        }
        if let Some(x) = self.get_xor_key_from_templates() {
            *self.image_xor_key.lock() = Some(x);
            return x;
        }
        // Probe sibling _t.dat / _h.dat tails.
        let _ = aes_key;
        for cand in [
            PathBuf::from(format!("{}_h.dat", dat_path.display().to_string().trim_end_matches(".dat"))),
            PathBuf::from(format!("{}_t.dat", dat_path.display().to_string().trim_end_matches(".dat"))),
            dat_path.to_path_buf(),
        ] {
            if let Ok(bytes) = fs::read(&cand) {
                let start = bytes.len().saturating_sub(2 + 32);
                let tail = &bytes[start..];
                for i in 0..tail.len().saturating_sub(1) {
                    let key = tail[tail.len() - 2 - i] ^ 0xFF;
                    if tail[tail.len() - 1 - i] ^ key == 0xD9 {
                        *self.image_xor_key.lock() = Some(key);
                        return key;
                    }
                }
            }
        }
        0x88
    }

    pub fn decrypt_image_file(&self, dat_path: &Path) -> Result<Vec<u8>, String> {
        let data = fs::read(dat_path).map_err(|e| format!("读取图片失败: {}", e))?;
        if data.is_empty() {
            return Err(format!("空文件: {}", dat_path.display()));
        }
        let magic = &data[..data.len().min(6)];
        if magic == V2_MAGIC {
            if data.len() < 31 {
                return Err("V2 图片密文首块不完整".into());
            }
            let probe = &data[15..31];
            let aes_size = u32::from_le_bytes([data[6], data[7], data[8], data[9]]) as usize;
            let xor_size = u32::from_le_bytes([data[10], data[11], data[12], data[13]]) as usize;
            let aes_key = self.resolve_image_key(probe, dat_path)?;
            let xor_key = self.xor_key_for(dat_path, Some(&aes_key));
            let aes_blk = aligned_aes_block_size(aes_size);
            let mut off = 15usize;
            let aes_data = &data[off..(off + aes_blk).min(data.len())];
            off += aes_blk;
            if off > data.len() || xor_size > data.len().saturating_sub(off) {
                return Err("V2 图片密文长度异常".into());
            }
            let raw_data = &data[off..data.len() - xor_size];
            let xor_data = &data[data.len() - xor_size..];
            let key_bytes = image_key_bytes(&aes_key);
            let mut pt = aes_ecb_decrypt(&key_bytes, aes_data)?;
            let pad = *pt.last().unwrap_or(&0) as usize;
            if (1..=16).contains(&pad) && pad <= pt.len() && pt[pt.len() - pad..].iter().all(|&b| b == pad as u8) {
                pt.truncate(pt.len() - pad);
            }
            let mut out = pt;
            out.extend_from_slice(raw_data);
            out.extend(xor_data.iter().map(|b| b ^ xor_key));
            let (trimmed, _) = strip_container_footer(&out);
            Ok(trimmed)
        } else if magic == V1_MAGIC {
            let xor_key = self.xor_key_for(dat_path, None);
            Ok(data[22..].iter().map(|b| b ^ xor_key).collect())
        } else {
            for cand in [0x88u8, 0x30, 0xFF, 0xE9] {
                let out: Vec<u8> = data.iter().map(|b| b ^ cand).collect();
                if out.starts_with(&[0xFF, 0xD8, 0xFF]) || out.starts_with(b"\x89PNG") {
                    return Ok(out);
                }
            }
            Err(format!("无法识别的图片加密格式: {}", dat_path.display()))
        }
    }

    fn find_image_dat(&self, user: &str, md5: &str) -> Option<PathBuf> {
        let base = self.account_dir.join("msg").join("attach").join(md5_hex(user.as_bytes()));
        let mut best: Option<PathBuf> = None;
        fn walk(dir: &Path, md5: &str, best: &mut Option<PathBuf>) {
            let Ok(entries) = fs::read_dir(dir) else { return };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, md5, best);
                } else if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if name == format!("{}_h.dat", md5) {
                        *best = Some(p);
                        return;
                    }
                    if name == format!("{}.dat", md5) {
                        *best = Some(p);
                    } else if name == format!("{}_t.dat", md5) && best.is_none() {
                        *best = Some(p);
                    }
                }
            }
        }
        walk(&base, md5, &mut best);
        best
    }

    /// Download/decrypt an image message into raw image bytes.
    pub fn load_message_image(&self, user: &str, msg: &MessageRow) -> Result<Vec<u8>, String> {
        let mut text = String::from_utf8_lossy(&msg.packed_info_data).to_string();
        if text.trim().is_empty() {
            text = String::from_utf8_lossy(&msg.compress_content).to_string();
        }
        let md5 = RegexMd5::extract(&text).ok_or_else(|| "消息中未找到图片 md5".to_string())?;
        let dat = self.find_image_dat(user, &md5).ok_or_else(|| "本地未找到该图片缓存文件（可能尚未下载）".to_string())?;
        self.decrypt_image_file(&dat)
    }
}

type RegexMd5 = Md5RegexHelper;

struct Md5RegexHelper;
impl Md5RegexHelper {
    fn extract(text: &str) -> Option<String> {
        let re = regex::Regex::new(r"([0-9a-fA-F]{32})").ok()?;
        // Prefer packed_info_data style md5 attribute if present.
        if let Some(caps) = regex::Regex::new(r#"md5=\"([0-9a-fA-F]{32})\""#).ok()?.captures(text) {
            return Some(caps.get(1)?.as_str().to_lowercase());
        }
        re.captures(text).map(|c| c.get(1).unwrap().as_str().to_lowercase())
    }
}

fn friendly_content(content: &[u8], mtype: &str, compress_content: &[u8]) -> String {
    let placeholder = format!("[{}]", mtype);
    let text = decode_content_bytes(content, mtype);
    if !text.trim().is_empty() {
        return text;
    }
    if !compress_content.is_empty() {
        let alt = decode_content_bytes(compress_content, mtype);
        if alt != placeholder && !alt.trim().is_empty() {
            return alt;
        }
    }
    placeholder
}

fn decode_content_bytes(content: &[u8], mtype: &str) -> String {
    if content.is_empty() {
        return String::new();
    }
    if let Ok(text) = std::str::from_utf8(content) {
        let mut cleaned = text.trim().to_string();
        if content.windows(2).any(|w| w == b"\x01\x00") {
            if let Some(idx) = cleaned.find('\u{1}') {
                cleaned = cleaned[..idx].trim().to_string();
            }
        }
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    if content.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        if let Ok(decompressed) = zstd::stream::decode_all(content) {
            if let Ok(text) = String::from_utf8(decompressed) {
                let trimmed = text.trim().to_string();
                if !trimmed.is_empty() {
                    return trimmed;
                }
            }
        }
        if let Some(text) = extract_text_from_blob(content) {
            return text;
        }
    }
    if mtype == "图片" {
        let re = regex::bytes::Regex::new(r#"md5="([0-9a-fA-F]{32})""#).ok();
        if let Some(re) = re {
            if let Some(caps) = re.captures(content) {
                return format!("[图片 md5={}]", String::from_utf8_lossy(&caps[1]));
            }
        }
    }
    format!("[{}]", mtype)
}

fn looks_like_text(t: &str) -> bool {
    if t.is_empty() {
        return false;
    }
    let total = t.chars().count() as f64;
    let mut bad = 0usize;
    let mut printable = 0usize;
    for ch in t.chars() {
        if ch == '\n' || ch == '\r' || ch == '\t' {
            printable += 1;
            continue;
        }
        let c = ch as u32;
        let is_bad = c < 0x20 || (0x7F..=0x9F).contains(&c) || c == 0xFFFD;
        if is_bad {
            bad += 1;
        } else {
            printable += 1;
        }
    }
    printable as f64 / total >= 0.7 && bad as f64 / total <= 0.1
}

fn extract_text_from_blob(content: &[u8]) -> Option<String> {
    fn try_off(content: &[u8], off: usize) -> Option<String> {
        if off >= content.len() {
            return None;
        }
        let mut chunk = &content[off..];
        if let Some(pos) = chunk.windows(2).position(|w| w == b"\x01\x00") {
            chunk = &chunk[..pos];
        }
        let t = std::str::from_utf8(chunk).ok()?;
        let cleaned: String = t
            .chars()
            .filter(|c| !matches!(*c as u32, 0..=9 | 11 | 12 | 14..=31 | 127))
            .collect();
        let cleaned = cleaned.trim().to_string();
        if cleaned.is_empty() || !looks_like_text(&cleaned) {
            return None;
        }
        Some(cleaned)
    }
    if let Some(t) = try_off(content, 10) {
        return Some(t);
    }
    for off in 0..content.len().min(16) {
        if off == 10 {
            continue;
        }
        if let Some(t) = try_off(content, off) {
            return Some(t);
        }
    }
    None
}

fn decrypt_file(src: &Path, dst: &Path, key: &[u8], _replace: bool) -> Result<(), String> {
    let mut fin = fs::File::open(src).map_err(|e| e.to_string())?;
    if let Some(parent) = dst.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut fout = fs::File::create(dst).map_err(|e| e.to_string())?;
    let mut pgno = 1usize;
    loop {
        let mut page = vec![0u8; PAGE_SZ];
        let n = fin.read(&mut page).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        let pt = decrypt_page(key, &page, pgno)?;
        fout.write_all(&pt).map_err(|e| e.to_string())?;
        pgno += 1;
    }
    fout.flush().map_err(|e| e.to_string())?;
    Ok(())
}

fn merge_wal(dst: &Path, wal_path: &Path, key: &[u8], from_frame: usize) -> Result<i64, String> {
    let mut wal = fs::File::open(wal_path).map_err(|e| e.to_string())?;
    let mut header = [0u8; WAL_HEADER_SZ];
    wal.read_exact(&mut header).map_err(|e| e.to_string())?;
    let wal_salt = &header[16..24];
    let wal_size = wal.metadata().map(|m| m.len()).unwrap_or(0) as usize;
    if wal_size <= WAL_HEADER_SZ {
        return Ok(0);
    }
    let n = (wal_size - WAL_HEADER_SZ) / WAL_FRAME_SZ;
    let mut last_commit: Option<usize> = None;
    for i in from_frame..n {
        let offset = WAL_HEADER_SZ + i * WAL_FRAME_SZ;
        wal.seek(SeekFrom::Start(offset as u64)).map_err(|e| e.to_string())?;
        let mut frame_hdr = [0u8; 24];
        if wal.read_exact(&mut frame_hdr).is_err() {
            break;
        }
        let commit = u32::from_be_bytes([frame_hdr[4], frame_hdr[5], frame_hdr[6], frame_hdr[7]]);
        if &frame_hdr[8..16] == wal_salt && commit != 0 {
            last_commit = Some(i);
        }
    }
    let merge_end = last_commit.map(|x| x + 1).unwrap_or(n);
    let mut out = fs::OpenOptions::new().read(true).write(true).open(dst).map_err(|e| e.to_string())?;
    let mut max_pgno: u32 = 0;
    let mut last = from_frame as i64;
    for i in from_frame..merge_end {
        let offset = WAL_HEADER_SZ + i * WAL_FRAME_SZ;
        wal.seek(SeekFrom::Start(offset as u64)).map_err(|e| e.to_string())?;
        let mut frame_hdr = [0u8; 24];
        if wal.read_exact(&mut frame_hdr).is_err() {
            break;
        }
        let mut page = vec![0u8; PAGE_SZ];
        if wal.read_exact(&mut page).is_err() {
            break;
        }
        let pgno = u32::from_be_bytes([frame_hdr[0], frame_hdr[1], frame_hdr[2], frame_hdr[3]]);
        last = (i + 1) as i64;
        if &frame_hdr[8..16] != wal_salt {
            continue;
        }
        let pt = decrypt_page(key, &page, pgno as usize)?;
        if pgno == 1 {
            if key.len() == 48 {
                if pt.len() < PAGE_SZ || &pt[16..18] != b"\x01\x01" {
                    continue;
                }
            } else if &pt[..16] != b"SQLite format 3\0" {
                continue;
            }
        } else if ![0u8, 2, 5, 10, 13].contains(&pt[0]) {
            continue;
        }
        out.seek(SeekFrom::Start(((pgno as u64) - 1) * PAGE_SZ as u64)).map_err(|e| e.to_string())?;
        out.write_all(&pt).map_err(|e| e.to_string())?;
        max_pgno = max_pgno.max(pgno);
    }
    out.flush().map_err(|e| e.to_string())?;
    let db_size = out.metadata().map(|m| m.len() as usize).unwrap_or(0);
    let db_pages = ((db_size + PAGE_SZ - 1) / PAGE_SZ) as u32;
    let mut page1 = vec![0u8; PAGE_SZ];
    out.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    out.read_exact(&mut page1).map_err(|e| e.to_string())?;
    let hdr_pages = u32::from_be_bytes([page1[28], page1[29], page1[30], page1[31]]);
    let new_pages = hdr_pages.max(max_pgno).max(db_pages);
    if new_pages != hdr_pages {
        page1[28..32].copy_from_slice(&new_pages.to_be_bytes());
        out.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        out.write_all(&page1).map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
    }
    Ok(last)
}

fn check_sqlite_ok(path: &Path) -> bool {
    let Ok(conn) = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return false;
    };
    let mut stmt = match conn.prepare("PRAGMA quick_check") {
        Ok(s) => s,
        Err(_) => return false,
    };
    let mut rows = match stmt.query([]) {
        Ok(r) => r,
        Err(_) => return false,
    };
    let mut ok = false;
    while let Ok(Some(row)) = rows.next() {
        let s: String = row.get::<_, String>(0).unwrap_or_default();
        ok = s == "ok";
    }
    ok
}

fn aligned_aes_block_size(aes_size: usize) -> usize {
    if aes_size % 16 == 0 {
        aes_size + 16
    } else {
        aes_size + (16 - aes_size % 16)
    }
}

fn image_key_bytes(key: &str) -> Vec<u8> {
    let data = key.as_bytes();
    let mut out = data[..data.len().min(16)].to_vec();
    while out.len() < 16 {
        out.push(0);
    }
    out
}

fn jpeg_like(pt: &[u8]) -> bool {
    if pt.len() >= 3 && pt[..3] == [0xFF, 0xD8, 0xFF] {
        if pt.len() >= 10 && pt[3] == 0xE0 && &pt[5..10] == b"JFIF\0" {
            return true;
        }
        if pt.len() >= 10 && pt[3] == 0xE1 && &pt[5..10] == b"Exif\0\0" {
            return true;
        }
        if pt.len() >= 5 && [0xE0, 0xE1, 0xE2, 0xDB, 0xC0, 0xC2, 0xDA, 0xEE].contains(&pt[3]) && pt[4] == 0 {
            return true;
        }
        return false;
    }
    pt.starts_with(b"\x89PNG") || pt.starts_with(b"GIF8") || pt.starts_with(b"RIFF") || pt.starts_with(b"wxgf")
}

fn validate_image_key(key: &str, probe: &[u8]) -> bool {
    if probe.len() < 16 {
        return false;
    }
    let key_bytes = image_key_bytes(key);
    let Ok(pt) = aes_ecb_decrypt(&key_bytes, &probe[..16]) else {
        return false;
    };
    jpeg_like(&pt)
}

fn strip_container_footer(plain: &[u8]) -> (Vec<u8>, usize) {
    let marks: [(&[u8], &[u8]); 2] = [
        (b"\xff\xd8", b"\xff\xd9"),
        (b"\x89PNG\r\n\x1a\n", b"\x49\x45\x4e\x44\xae\x42\x60\x82"),
    ];
    for (soi, end) in marks {
        if plain.len() <= end.len() || !plain.starts_with(soi) {
            continue;
        }
        if plain.ends_with(end) {
            return (plain.to_vec(), 0);
        }
        if let Some(pos) = rfind_subslice(plain, end) {
            if pos > 0 && plain.len() - pos - end.len() <= 32 {
                return (plain[..pos + end.len()].to_vec(), plain.len() - pos - end.len());
            }
        }
    }
    (plain.to_vec(), 0)
}

fn rfind_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

#[allow(dead_code)]
fn _unused_derive(dword: u32, wxid: &str) -> (String, u8) {
    let xor_key = (dword & 0xFF) as u8;
    let digest = md5_hex(format!("{}{}", dword, wxid).as_bytes());
    (digest[..16].to_string(), xor_key)
}
