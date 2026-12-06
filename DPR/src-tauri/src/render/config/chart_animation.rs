//! 「谱面动画」TOML 的读写：预览、导出与 `patch_chart_animation`。

use super::*;

/// 八套演出动画的默认值（扁平的一个 JSON 对象，键名与 `RenderConfig` 的字段同名）。
///
/// 默认值的唯一来源是 `assets/chart-animation.toml`：`RenderConfig::default()` 从
/// `dps::config::Config::default()` 取，后者又读那个文件。前端启动时拉一次，覆盖自己那份。
#[tauri::command]
pub fn chart_animation_defaults() -> serde_json::Value {
    let Ok(serde_json::Value::Object(all)) = serde_json::to_value(RenderConfig::default()) else {
        return serde_json::Value::Object(serde_json::Map::new());
    };
    let picked = all
        .into_iter()
        .filter(|(key, _)| CHART_ANIMATION_PREFIXES.iter().any(|p| key.starts_with(p)))
        .collect::<serde_json::Map<_, _>>();
    serde_json::Value::Object(picked)
}

/// 八套演出在 `assets/chart-animation.toml` 里所属的表：`RenderConfig` 的键名去掉族名、
/// 再摘掉 `Sp` 就是表里的键（`xuejiangSpFakeNotes` → `[xuejiang] fakeNotes`，
/// `rrHitFxColor` → `[rr] hitFxColor`）。
pub(crate) const CHART_ANIMATION_FAMILIES: [(&str, &str); 8] = [
    ("xuejiang", "xuejiang"),
    ("baoying", "baoying"),
    ("jingluan", "jingluan"),
    ("qzkago", "qzkago"),
    ("clockParadox", "clockParadox"),
    ("mopemope", "mopemope"),
    ("message", "message"),
    ("rr", "rr"),
];

/// 把调试窗口调好的八套演出参数写回 `assets/chart-animation.toml`，返回写到的文件。
///
/// 只替换现有键的**值**：文件里每个键上面都有一行说明，整篇重新序列化会把注释全丢掉。
/// 落盘前先按 `dps::chart_animation::ChartAnimation` 反序列化一遍（`deny_unknown_fields`
/// 加上全字段必填），拼坏了当场报错、不覆盖原文件。
///
/// 默认值在引擎里是启动时读一次、之后用缓存，所以写完要重启程序才生效。
#[tauri::command]
pub async fn save_chart_animation(
    config: RenderConfig,
) -> Result<String, tauri::ipc::InvokeError> {
    crate::wrap_async(async move { write_chart_animation(&config) }).await
}

pub(crate) fn write_chart_animation(config: &RenderConfig) -> Result<String> {
    let path = dps::chart_animation::source_path().context("找不到 assets/chart-animation.toml")?;
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("读取 {} 失败", path.display()))?;
    let values = chart_animation_values(config);
    let patched = patch_chart_animation(&text, &values);
    let _: dps::chart_animation::ChartAnimation =
        toml::from_str(&patched).context("改完的 chart-animation.toml 解析不了，没有写盘")?;
    std::fs::write(&path, patched).with_context(|| format!("写入 {} 失败", path.display()))?;
    Ok(path.display().to_string())
}

/// 从渲染配置里挑出八套演出的参数，整理成 `表名 → 键名 → 值`。
pub(crate) fn chart_animation_values(config: &RenderConfig) -> FxHashMap<String, FxHashMap<String, toml::Value>> {
    let mut out: FxHashMap<String, FxHashMap<String, toml::Value>> = FxHashMap::default();
    let Ok(serde_json::Value::Object(all)) = serde_json::to_value(config) else {
        return out;
    };
    for (key, value) in all {
        let Some((table, rest)) = CHART_ANIMATION_FAMILIES.iter().find_map(|(family, table)| {
            key.strip_prefix(family).map(|rest| (*table, rest))
        }) else {
            continue;
        };
        let rest = rest.strip_prefix("Sp").unwrap_or(rest);
        let Some(name) = lower_first(rest) else {
            continue;
        };
        let Some(value) = json_to_toml(&value) else {
            continue;
        };
        out.entry(table.to_string()).or_default().insert(name, value);
    }
    out
}

/// `FakeNotes` → `fakeNotes`；空串（键名就是族名本身）返回 `None`。
pub(crate) fn lower_first(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let first = chars.next()?;
    Some(first.to_lowercase().chain(chars).collect())
}

/// JSON 值转 TOML 值，与全局配置同一套写法：浮点最多三位小数（f32 抬成 f64 会带一长串
/// 尾巴），整数保持整数（`burstCombo = 240` 不该写成 `240.0`），颜色统一成大写 `#RRGGBB`
/// （`colorA` / `colorB` / `hitFxColor` 都按色号存，旧文件里的三浮点数组仍然读得懂）。
pub(crate) fn json_to_toml(value: &serde_json::Value) -> Option<toml::Value> {
    use serde_json::Value as Json;
    Some(match value {
        Json::Bool(it) => toml::Value::Boolean(*it),
        Json::Number(it) => match it.as_i64() {
            Some(int) => toml::Value::Integer(int),
            None => toml::Value::Float(crate::common::round_float(it.as_f64()?)),
        },
        Json::String(it) => match color_text(it) {
            Some(hex) => toml::Value::String(hex),
            None => toml::Value::String(it.clone()),
        },
        Json::Array(items) => toml::Value::Array(items.iter().filter_map(json_to_toml).collect()),
        Json::Null | Json::Object(_) => return None,
    })
}

/// 颜色统一写成大写色号；不像颜色的字符串原样返回。
pub(crate) fn color_text(text: &str) -> Option<String> {
    let rgb = crate::color_hex::from_hex(text)?;
    Some(crate::color_hex::to_hex(&rgb))
}

/// 按 `表名 → 键名 → 新值` 逐行改写 TOML 文本，注释、空行与键的顺序原样保留。
pub(crate) fn patch_chart_animation(
    text: &str,
    values: &FxHashMap<String, FxHashMap<String, toml::Value>>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut table = String::new();
    for line in text.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        let trimmed = body.trim_start();
        let indent = &body[..body.len() - trimmed.len()];
        if let Some(name) = trimmed.strip_prefix('[').and_then(|it| it.split(']').next()) {
            table = name.trim().to_string();
            out.push_str(line);
            continue;
        }
        let replaced = trimmed.split_once('=').and_then(|(key, rest)| {
            let name = key.trim();
            let value = values.get(&table)?.get(name)?;
            let mut line = format!("{indent}{name} = {value}");
            if let Some(comment) = split_comment(rest) {
                line.push(' ');
                line.push_str(comment.trim_end());
            }
            Some(line)
        });
        match replaced {
            Some(mut line) => {
                if line.ends_with('\n') {
                    line.pop();
                }
                out.push_str(&line);
                out.push('\n');
            },
            None => out.push_str(line),
        }
    }
    out
}

/// 从 TOML 一行的「等号后面」里切出注释：只认引号外的 `#`
/// （`hitFxColor = "#FBA373"` 的值里就有一个 `#`，找第一个 `#` 会把值本身切断）。
pub(crate) fn split_comment(rest: &str) -> Option<&str> {
    let mut quoted = false;
    let mut escaped = false;
    for (offset, ch) in rest.char_indices() {
        match ch {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '#' if !quoted => return Some(&rest[offset..]),
            _ => {},
        }
    }
    None
}
