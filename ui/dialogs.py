"""Original pure PySide6 modal dialogs for Knowledge Base and Friend Personas."""

from __future__ import annotations

from PySide6.QtCore import Qt
from PySide6.QtWidgets import (
    QAbstractItemView,
    QHBoxLayout,
    QHeaderView,
    QListWidgetItem,
    QTableWidgetItem,
    QWidget,
)

from ui.widgets import (
    BodyLabel,
    CaptionLabel,
    ComboBox,
    LineEdit,
    ListWidget,
    ModernDialog,
    PlainTextEdit,
    PushButton,
    SubtitleLabel,
    TableWidget,
    ToastManager,
)


class NewNoteDialog(ModernDialog):
    """Modal dialog for creating a new plain-text knowledge note."""

    def __init__(
        self,
        parent: QWidget | None = None,
        initial_title: str = "",
        initial_body: str = "",
        heading: str = "新建纯文本知识笔记",
        info_text: str = "",
        yes_text: str = "保存并入库",
    ):
        super().__init__(title=heading, parent=parent)
        self.titleLabel = SubtitleLabel(heading, self)
        self.lblTitle = BodyLabel("笔记标题:", self)
        self.entTitle = LineEdit(self)
        self.entTitle.setText(initial_title or "个人常用资料与问答")
        self.entTitle.setClearButtonEnabled(True)

        self.lblBody = CaptionLabel(
            info_text or "知识内容（可直接粘贴个人日程、商品报价、常见问题 FAQ 等）:",
            self,
        )
        self.lblBody.setWordWrap(True)
        self.txtBody = PlainTextEdit(self)
        self.txtBody.setPlaceholderText("在此输入或粘贴知识库内容...")
        self.txtBody.setMinimumSize(480, 240)
        if initial_body:
            self.txtBody.setPlainText(initial_body)

        self.viewLayout.addWidget(self.titleLabel)
        self.viewLayout.addWidget(self.lblTitle)
        self.viewLayout.addWidget(self.entTitle)
        self.viewLayout.addWidget(self.lblBody)
        self.viewLayout.addWidget(self.txtBody)

        self.yesButton.setText(yes_text)
        self.cancelButton.setText("取消")
        self.setMinimumWidth(560)

    def validate(self) -> bool:
        """Ensure note content is not empty before accepting."""
        if not self.txtBody.toPlainText().strip():
            ToastManager.show(
                self,
                level="warning",
                title="内容为空",
                content="请输入笔记内容后再保存入库。",
                duration=2500,
                position="top",
            )
            return False
        return True

    def get_note_data(self) -> tuple[str, str]:
        """Return (title, body) entered by the user."""
        return self.entTitle.text().strip(), self.txtBody.toPlainText().strip()


class ChunkPreviewDialog(ModernDialog):
    """Modal dialog for previewing parsed chunks of a knowledge document."""

    def __init__(self, doc: dict, parent: QWidget | None = None):
        name = doc.get("name", "未知文档")
        super().__init__(title=f"文档切片预览 - {name}", parent=parent)
        enabled_txt = "启用" if doc.get("enabled", True) else "停用"
        chunks = doc.get("chunks", [])
        info = (
            f"文档：{name}  |  状态：{enabled_txt}  |  "
            f"总字数：{doc.get('char_count', 0)}  |  切片数：{len(chunks)}"
        )
        friend = str(doc.get("friend") or "").strip()
        if friend:
            info += f"  |  归属好友：{friend}"

        self.titleLabel = SubtitleLabel(f"文档切片预览 - {name}", self)
        self.infoLabel = CaptionLabel(info, self)
        self.infoLabel.setWordWrap(True)

        self.txtPreview = PlainTextEdit(self)
        self.txtPreview.setReadOnly(True)
        self.txtPreview.setMinimumSize(560, 340)

        blocks = []
        for ch in chunks:
            idx = ch.get("idx", 0) + 1
            c_len = ch.get("char_count", 0)
            c_txt = ch.get("text", "")
            blocks.append(f"--- [切片 #{idx} | {c_len} 字] ---\n{c_txt}")
        self.txtPreview.setPlainText("\n\n".join(blocks) if blocks else "（无切片内容）")

        self.viewLayout.addWidget(self.titleLabel)
        self.viewLayout.addWidget(self.infoLabel)
        self.viewLayout.addWidget(self.txtPreview)

        self.yesButton.setText("关闭")
        self.cancelButton.hide()
        self.setMinimumWidth(640)


