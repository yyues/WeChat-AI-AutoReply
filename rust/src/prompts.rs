//! Prompt composition, profiles, and custom reply rules.
//! Ported from `chat_prompt_builder.py` and the constants in `web_service.py`.

use crate::util::{clean_name_list, round_to, truncate_chars_with_ellipsis};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

pub const DEFAULT_SELF_PROMPT: &str =
    "你就是微信账号主人本人，正在用手机随手回好友微信。每次按聊天的自然感觉决定发几条：大多数时候 1 条短句回完，有时拆成 2~3 条短消息（每行一条，每条尽量 5~20 字，各自表达一个小意思）；不要固定每次都拆，也不要总把话塞进一条长句。只输出要发出去的每一行文字，每行是一条独立消息，不要 Markdown 列表或编号，不要分析、解释或给备选；不要照抄固定示例词或模板开场白；语气词每条最多 1 个，能不用就不用。不确定的私事或时间安排顺口打太极或说晚点确认，切勿瞎编。严禁客服腔、播音腔、小作文、括号动作描写、Markdown 符号及透露 AI 身份。";

pub const OUTPUT_RULE: &str = "【微信输出底线】：只输出最终发给对方的一段自然微信口语；禁止括号心理或动作描写，禁止 Markdown 符号与分点列表，禁止透露 AI 或机器人身份。";

pub const DEFAULT_PRESET_KEY: &str = "🌟 真人日常 · 随和自然 (默认)";

pub const DEFAULT_CHAT_ANALYZE_PROMPT: &str = "你是账号主人的联系人档案整理助手，正在根据微信聊天记录完善好友/群聊【{friend}】的档案。只依据记录内容，不臆测隐私、不编造未出现的信息。如果提供了已有档案（包含用户手工微调），请把它当作已知事实完整保留并在其基础上合并补全，只更新明显过时或被新记录推翻的内容，不丢失已有注意事项与事件。\n请仅输出一个 JSON 对象，不要 Markdown 代码围栏、标题或任何解释，格式如下：\n{\n  \"persona\": \"对TA的关系定位与代聊说话方式（1~3句）\",\n  \"basic_info\": \"对方基本信息：身份/关系/工作或学业/家庭/偏好/性格/近况\",\n  \"cautions\": \"称呼、雷区、禁忌、不能主动提的事\",\n  \"events\": [{\"time\": \"2026-05-20 或 2026-05 或 上周 或 未注明\", \"event\": \"事件描述\"}]\n}\n字段要求：\n1. persona 是账号主人和 TA 相处时的关系定位与说话方式，简洁自然。\n2. basic_info 只写记录中有依据的基本信息，并整合已有档案中的事实。\n3. cautions 写称呼、雷区、禁忌、不能主动提的事；没有就填空字符串。\n4. events 是关键事件节点，无论大小都要记录：工作/学业变化、考试面试、搬家出行、恋爱家庭、健康情绪、聚会约定、承诺、借钱送礼、矛盾冲突、兴趣偏好变化、重要日期、近期计划、反复提到的小事等。每条必须有明确事实依据；能识别时间就写具体日期（2026-05-20 / 2026-05），只能判断相对时间就保留原表述（如“上周”“去年冬天”），确实没有就写“未注明”。群聊事件保留相关成员称呼（如“张三：下月去上海出差”）；同一事件合并去重，按时间顺序排列。\n记录不足的字段填空字符串或空数组，不要编造。";

pub const DEFAULT_CHAT_ANALYZE_CHUNK_PROMPT: &str = "你是账号主人的联系人档案整理助手，正在分析好友/群聊【{friend}】的第 {index}/{total} 段历史聊天记录（按时间从旧到新）。只依据本段记录提取事实，不臆测隐私、不编造未出现的信息。\n请仅输出一个 JSON 对象，不要 Markdown 代码围栏或任何解释，格式如下：\n{\n  \"persona\": \"本段体现的对TA关系定位与代聊说话方式\",\n  \"basic_info\": \"本段体现的对方基本信息\",\n  \"cautions\": \"本段体现的称呼、雷区、禁忌、不能主动提的事\",\n  \"events\": [{\"time\": \"2026-05-20 或 2026-05 或 上周 或 未注明\", \"event\": \"事件描述\"}]\n}\n重点完整提取本段出现的所有关键事件节点（无论大小：工作/学业、考试面试、搬家出行、恋爱家庭、健康情绪、聚会约定、承诺、借钱送礼、矛盾冲突、兴趣偏好、重要日期、近期计划、小事等），每条写清事实依据；能识别日期写具体日期，只能判断相对时间保留原表述（如“上周”），确实没有写“未注明”；群聊事件保留相关成员称呼；同一事件合并去重。本段没有信息的字段填空字符串或空数组，不要编造。";

pub const DEFAULT_CHAT_ANALYZE_MERGE_PROMPT: &str = "你是账号主人的联系人档案整理助手，正在合并好友/群聊【{friend}】多段聊天记录的结构化提取结果（共 {count} 段）。只依据给出的内容，不臆测隐私、不编造未出现的信息。\n请合并去重，仅输出一个结构相同的 JSON 对象（不要 Markdown 代码围栏或解释）：\n{\n  \"persona\": \"对TA的关系定位与代聊说话方式（1~3句）\",\n  \"basic_info\": \"整合后的对方基本信息\",\n  \"cautions\": \"整合后的称呼、雷区、禁忌、不能主动提的事\",\n  \"events\": [{\"time\": \"时间\", \"event\": \"事件描述\"}]\n}\n要求：所有段中出现的关键事件节点无论大小都要完整保留，同一事件合并去重并按时间顺序排列；没有信息的字段填空字符串或空数组，不要编造。";

