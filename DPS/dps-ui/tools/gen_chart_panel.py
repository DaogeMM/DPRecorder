#!/usr/bin/env python3
"""把 DPRecorder 渲染页的「谱面」面板照搬成 DPSimulator 设置页的一张表。

用法：

    python DPS/dps-ui/tools/gen_chart_panel.py            # 重新生成（直接写文件）
    python DPS/dps-ui/tools/gen_chart_panel.py --emit     # 只打印 Rust 源码与待补文案
    python DPS/dps-ui/tools/gen_chart_panel.py --dry      # 打印抓到的行，便于核对顺序

数据来源
--------
* 顺序与结构：`DPR/src/components/ConfigView.vue` 的 `grp-chart` 组，以及它引用的
  `DPR/src/components/config/{BlockAreaSection,ChartModSection,MoreChartSection}.vue`。
  不手抄顺序，逐字节扫模板里的 CfgSwitch / CfgField / PhiSubMenu / PhiSection。
* 控件类型与取值范围：`DPS/dps/src/config.rs` 的 `Config` 字段类型 + 模板里的
  `:min` / `:max`。
* 灰显条件（关联 / 互斥）：模板上的 `:disabled="…"`，原样搬成每行的依赖表达式。
* 中文：`DPR/src/locales/zh-CN/config.json`，写进
  `DPS/dps-ui/locales/zh-CN/settings.ftl` 的 `item-*` / `section-*`。

产物
----
* `DPS/dps-ui/src/page/settings/chart_panel.rs` —— `ROWS_CHART`、`DIMS_CHART`、
  `dim_flag()` 与 `chart_ref()`。
* `settings.ftl` 里缺失的 `item-*` / `section-*`（只追加，不改已有条目）。
"""

import json
import os
import re
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))
DPR = os.path.join(ROOT, "DPR", "src", "components")
CONFIG_RS = os.path.join(ROOT, "DPS", "dps", "src", "config.rs")
FTL = os.path.join(ROOT, "DPS", "dps-ui", "locales", "zh-CN", "settings.ftl")
LOCALE = os.path.join(ROOT, "DPR", "src", "locales", "zh-CN", "config.json")
OUT = os.path.join(ROOT, "DPS", "dps-ui", "src", "page", "settings", "chart_panel.rs")

MAIN = os.path.join(DPR, "ConfigView.vue")
PARTS = {
    "BlockAreaSection": os.path.join(DPR, "config", "BlockAreaSection.vue"),
    "ChartModSection": os.path.join(DPR, "config", "ChartModSection.vue"),
    "MoreChartSection": os.path.join(DPR, "config", "MoreChartSection.vue"),
}

TAGS = ("CfgSwitch", "CfgField", "PhiSubMenu", "PhiSection", "CfgRadio", "CfgSlider")

# 模板里用到了、DPS Config 目前还没有的字段：先在 config.rs 里登记，这里才会生成行。
# 键 -> (DPS 字段名, 类型)
EXTRA_FIELDS = {
    "playerAvatar": ("player_avatar", "String"),
    "noteUniformScale": ("note_uniform_scale", "bool"),
    "holdPartialCover": ("hold_partial_cover", "bool"),
    "negativeLengthHold": ("negative_length_hold", "bool"),
    "holdParticleIntervalRatio": ("hold_particle_interval_ratio", "f32"),
    "lineLength": ("line_length", "f32"),
    "backgroundDim": ("background_dim", "f32"),
}

# 只跳过没有配置字段、纯属渲染页预览的开关（左右分屏）。
# DPS 旧设置页里已有的项也照搬，两边条目以 DPRecorder 的谱面面板为准。
SKIP_KEYS = {"playSplitView"}

# config.rs 里类型不是「字符串 / 数值」、需要专门控件的字段。
SPECIAL = ("judgeMode", "aspectRatio", "challengeColor")

# v-if="false" 的雪降SP 调试区与「测试」段整体不搬：前者默认不显示，
# 后者是给开发者试固定轨/变速用的，不属于常规配置。
SKIP_SECTIONS = {"sec-chart-debug", "sec-chart-test"}