class EventEditDialog(ModernDialog):
    """关键事件节点编辑弹窗（时间 + 事件描述）。"""

    def __init__(
        self,
        time_text: str = "",
        event_text: str = "",
        parent: QWidget | None = None,
    ):
        title_txt = "编辑关键事件节点"
        super().__init__(title=title_txt, parent=parent)
        self.titleLabel = SubtitleLabel(title_txt, self)
        self.viewLayout.addWidget(self.titleLabel)
        self.viewLayout.addWidget(BodyLabel("时间（如 2026-05 / 去年冬天，留空记为未注明）:", self))
        self.entTime = LineEdit(self)
        self.entTime.setText(time_text if time_text and time_text != "未注明" else "")
        self.entTime.setPlaceholderText("例如：2026-05-20、去年冬天、未注明")
        self.entTime.setClearButtonEnabled(True)
        self.viewLayout.addWidget(self.entTime)

        self.viewLayout.addWidget(BodyLabel("事件节点（无论大小，记录关键事实）:", self))
        self.txtEvent = PlainTextEdit(self)
        self.txtEvent.setPlainText(event_text)
        self.txtEvent.setMinimumSize(460, 110)
        self.txtEvent.setPlaceholderText("例如：开始准备跳槽，目标杭州后端岗位")
        self.viewLayout.addWidget(self.txtEvent)

        self.yesButton.setText("保存事件")
        self.cancelButton.setText("取消")
        self.setMinimumWidth(540)

    def validate(self) -> bool:
        if not self.txtEvent.toPlainText().strip():
            ToastManager.show(
                self,
                level="warning",
                title="缺少事件内容",
                content="请填写关键事件描述。",
                duration=2500,
                position="top",
            )
            return False
        return True

    def get_event_data(self) -> tuple[str, str]:
        time_txt = self.entTime.text().strip() or "未注明"
        return time_txt, self.txtEvent.toPlainText().strip()


