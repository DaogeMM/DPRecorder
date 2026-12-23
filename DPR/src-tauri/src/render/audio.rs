//! 音频重采样、声道增益与打击音定位。

use super::*;
use std::io::{BufWriter, Write};

/// 把音频线性重采样到 `target_rate`（保持时长与音高；`Frame` 自带 `interpolate`）。
///
/// 资源包与曲子里的音频不一定是 48kHz（自制材质包常见 44.1kHz），而渲染管线固定按 48000
/// 合成 ⇒ 这里统一就地重采样，采样率对不上时只留一条 `warn`，不让整个渲染
/// 因为这一条音频失败。
pub(crate) fn resample_to(clip: &AudioClip, target_rate: u32, name: &str) -> AudioClip {
    let rate = clip.sample_rate();
    if rate == target_rate || rate == 0 {
        return clip.clone();
    }
    let frames = clip.frames();
    if frames.is_empty() {
        return AudioClip::from_raw(Vec::new(), target_rate);
    }
    warn!(
        "[音频] `{}` 的采样率 {}Hz，已重采样到 {}Hz",
        name, rate, target_rate
    );
    let out_frames =
        ((frames.len() as f64 * target_rate as f64 / rate as f64).ceil() as usize).max(1);
    let mut out = Vec::with_capacity(out_frames);
    for i in 0..out_frames {
        let pos = i as f64 * rate as f64 / target_rate as f64;
        let i0 = (pos.floor() as usize).min(frames.len() - 1);
        let i1 = (i0 + 1).min(frames.len() - 1);
        let frac = (pos - i0 as f64) as f32;
        out.push(frames[i0].interpolate(&frames[i1], frac));
    }
    AudioClip::from_raw(out, target_rate)
}

/// 把「声道设定」编成 ffmpeg 滤镜片段：先统一成立体声，再按增益收放左右声道。
///
/// 单声道素材（按键音就是）先 `aformat` 复制成两个声道，`pan` 的 `c0`/`c1` 才有意义；
/// 两个增益都是 1 时返回空串，成片音轨保持原样、不加多余滤镜。
/// 增益小于 0 没有物理意义，这里按下限 0（静音）处理。
pub(crate) fn channel_gain_filter(left: f32, right: f32) -> String {
    let (left, right) = (left.max(0.), right.max(0.));
    if left == 1. && right == 1. {
        return String::new();
    }
    format!(",aformat=channel_layouts=stereo,pan=stereo|c0={left}*c0|c1={right}*c1")
}

/// 「立体按键」：按按键的横向位置（谱面坐标 -1..1）把打击音分到四个声道分区。
///
/// 最外侧两段（|x| ≥ 0.5）只响靠边的那一侧（对侧完全静音）；中间两段（|x| < 0.5）
/// 保持靠边一侧满增益，另一侧从居中的 1 线性降到 0，走到 ±0.5 时正好接上「单侧响」。
/// 这样居中时左右都是 1（和关闭时听到的一样），越靠边越偏，没有台阶感。
pub(crate) fn stereo_hit_gains(enabled: bool, position: f64) -> (f32, f32) {
    if !enabled {
        return (1., 1.);
    }
    let x = position.clamp(-1., 1.) as f32;
    if x < 0. {
        (1., (1. + 2. * x).clamp(0., 1.))
    } else {
        ((1. - 2. * x).clamp(0., 1.), 1.)
    }
}

/// 把一段 f32 立体声交错采样直接写成 32 位浮点 WAV。
///
/// 临时音轨只在进程内生成，交给主 ffmpeg 当输入；直接写 WAV 可以省掉过去为了转出同样
/// 字节而要额外启动的 ffmpeg 进程与管道拷贝。
pub(crate) fn write_audio_wav(output: &Path, sample_rate: u32, samples: &[f32]) -> Result<()> {
    let data_len = samples.len() * std::mem::size_of::<f32>();
    if data_len > (u32::MAX - 36) as usize {
        bail!(
            "音频太长，WAV 单文件放不下（{} 字节）：{}",
            data_len,
            output.display()
        );
    }
    let data_len = data_len as u32;
    let mut writer = BufWriter::with_capacity(64 * 1024, std::fs::File::create(output)?);
    writer.write_all(b"RIFF")?;
    writer.write_all(&(36 + data_len).to_le_bytes())?;
    writer.write_all(b"WAVEfmt ")?;
    writer.write_all(&16u32.to_le_bytes())?;
    writer.write_all(&3u16.to_le_bytes())?; // IEEE float
    writer.write_all(&2u16.to_le_bytes())?; // stereo
    writer.write_all(&sample_rate.to_le_bytes())?;
    writer.write_all(&(sample_rate * 8).to_le_bytes())?; // byte rate = rate * 2ch * 4B
    writer.write_all(&8u16.to_le_bytes())?; // block align
    writer.write_all(&32u16.to_le_bytes())?; // bits per sample
    writer.write_all(b"data")?;
    writer.write_all(&data_len.to_le_bytes())?;
    let bytes = unsafe {
        std::slice::from_raw_parts(
            samples.as_ptr() as *const u8,
            std::mem::size_of_val(samples),
        )
    };
    writer.write_all(bytes)?;
    writer.flush()?;
    Ok(())
}