# DPSimulator 不显示的条目：「自定义难度」只是加载界面色块里的文本，「谱面进水」「谱面进岩浆」整组是
# DPRecorder 的水面 / 岩浆渲染，游玩页都没有对应效果，面板里直接不出现。
HIDE_KEYS = {
    "difficulty",
    "waterScreen", "waterOpacity", "waterFlowSpeed", "waterCellScale",
    "waterHp", "waterDrownDelay", "waterDamage", "waterDamageInterval",
    "waterDeathTime", "waterDeathParticles", "waterSfxVolume", "waterSfxMax",
    "lavaFall", "lavaOpacity", "lavaFlowSpeed", "lavaBlobSize",
    "lavaLength", "lavaHp", "lavaBurnDelay", "lavaDamage",
    "lavaDamageInterval", "lavaDeathTime", "lavaDeathParticles",
    "lavaSfxVolume", "lavaSfxMax",
}

# DPR 的 config.json 里压根没有文案的键（i18n 会直接把键名显示出来）。
# 这些在 DPS 侧得给一句中文，否则 tl! 找不到键会 panic。
RAW_TEXT = {
    "item-particle": "粒子",
    "item-particle-tip": "打击与长按的粒子特效总开关",
    "item-particle-square": "方形粒子",
    "item-particle-square-tip": "粒子画成方块，关掉则用贴图",
    "item-render-bg": "背景",
    "item-render-bg-tip": "画曲绘背景",
    "item-render-block-area-tip": "画噪域",
    "item-render-extra-tip": "画判定线以外的演出元素",
    "item-note-uniform-scale": "统一缩放",
    "item-note-uniform-scale-tip": "各键型贴图按同一比例缩放，不按各自宽高比拉伸",
    "item-hold-partial-cover": "长按局部遮挡",
    "item-hold-partial-cover-tip": "长按条身按端帽裁掉被遮住的一段",
    "item-negative-length-hold": "负长度长按",
    "item-negative-length-hold-tip": "允许长按长度为负，画出来是头尾互换的反向条",
    "item-hold-particle-interval-ratio": "长按粒子间隔",
    "item-hold-particle-interval-ratio-tip": "长按条粒子的间隔倍率，1 = 资源包默认",
    "item-render-line-extra-tip": "画判定线以外的装饰线",
    "item-line-length": "判定线长度",
    "item-line-length-tip": "判定线长度，单位屏宽 / 10",
    "item-chart-mod-replace-tap": "替换 TAP",
    "item-chart-mod-replace-drag": "替换 DRAG",
    "item-chart-mod-replace-hold": "替换 HOLD",
    "item-chart-mod-replace-flick": "替换 FLICK",
    "item-preserve-framebuffer-tip": "保留上一帧画面，部分演出需要",
}

# `dim_of` 里翻不出来的表达式（出现非 bool 字段）记在这里，生成完打出来核对。
DIM_UNSUPPORTED = []

# 分组标题的 ftl 键：DPR 里 title.* 的键不一定和 DOM id 一致，这里手工钉死。
SECTION_FTL = {
    "sec-render-item": ("section-render-item", "render-item"),
    "sec-chart-bg": ("section-chart-bg", "title.background"),
    "sec-player": ("section-player", "title.player"),
    "sec-chart-key": ("section-chart-key", "title.keys"),
    "sec-chart-line": ("section-chart-line", "title.judge-line"),
    "sec-block-area": ("section-block-area", "title.block-area"),
    "sec-chart-mod": ("section-chart-mod", "title.chart-mod"),
    "sec-more-chart": ("section-more-chart", "title.more"),
    "sec-chart-test": ("section-chart-test", "title.chart-test"),
}

# 侧栏栏目标题键（home.ftl）：每个 DPR 顶层面板对应 DPS 设置页里的一个栏目。
TAB_FTL = {
    "sec-render-item": "elements",
    "sec-chart-bg": "interface",
    "sec-player": "player",
    "sec-chart-key": "keys",
    "sec-chart-line": "judge-line",
    "sec-block-area": "noise",
    "sec-chart-mod": "chart-mod",
    "sec-more-chart": "more",
}