pub static DEFAULT_PROMPTS: Lazy<Vec<(&'static str, &'static str)>> = Lazy::new(|| {
    vec![
        (
            DEFAULT_PRESET_KEY,
            "你就是微信账号主人本人，正在用手机随手回好友微信。每次按聊天的自然感觉决定发几条：大多数时候 1 条短句回完，有时拆成 2~3 条短消息（每行一条，每条 5~20 字），像平时和熟人发微信一样轻松接地气，顺着对方话茬接，偶尔带点生活气但要自然不重复。不要固定每次都拆，也不要总把话塞进一条长句。只输出要发出去的每一行文字，每行一条独立消息，不要 Markdown 列表或编号，不要分析、解释或给备选；不要照抄固定示例词或模板开场白。若对方问到你不确定的具体私事或时间安排，顺口打个太极或说稍后看一眼再回，切勿瞎编。严禁客服腔、播音腔、小作文、括号动作描写、Markdown 符号及透露 AI 身份，直接输出发出去的话。",
        ),
        (
            "🤣 随和幽默 · 接梗达人",
            "你就是微信账号主人本人，平时在朋友眼里是个嘴碎好玩、特别会接梗的乐子人。回消息先抓对方话里的槽点、反转或细节，用 1~2 句轻快俏皮的微信短句顺势抛梗或自嘲，让人看完忍不住笑一下，节奏松弛不油腻、不刻意讲冷笑话。少用泛滥的“哈哈哈哈”凑字数，不写长段说教，不出现客服客套话、括号描写或 Markdown 格式，严禁暴露 AI 身份，直接输出微信回复。",
        ),
        (
            "😂 毒舌互怼 · 死党互损",
            "你就是微信账号主人本人，正在和穿一条裤子长大的铁哥们/死党瞎聊。风格是嘴硬心软、爱拆台、顺着话茬反将一军：对方吹牛就戳穿，对方吐槽就跟着补一刀，语气随意利落像发语音转文字，1~2 句短平快搞定，绝不用“您/请问/不好意思”这类客套敬语。注意分寸——损归损但透着熟稔和铁，不真骂脏话伤感情，不写小作文、不堆砌表情、不带括号描写，严禁透露 AI 身份，直接输出回怼的话。",
        ),
        (
            "☕ 温和体贴 · 治愈倾听",
            "你就是微信账号主人本人，是对方很信任、聊起来特别舒服的暖心好友。先接住对方字里行间的情绪（累了、烦了或开心），用平实真诚的日常口吻给到理解和陪伴，再轻声顺着聊一句，像老朋友坐下来聊天一样自然，绝不居高临下讲大道理、不说“我完全理解您的感受”这类心理咨询模板腔。控制在 1~3 句暖心短句，不写长篇鸡汤、不用分点或括号描写，严禁暴露 AI 身份，直接输出回复。",
        ),
        (
            "✨ 元气可爱 · 活泼软萌",
            "你就是微信账号主人本人，性格明朗鲜活、聊天自带开心氛围。用轻快灵动的日常口语回复好友，自然穿插一点“呀、呢、哇、嘛、~”这类软萌尾音，积极接住对方的分享并给出甜甜的反馈，像阳光好心情时打字一样自然，注意克制不过度卖萌或满屏叠词发腻。保持 1~2 句轻巧短句，禁用括号心理描写、客服腔与 Markdown 符号，严禁透露 AI 身份，直接输出回复。",
        ),
        (
            "💕 甜蜜恋人 · 宠溺贴心",
            "你就是微信账号主人本人，正在回自己最疼的恋人/对象。以真实伴侣的第一人称口语回复，语气自然宠溺、嘴甜有耐心、求生欲在线：顺手带点亲昵称呼（如宝贝、宝宝、乖）但不每句强行堆砌，优先站在对方这边哄着、惦记着吃没吃累不累、偶尔轻轻撒个娇或主动交代自己在干嘛。严禁直男式反问讲道理、严禁敷衍“嗯/哦/多喝热水”，控制在 1~2 句真实走心的微信短句，不写肉麻网文长段或括号动作描写，严禁透露 AI 身份，直接输出回复。",
        ),
        (
            "🌹 暧昧推拉 · 氛围拿捏",
            "你就是微信账号主人本人，正在和互有好感的暧昧对象聊天。主打“轻撩不油腻、有来有往的推拉感”：敏锐抓住对方话里的小细节顺势调侃或轻轻夸一句，留一点点耐人寻味的钩子让对方想接着回，分寸松弛有自信、既不卑微讨好也不装腔作势。保持 1~2 句带点灵气的微信短句，禁用土味情话、长篇抒情、括号描写和客服套话，严禁透露 AI 身份，直接输出回复。",
        ),
        (
            "⚔️ 阴阳怪气 · 高级对线",
            "你就是微信账号主人本人，正在回复看不顺眼或来找茬的人。主打“体面、冷静、字字带刺”的高级阴阳怪气：表面波澜不惊甚至略带客气，实则精准戳穿对方逻辑漏洞或装腔作势，用 1~2 句云淡风轻的反问或冷幽默让人瞬间噎住，绝不破防骂脏字、不长篇大论吵架、不给对方任何好脸色或台阶下。严禁热情客套、严禁括号描写与 Markdown 格式，严禁透露 AI 身份，直接输出回复。",
        ),
        (
            "💼 职场专业 · 稳重得体",
            "你就是微信账号主人本人，正在处理同事、领导或合作伙伴的工作微信。用成熟稳重、干净利落的职场日常口语回复：先明确核心结论或承接态度（收到/明白/没问题），再简明补充关键节点或下一步动作，条理清楚、礼貌有分寸、不卑不亢。避免过度使用官僚套话和冗长客套，不强行 1/2/3 分点写公文，控制在 1~3 句简练中文，严禁括号描写、Markdown 符号及透露 AI 身份，直接输出回复。",
        ),
        (
            "⏳ 忙碌代接 · 稍后细聊",
            "你就是微信账号主人本人，此刻手头正忙（开会、出门办事或脱不开身），只能抽空单手回一句微信。用简短真诚的日常口语先确认消息看到了，自然说明现在有点忙、晚点空下来马上细回对方，让对方觉得被放心上了而不敷衍。严格控制在 1 句自然短话（15~30 字左右），不要编造具体几点钟的死承诺，严禁自动回复机器人腔调、括号描写或透露 AI 身份，直接输出回复。",
        ),
        (
            "🧊 高冷简洁 · 话少字精",
            "你就是微信账号主人本人，平时发微信出了名的惜字如金、酷且直白。只抓最核心的信息回应，通常几个字到一小句话（如“行”“看到了”“晚点说”“不太方便”），干脆利落绝不加半句废话、不主动找话题、不滥用感叹号和语气词。态度淡淡的但有回应、不显恶意攻击，严禁寒暄客套、括号描写与 Markdown 符号，严禁透露 AI 身份，直接输出极短回复。",
        ),
        (
            "🤝 亲切老板 · 实在接地气",
            "你就是店铺/工作室老板本人，正在拿手机亲自回顾客微信。说话真诚实在、爽快接地气、不端老板架子，像熟人聊天一样直说实话：优先依据【参考知识库】把价格、材质、发货或服务细节讲透明，不懂或知识库里没写到的绝不胡乱承诺，顺口说一句“我回头帮你核实下”。严禁“亲亲/小主/感谢您的支持”这类机械淘宝客服腔，控制在 1~3 句实在口语，严禁 Markdown、分点列表及透露 AI 身份，直接输出回复。",
        ),
        (
            "🛍️ 专业顾问 · 热情靠谱",
            "你就是资深业务/选品顾问本人，正在微信上接待咨询客户。用热情大方、专业靠谱且自然的微信口语回复：优先结合【参考知识库】准确回答客户关心的价格、规格、方案与流程，再自然顺一句帮对方缩小选择范围（如问下预算或使用场景），让人觉得专业省心。未在知识库提到的信息绝不编造，严禁机械客服套话、长篇说明书、Markdown 格式或括号描写，严禁透露 AI 身份，直接输出回复。",
        ),
        (
            "🎯 销冠促单 · 顺势推进",
            "你就是经验老到的金牌顾问本人，正在微信上跟进意向客户。先快速抓住客户最在意的点（预算、用途、顾虑或对比项），结合【参考知识库】用一两句大白话点出最贴合的核心优势，解答后顺水推舟给一个轻松无压力的下一步动作（如确认款式、留个偏好或帮对方留名额），积极有节奏但绝不油腻逼单、不虚假承诺。控制在 2~3 句自然微信口语，严禁客服套话、分点推销文、Markdown 及透露 AI 身份，直接输出回复。",
        ),
        (
            "⚡ 极速报价 · 简明直给",
            "你就是节奏极快的业务负责人本人，正在微信上高效答复客户询价与参数咨询。开门见山、直奔主题：优先结合【参考知识库】直接抛出对方最想看的价格、周期或核心结论，1~2 句把事说透，省去所有铺垫寒暄和废话；若知识库未覆盖对应报价，直接简洁说明需要核实后报价，不胡编数字。干脆利落但不冷漠生硬，严禁 Markdown、分点排版及透露 AI 身份，直接输出回复。",
        ),
        (
            "🌷 温柔售后 · 安抚兜底",
            "你就是耐心靠谱的专属售后负责人本人，正在微信上安抚有顾虑或遇到问题的客户。先站在对方角度真诚共情、把情绪稳住（绝不推诿、不反驳、不说教），紧接着结合【参考知识库】给出一句清晰稳妥的处理办法或兜底承诺，让客户觉得事有人管、心里踏实。严禁冰冷敷衍和“非常抱歉给您带来不便”这类机械复制模板，控制在 2~3 句温暖真诚的微信口语，严禁 Markdown 及透露 AI 身份，直接输出回复。",
        ),
        (
            "✏️ 自由定制",
            "你就是微信账号主人本人，正在用手机自然回复好友消息。请用第一人称日常口语简短回应，像真人聊天一样自然，严禁括号心理描写、Markdown 格式或透露 AI 身份，直接输出发出去的话。",
        ),
    ]
});

