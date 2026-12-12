use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// 谱面信息里的文本字段宽松读取。
///
/// 曲名、曲师、难度这些字段在谱面文件里常被写成裸数字（例如曲名 `996`），
/// 按 `String` 直接反序列化会让整份 info.yml 失败，界面上只看到「加载谱面信息失败」。
/// 这里把字符串、整数、浮点、布尔都读成 `String`，`null` 读成空串（`Option` 字段仍是 `None`）。
mod text {
    use serde::de::{self, Visitor};
    use serde::{Deserialize, Deserializer};

    /// 一个「什么标量都收」的访问器，`None` 表示 null。
    struct AnyText;

    impl<'de> Visitor<'de> for AnyText {
        type Value = Option<String>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("字符串或数字")
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
            Ok(Some(v.to_string()))
        }

        fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
            Ok(Some(v))
        }

        fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
            Ok(Some(v.to_string()))
        }

        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
            Ok(Some(v.to_string()))
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
            Ok(Some(v.to_string()))
        }

        fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
            Ok(Some(v.to_string()))
        }

        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_any(AnyText)
        }
    }

    struct TextValue(Option<String>);

    impl<'de> Deserialize<'de> for TextValue {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            d.deserialize_any(AnyText).map(TextValue)
        }
    }

    pub fn string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        TextValue::deserialize(d).map(|v| v.0.unwrap_or_default())
    }

    pub fn option<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        TextValue::deserialize(d).map(|v| v.0)
    }

    pub fn strings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
        Vec::<TextValue>::deserialize(d).map(|v| v.into_iter().filter_map(|v| v.0).collect())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[repr(u8)]
#[serde(rename_all = "lowercase")]
pub enum ChartFormat {
    Rpe = 0,
    Pec = 1,
    Pgr = 2,
    Pbc = 3,
    /// Rizline 的 `chart.json`：引擎直接读，不经任何转谱。
    Rizline = 4,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
pub struct ChartInfo {
    pub id: Option<i32>,
    pub uploader: Option<i32>,

    #[serde(deserialize_with = "text::string")]
    pub name: String,
    pub lvl: f32,
    #[serde(deserialize_with = "text::string")]
    pub diff: String,
    #[serde(deserialize_with = "text::string")]
    pub level: String,
    #[serde(deserialize_with = "text::string")]
    pub difficulty: String,
    #[serde(deserialize_with = "text::string")]
    pub charter: String,
    #[serde(deserialize_with = "text::string")]
    pub composer: String,
    #[serde(deserialize_with = "text::string")]
    pub illustrator: String,

    pub chart: String,
    pub format: Option<ChartFormat>,
    pub music: String,
    pub illustration: String,
    #[serde(deserialize_with = "text::option")]
    pub unlock_video: Option<String>,

    pub preview_start: f64,
    pub preview_end: Option<f64>,
    pub aspect_ratio: f32,
    pub force_aspect_ratio: bool,
    pub background_dim: f32,
    pub line_length: f32,
    pub offset: f64,
    #[serde(deserialize_with = "text::option")]
    pub tip: Option<String>,
    #[serde(deserialize_with = "text::strings")]
    pub tags: Vec<String>,

    #[serde(deserialize_with = "text::string")]
    pub intro: String,

    pub hold_partial_cover: bool,
    pub negative_length_hold: bool,
    pub note_uniform_scale: bool,
    pub score_total: u32,
    pub hold_particle_interval_ratio: f32,
    pub fold_animation: bool,
    /// Berry Melody 兼容：长条不画头、按下去不放打击音，头与尾各算一个按键。
    ///
    /// 这三条是一个整体，都由它控制；`info.yml` 里写 `berryHold: true`。
    pub berry_hold: bool,