def kebab(name):
    s = re.sub(r"([a-z0-9])([A-Z])", r"\1-\2", name)
    s = re.sub(r"([A-Z]+)([A-Z][a-z])", r"\1-\2", s)
    return s.replace("_", "-").lower()


def camel(name):
    head, *rest = name.split("_")
    return head + "".join(it[:1].upper() + it[1:] for it in rest)


def camel_to_snake(name):
    s = re.sub(r"([A-Z]+)([A-Z][a-z])", r"\1_\2", name)
    s = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", s)
    return s.lower()


def parse_config_fields(path):
    text = open(path, encoding="utf-8").read()
    start = text.index("pub struct Config {")
    end = text.index("\n}", start)
    fields = {}
    for line in text[start:end].splitlines():
        line = re.sub(r"//.*$", "", line).strip()
        m = re.match(r"pub (\w+): (.+?),?$", line)
        if m:
            fields[m.group(1)] = m.group(2).rstrip(",").strip()
    return fields


def strip_comments(text):
    return re.sub(r"<!--.*?-->", "", text, flags=re.S)


def slice_template(text):
    m = re.search(r"<template>(.*)</template>", text, flags=re.S)
    return strip_comments(m.group(1) if m else text)


def tag_end(text, i):
    quote = None
    while i < len(text):
        ch = text[i]
        if quote:
            if ch == quote:
                quote = None
        elif ch in "'\"":
            quote = ch
        elif ch == ">":
            return i + 1
        i += 1
    return len(text)


def attr(tag, name):
    m = re.search(r'(?<![:\w-])' + re.escape(name) + r'\s*=\s*"([^"]*)"', tag)
    return m.group(1) if m else None


def attr_num(tag, name):
    value = re.search(r':?' + re.escape(name) + r'="(-?[\d.]+)"', tag)
    try:
        return float(value.group(1)) if value else None
    except ValueError:
        return None


def t_call(tag, name):
    m = re.search(r'(?<![:\w-])' + re.escape(name) + r'="t\(\'([^\']+)\'\)"', tag)
    if m:
        return m.group(1)
    m = re.search(r':' + re.escape(name) + r'="t\(\'([^\']+)\'\)"', tag)
    return m.group(1) if m else None


def strip_tags(text):
    return re.sub(r"<[^>]*>", " ", text)


def find_literal_label(tag):
    """`label="…"` 直接写死的中文（没有走 t()）。"""
    value = attr(tag, "label")
    if not value or "t(" in value or value.startswith(":"):
        return None
    return value if re.search(r"[\u4e00-\u9fff]", value) else None


def norm_dim(expr):
    """把模板里的 `:disabled` 表达式压成 `!a&b|c` 形式，只保留取反 / 与 / 或。"""
    if not expr:
        return None
    expr = re.sub(r"\s+", "", expr)
    expr = expr.replace("&&", "&").replace("||", "|")
    if not re.fullmatch(r"[!A-Za-z0-9_&|]+", expr):
        return None
    return expr


ROW_START = re.compile(r"<(CfgSwitch|CfgField|PhiSubMenu|PhiSection|CfgRadio|CfgSlider)\b")


def dim_of(tag, text, i):
    """行自己的 `:disabled`；CfgField 的灰显写在内层输入框上，所以往后看一小段。"""
    expr = attr(tag, ":disabled")
    if expr is None:
        window = text[i:i + 1200]
        m = ROW_START.search(window)
        if m:
            window = window[:m.start()]
        m = re.search(r':disabled="([^"]*)"', window)
        expr = m.group(1) if m else None
    return norm_dim(expr)