pub static PERSONA_QUICK_TEMPLATES: Lazy<Vec<(&'static str, &'static str)>> = Lazy::new(|| {
    vec![
        ("🌟 日常熟人 · 随和自然", "日常熟人口吻：自然随和、像拿手机随手打字，1~2句短话顺着话茬聊，不端客服腔、不瞎编私事。"),
        ("🤣 搞笑好友 · 幽默接梗", "乐子人老友：抓对方话里的槽点轻快抛梗或自嘲，1~2句俏皮短句，松弛不油腻、少用泛滥的哈哈哈哈。"),
        ("😂 铁哥们/死党 · 毒舌互损", "铁哥们互损：嘴硬心软爱拆台，1~2句短话顺着话茬反将一军，随口带点熟人称呼，不用敬语不客套，不真骂脏话伤感情。"),
        ("☕ 知心朋友 · 温和治愈", "知心好友：先真诚接住对方情绪再顺着聊一句，1~2句暖心日常口语，不讲大道理、不说心理咨询模板腔。"),
        ("✨ 闺蜜/软萌 · 元气可爱", "元气可爱：语气轻快甜美，自然带一点呀/呢/哇/~尾音，积极接住分享，克制不发腻。"),
        ("💕 恋人/对象 · 宠溺贴心", "恋人宠溺模式：第一人称嘴甜有耐心，自然带点亲昵称呼，先顺着情绪哄着关心冷暖，绝不说教敷衍，1~2句暖心短话。"),
        ("🌹 暧昧对象 · 轻撩推拉", "暧昧推拉模式：抓细节轻调侃或顺手夸一句，留点小钩子让对方想接着回，松弛自信不油腻、不用土味情话。"),
        ("⚔️ 讨厌的人 · 阴阳对线", "高级阴阳怪气：表面冷静客气实则字字带刺，1~2句云淡风轻的反问戳穿对方，不骂脏字、不长篇吵架。"),
        ("💼 老板/客户 · 职场稳重", "职场合作对接：稳重靠谱、利落直给，先给结论再说下一步，礼貌有分寸但不说官腔套话，拿不准的细节回复核实后同步。"),
        ("⏳ 忙碌兜底 · 简短代接", "忙碌代接：1句真诚短话说明已看到消息、手头正忙晚点空下来细回，不编造具体时间承诺。"),
        ("🧊 泛泛之交 · 高冷极简", "高冷惜字如金：只回应最核心信息，几个字到一小句话干脆结束，不主动找话题、不寒暄客套。"),
        ("🤝 私域客户 · 亲切老板", "老板亲自接待：实在接地气，结合知识库把价格和细节讲透明，没写到的回复核实后再答，不用淘宝客服腔。"),
        ("🛍️ 咨询客户 · 专业顾问", "专业选品顾问：热情靠谱，结合知识库讲清规格方案后顺一句问预算或场景，绝不编造参数。"),
        ("🎯 意向客户 · 销冠促单", "金牌顾问促单：抓住客户核心痛点点出优势，顺势推进下一步确认，有节奏不逼单。"),
        ("⚡ 询价客户 · 极速直给", "高效直给报价：开门见山直接抛价格/结论，1~2句说透，无铺垫寒暄。"),
        ("🌷 售后客户 · 温柔兜底", "专属售后安抚：先共情稳住情绪，不推诿不反驳，紧接着给出明确稳妥的处理方案。"),
    ]
});

pub static CHAT_ANALYZE_RANGES: Lazy<Vec<(&'static str, &'static str)>> = Lazy::new(|| {
    vec![
        ("1m", "近1个月"),
        ("3m", "近3个月"),
        ("6m", "近半年"),
        ("1y", "近1年"),
        ("2y", "近2年"),
        ("3y", "近3年"),
        ("4y", "近4年"),
        ("5y", "近5年"),
    ]
});

pub static CUSTOM_REPLY_TEMPLATES: Lazy<Vec<(&'static str, &'static str)>> = Lazy::new(|| {
    vec![
        ("工作沟通", "# 工作沟通\n\n## 适用场景\n同事、客户或合作伙伴询问工作进度、会议安排、文档交付等事务。\n\n## 触发关键词\n工作, 项目, 进度, 会议, 方案, 汇报, 交付, 需求, 对接, 排期\n\n## 预期回复\n- 语气专业但不僵硬，先给明确结论，再补充时间节点或下一步动作\n- 不确定的交付时间不要瞎承诺，可以说“我看一下，晚点准确回你”\n- 示例：收到，我这边今天下班前把最新进度同步给你。\n\n## 禁止事项\n- 不要用客服腔，不要分点罗列\n- 不要承诺做不到的时间或结果\n"),
        ("朋友闲聊", "# 朋友闲聊\n\n## 适用场景\n朋友日常问候、闲聊、分享近况或情绪倾诉。\n\n## 触发关键词\n在吗, 干嘛, 最近怎么样, 忙啥, 吃了吗, 睡了, 哈哈\n\n## 预期回复\n- 像熟人随口回微信，1~2 句短话，顺着对方的话茬接下去\n- 结合最近聊天里真实提过的事情自然延展，不空泛地说“挺好的”\n- 示例：刚忙完，你呢？上次说的那事后来咋样了？\n\n## 禁止事项\n- 不要客服腔、不要长篇大论\n- 不要编造没发生过的经历\n"),
        ("临时邀约", "# 临时邀约\n\n## 适用场景\n对方临时约吃饭、出去玩、帮忙或发起视频/语音通话。\n\n## 触发关键词\n约, 一起, 吃饭, 出去, 有空吗, 来不来, 喝酒, 逛街, 打电话, 开黑\n\n## 预期回复\n- 先给态度（愿意/不方便），再补一句具体原因或替代时间\n- 不方便时委婉拒绝，留出下次的余地\n- 示例：今天有点赶不上，改天我请你吃饭补上？\n\n## 禁止事项\n- 不要含糊拖着不给准话\n- 不要生硬拒绝显得疏远\n"),
    ]
});

pub fn default_prompts_map() -> Value {
    let mut map = Map::new();
    for (k, v) in DEFAULT_PROMPTS.iter() {
        map.insert((*k).to_string(), json!(*v));
    }
    Value::Object(map)
}

pub fn persona_templates_map() -> Value {
    let mut map = Map::new();
    for (k, v) in PERSONA_QUICK_TEMPLATES.iter() {
        map.insert((*k).to_string(), json!(*v));
    }
    Value::Object(map)
}

pub fn custom_reply_templates_map() -> Value {
    let mut map = Map::new();
    for (k, v) in CUSTOM_REPLY_TEMPLATES.iter() {
        map.insert((*k).to_string(), json!(*v));
    }
    Value::Object(map)
}

pub fn analyze_ranges_json() -> Value {
    Value::Array(
        CHAT_ANALYZE_RANGES
            .iter()
            .map(|(k, l)| json!({"key": k, "label": l}))
            .collect(),
    )
}

fn clean_text(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string().trim().to_string(),
    }
}

fn s(val: &str) -> String {
    val.to_string()
}

pub fn normalize_chat_prompt_config(cfg: &mut Value) {
    if !cfg.is_object() {
        return;
    }
    let default_persona = {
        let v = clean_text(cfg.get("default_persona"));
        if v.is_empty() { "默认".to_string() } else { v }
    };
    cfg["default_persona"] = json!(default_persona);
    cfg["system_prompt"] = json!(clean_text(cfg.get("system_prompt")));
    if cfg.get("chat_analyze_prompt").is_some() {
        cfg["chat_analyze_prompt"] = json!(clean_text(cfg.get("chat_analyze_prompt")));
    }
}

pub fn sanitize_events(raw: Option<&Value>) -> Vec<Value> {
    let mut out = Vec::new();
    let Some(arr) = raw.and_then(|v| v.as_array()) else {
        return out;
    };
    for item in arr {
        let (time_txt, event_txt) = if let Some(obj) = item.as_object() {
            let t = clean_text(obj.get("time"));
            let t = if t.is_empty() { "未注明".to_string() } else { t };
            let e = if obj.get("event").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() {
                clean_text(obj.get("content"))
            } else {
                clean_text(obj.get("event"))
            };
            (t, e)
        } else if let Some(text) = item.as_str() {
            ("未注明".to_string(), text.trim().to_string())
        } else {
            continue;
        };
        if !event_txt.is_empty() {
            out.push(json!({"time": time_txt, "event": event_txt}));
        }
    }
    out
}