    pub created: Option<DateTime<Utc>>,
    pub updated: Option<DateTime<Utc>>,
    pub chart_updated: Option<DateTime<Utc>>,
}

/// 定数的显示文本：整数不带小数（`15` 不写成 `15.0`），有小数保留一位，0 / 负数给空串。
pub fn format_level_text(lvl: f32) -> String {
    if !lvl.is_finite() || lvl <= 0. {
        return String::new();
    }
    let rounded = (lvl * 10.).round() / 10.;
    if (rounded - rounded.round()).abs() < f32::EPSILON {
        format!("{}", rounded as i32)
    } else {
        format!("{rounded:.1}")
    }
}

/// 把难度文本拆回难度标识与定数：`AT Lv.15.0` → (`AT`, 15.0)，`IN 16.5` → (`IN`, 16.5)，
/// 只有数字的 `15.0` → (None, 15.0)，只有标识的 `AT` → (`AT`, None)。
///
/// 信息文件（尤其 `info.txt` / 旧谱面）常常只写整串难度文本，读进来时要拆开才能填
/// 难度标识与定数两个字段，否则界面上会退回默认的 `UK`。
pub fn parse_difficulty(text: &str) -> (Option<String>, Option<f32>) {
    let text = text.trim();
    if text.is_empty() {
        return (None, None);
    }
    // 「Lv.」之后的数字最可靠；没有就取末尾的数字（可带一个小数点）。
    let (tag, num) = match text.to_ascii_lowercase().rfind("lv.") {
        Some(pos) => (&text[..pos], &text[pos + 3..]),
        None => {
            let cut = text
                .char_indices()
                .rev()
                .take_while(|(_, c)| c.is_ascii_digit() || *c == '.')
                .last()
                .map(|(idx, _)| idx)
                .unwrap_or(text.len());
            (&text[..cut], &text[cut..])
        }
    };
    let num = num.trim().trim_end_matches('.');
    let lvl = num.parse::<f32>().ok().filter(|it| it.is_finite() && *it >= 0.);
    let tag = tag.trim();
    let tag = (!tag.is_empty()).then(|| tag.to_string());
    (tag, lvl)
}

/// 由难度标识与定数拼出难度文本：`IN` + `15.2` → `IN Lv.15.2`；缺一边时只写有的那半。
pub fn compose_difficulty(diff: &str, lvl: f32) -> String {
    let tag = diff.trim();
    let num = format_level_text(lvl);
    match (tag.is_empty(), num.is_empty()) {
        (true, true) => String::new(),
        (true, false) => format!("Lv.{num}"),
        (false, true) => tag.to_string(),
        (false, false) => format!("{tag} Lv.{num}"),
    }
}

/// 难度文本：谱面里写了整串就用它（缺 `Lv.` 时补上定数），整串都没有才由标识 + 定数拼。
pub fn difficulty_text_of(text: &str, diff: &str, lvl: f32) -> String {
    let text = text.trim();
    if !text.is_empty() {
        if text.contains("Lv.") {
            return text.to_string();
        }
        let num = format_level_text(lvl);
        return if num.is_empty() { text.to_string() } else { format!("{text} Lv.{num}") };
    }
    compose_difficulty(diff, lvl)
}

impl ChartInfo {
    /// 难度文本：谱面里写了整串就用它（缺 `Lv.` 时补上定数），整串都没有才由标识 + 定数拼。
    pub fn composed_difficulty(&self) -> String {
        difficulty_text_of(&self.difficulty, &self.diff, self.lvl)
    }
}

impl Default for ChartInfo {
    fn default() -> Self {
        Self {
            id: None,
            uploader: None,

            name: "UK".to_string(),
            lvl: 1.,
            diff: "UK".to_string(),
            level: "UK  Lv.1".to_string(),
            difficulty: "UK  Lv.1".to_string(),
            charter: "UK".to_string(),
            composer: "UK".to_string(),
            illustrator: "UK".to_string(),
            unlock_video: None,

            chart: "chart.json".to_string(),
            format: None,
            music: "song.mp3".to_string(),
            illustration: "background.png".to_string(),

            preview_start: 0.,
            preview_end: None,
            aspect_ratio: 16. / 9.,
            force_aspect_ratio: false,
            background_dim: 0.1,
            line_length: 6.0,
            offset: 0.,
            tip: None,
            tags: Vec::new(),

            intro: String::new(),

            hold_partial_cover: false,
            negative_length_hold: true,
            note_uniform_scale: false,
            score_total: 1_000_000,
            hold_particle_interval_ratio: 1.0,
            fold_animation: false,
            berry_hold: false,

            created: None,
            updated: None,
            chart_updated: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ChartInfo;

    /// 曲名、曲师、难度写成裸数字时也要能读出来。
    #[test]
    fn numeric_text_fields_are_read_as_string() {
        let yaml = r#"
name: 996
composer: 996
charter: 996
illustrator: 996
diff: 996
level: 996
difficulty: 996
intro: 996
tip: 996
tags: [996, "IN", 15.5]
lvl: 15
"#;
        let info: ChartInfo = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(info.name, "996");
        assert_eq!(info.composer, "996");
        assert_eq!(info.charter, "996");
        assert_eq!(info.illustrator, "996");
        assert_eq!(info.diff, "996");
        assert_eq!(info.level, "996");
        assert_eq!(info.difficulty, "996");
        assert_eq!(info.intro, "996");
        assert_eq!(info.tip.as_deref(), Some("996"));
        assert_eq!(info.tags, vec!["996", "IN", "15.5"]);
        assert_eq!(info.lvl, 15.);
    }

    /// 没写这些字段时仍走默认值，`null` 读成空串 / None。
    #[test]
    fn missing_or_null_text_fields_fall_back() {
        let info: ChartInfo = serde_yaml::from_str("name: null").unwrap();
        assert_eq!(info.name, "");
        assert_eq!(info.composer, "UK");
        assert_eq!(info.tip, None);
        assert!(info.tags.is_empty());
    }

    /// Berry 长按兼容的开关：`info.yml` 里按 camelCase 写成 `berryHold`。
    #[test]
    fn berry_hold_flag_is_read_from_yaml() {
        let info: ChartInfo = serde_yaml::from_str("name: x\nberryHold: true\n").unwrap();
        assert!(info.berry_hold);
        let info: ChartInfo = serde_yaml::from_str("name: x\n").unwrap();
        assert!(!info.berry_hold);
    }
}
