<div align="center">

# 🤖 WeChat-AI-AutoReply（个人 Fork 改造版）
### 微信 AI 主动聊天助手

**基于本地数据库直读与实时上下文的 PC 微信 AI 聊天工具**  
*SQLCipher 数据库直读消息 · Listener 实时监听 · 真实聊天上下文 · 白名单防火墙 · 回读数据库验真发送*

<p align="center">
  <img src="https://img.shields.io/badge/Version-v2.0.3%20fork--mod-brightgreen?style=flat-square" alt="Version">
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%7C%2011-0078D6?logo=windows&style=flat-square" alt="Platform">
  <img src="https://img.shields.io/badge/WeChat-4.x-07C160?logo=wechat&style=flat-square" alt="WeChat">
  <img src="https://img.shields.io/badge/Python-3.10%2B-3776AB?logo=python&style=flat-square" alt="Python">
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-AGPLv3-blue.svg?style=flat-square" alt="License">
  </a>
</p>

</div>

---

## 🎯 项目定位与改造说明

本项目是我基于 [WeChat-AI-AutoReply](https://github.com/Luofeng-Cloud/WeChat-AI-AutoReply) 的 **Fork 个人改造版**。

- **改造目标**：用来解决日常聊天问题，核心方式是让 AI **主动发起聊天**，通过主动找话题、关心对方等方式提升好友好感度；
- **与原项目的区别**：原项目定位是被动式的「收到消息 → AI 自动回复」工具，而本项目的目标是主动式聊天交互；
- **当前进度**：✅ 已落地「主动发起 · 草稿确认制」最小闭环：`proactive_engine.py` 负责硬规则闸门（免打扰 / 活跃时段 / 每日配额 / 冷却 / 未回复熔断）+ 记忆型由头出稿，生成结果只写入 `runtime/proactive/drafts.json` 形成待确认草稿，需在控制中心「主动聊天」页确认或改写后才发送，对方回复后自动复位状态并作废过期草稿。

> 后续迭代方向：对方活跃时段学习、好感信号（回复速度 / 字数比 / 是否反问）统计与频次自适应、多联系人并行。

---

## 🌟 现有基础能力（继承自上游）

- **🗄️ 本地数据库直读消息**  
  基于只读方式获取本机已登录微信 4.x 的 SQLCipher 4 数据库密钥并解密 `message_*.db` / `contact.db`，直接读取准确的消息文本、发送者、群成员名、时间与消息类型，不依赖易出错的聊天气泡 OCR。`Listener` 按数据库增量 `sort_seq` 轮询，每会话独立工作线程分发，不抢微信窗口焦点。

- **🧠 每次回复自动带入真实聊天上下文**  
  回复前自动从数据库读取该会话最近 N 条真实聊天记录（默认 20 条、最多 3000 字，可配置），包含双方消息，群聊带发送者名，重启后也不会丢失上下文。

- **📨 回读数据库验真发送**  
  发送使用 UIA 优先、坐标 + OCR 兜底驱动，并在发送后回读数据库确认新消息落库，避免重复发送与脱靶。

- **🛡️ 白名单硬核防火墙**  
  - 严格仅对**白名单内的指定好友/明确配置的群聊**触发；
  - 未显式加入白名单的群聊、服务号、订阅号、陌生人私聊一律拦截；
  - 同名联系人存在歧义时拒绝加入监听，发送前再次校验白名单与会话标识，杜绝串发。

- **🎨 现代双色卡片控制中心（纯 PySide6 UI）**  
  基于纯 **PySide6（LGPLv3）** 与自研 QSS/QPainter 组件库的桌面控制台，模块化拆分为控制台与实时监控、AI 引擎、聊天 Prompt、AI 解析、白名单防火墙、个人知识库与仿真测试沙盒 7 大页面；支持浅色/深色主题一键切换、平滑动效与非阻塞 Toast 提示。

- **🎭 聊天 Prompt · 我的档案 / 联系人档案与关键事件脉络**  
  支持按聊天场景维护多份「我的档案」（人设 Prompt + 场景基本信息 + 注意事项），并为每个好友/群聊绑定对应档案与 Skill；联系人档案记录专属人设、对方基本信息、注意事项与按时间排列的关键事件节点，由 AI 解析聊天记录自动总结完善，也可人工微调。

- **📚 本地个人知识库（Lightweight RAG）**  
  支持一键上传 `.txt` / `.md` / `.docx` / `.csv` / `.pdf` 文档或直接新建文本笔记。内置**双模式自适应检索**（小文档全量直通，大文档本地毫秒级 BM25 召回），上传即热生效，无额外向量 API 费用。

- **🖼️ 多模态识图（图片/表情包解密）**  
  支持从本地数据库解密的图片消息中提取图片/表情包并传给多模态视觉模型；语音消息当前以提示占位方式交给 AI 自然回应。

- **🌐 主流大模型无缝兼容**  
  原生支持 OpenAI 标准协议，可接入 **DeepSeek (V3/R1)**、**MiniMax**、**Qwen (通义千问)**、**Moonshot (Kimi)**、**智谱 GLM**、**ChatGPT (GPT-4o)** 等主流 API。

---

## 📊 架构机制对比

| 对比维度 | 传统 Hook / 内存注入 | 传统按键精灵 / 坐标点击 | 🤖 本项目 (数据库直读+回读验真) |
| :--- | :--- | :--- | :--- |
| **安全性** | ❌ 易被特征风控/封号 | ⚠️ 易点击漂移 | ✅ **只读解密本地数据库 + 白名单校验，零代码注入** |
| **识别准确率** | ⚠️ 协议易失效 | ❌ 截图 OCR 误差高 | ✅ **数据库直读文本/发送者/类型，无 OCR 气泡误差** |
| **上下文** | ❌ 需自行维护 | ❌ 仅当前屏幕 | ✅ **每次自动带入最近真实聊天记录，重启不丢失** |
| **防串发机制** | 依赖内存协议解析 | ❌ 极易错位串发 | ✅ **数据库 username 精确匹配 + 发送前白名单校验 + 回读验真** |
| **版本适应性** | 每次微信更新必须重写基址 | 依赖固定分辨率 | ✅ **已适配微信 4.2.1.11，双库提取失败可运行 doctor 排查** |

---

## 🚀 极简上手指南 (Quick Start)

### 源码运行与开发部署 (Run from Source)

#### 1. 克隆仓库
```bash
git clone https://github.com/yyues/WeChat-AI-AutoReply.git
cd WeChat-AI-AutoReply
```

#### 2. 安装依赖
> 请使用 **Python 3.10 ~ 3.12**（已在 3.12.14 验证）。如默认 `python` 版本过高，请先用 3.12 创建虚拟环境：
```bash
py -3.12 -m venv .venv
.venv\Scripts\activate
pip install -r requirements.txt
```
若直连 PyPI 出现 SSL 错误，可加国内镜像：`pip install -r requirements.txt -i https://pypi.tuna.tsinghua.edu.cn/simple`

> 首次启动前需确保 **PC 微信 4.x 已登录且运行中**，程序会只读扫描进程内存获取本地数据库密钥并缓存；可用 `.venv\Scripts\python.exe -m wechatauto doctor` 检查账号、数据库密钥与 UIA 控件树状态。

#### 3. 配置文件准备
复制配置模板文件：
```bash
copy wechat_config.example.json wechat_config_dev.json
```
在 `wechat_config_dev.json` 中配置您的 `api_key`、`api_base` 以及好友白名单 `whitelist`。

#### 4. 运行可视化控制中心
直接双击项目根目录的 `启动控制中心.bat` 即可启动（自动使用 `.venv` 中的 Python 3.12，无需手动激活环境）。

或在终端中执行：
```bash
.venv\Scripts\python.exe wechat_bot_gui_dev.py
```

---

## ⚙️ 核心配置说明 (`wechat_config_dev.json`)

```json
{
    "ai_engine": "openai_api",
    "openai_api": {
        "api_key": "sk-your-key-here",
        "api_base": "https://api.xiaomimimo.com/v1",
        "model": "mimo-v2.6-flash",
        "temperature": 0.7
    },
    "whitelist_mode": true,
    "whitelist": [
        "好友微信备注名A",
        "好友微信备注名B"
    ],
    "friend_personas": {
        "好友微信备注名A": "死党互损模式：说话幽默接地气、互怼开玩笑，绝不客套拘谨",
        "默认": "真人好友模式：语气随和、口语化、真诚得体"
    },
    "friend_skills": {
        "好友微信备注名A": ["goutoujunshi"]
    },
    "check_interval_seconds": 0.8,
    "reply_debounce_seconds": 0.8,
    "context_history_count": 20,
    "context_history_max_chars": 3000,
    "wechat_source": {
        "interval": 1.0,
        "resolve_refresh_seconds": 30.0
    },
    "prompt_preset": "🌟 真人日常 · 随和自然 (默认)"
}
```

> `context_history_count` 控制每次回复带入的最近真实聊天记录条数，`context_history_max_chars` 控制上下文最大字符数；`reply_debounce_seconds` 控制同一会话连发消息的聚合等待时间。

---

## 📁 仓库结构

```text
WeChat-AI-AutoReply/
├── wechat_ai_bot_dev.py          # 后台守护进程 (配置加载 + AI 回复生成 + 数据库引擎调度)
├── proactive_engine.py           # 主动发起引擎 (硬规则闸门 + 草稿确认制 + 回复复位与状态记账)
├── wechat_db_engine.py           # 数据库直读消息引擎 (Listener 监听 + 真实上下文 + 回读验真发送)
├── wechat_bot_gui_dev.py         # 现代化控制中心 GUI (纯 PySide6 原创现代卡片 UI + 实时日志 + 知识库 + 沙盒)
├── ui/                           # 自研纯 PySide6 主题、图标、组件、页面与弹窗 (theme.py / icons.py / widgets.py / pages.py / dialogs.py)
├── knowledge_base.py             # 轻量级本地个人知识库引擎 (多格式解析 + 直通/BM25 双模式检索)
├── media_vision.py               # 图片压缩编码、感知哈希与多模态请求构造工具
├── kill_wechat_bot_dev.py        # 安全进程清理终结脚本 (精准定向关闭守护)
├── wechat_config.example.json    # 通用脱敏配置文件模板
├── requirements.txt              # Python 依赖清单
├── .gitignore                    # 排除规则 (严防私密配置、知识库与日志外泄)
├── LICENSE                       # GNU AGPL-3.0 开源许可证
└── README.md                     # 项目说明文档
```

---

## 🔗 Fork 信息

- **本项目（Fork 仓库）**：https://github.com/yyues/WeChat-AI-AutoReply
- **上游原项目**：https://github.com/Luofeng-Cloud/WeChat-AI-AutoReply
- 本仓库保留上游项目的全部基础能力与 AGPL-3.0 开源协议，后续改造改动将在此基础上进行。

---

## ⚠️ 免责声明 (Disclaimer)

1. 本项目仅供技术交流与个人本机数据自动化学习研究使用；
2. 本项目仅读取本人已登录设备上的本地数据库，不提供绕过登录、验证码或未授权访问他人数据的能力；发送依赖 Windows UIA/OCR 自动化，使用时请保持微信窗口可用并遵守微信使用规范；
3. 请合理配置并使用自动化助手，使用者须自行承担使用过程中的相关法律与合规责任。

---

## 📄 开源许可证 (License)

本项目基于 [GNU Affero General Public License v3.0 (AGPL-3.0)](LICENSE) 许可协议开源。