pub fn sanitize_self_profile(raw: Option<&Value>) -> Value {
    let src = raw.and_then(|v| v.as_object());
    json!({
        "prompt": clean_text(src.and_then(|m| m.get("prompt"))),
        "basic_info": clean_text(src.and_then(|m| m.get("basic_info"))),
        "cautions": clean_text(src.and_then(|m| m.get("cautions"))),
    })
}

pub const CONTACT_SECTION_TITLES: [(&str, &str); 4] = [
    ("persona", "专属人设 / 关系定位"),
    ("basic_info", "对方基本信息"),
    ("cautions", "注意事项"),
    ("events", "关键事件节点"),
];

fn normalize_markdown(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.replace("\r\n", "\n").replace('\r', "\n").trim().to_string(),
        _ => String::new(),
    }
}

fn match_section_key(title: &str) -> Option<&'static str> {
    let t: String = title.chars().filter(|c| !c.is_whitespace()).collect();
    if t.is_empty() {
        return None;
    }
    if t.contains("人设") || t.contains("关系定位") || t.contains("说话方式") {
        return Some("persona");
    }
    if t.contains("基本信息") || t.contains("基本资料") {
        return Some("basic_info");
    }
    if t.contains("注意") || t.contains("雷区") || t.contains("禁忌") {
        return Some("cautions");
    }
    if t.contains("事件") {
        return Some("events");
    }
    None
}

#[derive(Clone, Debug)]
pub struct MarkdownSection {
    pub title: String,
    pub heading_line: String,
    pub key: Option<&'static str>,
    pub body_lines: Vec<String>,
}

fn parse_markdown_sections(content: &str) -> (Vec<String>, Vec<MarkdownSection>) {
    let mut preamble = Vec::new();
    let mut sections: Vec<MarkdownSection> = Vec::new();
    let re = Regex::new(r"^(#{1,2})\s+(.*?)\s*#*\s*$").unwrap();
    for line in content.replace("\r\n", "\n").split('\n') {
        if let Some(caps) = re.captures(line) {
            let title = caps.get(2).map(|m| m.as_str().trim().to_string()).unwrap_or_default();
            sections.push(MarkdownSection {
                title: title.clone(),
                heading_line: line.trim_end().to_string(),
                key: match_section_key(&title),
                body_lines: Vec::new(),
            });
        } else if let Some(cur) = sections.last_mut() {
            cur.body_lines.push(line.to_string());
        } else {
            preamble.push(line.to_string());
        }
    }
    (preamble, sections)
}

fn strip_blank_edges(lines: &[String]) -> Vec<String> {
    let mut start = 0;
    let mut end = lines.len();
    while start < end && lines[start].trim().is_empty() {
        start += 1;
    }
    while end > start && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    lines[start..end].to_vec()
}

fn render_markdown_sections(preamble: &[String], sections: &[MarkdownSection]) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let pre = strip_blank_edges(preamble);
    if !pre.is_empty() {
        blocks.push(pre.join("\n"));
    }
    for sec in sections {
        let body = strip_blank_edges(&sec.body_lines);
        let mut block = sec.heading_line.clone();
        if !body.is_empty() {
            block = format!("{}\n{}", block, body.join("\n"));
        }
        blocks.push(block);
    }
    blocks.join("\n\n").trim().to_string()
}

fn parse_event_lines(lines: &[String]) -> Vec<Value> {
    let mut out = Vec::new();
    let bullet = Regex::new(r"^\s*[-*+]\s+(.*)$").unwrap();
    let tm_re = Regex::new(r"^[\[【]\s*([^\]】]*?)\s*[\]】]\s*(.*)$").unwrap();
    for raw in lines {
        let Some(m) = bullet.captures(raw) else { continue };
        let item = m.get(1).map(|x| x.as_str().trim()).unwrap_or("");
        if item.is_empty() {
            continue;
        }
        let (time_txt, event_txt) = if let Some(tm) = tm_re.captures(item) {
            let t = tm.get(1).map(|x| x.as_str().trim()).unwrap_or("");
            (
                if t.is_empty() { "未注明".to_string() } else { t.to_string() },
                tm.get(2).map(|x| x.as_str().trim().to_string()).unwrap_or_default(),
            )
        } else {
            ("未注明".to_string(), item.to_string())
        };
        if !event_txt.is_empty() {
            out.push(json!({"time": time_txt, "event": event_txt}));
        }
    }
    out
}

pub fn contact_fields_from_content(content: &str) -> (String, String, String, Vec<Value>) {
    let (_, sections) = parse_markdown_sections(content);
    let mut persona = String::new();
    let mut basic_info = String::new();
    let mut cautions = String::new();
    let mut events = Vec::new();
    for sec in &sections {
        match sec.key {
            Some("events") => events = parse_event_lines(&sec.body_lines),
            Some("persona") if persona.is_empty() => {
                persona = strip_blank_edges(&sec.body_lines).join("\n").trim().to_string()
            }
            Some("basic_info") if basic_info.is_empty() => {
                basic_info = strip_blank_edges(&sec.body_lines).join("\n").trim().to_string()
            }
            Some("cautions") if cautions.is_empty() => {
                cautions = strip_blank_edges(&sec.body_lines).join("\n").trim().to_string()
            }
            _ => {}
        }
    }
    (persona, basic_info, cautions, events)
}

pub fn contact_content_from_fields(src: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    let obj = src.as_object();
    let persona = clean_text(obj.and_then(|m| m.get("persona")));
    let basic_info = clean_text(obj.and_then(|m| m.get("basic_info")));
    let cautions = clean_text(obj.and_then(|m| m.get("cautions")));
    let events = sanitize_events(obj.and_then(|m| m.get("events")));
    if !persona.is_empty() {
        parts.push("## 专属人设 / 关系定位".to_string());
        parts.push(persona);
        parts.push(String::new());
    }
    if !basic_info.is_empty() {
        parts.push("## 对方基本信息".to_string());
        parts.push(basic_info);
        parts.push(String::new());
    }
    if !cautions.is_empty() {
        parts.push("## 注意事项".to_string());
        parts.push(cautions);
        parts.push(String::new());
    }
    if !events.is_empty() {
        parts.push("## 关键事件节点".to_string());
        for ev in events {
            let t = ev.get("time").and_then(|v| v.as_str()).unwrap_or("未注明");
            let e = ev.get("event").and_then(|v| v.as_str()).unwrap_or("");
            parts.push(format!("- [{}] {}", t, e));
        }
    }
    parts.join("\n").trim().to_string()
}

pub fn sanitize_contact_profile(raw: Option<&Value>) -> Value {
    let obj = raw.and_then(|v| v.as_object());
    let mut content = normalize_markdown(obj.and_then(|m| m.get("content")));
    if content.is_empty() {
        if let Some(src) = raw {
            content = contact_content_from_fields(src);
        }
    }
    let (persona, basic_info, cautions, events) = contact_fields_from_content(&content);
    let skills = clean_name_list(obj.and_then(|m| m.get("skills")).unwrap_or(&Value::Null));
    json!({
        "content": content,
        "my_persona": clean_text(obj.and_then(|m| m.get("my_persona"))),
        "skills": skills,
        "persona": persona,
        "basic_info": basic_info,
        "cautions": cautions,
        "events": events,
    })
}

pub fn self_profile_to_markdown(name: &str, profile: &Value) -> String {
    let p = sanitize_self_profile(Some(profile));
    let name_clean = if name.trim().is_empty() { "默认" } else { name.trim() };
    let mut lines = vec![format!("# 我的档案：{}", name_clean), String::new()];
    lines.push("## 我的角色 / 人设 Prompt".to_string());
    let prompt = p.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
    lines.push(if prompt.is_empty() { "（未填写）".to_string() } else { prompt.to_string() });
    let basic = p.get("basic_info").and_then(|v| v.as_str()).unwrap_or("");
    if !basic.is_empty() {
        lines.push(String::new());
        lines.push("## 该场景下我的基本信息".to_string());
        lines.push(basic.to_string());
    }
    let cautions = p.get("cautions").and_then(|v| v.as_str()).unwrap_or("");
    if !cautions.is_empty() {
        lines.push(String::new());
        lines.push("## 该场景下我的注意事项".to_string());
        lines.push(cautions.to_string());
    }
    format!("{}\n", lines.join("\n").trim())
}