def walk(text, rows, state):
    i = 0
    while True:
        m = re.search(r"<(/?)(" + "|".join(TAGS + tuple(PARTS)) + r")\b", text[i:])
        if not m:
            return
        closing, name = m.group(1), m.group(2)
        start = i + m.start()
        end = tag_end(text, i + m.end())
        tag = text[start:end]
        i = end
        if closing:
            if name == "PhiSubMenu":
                state["level"] = max(0, state["level"] - 1)
            elif name == "PhiSection":
                state["section"] = None
            continue
        if name == "PhiSection":
            sec = parse_section(tag)
            if sec is None:
                i = skip_to(text, i, "PhiSection")
                continue
            state["section"] = sec
            continue
        if name in PARTS:
            body = slice_template(open(PARTS[name], encoding="utf-8").read())
            walk(body, rows, state)
            continue
        if name == "PhiSubMenu":
            sub = parse_submenu(tag, state, dim_of(tag, text, i))
            if sub is not None:
                rows.append(sub)
            if not tag.endswith("/>"):
                state["level"] = min(1, state["level"] + 1)
            continue
        if name in ("CfgSwitch", "CfgField", "CfgRadio", "CfgSlider"):
            row = parse_row(tag, name, state, dim_of(tag, text, i))
            if row is not None:
                rows.append(row)
            if name == "CfgField" and not tag.endswith("/>"):
                i = skip_to(text, i, "CfgField")
            continue


def skip_to(text, i, name):
    m = re.search(r"</" + name + r">", text[i:])
    return i + m.end() if m else i


def parse_section(tag):
    sid = attr(tag, "id") or ""
    if sid in SKIP_SECTIONS:
        return None
    if re.search(r'v-(if|show)="false"', tag):
        return None
    return {"id": sid, "title": t_call(tag, "title")}


def parse_submenu(tag, state, dim):
    field = attr(tag, "field")
    holder = False
    if not field:
        # 纯分组用的齿轮（没有配置字段、只把子项缩进挂进来，例如「翻转屏幕」）。
        sid = attr(tag, "id") or ""
        if not sid.startswith("sec3-"):
            return None
        field = camel(sid.removeprefix("sec3-").replace("-", "_"))
        holder = True
    if state["section"] is None:
        return None
    return {
        "kind": "sub",
        "key": field,
        "label": t_call(tag, "label") or find_literal_label(tag),
        "tip": t_call(tag, "tip"),
        "toggle": "no-toggle" not in tag,
        "section": state["section"],
        "level": state["level"],
        "dim": dim,
        "holder": holder,
    }


def parse_row(tag, name, state, dim):
    field = attr(tag, "field")
    if field is None:
        # 少数行没有 `field`：退回 `v-model` / `:model-value` 上绑的字段名，
        # 例如判定模式（`judgeMode`）与宽高双框（`aspectRatio`）。
        m = re.search(r':?v-model="([A-Za-z_]\w*)"', tag)
        if m:
            field = m.group(1)
        elif "aspectRatio" in tag:
            field = "aspectRatio"
        else:
            return None
    if state["section"] is None:
        return None
    return {
        "kind": "switch" if name == "CfgSwitch" else "field",
        "key": field,
        "label": t_call(tag, "label") or find_literal_label(tag),
        "tip": t_call(tag, "tip"),
        "min": attr_num(tag, "min"),
        "max": attr_num(tag, "max"),
        "section": state["section"],
        "level": state["level"],
        "dim": dim,
    }


def find_chart_group(text):
    start = text.index('id="grp-chart"')
    open_at = text.rindex("<PhiGroup", 0, start)
    close_at = text.index("</PhiGroup>", start)
    return text[open_at:close_at + len("</PhiGroup>")]


def kind_of(key, ty):
    if key == "aspectRatio":
        return "F32Opt"
    if key == "judgeMode":
        return "JudgeMode"
    if key == "judgeRangeTransition":
        return "Transition"
    if key == "challengeColor":
        return "ChallengeColor"
    if ty is None:
        return None
    if ty == "bool":
        return "Switch"
    if ty == "f32":
        return "F32"
    if ty == "f64":
        return "F64"
    if ty == "u32":
        return "U32"
    if ty == "usize":
        return "US"
    if ty == "String":
        return "ColorText" if re.search(r"color", key, re.I) else "Text"
    if ty == "[f32; 3]":
        return "Color"
    if ty == "Option<[f32; 3]>":
        return "ColorOpt"
    if ty == "Option<f32>":
        return "F32Opt"
    return None


def resolve(locale, *keys):
    for key in keys:
        if not key:
            continue
        if isinstance(locale.get(key), str):
            return locale[key]
        cur = locale
        ok = True
        for part in key.split("."):
            if isinstance(cur, dict) and part in cur:
                cur = cur[part]
            else:
                ok = False
                break
        if ok and isinstance(cur, str):
            return cur
    return None


