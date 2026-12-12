//! 渲染器用到的音频接口。DPS 自己放音效，这里只要一个占位实现，
//! 让搬过来的绘制代码保持原样（`draw_notes` 里会调用 `play_hit_sound`）。

/// `RenderPipeline::draw_notes` 的音频参数。
///
/// 参考实现里这个类型持有 sasa 的 AudioManager / BGM / 音效句柄；DPS 不引入
/// 那套依赖，所以这里只留一个空壳，接口签名与调用处一致即可。
#[derive(Default)]
pub struct AudioController;

impl AudioController {
    /// 占位实现：什么都不做。DPS 侧的击打音效由引擎自己放。
    ///
    /// `note_type` 的取值沿用谱面 `Note::note_type`（0/2 = 打击，1/3 = 拖动），
    /// 接真音频时按这个分流即可。
    pub fn play_hit_sound(&mut self, _note_type: u32) {}
}