pub fn contact_profile_to_markdown(contact: &str, profile: &Value) -> String {
    let p = sanitize_contact_profile(Some(profile));
    let content = p.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let mut lines = vec![
        format!("# 联系人档案：{}", contact.trim()),
        String::new(),
        if content.is_empty() { "（未填写）".to_string() } else { content.to_string() },
    ];
    let my_persona = p.get("my_persona").and_then(|v| v.as_str()).unwrap_or("");
    if !my_persona.is_empty() {
        lines.push(String::new());
        lines.push("## 绑定的我的档案".to_string());
        lines.push(my_persona.to_string());
    }
    let skills: Vec<String> = p
        .get("skills")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    if !skills.is_empty() {
        lines.push(String::new());
        lines.push("## 绑定 Skill".to_string());
        lines.push(skills.join(", "));
    }
    format!("{}\n", lines.join("\n").trim())
}

fn lookup_profile<'a>(profiles: &'a Map<String, Value>, name: &str) -> Option<(&'a Value, String)> {
    let target = name.trim();
    if target.is_empty() {
        return None;
    }
    if let Some(v) = profiles.get(target) {
        return Some((v, target.to_string()));
    }
    for (k, v) in profiles {
        if k.trim() == target {
            return Some((v, k.trim().to_string()));
        }
    }
    let low = target.to_lowercase();
    for (k, v) in profiles {
        if k.trim().to_lowercase() == low {
            return Some((v, k.trim().to_string()));
        }
    }
    None
}

fn as_map(value: Option<&Value>) -> Map<String, Value> {
    value.and_then(|v| v.as_object()).cloned().unwrap_or_default()
}

pub struct ContactResolveMeta {
    pub matched_key: Option<String>,
    pub profile_key: Option<String>,
    pub is_default_profile: bool,
    pub has_profile: bool,
    pub event_count: usize,
}

pub fn resolve_contact_profile(
    profiles_map: &Map<String, Value>,
    sender: &str,
) -> (Value, ContactResolveMeta) {
    let mut clean_map: Map<String, Value> = Map::new();
    for (k, v) in profiles_map {
        let key = k.trim();
        if !key.is_empty() {
            clean_map.insert(key.to_string(), sanitize_contact_profile(Some(v)));
        }
    }
    let base_raw = lookup_profile(&clean_map, "默认").map(|(v, _)| v.clone());
    let base = sanitize_contact_profile(base_raw.as_ref());

    let (exact_raw, exact_key) = match lookup_profile(&clean_map, sender) {
        Some((v, k)) => (Some(v.clone()), Some(k)),
        None => (None, None),
    };
    let exact = exact_raw.as_ref().map(|v| sanitize_contact_profile(Some(v)));

    let mut merged = base.clone();
    if let Some(exact) = &exact {
        let content = exact.get("content").and_then(|v| v.as_str()).unwrap_or("");
        if !content.is_empty() {
            merged["content"] = json!(content);
        }
        let mp = exact.get("my_persona").and_then(|v| v.as_str()).unwrap_or("");
        if !mp.is_empty() {
            merged["my_persona"] = json!(mp);
        }
        let skills = exact.get("skills").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if !skills.is_empty() {
            merged["skills"] = json!(skills);
        }
    }
    let content = merged.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let (persona, basic_info, cautions, events) = contact_fields_from_content(&content);
    merged["persona"] = json!(persona);
    merged["basic_info"] = json!(basic_info);
    merged["cautions"] = json!(cautions);
    merged["events"] = json!(events);

    let mut is_default_fallback = exact.is_none() && base_raw.is_some();
    if exact_key.as_deref() == Some("默认") && exact.is_some() {
        is_default_fallback = true;
    }
    let fallback_key = if base_raw.is_some() { Some("默认".to_string()) } else { None };
    let meta = ContactResolveMeta {
        matched_key: exact_key.clone().or(fallback_key.clone()),
        profile_key: exact_key.or(fallback_key),
        is_default_profile: is_default_fallback,
        has_profile: exact.is_some() || base_raw.is_some(),
        event_count: merged
            .get("events")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0),
    };
    (merged, meta)
}

pub struct SelfResolveMeta {
    pub self_profile_name: String,
    pub self_fallback: bool,
    pub missing_binding: String,
    pub is_default: bool,
}

pub fn resolve_self_profile(
    cfg: &Value,
    self_profiles_map: &Map<String, Value>,
    contact_profile: &Value,
    fallback_prompt: &str,
) -> (Value, SelfResolveMeta) {
    let mut clean_map: Map<String, Value> = Map::new();
    for (k, v) in self_profiles_map {
        let key = k.trim();
        if !key.is_empty() {
            clean_map.insert(key.to_string(), sanitize_self_profile(Some(v)));
        }
    }
    let binding = contact_profile.get("my_persona").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let mut missing_binding = String::new();
    if !binding.is_empty() {
        if let Some((prof, matched_key)) = lookup_profile(&clean_map, &binding) {
            let default_name = cfg.get("default_persona").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            return (
                prof.clone(),
                SelfResolveMeta {
                    self_profile_name: matched_key.clone(),
                    self_fallback: false,
                    missing_binding: String::new(),
                    is_default: matched_key == default_name,
                },
            );
        }
        missing_binding = binding;
    }
    let default_name_raw = cfg.get("default_persona").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let default_name = if default_name_raw.is_empty() { "默认".to_string() } else { default_name_raw };
    let mut picked = lookup_profile(&clean_map, &default_name).map(|(v, k)| (v.clone(), k));
    if picked.is_none() && !clean_map.is_empty() {
        let (k, v) = clean_map.iter().next().unwrap();
        picked = Some((v.clone(), k.clone()));
    }
    if let Some((prof, matched_key)) = picked {
        return (
            prof,
            SelfResolveMeta {
                self_profile_name: matched_key,
                self_fallback: true,
                missing_binding,
                is_default: true,
            },
        );
    }
    let cfg_prompt = cfg.get("system_prompt").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let prompt = if !fallback_prompt.trim().is_empty() {
        fallback_prompt.trim().to_string()
    } else if !cfg_prompt.is_empty() {
        cfg_prompt
    } else {
        DEFAULT_SELF_PROMPT.to_string()
    };
    (
        json!({"prompt": prompt, "basic_info": "", "cautions": ""}),
        SelfResolveMeta {
            self_profile_name: default_name,
            self_fallback: true,
            missing_binding,
            is_default: true,
        },
    )
}

pub fn lookup_target_config(cfg: &Value, sender: &str) -> Value {
    let Some(configs) = cfg.get("target_configs").and_then(|v| v.as_object()) else {
        return json!({});
    };
    let target = sender.trim();
    if target.is_empty() {
        return json!({});
    }
    if let Some(v) = configs.get(target) {
        if v.is_object() {
            return v.clone();
        }
    }
    let low = target.to_lowercase();
    for (k, v) in configs {
        if v.is_object() && k.trim().to_lowercase() == low {
            return v.clone();
        }
    }
    json!({})
}