class MyPersonaEditDialog(ModernDialog):
    """我的档案（我的人设）新增/编辑弹窗。"""

    def __init__(
        self,
        name: str = "",
        profile: dict | None = None,
        edit_mode: bool = False,
        persona_templates: dict[str, str] | None = None,
        parent: QWidget | None = None,
    ):
        title_txt = "编辑我的档案" if edit_mode else "新增我的档案"
        super().__init__(title=title_txt, parent=parent)
        self._persona_templates = dict(persona_templates or {})
        profile = profile if isinstance(profile, dict) else {}
        self.titleLabel = SubtitleLabel(title_txt, self)
        self.viewLayout.addWidget(self.titleLabel)

        self.viewLayout.addWidget(BodyLabel("档案名称（按聊天场景命名，如：默认、家人面前、职场中）:", self))
        self.entName = LineEdit(self)
        self.entName.setText(name)
        self.entName.setPlaceholderText("例如：默认、好友面前、职场中、恋人面前")
        self.entName.setClearButtonEnabled(True)
        if edit_mode and name:
            self.entName.setReadOnly(True)
        self.viewLayout.addWidget(self.entName)

        self.cboQuickTpl = None
        if self._persona_templates:
            self.cboQuickTpl = ComboBox(self)
            self.cboQuickTpl.addItem("套用场景模板（可选）...")
            self.cboQuickTpl.addItems(list(self._persona_templates.keys()))
            self.cboQuickTpl.currentIndexChanged.connect(self._on_template_picked)
            self.viewLayout.addWidget(self.cboQuickTpl)

        self.viewLayout.addWidget(BodyLabel("我的角色 / 人设 Prompt（非空；该场景下的说话风格）:", self))
        self.txtPrompt = PlainTextEdit(self)
        self.txtPrompt.setPlainText(str(profile.get("prompt") or ""))
        self.txtPrompt.setMinimumSize(480, 120)
        self.txtPrompt.setPlaceholderText(
            "例如：你就是微信账号主人本人，和家人说话随和自然，1~2句短话，不客套..."
        )
        self.viewLayout.addWidget(self.txtPrompt)

        self.viewLayout.addWidget(BodyLabel("该场景下我的基本信息（可选；身份定位、近况、可透露范围）:", self))
        self.txtBasicInfo = PlainTextEdit(self)
        self.txtBasicInfo.setPlainText(str(profile.get("basic_info") or ""))
        self.txtBasicInfo.setMinimumHeight(70)
        self.txtBasicInfo.setPlaceholderText("例如：刚工作两年，在杭州租房，最近在学做饭...")
        self.viewLayout.addWidget(self.txtBasicInfo)

        self.viewLayout.addWidget(BodyLabel("该场景下的注意事项（可选；边界、称呼、不能主动聊的事）:", self))
        self.txtCautions = PlainTextEdit(self)
        self.txtCautions.setPlainText(str(profile.get("cautions") or ""))
        self.txtCautions.setMinimumHeight(70)
        self.txtCautions.setPlaceholderText("例如：不要主动聊工资和感情状况；不确定的事打太极，不编造细节。")
        self.viewLayout.addWidget(self.txtCautions)

        self.yesButton.setText("保存档案")
        self.cancelButton.setText("取消")
        self.setMinimumWidth(620)

    def _on_template_picked(self, idx: int) -> None:
        if idx <= 0 or self.cboQuickTpl is None:
            return
        key = self.cboQuickTpl.currentText()
        tpl = self._persona_templates.get(key, "")
        if tpl:
            self.txtPrompt.setPlainText(tpl)
        self.cboQuickTpl.blockSignals(True)
        self.cboQuickTpl.setCurrentIndex(0)
        self.cboQuickTpl.blockSignals(False)

    def validate(self) -> bool:
        if not self.entName.text().strip():
            ToastManager.show(
                self, level="warning", title="缺少档案名称",
                content="请填写档案名称（如：默认、职场中）。", duration=2500, position="top",
            )
            return False
        if not self.txtPrompt.toPlainText().strip():
            ToastManager.show(
                self, level="warning", title="缺少人设 Prompt",
                content="请填写该场景下我的角色/人设 Prompt。", duration=2500, position="top",
            )
            return False
        return True

    def get_profile_data(self) -> tuple[str, dict]:
        return self.entName.text().strip(), {
            "prompt": self.txtPrompt.toPlainText().strip(),
            "basic_info": self.txtBasicInfo.toPlainText().strip(),
            "cautions": self.txtCautions.toPlainText().strip(),
        }


