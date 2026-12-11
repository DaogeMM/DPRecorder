use crate::{
    client::{Chart, Ptr, User},
    dir,
};
use anyhow::Result;
use chrono::{DateTime, Utc};
use dps::{
    config::{Config, Mods},
    info::{difficulty_text_of, ChartInfo},
    scene::SimpleRecord,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, ops::DerefMut, path::Path};

fn default_score_total() -> u32 {
    1_000_000
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefChartInfo {
    pub id: Option<i32>,
    pub uploader: Option<Ptr<User>>,
    pub name: String,
    pub level: String,
    pub lvl: f32,
    pub difficulty: String,
    pub diff: String,
    #[serde(alias = "description")]
    pub intro: String,
    pub charter: String,
    pub composer: String,
    pub illustrator: String,
    #[serde(default="default_score_total")]
    pub score_total: u32,
    pub created: Option<DateTime<Utc>>,
    pub updated: Option<DateTime<Utc>>,
    pub chart_updated: Option<DateTime<Utc>>,
    #[serde(default)]
    pub has_unlock: bool,
}

impl BriefChartInfo {
    /// 难度文本：整串优先、缺 `Lv.` 补定数、都没有才由标识 + 定数拼（与 `ChartInfo` 同规则）。
    pub fn composed_difficulty(&self) -> String {
        difficulty_text_of(&self.difficulty, &self.diff, self.lvl)
    }

    pub fn from_chart(chart: &Chart) -> Self {
        Self {
            id: Some(chart.id),
            uploader: Some(chart.uploader.clone()),
            name: chart.name.clone(),
            lvl: chart.lvl,
            level: chart.level.clone(),
            difficulty: chart.difficulty.clone(),
            diff: chart.diff.clone(),
            intro: chart.description.clone().unwrap_or_default(),
            charter: chart.charter.clone(),
            composer: chart.composer.clone(),
            illustrator: chart.illustrator.clone(),
            score_total: 1_000_000,
            created: Some(chart.created),
            updated: Some(chart.updated),
            chart_updated: Some(chart.chart_updated),
            has_unlock: false,
        }
    }
}

impl From<ChartInfo> for BriefChartInfo {
    fn from(info: ChartInfo) -> Self {
        Self {
            id: info.id,
            uploader: info.uploader.map(Ptr::new),
            name: info.name,
            level: info.level.clone(),
            difficulty: info.difficulty,
            lvl: info.lvl,
            diff: info.diff,
            intro: info.intro,
            charter: info.charter,
            composer: info.composer,
            illustrator: info.illustrator,
            score_total: info.score_total,
            created: info.created,
            updated: info.updated,
            chart_updated: info.chart_updated,
            has_unlock: info.unlock_video.is_some(),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct LocalChart {
    #[serde(flatten)]
    pub info: BriefChartInfo,
    pub local_path: String,
    /// 加入本地谱面库的时间，导入 / 下载时记下；老数据没有这一项，列表排序时退回文件时间。
    #[serde(default)]
    pub added: Option<DateTime<Utc>>,
    pub record: Option<SimpleRecord>,
    #[serde(default)]
    pub mods: Mods,
    /// 谱面自己的 Mods 是否被玩家改过：没改过时套用设置页的「默认 Mods」。
    #[serde(default)]
    pub mods_customized: bool,
    /// 上次游玩这张谱面时的速度，`None` = 还没记过（用全局值）。
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub played_unlock: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    pub me: Option<User>,
    pub charts: Vec<LocalChart>,
    pub config: Config,
    pub message_check_time: Option<DateTime<Utc>>,
    pub language: Option<String>,
    pub theme: usize,
    pub tokens: Option<(String, String)>,
    pub respacks: Vec<String>,
    pub respack_id: usize,
    pub accept_invalid_cert: bool,
}

impl Data {
    pub async fn init(&mut self) -> Result<()> {
        // 集合式谱面一档难度一条记录，记录名带 `#<难度>`，磁盘上仍是同一个文件夹
        self.charts.retain(|it| dir::chart_path(&it.local_path).is_ok_and(|path| Path::new(&path).exists()));
        let occurred: HashSet<_> = self.charts.iter().map(|it| it.local_path.clone()).collect();
        // 已经记在册的谱面文件夹不用再扫一遍：一个文件夹里的各档难度开头就都扫出来了
        let known: HashSet<_> = self.charts.iter().map(|it| dir::chart_folder(&it.local_path).to_owned()).collect();
        for entry in std::fs::read_dir(dir::custom_charts()?)? {
            let entry = entry?;
            let filename = entry.file_name();
            let filename = filename.to_string_lossy().into_owned();
            // 导入时的暂存目录（`.import-*`）不是谱面
            if filename.starts_with('.') {
                continue;
            }
            let local = format!("custom/{filename}");
            if known.contains(&local) {
                continue;
            }
            // 每档难度一条记录；手抄进来的集合式谱面在这里顺手补齐 `info_<难度>.yml`
            let entries = crate::import::local_chart_entries(&local, None).await.unwrap_or_default();
            for chart in entries {
                if occurred.contains(&chart.local_path) {
                    continue;
                }
                self.charts.push(chart);
            }
        }
        for entry in std::fs::read_dir(dir::downloaded_charts()?)? {
            let entry = entry?;
            let filename = entry.file_name();
            let filename = filename.to_str().unwrap();
            let filename = format!("download/{filename}");
            let Ok(id): Result<i32, _> = filename.parse() else { continue };
            if occurred.contains(&filename) {
                continue;
            }
            let path = entry.path();
            let Ok(mut fs) = dps::fs::fs_from_file(&path) else {
                continue;
            };
            let result = dps::fs::load_info(fs.deref_mut()).await;
            if let Ok(info) = result {
                self.charts.push(LocalChart {
                    info: BriefChartInfo { id: Some(id), ..info.into() },
                    local_path: filename,
                    added: None,
                    record: None,
                    mods: Mods::default(),
                    mods_customized: false,
                    speed: None,
                    played_unlock: false,
                });
            }
        }
        if let Some(res_pack_path) = &mut self.config.res_pack_path {
            if res_pack_path.starts_with('/') {
                // for compatibility
                *res_pack_path = "chart.zip".to_owned();
            }
        }
        self.config.init();
        Ok(())
    }

    pub fn find_chart_by_path(&self, local_path: &str) -> Option<usize> {
        self.charts.iter().position(|local| local.local_path == local_path)
    }
}