def build_rows(fields, locale):
    text = slice_template(open(MAIN, encoding="utf-8").read())
    rows, report = [], []
    state = {"section": None, "level": 0}
    walk(find_chart_group(text), rows, state)

    out = []
    for row in rows:
        key = row["key"]
        if key in SKIP_KEYS:
            report.append("不搬 {}（纯预览开关，没有配置字段）".format(key))
            continue
        if key in HIDE_KEYS:
            report.append("DPSimulator 不显示 {}（游玩页没有这一项）".format(key))
            continue
        snake = EXTRA_FIELDS[key][0] if key in EXTRA_FIELDS else key if "_" in key else camel_to_snake(key)
        ty = fields.get(snake) or (EXTRA_FIELDS[key][1] if key in EXTRA_FIELDS else None)
        if row["kind"] == "sub":
            # PhiSubMenu 自己也带内联输入框（noteAlpha / hitFxAlpha）：有对应字段就照常给控件，
            # 没有字段的（flipScreen 那种）才是纯分组行。
            kind = {"f32": "F32", "f64": "F64"}.get(ty, "None")
            if row.get("holder"):
                kind = "None"
            elif row.get("toggle") and ty == "bool":
                kind = "Switch"
            elif ty == "String":
                kind = "Text"
        else:
            kind = kind_of(key, ty)
        # 颠倒界面：父行是「谱面翻转 / 界面翻转」两个开关的组合，没有独立字段。
        if key == "flipScreen":
            kind = "Switch"
        if kind is None:
            report.append("跳过 {}（Config 里没有 {} 字段）".format(key, snake))
            continue
        name = kebab(snake)
        out.append({
            "key": key,
            "snake": snake,
            "kind": kind,
            "label_key": "item-" + name,
            "tip_key": "item-" + name + "-tip",
            "label_text": resolve(locale, row["label"], kebab(key), key, name),
            "tip_text": resolve(locale, row["tip"], kebab(key) + "-tip", key + "-tip", name + "-tip"),
            "section": row["section"]["id"],
            "level": row["level"],
            "min": row.get("min"), "max": row.get("max"),
            "dim": row.get("dim"),
        })
    return out, report


def sections_of(rows):
    seen, out = set(), []
    for row in rows:
        sid = row["section"]
        if sid and sid not in seen:
            seen.add(sid)
            out.append(sid)
    return out


def tab_ranges(rows):
    """按 DPR 顶层面板切出侧栏各栏目的行区间（行是连续的，直接取游标）。"""
    out = []
    for i, row in enumerate(rows):
        tab = TAB_FTL.get(row["section"], "")
        if out and out[-1][0] == tab:
            out[-1] = (tab, out[-1][1], i + 1)
        else:
            out.append((tab, i, i + 1))
    return out


def num(v, default):
    if v is None:
        return default
    if v == int(v):
        return "{}.0".format(int(v))
    return "{}".format(repr(v)) + "f32"