class ContactProfileDialog(ModernDialog):
    """联系人/群聊档案微调与绑定弹窗（我的档案 / Skill / 关键事件）。"""

    def __init__(
        self,
        contact: str = "",
        profile: dict | None = None,
        edit_mode: bool = False,
        whitelist_candidates: list[str] | None = None,
        available_skills: list[str] | None = None,
        self_profile_names: list[str] | None = None,
        default_persona: str = "默认",
        persona_templates: dict[str, str] | None = None,
        heading: str | None = None,
        parent: QWidget | None = None,
    ):
        title_txt = heading or ("编辑联系人档案" if edit_mode else "新增联系人档案")
        super().__init__(title=title_txt, parent=parent)
        profile = profile if isinstance(profile, dict) else {}
        self._persona_templates = dict(persona_templates or {})
        self._events = []
        for ev in profile.get("events") or []:
            if isinstance(ev, dict):
                event_txt = str(ev.get("event") or "").strip()
                if event_txt:
                    self._events.append({
                        "time": str(ev.get("time") or "未注明").strip() or "未注明",
                        "event": event_txt,
                    })
            elif isinstance(ev, str) and ev.strip():
                self._events.append({"time": "未注明", "event": ev.strip()})

        self.titleLabel = SubtitleLabel(title_txt, self)
        self.viewLayout.addWidget(self.titleLabel)

        self.viewLayout.addWidget(BodyLabel("联系人/群聊备注名（或填“默认”作为兜底）:", self))
        self.entContact = LineEdit(self)
        self.entContact.setText(contact)
        self.entContact.setPlaceholderText("例如：张三、三人行、或填“默认”")
        self.entContact.setClearButtonEnabled(True)
        if edit_mode and contact:
            self.entContact.setReadOnly(True)

        self.cboQuickContact = None
        if not edit_mode:
            candidates = []
            for nm in (whitelist_candidates or []):
                s = str(nm or "").strip()
                if s and s not in candidates:
                    candidates.append(s)
            if "默认" not in candidates:
                candidates.append("默认")
            if candidates:
                self.cboQuickContact = ComboBox(self)
                self.cboQuickContact.addItem("（从白名单 / 默认快选）")
                self.cboQuickContact.addItems(candidates)
                self.cboQuickContact.setMinimumWidth(220)
                self.cboQuickContact.currentIndexChanged.connect(self._on_quick_contact_picked)

        if self.cboQuickContact is not None:
            row = QHBoxLayout()
            row.setSpacing(8)
            row.addWidget(self.entContact, 1)
            row.addWidget(self.cboQuickContact)
            self.viewLayout.addLayout(row)
        else:
            self.viewLayout.addWidget(self.entContact)

        self.viewLayout.addWidget(BodyLabel("该联系人聊天时使用我的哪份档案:", self))
        self.cboSelfProfile = ComboBox(self)
        self.cboSelfProfile.addItem(f"跟随默认（{default_persona or '默认'}）", "")
        names = []
        for nm in self_profile_names or []:
            s = str(nm or "").strip()
            if s and s not in names:
                names.append(s)
        for nm in names:
            self.cboSelfProfile.addItem(nm, nm)
        cur_my = str(profile.get("my_persona") or "").strip()
        if cur_my:
            idx = self.cboSelfProfile.findData(cur_my)
            if idx < 0:
                self.cboSelfProfile.addItem(cur_my, cur_my)
                idx = self.cboSelfProfile.count() - 1
            self.cboSelfProfile.setCurrentIndex(idx)
        self.viewLayout.addWidget(self.cboSelfProfile)

        self.viewLayout.addWidget(BodyLabel("专属人设 / 关系定位（对TA的说话方式与关系）:", self))
        self.cboQuickTpl = None
        if self._persona_templates:
            self.cboQuickTpl = ComboBox(self)
            self.cboQuickTpl.addItem("一键套用关系人设模板（可选）...")
            self.cboQuickTpl.addItems(list(self._persona_templates.keys()))
            self.cboQuickTpl.currentIndexChanged.connect(self._on_template_picked)
            self.viewLayout.addWidget(self.cboQuickTpl)
        self.txtPersona = PlainTextEdit(self)
        self.txtPersona.setPlainText(str(profile.get("persona") or ""))
        self.txtPersona.setMinimumHeight(78)
        self.txtPersona.setPlaceholderText("例如：铁哥们互损：嘴硬心软爱拆台，1~2句短话顺着话茬反将一军...")
        self.viewLayout.addWidget(self.txtPersona)

        self.viewLayout.addWidget(BodyLabel("对方基本信息（身份、关系、工作、喜好、性格、近况等）:", self))
        self.txtBasicInfo = PlainTextEdit(self)
        self.txtBasicInfo.setPlainText(str(profile.get("basic_info") or ""))
        self.txtBasicInfo.setMinimumHeight(70)
        self.viewLayout.addWidget(self.txtBasicInfo)

        self.viewLayout.addWidget(BodyLabel("注意事项（称呼、雷区、禁忌、不能主动提的事）:", self))
        self.txtCautions = PlainTextEdit(self)
        self.txtCautions.setPlainText(str(profile.get("cautions") or ""))
        self.txtCautions.setMinimumHeight(62)
        self.viewLayout.addWidget(self.txtCautions)

        self.viewLayout.addWidget(BodyLabel("关键事件节点（无论大小，按时间脉络记录）:", self))
        ev_btns = QHBoxLayout()
        ev_btns.setSpacing(8)
        self.btnAddEvent = PushButton("add", "添加事件", self)
        self.btnEditEvent = PushButton("edit", "编辑事件", self)
        self.btnDelEvent = PushButton("delete", "删除事件", self)
        ev_btns.addWidget(self.btnAddEvent)
        ev_btns.addWidget(self.btnEditEvent)
        ev_btns.addWidget(self.btnDelEvent)
        ev_btns.addStretch(1)
        self.viewLayout.addLayout(ev_btns)

        self.tblEvents = TableWidget(self)
        self.tblEvents.setColumnCount(2)
        self.tblEvents.setHorizontalHeaderLabels(["时间", "事件节点"])
        self.tblEvents.setSelectionBehavior(QAbstractItemView.SelectRows)
        self.tblEvents.setSelectionMode(QAbstractItemView.SingleSelection)
        self.tblEvents.setEditTriggers(QAbstractItemView.NoEditTriggers)
        self.tblEvents.verticalHeader().setVisible(False)
        self.tblEvents.setWordWrap(True)
        self.tblEvents.setMinimumHeight(125)
        self.tblEvents.horizontalHeader().setDefaultAlignment(Qt.AlignCenter)
        self.tblEvents.horizontalHeader().setSectionResizeMode(0, QHeaderView.ResizeToContents)
        self.tblEvents.horizontalHeader().setSectionResizeMode(1, QHeaderView.Stretch)
        self.viewLayout.addWidget(self.tblEvents)
        self.btnAddEvent.clicked.connect(self._add_event)
        self.btnEditEvent.clicked.connect(self._edit_event)
        self.btnDelEvent.clicked.connect(self._del_event)
        self.tblEvents.doubleClicked.connect(self._edit_event)
        self._refresh_events_table()

        avail = []
        for s in available_skills or []:
            name = str(s or "").strip()
            if name and name not in avail:
                avail.append(name)
        current_skills = [str(s or "").strip() for s in (profile.get("skills") or []) if str(s or "").strip()]
        avail_set = set(avail)
        extra = [s for s in current_skills if s not in avail_set]

        self.viewLayout.addWidget(BodyLabel("绑定 Skill（本地技能勾选，可多选）:", self))
        self.lblSkillsHint = CaptionLabel(
            f"已扫描到 {len(avail)} 个本地技能（项目 skills/ 与 ~/.agents/skills/）；未在列表中的可下方手动填写",
            self,
        )
        self.lblSkillsHint.setWordWrap(True)
        self.viewLayout.addWidget(self.lblSkillsHint)
        self.listSkills = ListWidget(self)
        self.listSkills.setMinimumHeight(105)
        for name in avail:
            item = QListWidgetItem(name)
            item.setFlags(item.flags() | Qt.ItemIsUserCheckable)
            item.setCheckState(Qt.Checked if name in current_skills else Qt.Unchecked)
            self.listSkills.addItem(item)
        self.viewLayout.addWidget(self.listSkills)

        self.viewLayout.addWidget(BodyLabel("其他技能名（多个用逗号分隔，可选）:", self))
        self.entExtraSkills = LineEdit(self)
        self.entExtraSkills.setText(", ".join(extra))
        self.entExtraSkills.setPlaceholderText("例如：goutoujunshi, another-skill")
        self.entExtraSkills.setClearButtonEnabled(True)
        self.viewLayout.addWidget(self.entExtraSkills)

        self.yesButton.setText("保存档案")
        self.cancelButton.setText("取消")
        self.setMinimumWidth(680)

    def _on_quick_contact_picked(self, idx: int) -> None:
        if idx <= 0 or self.cboQuickContact is None:
            return
        self.entContact.setText(self.cboQuickContact.currentText().strip())
        self.cboQuickContact.blockSignals(True)
        self.cboQuickContact.setCurrentIndex(0)
        self.cboQuickContact.blockSignals(False)

    def _on_template_picked(self, idx: int) -> None:
        if idx <= 0 or self.cboQuickTpl is None:
            return
        tpl = self._persona_templates.get(self.cboQuickTpl.currentText(), "")
        if tpl:
            self.txtPersona.setPlainText(tpl)
        self.cboQuickTpl.blockSignals(True)
        self.cboQuickTpl.setCurrentIndex(0)
        self.cboQuickTpl.blockSignals(False)

    def _refresh_events_table(self) -> None:
        self.tblEvents.setRowCount(len(self._events))
        for row, ev in enumerate(self._events):
            self.tblEvents.setItem(row, 0, QTableWidgetItem(ev.get("time") or "未注明"))
            self.tblEvents.setItem(row, 1, QTableWidgetItem(ev.get("event") or ""))

    def _add_event(self) -> None:
        dlg = EventEditDialog(parent=self)
        try:
            if dlg.exec():
                t, ev = dlg.get_event_data()
                self._events.append({"time": t, "event": ev})
                self._refresh_events_table()
        finally:
            dlg.deleteLater()

    def _edit_event(self) -> None:
        row = self.tblEvents.currentRow()
        if row < 0 or row >= len(self._events):
            ToastManager.show(self, level="info", title="提示", content="请先选中一条事件。", duration=2000, position="top")
            return
        cur = self._events[row]
        dlg = EventEditDialog(cur.get("time", ""), cur.get("event", ""), parent=self)
        try:
            if dlg.exec():
                t, ev = dlg.get_event_data()
                self._events[row] = {"time": t, "event": ev}
                self._refresh_events_table()
        finally:
            dlg.deleteLater()

    def _del_event(self) -> None:
        row = self.tblEvents.currentRow()
        if row < 0 or row >= len(self._events):
            ToastManager.show(self, level="info", title="提示", content="请先选中一条事件。", duration=2000, position="top")
            return
        del self._events[row]
        self._refresh_events_table()

    def _picked_skills(self) -> list[str]:
        picked = []
        for i in range(self.listSkills.count()):
            item = self.listSkills.item(i)
            if item is not None and item.checkState() == Qt.Checked:
                picked.append(item.text().strip())
        raw = self.entExtraSkills.text() or ""
        for part in raw.replace("，", ",").replace("、", ",").split(","):
            name = part.strip()
            if name and name not in picked:
                picked.append(name)
        return picked

    def validate(self) -> bool:
        contact = self.entContact.text().strip()
        if not contact:
            ToastManager.show(
                self, level="warning", title="缺少联系人名称",
                content="请填写联系人/群聊备注名（需与微信列表一致）。", duration=2500, position="top",
            )
            return False
        profile = self.get_profile_payload()
        if not any([
            profile.get("my_persona"),
            profile.get("persona"),
            profile.get("basic_info"),
            profile.get("cautions"),
            profile.get("events"),
            profile.get("skills"),
        ]):
            ToastManager.show(
                self, level="warning", title="档案内容为空",
                content="请至少填写/绑定一项内容，避免创建空档案。", duration=2500, position="top",
            )
            return False
        return True

    def get_profile_payload(self) -> dict:
        return {
            "my_persona": str(self.cboSelfProfile.currentData() or "").strip(),
            "persona": self.txtPersona.toPlainText().strip(),
            "basic_info": self.txtBasicInfo.toPlainText().strip(),
            "cautions": self.txtCautions.toPlainText().strip(),
            "events": [dict(ev) for ev in self._events],
            "skills": self._picked_skills(),
        }

    def get_contact_data(self) -> tuple[str, dict]:
        return self.entContact.text().strip(), self.get_profile_payload()