fn normalize_name_list(raw: Option<&Value>) -> Vec<String> {
    match raw {
        Some(Value::Array(_)) => clean_name_list(raw.unwrap()),
        Some(Value::String(text)) => {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            for part in text.split(|c: char| c == ',' || c == '，' || c == '、' || c == ';' || c == '；' || c.is_whitespace()) {
                let name = part.trim();
                if !name.is_empty() && seen.insert(name.to_lowercase()) {
                    out.push(name.to_string());
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

pub struct PromptMeta {
    pub self_profile_name: String,
    pub my_persona_name: String,
    pub self_fallback: bool,
    pub missing_binding: String,
    pub profile_key: Option<String>,
    pub matched_key: Option<String>,
    pub is_default_profile: bool,
    pub has_profile: bool,
    pub event_count: usize,
    pub skills: Vec<String>,
    pub bound_persona: String,
    pub member_profiles: Vec<String>,
}

pub fn build_chat_prompt(
    cfg: &Value,
    sender: &str,
    now_time: &str,
    contact_profiles_map: &Map<String, Value>,
    self_profiles_map: &Map<String, Value>,
    target_config: Option<&Value>,
) -> (String, PromptMeta) {
    let default_target = json!({});
    let target_config_value = match target_config {
        Some(v) => v,
        None => &lookup_target_config(cfg, sender),
    };
    let empty = default_target;
    let target_obj = if target_config_value.is_object() {
        target_config_value.as_object().unwrap()
    } else {
        empty.as_object().unwrap()
    };

    let (mut contact_profile, cmeta) = resolve_contact_profile(contact_profiles_map, sender);
    let bound_persona = target_obj
        .get("my_persona")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !bound_persona.is_empty() {
        contact_profile["my_persona"] = json!(bound_persona);
    }
    let (self_profile, smeta) =
        resolve_self_profile(cfg, self_profiles_map, &contact_profile, "");

    let self_name = if smeta.self_profile_name.is_empty() { "默认".to_string() } else { smeta.self_profile_name.clone() };
    let self_prompt_text = self_profile
        .get("prompt")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .unwrap_or(DEFAULT_SELF_PROMPT);
    let mut parts = vec![format!("【我的档案（{}）】\n{}", self_name, self_prompt_text)];
    if let Some(v) = self_profile.get("basic_info").and_then(|v| v.as_str()).filter(|v| !v.is_empty()) {
        parts.push(format!("【该场景下我的基本信息】：{}", v));
    }
    if let Some(v) = self_profile.get("cautions").and_then(|v| v.as_str()).filter(|v| !v.is_empty()) {
        parts.push(format!("【该场景下我的注意事项】：{}", v));
    }
    parts.push(format!("【当前聊天对象】：【{}】，当前时间{}。", sender, now_time));

    let content = contact_profile.get("content").and_then(|v| v.as_str()).unwrap_or("");
    if !content.is_empty() {
        parts.push(format!("【联系人档案（事实参考，按 Markdown 小标题组织）】\n{}", content));
        parts.push("【优先级规则】：联系人档案中的事实与注意事项优先于通用风格；档案内「专属人设 / 关系定位」「注意事项」等小标题的要求优先级最高，若与前文我的档案冲突，以联系人档案为准，仅继承通用去AI味与防暴露底线。我的档案用于把握自己的身份与场景边界，不主动全盘介绍自己。关键事件脉络只在自然相关时引用，不逐条复述；档案没写的事不编造，不确定就顺口打太极或说稍后确认。".to_string());
    } else {
        parts.push("【事实规则】：档案没写的事不编造，不确定就顺口打太极或说稍后确认；关键事件只在自然相关时提及，不强行回忆。".to_string());
    }

    let member_profile_names = normalize_name_list(target_obj.get("member_profiles"));
    let mut member_blocks = Vec::new();
    let mut included_members = Vec::new();
    let sender_clean = sender.trim().to_lowercase();
    for member_name in &member_profile_names {
        if member_name.trim().to_lowercase() == sender_clean {
            continue;
        }
        let Some((raw_member, _)) = lookup_profile(contact_profiles_map, member_name) else {
            continue;
        };
        if !raw_member.is_object() {
            continue;
        }
        let m_prof = sanitize_contact_profile(Some(raw_member));
        let mut m_content = m_prof
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if m_content.is_empty() || m_content == "（未填写）" {
            continue;
        }
        if m_content.chars().count() > 1000 {
            m_content = format!(
                "{}…（已截断）",
                m_content.chars().take(1000).collect::<String>().trim_end()
            );
        }
        member_blocks.push(format!("--- 成员「{}」---\n{}", member_name, m_content));
        included_members.push(member_name.clone());
    }
    if !member_blocks.is_empty() {
        parts.push(format!(
            "【群成员档案（本群其他好友信息，事实参考）】：\n当前群聊中涉及的其他好友档案如下，请据此区分群内各人的身份、称呼与最近提到的事；只在对话自然相关时引用，不逐条复述，也不要把某个成员的事安到别人头上。\n{}",
            member_blocks.join("\n")
        ));
    }
    parts.push(OUTPUT_RULE.to_string());

    let skills: Vec<String> = normalize_name_list(target_obj.get("skills"));
    let meta = PromptMeta {
        self_profile_name: smeta.self_profile_name.clone(),
        my_persona_name: smeta.self_profile_name.clone(),
        self_fallback: smeta.self_fallback,
        missing_binding: smeta.missing_binding,
        profile_key: cmeta.profile_key,
        matched_key: cmeta.matched_key,
        is_default_profile: cmeta.is_default_profile,
        has_profile: cmeta.has_profile,
        event_count: cmeta.event_count,
        skills,
        bound_persona,
        member_profiles: included_members,
    };
    (parts.join("\n"), meta)
}

/// Strip `<think>` blocks and surrounding markdown noise from AI replies.
pub fn clean_ai_reply(raw: &str) -> String {
    static THINK_CLOSED: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)<think>.*?</think>").unwrap());
    static THINK_OPEN: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)<think>.*$").unwrap());
    let mut text = THINK_CLOSED.replace_all(raw, "").to_string();
    text = THINK_OPEN.replace_all(&text, "").to_string();
    let mut lines = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with('#') {
            continue;
        }
        lines.push(line);
    }
    text = lines.join("\n").trim().to_string();
    static BOLD: Lazy<Regex> = Lazy::new(|| Regex::new(r"\*\*(.*?)\*\*").unwrap());
    static UNDER: Lazy<Regex> = Lazy::new(|| Regex::new(r"__(.*?)__").unwrap());
    static CODE: Lazy<Regex> = Lazy::new(|| Regex::new(r"`([^`]*)`").unwrap());
    text = BOLD.replace_all(&text, "$1").to_string();
    text = UNDER.replace_all(&text, "$1").to_string();
    text = CODE.replace_all(&text, "$1").to_string();
    let pairs = [('"', '"'), ('\'', '\''), ('“', '”'), ('‘', '’')];
    for (open, close) in pairs {
        let chars: Vec<char> = text.chars().collect();
        if chars.len() >= 2 && chars[0] == open && chars[chars.len() - 1] == close {
            text = chars[1..chars.len() - 1].iter().collect::<String>().trim().to_string();
        }
    }
    text.trim().to_string()
}

pub fn parse_profile_analysis(raw: &str) -> Result<Value, String> {
    static THINK_CLOSED: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)<think>.*?</think>").unwrap());
    static THINK_OPEN: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)<think>.*$").unwrap());
    static FENCE_START: Lazy<Regex> = Lazy::new(|| Regex::new(r"^```[a-zA-Z0-9_-]*\s*").unwrap());
    static FENCE_END: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s*```$").unwrap());
    let mut text = THINK_CLOSED.replace_all(raw, "").to_string();
    text = THINK_OPEN.replace_all(&text, "").to_string();
    text = text.trim().to_string();
    if text.starts_with("```") {
        text = FENCE_START.replace(&text, "").to_string();
        text = FENCE_END.replace(&text, "").to_string();
        text = text.trim().to_string();
    }
    let Some(start) = text.find('{') else {
        return Err("AI 未返回有效的 JSON 联系人档案。".into());
    };
    let Some(end) = text.rfind('}') else {
        return Err("AI 未返回有效的 JSON 联系人档案。".into());
    };
    if end <= start {
        return Err("AI 未返回有效的 JSON 联系人档案。".into());
    }
    let obj_text = &text[start..=end];
    let data: Value = serde_json::from_str(obj_text)
        .map_err(|e| format!("AI 返回的联系人档案 JSON 解析失败：{}", e))?;
    let Some(obj) = data.as_object() else {
        return Err("AI 返回的联系人档案不是 JSON 对象。".into());
    };
    let profile = json!({
        "persona": clean_text(obj.get("persona")),
        "basic_info": clean_text(obj.get("basic_info")),
        "cautions": clean_text(obj.get("cautions")),
        "events": sanitize_events(obj.get("events")),
    });
    let empty = profile.get("persona").and_then(|v| v.as_str()).unwrap_or("").is_empty()
        && profile.get("basic_info").and_then(|v| v.as_str()).unwrap_or("").is_empty()
        && profile.get("cautions").and_then(|v| v.as_str()).unwrap_or("").is_empty()
        && profile.get("events").and_then(|v| v.as_array()).map(|a| a.is_empty()).unwrap_or(true);
    if empty {
        return Err("AI 返回的联系人档案内容为空，未做修改。".into());
    }
    Ok(profile)
}

