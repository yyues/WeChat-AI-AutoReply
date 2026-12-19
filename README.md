# WeChat AI AutoReply（Rust / Tauri 桌面版）

基于本地数据库直读的 PC 微信 AI 聊天助手：Rust 后端负责控制中心 API、知识库、聊天分析与主动聊天；Tauri 桌面壳加载 React 控制中心界面。

## 目录结构

| 路径 | 说明 |
| :--- | :--- |
| `rust/` | Rust 后端与 Tauri 桌面程序 |
| `ui_web/` | React + Ant Design 控制中心前端 |
| `packaging/` | 构建脚本（PowerShell / BAT） |
| `start.bat` | 启动桌面程序 |
| `build.bat` | 一键构建并输出到 `dist\WeChatAI` |
| `wechat_config.example.json` | 配置模板（复制为 `wechat_config_dev.json` 使用） |
| `knowledge_base/`、`runtime/` | 运行时数据目录（自动生成） |
| `skills/` | 内置技能目录（`<技能名>/SKILL.md`） |

## 环境要求

- Windows 10 / 11（已安装 WebView2 Runtime）
- 已登录并保持运行的 PC 微信 4.x
- Rust 工具链（`rustup`，MSVC 目标）
- Node.js / npm（仅首次构建前端需要）

## 快速开始

1. 将 `wechat_config.example.json` 复制为 `wechat_config_dev.json`，填写 API Key、接口地址、模型和白名单。
2. 双击 `start.bat`。
   - 若尚未构建，会自动构建 `ui_web` 并执行 `cargo run`。
   - 已构建过时直接启动 `rust\target\release` 或 `rust\target\debug` 下的可执行文件。

也可以手动运行：

```powershell
cd rust

# 桌面版（Tauri 窗口）
cargo run

# 仅后端 + 静态页面（浏览器打开 http://127.0.0.1:8765）
cargo run -- --serve --port 8765

# 单独运行后台守护进程（也可由界面启动）
cargo run -- --bot
```

## 构建发布

双击根目录 `build.bat`，或执行：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File packaging\build.ps1
```

可选参数：

- `-SkipFrontend`：跳过 `npm run build`
- `-SkipRust`：跳过 `cargo build --release`

输出位于 `dist\WeChatAI`，包含：

- `wechat-ai-autoreply.exe`
- `ui_web\dist`
- `skills`、`wechat_config.example.json`、`wechat_proactive_ai.ico`

首次运行前将目录内的 `wechat_config.example.json` 复制为 `wechat_config_dev.json` 并填写配置。

## 主要功能

- **微信数据库直读**：SQLCipher 解密、WAL 合并、密钥缓存/内存扫描、会话与消息读取、图片 `.dat` 解密
- **AI 自动回复**：OpenAI 兼容接口、多模态图片、真实聊天上下文、防抖合并、主动聊天草稿确认制
- **知识库**：TXT / Markdown / CSV / DOCX / PDF 导入、笔记、小文档直通与 BM25 检索
- **档案与规则**：我的档案、联系人档案、群成员档案、自定义回复规则与预览
- **控制中心**：白名单/黑名单、好友与群聊候选同步、AI 引擎配置、实时日志/状态、聊天记录解析与批量解析、沙盒测试
- **窗口与发送**：微信离屏/召回、PrintWindow 截图、Windows 系统 OCR 标题校验、剪贴板粘贴与绿气泡差分验证

## 说明

- 发送链路使用 Windows 自带 OCR 识别标题与侧栏，需要系统安装中文 OCR 语言包（中文版 Windows 默认具备）。
- 配置、知识库、草稿与日志均保存在程序工作目录，请勿提交 `wechat_config_dev.json`。
