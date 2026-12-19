//! Application paths. Mirrors the Python behavior: when packaged the workspace is
//! the executable directory, otherwise the current working directory (the repo root).

use std::path::PathBuf;
use std::sync::OnceLock;

static WORKSPACE: OnceLock<PathBuf> = OnceLock::new();

pub fn init_workspace(dir: PathBuf) {
    let _ = WORKSPACE.set(dir);
}

pub fn workspace_dir() -> PathBuf {
    if let Some(dir) = WORKSPACE.get() {
        return dir.clone();
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            // Packaged app: config lives next to the executable.
            if parent.join("wechat_config_dev.json").exists() || parent.join("ui_web").join("dist").is_dir() {
                return parent.to_path_buf();
            }
            // Dev build under rust/target/{debug,release}: walk up to the repo root.
            let mut cur = parent.to_path_buf();
            for _ in 0..5 {
                if cur.join("wechat_config_dev.json").exists() || cur.join("ui_web").join("package.json").exists() {
                    return cur;
                }
                if !cur.pop() {
                    break;
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("wechat_config_dev.json").exists() || cwd.join("ui_web").join("package.json").exists() {
            return cwd;
        }
        if cwd.file_name().and_then(|s| s.to_str()) == Some("rust") {
            if let Some(parent) = cwd.parent() {
                return parent.to_path_buf();
            }
        }
        return cwd;
    }
    PathBuf::from(".")
}

pub fn config_file() -> PathBuf {
    workspace_dir().join("wechat_config_dev.json")
}

pub fn config_example_file() -> PathBuf {
    workspace_dir().join("wechat_config.example.json")
}

pub fn log_file() -> PathBuf {
    workspace_dir().join("wechat_bot_dev.log")
}

pub fn pid_file() -> PathBuf {
    workspace_dir().join("wechat_bot_dev.pid")
}

pub fn knowledge_base_dir() -> PathBuf {
    workspace_dir().join("knowledge_base")
}

pub fn knowledge_base_files_dir() -> PathBuf {
    knowledge_base_dir().join("files")
}

pub fn knowledge_base_index_file() -> PathBuf {
    knowledge_base_dir().join("kb_index.json")
}

pub fn proactive_config_dir() -> PathBuf {
    workspace_dir().join("proactive")
}

pub fn proactive_settings_file() -> PathBuf {
    proactive_config_dir().join("settings.md")
}

pub fn proactive_contacts_dir() -> PathBuf {
    proactive_config_dir().join("contacts")
}

pub fn runtime_proactive_dir() -> PathBuf {
    workspace_dir().join("runtime").join("proactive")
}

pub fn proactive_state_file() -> PathBuf {
    runtime_proactive_dir().join("state.json")
}

pub fn proactive_drafts_file() -> PathBuf {
    runtime_proactive_dir().join("drafts.json")
}

pub fn proactive_commands_dir() -> PathBuf {
    runtime_proactive_dir().join("commands")
}

pub fn skills_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![workspace_dir().join("skills")];
    if let Ok(home) = std::env::var("USERPROFILE") {
        dirs.push(PathBuf::from(home).join(".agents").join("skills"));
    }
    dirs
}

pub fn analyze_checkpoint_file() -> PathBuf {
    workspace_dir().join(".chat_analyze_checkpoint.json")
}

pub fn batch_report_file() -> PathBuf {
    workspace_dir().join(".chat_batch_analyze_report.json")
}

pub fn ui_dist_dir() -> PathBuf {
    workspace_dir().join("ui_web").join("dist")
}

pub fn stickers_dir() -> PathBuf {
    workspace_dir().join("stickers")
}

pub fn stickers_files_dir() -> PathBuf {
    stickers_dir().join("files")
}

pub fn stickers_index_file() -> PathBuf {
    stickers_dir().join("index.json")
}

pub fn stickers_state_file() -> PathBuf {
    workspace_dir().join("runtime").join("stickers_state.json")
}