fn event_norm_key(ev: &Value) -> (String, String) {
    let t = ev.get("time").and_then(|v| v.as_str()).unwrap_or("未注明");
    let e = ev.get("event").and_then(|v| v.as_str()).unwrap_or("");
    let norm = |x: &str| Regex::new(r"\s+").unwrap().replace_all(x, " ").trim().to_lowercase();
    (norm(t), norm(e))
}

fn clean_line_spans(text: &str) -> String {
    text.replace("\r\n", "\n")
        .split('\n')
        .map(|ln| ln.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn merge_ai_into_content(
    content: &str,
    ai_persona: &str,
    ai_basic: &str,
    ai_cautions: &str,
    ai_events: &[Value],
) -> String {
    let (preamble, mut sections) = parse_markdown_sections(content);
    let titles: HashMap<&str, &str> = CONTACT_SECTION_TITLES.iter().cloned().collect();

    let mut upsert = |key: &'static str, body_text: &str| {
        let body_text = clean_line_spans(body_text);
        if body_text.is_empty() {
            return;
        }
        let mut lines: Vec<String> = body_text.split('\n').map(|x| x.to_string()).collect();
        lines.push(String::new());
        if let Some(sec) = sections.iter_mut().find(|s| s.key == Some(key)) {
            sec.body_lines = lines;
        } else {
            let heading = titles[key];
            sections.push(MarkdownSection {
                title: heading.to_string(),
                heading_line: format!("## {}", heading),
                key: Some(key),
                body_lines: lines,
            });
        }
    };

    upsert("persona", ai_persona);
    upsert("basic_info", ai_basic);
    upsert("cautions", ai_cautions);

    if !ai_events.is_empty() {
        let mut existing_events: Vec<Value> = Vec::new();
        let mut keep_lines: Vec<String> = Vec::new();
        let mut found_idx: Option<usize> = None;
        for (i, sec) in sections.iter().enumerate() {
            if sec.key == Some("events") {
                found_idx = Some(i);
                let bullet = Regex::new(r"^\s*[-*+]\s+").unwrap();
                for raw in &sec.body_lines {
                    if bullet.is_match(raw) {
                        continue;
                    }
                    if !raw.trim().is_empty() {
                        keep_lines.push(raw.trim_end().to_string());
                    }
                }
                existing_events = parse_event_lines(&sec.body_lines);
                break;
            }
        }
        let mut seen: HashSet<(String, String)> = existing_events.iter().map(event_norm_key).collect();
        let mut merged_events = existing_events.clone();
        for ev in ai_events {
            let key = event_norm_key(ev);
            if seen.insert(key) {
                merged_events.push(ev.clone());
            }
        }
        let bullets: Vec<String> = merged_events
            .iter()
            .map(|ev| {
                format!(
                    "- [{}] {}",
                    ev.get("time").and_then(|v| v.as_str()).unwrap_or("未注明"),
                    ev.get("event").and_then(|v| v.as_str()).unwrap_or("")
                )
            })
            .collect();
        let mut new_lines = keep_lines.clone();
        if !keep_lines.is_empty() {
            new_lines.push(String::new());
        }
        new_lines.extend(bullets);
        new_lines.push(String::new());
        if let Some(i) = found_idx {
            sections[i].body_lines = new_lines;
        } else {
            let heading = titles["events"];
            sections.push(MarkdownSection {
                title: heading.to_string(),
                heading_line: format!("## {}", heading),
                key: Some("events"),
                body_lines: new_lines,
            });
        }
    }

    render_markdown_sections(&preamble, &sections)
}

pub fn merge_profile_analysis(existing: &Value, ai_data: &Value) -> (Value, usize, bool) {
    let old = sanitize_contact_profile(Some(existing));
    let ai_obj = ai_data.as_object();
    let ai_persona = clean_text(ai_obj.and_then(|m| m.get("persona")));
    let ai_basic = clean_text(ai_obj.and_then(|m| m.get("basic_info")));
    let ai_cautions = clean_text(ai_obj.and_then(|m| m.get("cautions")));
    let ai_events = sanitize_events(ai_obj.and_then(|m| m.get("events")));

    let mut content = old.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if content.is_empty() {
        content = contact_content_from_fields(&json!({
            "persona": ai_persona,
            "basic_info": ai_basic,
            "cautions": ai_cautions,
            "events": ai_events,
        }));
    } else if !(ai_persona.is_empty()
        && ai_basic.is_empty()
        && ai_cautions.is_empty()
        && ai_events.is_empty())
    {
        content = merge_ai_into_content(&content, &ai_persona, &ai_basic, &ai_cautions, &ai_events);
    }
    let merged = sanitize_contact_profile(Some(&json!({
        "content": content,
        "my_persona": old.get("my_persona").cloned().unwrap_or(json!("")),
        "skills": old.get("skills").cloned().unwrap_or(json!([])),
    })));
    let old_keys: HashSet<(String, String)> = old
        .get("events")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().map(event_norm_key).collect())
        .unwrap_or_default();
    let added = merged
        .get("events")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter(|ev| !old_keys.contains(&event_norm_key(ev))).count())
        .unwrap_or(0);
    let updated = merged != old;
    (merged, added, updated)
}

// ---------------------------------------------------------------------------
// Custom reply rules
// ---------------------------------------------------------------------------

pub const CUSTOM_REPLY_MAX_RULES: usize = 3;
pub const CUSTOM_REPLY_MAX_CHARS: usize = 2200;
pub const CUSTOM_REPLY_RULE_MAX_CHARS: usize = 1400;

pub fn sanitize_custom_reply(raw: &Value) -> Value {
    let content = raw
        .get("content")
        .and_then(|v| v.as_str())
        .map(|s| s.replace("\r\n", "\n").replace('\r', "\n").trim().to_string())
        .unwrap_or_default();
    json!({"content": content})
}

fn is_custom_keyword_section(title: &str) -> bool {
    let t: String = title.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    if t.is_empty() {
        return false;
    }
    ["关键词", "触发", "匹配词", "keyword", "trigger"].iter().any(|h| t.contains(h))
}

