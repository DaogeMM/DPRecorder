//! 音频重采样、声道增益与打击音定位。

use super::*;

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

/// 把一段 f32 立体声交错采样写成 wav（交给 ffmpeg 转发）。
///
/// 主 ffmpeg 开跑前就要拿到所有音轨，而「哪些按键溺水死了」只有帧循环跑完才知道，所以打击音轨
/// 分两次写：主 ffmpeg 那一趟先给一条等长静音占位（保持滤镜结构不变），帧循环之后再写真正这条。
pub(crate) fn write_audio_wav(ffmpeg: &str, output: &Path, sample_rate: u32, samples: &[f32]) -> Result<()> {
    let mut proc = cmd_hidden(ffmpeg)
        .args(
            format!(
                "-y -f f32le -ar {} -ac 2 -i pipe:0 -c:a pcm_f32le -f wav",
                sample_rate
            )
            .split_whitespace(),
        )
        .arg(output)
        .args(["-loglevel", "warning"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| tl!("run-ffmpeg-failed"))?;
    {
        let input = proc.stdin.as_mut().unwrap();
        let byte_slice = unsafe {
            std::slice::from_raw_parts(
                samples.as_ptr() as *const u8,
                std::mem::size_of_val(samples),
            )
        };
        let mut writer = BufWriter::with_capacity(64 * 1024, input);
        writer.write_all(byte_slice)?;
        writer.flush()?;
    }
    let status = proc.wait()?;
    if !status.success() {
        bail!("{}", wav_failure_message("audio", output, status.code()));
    }
    Ok(())
}

/// 写 wav 那趟 ffmpeg 失败时的报错文字：哪条音轨、写到哪个文件、退出码是什么意思。
///
/// 这条音轨是主 ffmpeg 的输入，没写成时下游只会报「Output file is empty, nothing was
/// encoded」这种看不出根因的日志，所以把路径与解码后的退出码一起说清楚。
fn wav_failure_message(track: &str, output: &Path, code: Option<i32>) -> String {
    format!(
        "写{track}音轨 {} 失败：ffmpeg 退出码 {}",
        output.display(),
        crate::diagnose::format_exit_code(code.unwrap_or_default())
    )
}

/// 写一条指定长度的**静音** wav（分块写，避免再分配一整块静音缓冲）。
pub(crate) fn write_silent_wav(ffmpeg: &str, output: &Path, sample_rate: u32, samples: usize) -> Result<()> {
    let mut proc = cmd_hidden(ffmpeg)
        .args(
            format!(
                "-y -f f32le -ar {} -ac 2 -i pipe:0 -c:a pcm_f32le -f wav",
                sample_rate
            )
            .split_whitespace(),
        )
        .arg(output)
        .args(["-loglevel", "warning"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| tl!("run-ffmpeg-failed"))?;
    {
        let input = proc.stdin.as_mut().unwrap();
        let mut writer = BufWriter::with_capacity(64 * 1024, input);
        let chunk = vec![0u8; 64 * 1024];
        let mut left = samples * std::mem::size_of::<f32>();
        while left > 0 {
            let n = left.min(chunk.len());
            writer.write_all(&chunk[..n])?;
            left -= n;
        }
        writer.flush()?;
    }
    let status = proc.wait()?;
    if !status.success() {
        bail!("{}", wav_failure_message("静音", output, status.code()));
    }
    Ok(())
}

/// 把这一遍渲染里真正播放过的进水 / 岩浆音效写成一条 wav，返回 wav 与实际铺进去的事件数。
///
/// 这些音效由引擎实时播放（`sasa::Sfx`），主 ffmpeg 进程在开跑前拿不到，只能等帧循环跑完
/// 再补写：视频路径交给 `mix_water_sfx` 重混，逐帧导出直接混进 `audio.wav`。
pub(super) fn write_water_sfx_wav(
    ffmpeg: &str,
    events: &[(f64, usize, f32)],
    lava_events: &[(f64, usize, f32)],
    sample_rate: u32,
    video_length: f64,
    before_time: f64,
    speed_time_ratio: f64,
    play_start_time: f64,
) -> Result<(TempPath, usize)> {
    let sample_rate_f64 = sample_rate as f64;

    // 1) 解码素材，统一成目标采样率的立体声交错样本。
    //    进水与岩浆各自一份素材表，事件下标在**自己那张表里**取模 —— 两边都缺素材时各自
    //    为空即可，互不影响。
    fn decode_source(bytes: &[u8], sample_rate_f64: f64) -> Result<Vec<f32>> {
        let clip = AudioClip::new(bytes.to_vec()).context("decode water / lava sfx")?;
        let rate = clip.sample_rate().max(1) as f64;
        let data = clip.to_vec();
        // `AudioClip` 不给声道字段，用「帧数 = 时长 × 采样率」反推，再夹到 1..=2 声道
        let frames = ((clip.length() as f64 * rate).round() as usize).max(1);
        let channels = (data.len() / frames).clamp(1, 2);
        let out_frames = ((frames as f64 * sample_rate_f64 / rate).ceil() as usize).max(1);
        let mut out = Vec::with_capacity(out_frames * 2);
        for i in 0..out_frames {
            let pos = i as f64 * rate / sample_rate_f64;
            let i0 = pos.floor() as usize;
            let i1 = (i0 + 1).min(frames - 1);
            let frac = (pos - i0 as f64) as f32;
            for c in 0..2 {
                let c = c.min(channels - 1);
                let s0 = data.get(i0 * channels + c).copied().unwrap_or_default();
                let s1 = data.get(i1 * channels + c).copied().unwrap_or_default();
                out.push(s0 + (s1 - s0) * frac);
            }
        }
        Ok(out)
    }
    let mut water_src: Vec<Vec<f32>> = Vec::new();
    for bytes in dps::core::water::hit_sfx_bytes().iter() {
        water_src.push(decode_source(bytes, sample_rate_f64)?);
    }
    let mut lava_src: Vec<Vec<f32>> = Vec::new();
    for bytes in dps::core::lava::sfx_bytes().iter() {
        lava_src.push(decode_source(bytes, sample_rate_f64)?);
    }

    // 2) 铺进一条与视频等长的缓冲区（末尾多留最长素材的长度）
    let longest = water_src
        .iter()
        .chain(lava_src.iter())
        .map(|s| s.len())
        .max()
        .unwrap_or(0);
    let total = ((video_length.max(0.) * sample_rate_f64).ceil() as usize) * 2 + longest;
    let mut water = vec![0f32; total];
    // 谱面时间 -> 视频里的位置（和 `place_sfx` 给音符音效用的是同一套换算）；引擎的实例池是
    // 「素材轮流建」的，下标取模落回素材（`idx` 可能 >= 素材数）。
    fn place_events(
        events: &[(f64, usize, f32)],
        sources: &[Vec<f32>],
        buf: &mut [f32],
        sample_rate_f64: f64,
        before_time: f64,
        speed_time_ratio: f64,
        play_start_time: f64,
    ) -> usize {
        if sources.is_empty() {
            return 0;
        }
        let mut played = 0usize;
        for &(time, idx, volume) in events {
            let position = before_time + (time - play_start_time) * speed_time_ratio;
            if position < 0. {
                continue;
            }
            let Some(src) = sources.get(idx % sources.len()) else {
                continue;
            };
            let start = (position * sample_rate_f64).round() as usize * 2;
            if start >= buf.len() {
                continue;
            }
            for (i, sample) in src.iter().enumerate() {
                let pos = start + i;
                if pos >= buf.len() {
                    break;
                }
                buf[pos] += *sample * volume;
            }
            played += 1;
        }
        played
    }
    let mut played = place_events(
        events,
        &water_src,
        &mut water,
        sample_rate_f64,
        before_time,
        speed_time_ratio,
        play_start_time,
    );
    played += place_events(
        lava_events,
        &lava_src,
        &mut water,
        sample_rate_f64,
        before_time,
        speed_time_ratio,
        play_start_time,
    );
    // 3) 写成采样率与音轨一致的 wav
    // 进水 / 受伤音效单独成一条 wav 交给最后的 remux；文件名也用 `sfx`，
    // 和按键音轨（`sfx`）在日志与临时目录里保持一致。
    let water_wav = TempPath::new("sfx");
    {
        let mut proc = cmd_hidden(ffmpeg)
            .args(
                format!(
                    "-y -f f32le -ar {} -ac 2 -i pipe:0 -c:a pcm_f32le -f wav",
                    sample_rate
                )
                .split_whitespace(),
            )
            .arg(water_wav.path())
            .args(["-loglevel", "warning"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| tl!("run-ffmpeg-failed"))?;
        {
            let input = proc.stdin.as_mut().unwrap();
            let byte_slice = unsafe {
                std::slice::from_raw_parts(
                    water.as_ptr() as *const u8,
                    std::mem::size_of_val(water.as_slice()),
                )
            };
            let mut writer = BufWriter::with_capacity(64 * 1024, input);
            writer.write_all(byte_slice)?;
            writer.flush()?;
        }
        let status = proc.wait()?;
        if !status.success() {
            bail!(
                "{}",
                wav_failure_message("进水 / 受伤", water_wav.path(), status.code())
            );
        }
    }
    drop(water);
    Ok((water_wav, played))
}

/// 把这一遍渲染里真正播放过的进水 / 岩浆音效（见 [`dps::core::water::take_sfx_events`] 与
/// [`dps::core::lava::take_sfx_events`]）混进渲染好的视频。
///
/// 这些音效由引擎实时播放（`sasa::Sfx`），而主 ffmpeg 进程在开跑前就要拿到三条 wav 轨，
/// 所以只能等视频写完再补一遍：`-c:v copy` 只重混音频、不重编码画面，代价很小。
/// 素材（[`dps::core::water::hit_sfx_bytes`] / [`dps::core::lava::sfx_bytes`]）是 44.1 kHz 的
/// mp3，这里线性重采样到音轨的 48 kHz；事件时刻是引擎的**谱面时间**，按「音符音效」那套公式
/// 换算成视频里的位置（`before_time + (t - play_start_time) * speed_time_ratio`）。
/// 音量已由引擎按 `water_sfx_volume` / `lava_sfx_volume` 施加在事件里，这里不再乘全局
/// `volume_sfx`（与实时播放一致）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn mix_water_sfx(
    ffmpeg: &str,
    output_path: &Path,
    events: &[(f64, usize, f32)],
    lava_events: &[(f64, usize, f32)],
    sfx_wav: Option<&Path>,
    volume_sfx: f32,
    sample_rate: u32,
    video_length: f64,
    before_time: f64,
    speed_time_ratio: f64,
    play_start_time: f64,
    hires: bool,
    force_limit: bool,
    limit_threshold: f32,
    sfx_channel_gain: &str,
    separate_tracks: bool,
) -> Result<()> {
    let (water_wav, played) = write_water_sfx_wav(
        ffmpeg,
        events,
        lava_events,
        sample_rate,
        video_length,
        before_time,
        speed_time_ratio,
        play_start_time,
    )?;
    // 缺 `appendant.water.zip` / `appendant.lavafall.zip` 时这里没有素材，但**不能**因此整体
    // 返回：真正的打击音轨（`sfx_wav`）也靠这趟 remux 混进视频，提前返回就等于把打击音整条
    // 丢掉，成片只剩背景音（主 ffmpeg 那条打击轨是静音占位）。
    if played == 0 && sfx_wav.is_none() {
        return Ok(());
    }

    // 4) remux：视频流原样 copy，把进水音轨 / 打击音轨混进原音轨
    let mut chain = String::new();
    if sfx_wav.is_some() {
        // 打击音轨在主 ffmpeg 那一趟只是 `[1:a]volume=<volume_sfx>` 的静音占位，
        // 真正的声音在这里补上音量与左右声道（和音乐那一路同一套「先立体声再 pan」）。
        chain += &format!("[2:a]volume={}{}[s];", volume_sfx, sfx_channel_gain);
    }
    chain += "[1:a]";
    if force_limit {
        // 同上：`alimiter` 的 `limit` 量程 0.0625 ~ 1。
        chain += &format!(
            "alimiter=limit={}:level=false:attack=0.1:release=1",
            limit_threshold.clamp(0.0625, 1.0)
        );
    } else {
        chain += "anull";
    }
    chain += "[w];";
    let map = if separate_tracks {
        // 分离音轨：音乐那条原样带过，进水与打击音只混进按键音那条（0 = 音乐、1 = 按键音）。
        chain += "[0:a:0]anull[am];[0:a:1][w]";
        if sfx_wav.is_some() {
            chain += "[s]amix=inputs=3:duration=first:normalize=0[as0];";
        } else {
            chain += "amix=inputs=2:duration=first:normalize=0[as0];";
        }
        if hires {
            chain += "[as0]anull[as]";
        } else {
            chain += "[as0]alimiter=limit=1.0:level=false:attack=0.1:release=1[as]";
        }
        " -map [am] -map [as] -metadata:s:a:1 title=sfx -metadata:s:a:1 handler_name=sfx"
    } else {
        chain += "[0:a][w]";
        if sfx_wav.is_some() {
            chain += "[s]amix=inputs=3:duration=first:normalize=0";
        } else {
            chain += "amix=inputs=2:duration=first:normalize=0";
        }
        if hires {
            chain += "[a]";
        } else {
            chain += "[a0];[a0]alimiter=limit=1.0:level=false:attack=0.1:release=1[a]";
        }
        " -map [a]"
    };

    // 第二趟（混轨）先写到旁边一个临时文件，成功后再改名回 `output_path`；
    // 临时文件名用 `sfx` 标出「这是音轨那一步的产物」（按键音轨同样叫 sfx）。
    let mixed_path = output_path.with_extension(if hires {
        "sfx.mov"
    } else {
        "sfx.mp4"
    });
    let args = format!(
        "-c:a {} -c:v copy -movflags +faststart -filter_complex {} -map 0:v:0{} -f {}",
        if hires {
            "pcm_f32le"
        } else {
            "aac -b:a 320k"
        },
        chain,
        map,
        if hires { "mov" } else { "mp4" }
    );
    let mut remux = cmd_hidden(ffmpeg);
    remux
        .args(["-y", "-i"])
        .arg(output_path)
        .args(["-i"])
        .arg(water_wav.path());
    if let Some(path) = sfx_wav {
        remux.args(["-i"]).arg(path);
    }
    let status = remux
        .args(args.split_whitespace())
        .arg(&mixed_path)
        .args(["-loglevel", "warning"])
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| tl!("run-ffmpeg-failed"))?
        .wait()?;
    if !status.success() {
        let _ = std::fs::remove_file(&mixed_path);
        bail!(
            "混入进水 / 打击音轨失败（ffmpeg 退出码 {}）：原视频 {} 已保留，只是少了这两条音轨",
            crate::diagnose::format_exit_code(status.code().unwrap_or_default()),
            output_path.display()
        );
    }
    std::fs::rename(&mixed_path, output_path).with_context(|| {
        format!(
            "replace {} with {}",
            output_path.display(),
            mixed_path.display()
        )
    })?;
    crate::console!(
        "[混音] 已把 {} 个进水音效{}混入视频音轨：{}",
        played,
        if sfx_wav.is_some() { "与打击音轨" } else { "" },
        output_path.display()
    );
    Ok(())
}