def rust_str(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def dim_flags(rows):
    """`:disabled` 里引用到的字段 -> snake 名，只保留 Config 里的 bool 字段。"""
    names = {}
    for row in rows:
        expr = row.get("dim")
        if not expr:
            continue
        for atom in re.split(r"[&|]", expr):
            name = atom.lstrip("!")
            if name:
                names.setdefault(name, camel_to_snake(name))
    return names


def kind_text(kind):
    """行字面量里的控件类型一律带 `ExtKind::` 前缀，免得依赖 import 列表。"""
    return "ExtKind::" + kind


def rust_dim(expr, fields):
    """把 `:disabled` 的 JS 表达式翻成 Rust bool 表达式；有非 bool 字段就放弃这一行。"""
    if not expr:
        return None
    out = []
    for part in re.findall(r"[A-Za-z_][A-Za-z0-9_]*|[!&|()]+|\s+", expr):
        if re.fullmatch(r"[!&|()]+|\s+", part):
            out.append(part)
        elif re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", part):
            snake = camel_to_snake(part)
            if fields.get(snake) != "bool":
                return None
            out.append("c." + snake)
        else:
            return None
    return "".join(out)


def write_rust(rows, fields):
    flags = dim_flags(rows)
    lines = [
        "// 由 `DPS/dps-ui/tools/gen_chart_panel.py` 从 DPRecorder 渲染页的谱面面板生成。",
        "// 行顺序、分组、标题、介绍、灰显条件都照搬那边；改面板请改脚本后重新生成，不要手调这里。",
        "",
        "use super::{ExtKind, ExtRef, ExtRow};",
        "use dps::config::Config;",
        "",
        "/// 设置页「谱面」页：DPRecorder 渲染页里 grp-chart 的全部条目，顺序完全一致。",
        "/// 标签与介绍键固定是 `item-<kebab(key)>` 与 `item-<kebab(key)>-tip`。",
        "const fn row(",
        "    key: &'static str,",
        "    label: &'static str,",
        "    tip: &'static str,",
        "    kind: ExtKind,",
        "    section: &'static str,",
        "    level: u8,",
        ") -> ExtRow {",
        "    ExtRow { key, label, tip, kind, min: f32::MIN, max: f32::MAX, section, level }",
        "}",
        "",
        "pub(super) static ROWS_CHART: &[ExtRow] = &[",
    ]
    last = None
    for row in rows:
        if row["section"] != last:
            last = row["section"]
            lines.append("    // " + last)
        if row["min"] is None and row["max"] is None:
            lines.append('    row({}, {}, {}, {}, {}, {}),'.format(
                rust_str(row["key"]), rust_str(row["label_key"]), rust_str(row["tip_key"]),
                kind_text(row["kind"]), rust_str(SECTION_FTL.get(row["section"], ("", ""))[0]), row["level"]))
        else:
            lines.append('    ExtRow {{ key: {}, label: {}, tip: {}, kind: {}, min: {}, max: {}, section: {}, level: {} }},'.format(
                rust_str(row["key"]), rust_str(row["label_key"]), rust_str(row["tip_key"]),
                kind_text(row["kind"]), num(row["min"], "f32::MIN"), num(row["max"], "f32::MAX"),
                rust_str(SECTION_FTL.get(row["section"], ("", ""))[0]), row["level"]))
    lines += ["];", ""]
    lines.append("/// 侧栏各栏目的行区间：栏目标题键、起始行、结束行（左闭右开）。")
    lines.append("pub(super) static CHART_TABS: &[(&str, usize, usize)] = &[")
    for tab, start, end in tab_ranges(rows):
        lines.append("    ({}, {}, {}),".format(rust_str(tab), start, end))
    lines += ["];", ""]
    lines += [
        "/// 每行的灰显系数，原样搬模板里的 `:disabled`：`!` 取反、`&&` 与、`||` 或，",
        "/// 命中的行按 0.45 变淡；表达式里出现非 bool 字段时这一行不做灰显。",
        "pub(super) fn dim_of(c: &Config, key: &str) -> f32 {",
        "    match key {",
    ]
    for row in rows:
        code = rust_dim(row.get("dim") or "", fields)
        if code:
            lines.append("        {} => if {} {{ 0.45 }} else {{ 1. }},".format(rust_str(row["key"]), code))
        elif row.get("dim"):
            DIM_UNSUPPORTED.append((row["key"], row["dim"]))
    lines += ["        _ => 1.,", "    }", "}", ""]
    lines += [
        "/// 每一行的控件类型，`touch` 据此决定点一下是开关、循环还是弹输入框。",
        "pub(super) fn kind(key: &str) -> Option<ExtKind> {",
        "    Some(match key {",
    ]
    for row in rows:
        if row["kind"] != "None":
            lines.append("        {} => ExtKind::{}, ".format(rust_str(row["key"]), row["kind"]))
    lines += ["        _ => return None,", "    })", "}", ""]
    refs = []
    ref_of = {
        "Switch": "B", "F32": "F", "F64": "D", "U32": "U", "US": "US",
        "Text": "T", "ColorText": "T", "Color": "C", "ColorOpt": "CO", "F32Opt": "FO",
    }
    for row in rows:
        if row["key"] == "judgeMode":
            refs.append('        "judgeMode" => ExtRef::G(&mut c.all_good, &mut c.all_bad),')
        elif row["key"] == "judgeRangeTransition":
            refs.append('        "judgeRangeTransition" => ExtRef::TR(c),')
        elif row["key"] == "challengeColor":
            refs.append('        "challengeColor" => ExtRef::CC(&mut c.challenge_color),')
        elif row["key"] == "flipScreen":
            pass
        elif row["kind"] in ref_of:
            refs.append('        {} => ExtRef::{}(&mut c.{}),'.format(
                rust_str(row["key"]), ref_of[row["kind"]], row["snake"]))
    lines += [
        "/// 谱面页每一行指向的配置字段；纯分组行（`ExtKind::None`）没有可写字段，返回 `None`。",
        "pub(super) fn chart_ref<'a>(c: &'a mut Config, key: &str) -> Option<ExtRef<'a>> {",
        "    Some(match key {",
        *refs,
        "        _ => return None,",
        "    })",
        "}",
        "",
    ]
    return "\n".join(lines)


def missing_texts(rows):
    out = [r["label_key"] for r in rows if not r["label_text"] and r["label_key"] not in RAW_TEXT]
    out += [r["tip_key"] for r in rows if not r["tip_text"] and r["tip_key"] not in RAW_TEXT]
    return out


def ftl_additions(rows, locale):
    text = open(FTL, encoding="utf-8").read()
    have = set(re.findall(r"^([\w-]+)\s*=", text, flags=re.M))
    add = []
    for sid in sections_of(rows):
        key, title_key = SECTION_FTL.get(sid, ("", ""))
        if not key or key in have or key in [it[0] for it in add]:
            continue
        value = resolve(locale, title_key, "title." + sid.removeprefix("sec-"))
        if value:
            add.append((key, value))
    for row in rows:
        for key, value in ((row["label_key"], row["label_text"]), (row["tip_key"], row["tip_text"])):
            value = value or RAW_TEXT.get(key)
            if key in have or key in [it[0] for it in add]:
                continue
            if value:
                add.append((key, value))
    return add


def validate(rows):
    """生成后自检：每行的标题 / 介绍键都要在 zh-CN 的 ftl 里，缺键时界面会直接显示键名。"""
    text = open(FTL, encoding="utf-8").read()
    have = set(re.findall(r"^([\w-]+)\s*=", text, flags=re.M))
    miss = []
    for row in rows:
        for key in (row["label_key"], row["tip_key"]):
            if key and key not in have and key not in miss:
                miss.append(key)
    print("自检：{} 行、{} 个分组，缺文案键 {} 个{}".format(
        len(rows), len(sections_of(rows)), len(miss), "：" + ", ".join(miss) if miss else ""))


def main():
    fields = parse_config_fields(CONFIG_RS)
    locale = json.load(open(LOCALE, encoding="utf-8"))
    rows, report = build_rows(fields, locale)
    text = write_rust(rows, fields)
    add = ftl_additions(rows, locale)
    for key, expr in DIM_UNSUPPORTED:
        print("灰显表达式翻不出来，已忽略:", key, expr)
    if "--dry" in sys.argv:
        for row in rows:
            print(json.dumps(row, ensure_ascii=False))
        print("---- sections")
        for sid in sections_of(rows):
            print(sid, SECTION_FTL.get(sid))
        print("---- report")
        for line in report:
            print(line)
        print("---- 文案待补:", len(missing_texts(rows)))
        return
    if "--emit" in sys.argv:
        # 受限环境里子进程写不了仓库，先打印出来再交给上层落盘。
        print(text)
        print("---- FTL")
        for key, value in add:
            print("{} = {}".format(key, value.replace('"', '\\"')))
        print("---- report")
        for line in report:
            print(line)
        print("---- 文案待补:", len(missing_texts(rows)))
        return
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    open(OUT, "w", encoding="utf-8", newline="\n").write(text)
    if add:
        with open(FTL, "a", encoding="utf-8", newline="\n") as f:
            f.write("\n# DPRecorder 谱面面板搬过来的标题与介绍。\n")
            for key, value in add:
                f.write("{} = {}\n".format(key, value.replace("\n", " ")))
    for line in report:
        print(line)
    print("rows:", len(rows), "ftl:", len(add))
    validate(rows)


if __name__ == "__main__":
    main()