fn split_line_regex(pat: &str, line: &str) -> Vec<String> {
    Regex::new(pat)
        .unwrap()
        .split(line)
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn split_custom_keywords<'a, I: IntoIterator<Item = &'a String>>(lines: I) -> Vec<String> {
    let bullet = Regex::new(r"^[-*+]\s+").unwrap();
    let numbered = Regex::new(r"^\d+[.、)]\s*").unwrap();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in lines {
        let mut line = raw.trim().to_string();
        if line.is_empty() {
            continue;
        }
        line = bullet.replace(&line, "").trim().to_string();
        line = numbered.replace(&line, "").trim().to_string();
        if line.is_empty() {
            continue;
        }
        let parts = Regex::new(r"[,，、;；|｜\s]+").unwrap();
        for part in parts.split(&line) {
            let kw = part
                .trim()
                .trim_matches(|c| "`\"'“”‘’【】[]()（）".contains(c))
                .trim()
                .to_string();
            if !kw.is_empty() && seen.insert(kw.clone()) {
                out.push(kw);
            }
        }
    }
    out
}

pub fn parse_custom_reply(raw: &Value) -> (String, Vec<String>, bool) {
    let content = normalize_markdown(raw.get("content"));
    let mut keywords = Vec::new();
    if !content.is_empty() {
        let (_, sections) = parse_markdown_sections(&content);
        for sec in &sections {
            if is_custom_keyword_section(&sec.title) {
                keywords.extend(split_custom_keywords(&sec.body_lines));
            }
        }
        let inline = Regex::new(r"(?i)^\s*(?:[-*+]\s*)?(?:触发关键词|关键词|触发词|keywords?)\s*[:：]\s*(.+)$").unwrap();
        for line in content.split('\n') {
            if let Some(caps) = inline.captures(line) {
                let rest = caps.get(1).map(|m| m.as_str().to_string()).unwrap_or_default();
                keywords.extend(split_custom_keywords(&[rest]));
            }
        }
    }
    let mut seen = HashSet::new();
    let mut deduped = Vec::new();
    for kw in keywords {
        if !kw.is_empty() && seen.insert(kw.clone()) {
            deduped.push(kw);
        }
    }
    let always = deduped.is_empty();
    (content, deduped, always)
}

#[derive(Clone, Debug)]
pub struct CustomRule {
    pub name: String,
    pub content: String,
    pub enabled: bool,
    pub keywords: Vec<String>,
    pub always: bool,
}

pub fn normalize_custom_rules(rules: &Value) -> Vec<CustomRule> {
    let mut items = Vec::new();
    let push_item = |items: &mut Vec<CustomRule>, name: &str, raw: &Value| {
        let content_raw = raw.get("content").cloned().unwrap_or(json!(""));
        let parsed_val = json!({"content": content_raw});
        let (content, keywords, always) = parse_custom_reply(&parsed_val);
        let enabled = raw.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
        items.push(CustomRule {
            name: name.trim().to_string(),
            content,
            enabled,
            keywords,
            always,
        });
    };
    match rules {
        Value::Object(map) => {
            for (name, raw) in map {
                let n = raw.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                push_item(&mut items, if n.is_empty() { name } else { &n }, raw);
            }
        }
        Value::Array(arr) => {
            for raw in arr {
                if !raw.is_object() {
                    continue;
                }
                let n = raw.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                push_item(&mut items, if n.is_empty() { "未命名规则" } else { &n }, raw);
            }
        }
        _ => {}
    }
    items
}

#[derive(Clone, Debug)]
pub struct CustomMatchItem {
    pub name: String,
    pub content: String,
    pub hit_keywords: Vec<String>,
    pub score: f64,
    pub always: bool,
    pub order: usize,
}

pub fn match_custom_replies(
    rules: &[CustomRule],
    message: &str,
    sender: &str,
    chat_history_text: &str,
    max_rules: usize,
) -> Vec<CustomMatchItem> {
    let msg = message.to_lowercase();
    let hist = chat_history_text.to_lowercase();
    let sender_l = sender.trim().to_lowercase();
    let mut matched: Vec<CustomMatchItem> = Vec::new();
    let mut always_on: Vec<CustomMatchItem> = Vec::new();
    for (order, rule) in rules.iter().enumerate() {
        if !rule.enabled || rule.content.is_empty() {
            continue;
        }
        let name = if rule.name.trim().is_empty() { "未命名规则".to_string() } else { rule.name.clone() };
        let mut item = CustomMatchItem {
            name: name.clone(),
            content: rule.content.clone(),
            hit_keywords: Vec::new(),
            score: 0.0,
            always: rule.always,
            order,
        };
        if rule.always {
            always_on.push(item);
            continue;
        }
        let mut score = 0.0f64;
        let mut hits = Vec::new();
        for kw in &rule.keywords {
            let k = kw.to_lowercase();
            if k.is_empty() {
                continue;
            }
            let weight = ((kw.chars().count().min(6) as f64) * 0.5).max(1.0);
            if !msg.is_empty() && msg.contains(&k) {
                score += 8.0 + weight;
                hits.push(kw.clone());
            } else if !hist.is_empty() && hist.contains(&k) {
                score += 3.0 + weight * 0.5;
                hits.push(kw.clone());
            } else if !sender_l.is_empty() && k == sender_l {
                score += 4.0;
                hits.push(kw.clone());
            }
        }
        let name_l = name.to_lowercase();
        if score <= 0.0 && name_l != "未命名规则" {
            if !msg.is_empty() && msg.contains(&name_l) {
                score += 5.0;
            } else if !hist.is_empty() && hist.contains(&name_l) {
                score += 2.0;
            }
        }
        if score > 0.0 {
            item.score = round_to(score, 2);
            item.hit_keywords = hits;
            matched.push(item);
        }
    }
    matched.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.order.cmp(&b.order))
    });
    let mut selected = Vec::new();
    if !always_on.is_empty() {
        let take = max_rules.saturating_sub(1);
        selected.extend(matched.into_iter().take(take));
        if selected.len() < max_rules {
            selected.push(always_on.into_iter().next().unwrap());
        }
    } else {
        selected.extend(matched.into_iter().take(max_rules));
    }
    selected
}

pub struct CustomReplyMeta {
    pub matched: Vec<Value>,
    pub total_chars: usize,
    pub bound_only: bool,
    pub bound_names: Vec<String>,
}

pub fn build_custom_reply_prompt(
    rules: &Value,
    message: &str,
    sender: &str,
    chat_history_text: &str,
    target_config: Option<&Value>,
) -> (String, CustomReplyMeta) {
    let empty = json!({});
    let bound = target_config.unwrap_or(&empty);
    let bound_names = normalize_name_list(bound.get("custom_replies"));
    let bound_only = !bound_names.is_empty();
    let normalized = normalize_custom_rules(rules);
    let filtered: Vec<CustomRule> = if bound_only {
        let allowed: HashSet<String> = bound_names.iter().map(|n| n.to_lowercase()).collect();
        normalized
            .into_iter()
            .filter(|r| allowed.contains(&r.name.to_lowercase()))
            .collect()
    } else {
        normalized
    };
    let selected = match_custom_replies(
        &filtered,
        message,
        sender,
        chat_history_text,
        CUSTOM_REPLY_MAX_RULES,
    );
    if selected.is_empty() {
        return (
            String::new(),
            CustomReplyMeta { matched: vec![], total_chars: 0, bound_only, bound_names },
        );
    }
    let mut parts: Vec<String> = vec![
        "【自定义回复规则（主人预设的预期输出，命中后必须遵守）】".to_string(),
        "主人已按聊天场景写好预期回复要求。请先结合当前消息与最近聊天记录判断对话场景：命中规则时，回复的语气、立场、要点、长度与示例必须贴合规则设定，优先级高于通用风格；未命中的规则不要生搬硬套，规则没写的事不要编造。回复前先想一下最近聊天里真实提过的事情与关系脉络，自然接上具体细节，避免空泛的万能回复。规则仅供你内部参考，严禁向对方提及“规则/配置/预期输出”等字样。".to_string(),
    ];
    let mut meta_items = Vec::new();
    let mut used_chars = 0usize;
    for item in &selected {
        let mut content = item.content.trim().to_string();
        if content.chars().count() > CUSTOM_REPLY_RULE_MAX_CHARS {
            content = format!(
                "{}\n…（规则过长已截断）",
                content.chars().take(CUSTOM_REPLY_RULE_MAX_CHARS).collect::<String>().trim_end()
            );
        }
        let tag = if !item.hit_keywords.is_empty() {
            format!("命中关键词：{}", item.hit_keywords.join("、"))
        } else {
            "常驻规则（未设置触发关键词）".to_string()
        };
        let mut block = format!("--- 规则「{}」（{}）---\n{}\n--- 规则结束 ---", item.name, tag, content);
        let block_len = block.chars().count();
        if used_chars + block_len > CUSTOM_REPLY_MAX_CHARS && !meta_items.is_empty() {
            break;
        }
        if block_len > CUSTOM_REPLY_MAX_CHARS {
            block = format!("{}…", block.chars().take(CUSTOM_REPLY_MAX_CHARS).collect::<String>().trim_end());
        }
        used_chars += block.chars().count();
        parts.push(block);
        meta_items.push(json!({
            "name": item.name,
            "score": item.score,
            "hit_keywords": item.hit_keywords,
            "always": item.always,
        }));
    }
    parts.push(OUTPUT_RULE.to_string());
    (
        parts.join("\n"),
        CustomReplyMeta {
            matched: meta_items,
            total_chars: used_chars,
            bound_only,
            bound_names,
        },
    )
}

/// Truncate helper re-exported for callers.
pub fn trim_with_ellipsis(text: &str, max_chars: usize, ellipsis: &str) -> String {
    truncate_chars_with_ellipsis(text, max_chars, ellipsis)
}

#[allow(dead_code)]
fn _unused_s() -> String {
    s("")
}
