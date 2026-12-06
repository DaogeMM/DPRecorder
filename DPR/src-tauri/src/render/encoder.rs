//! 编码器列表、硬件编码器判断、YUV 着色器与探测结果的磁盘缓存。

use super::*;

pub const ENCODER_LIST_HEVC: [&str; 4] = ["hevc_nvenc", "hevc_qsv", "hevc_amf", "hevc_vaapi"];
pub const ENCODER_LIST_AVC: [&str; 4] = ["h264_nvenc", "h264_qsv", "h264_amf", "h264_vaapi"];

/// 这个编码器名字是不是「把整条编码都放在显卡上」的预置硬件编码器。
///
/// 只看名字 —— `use_global_config` 分支可能返回全局配置里手填的编码器，
/// 那种情况下**不能**假设它是硬件编码器。
pub(crate) fn is_hardware_encoder_name(encoder: &str) -> bool {
    ENCODER_LIST_HEVC.contains(&encoder) || ENCODER_LIST_AVC.contains(&encoder)
}

/// 这个编码器名字是不是「原生就吃 RGBA」的 NVENC。
///
/// `ffmpeg -h encoder=h264_nvenc` 的 `Supported pixel formats` 里有 `rgba` / `bgr0` /
/// `rgb0` —— 也就是说 RGB→YUV 的转换可以由 **显卡**（NVENC）自己做，不必在 CPU 上过一遍
/// swscale。1080p60 那一趟 swscale 是整条渲染里 CPU 侧最大的一块，所以高性能模式会换成
/// `-pix_fmt rgba` 把它整段省掉。qsv / amf / vaapi / libx* 都没有这个保证，一律不碰。
pub(crate) fn nvenc_native_rgba(encoder: &str) -> bool {
    matches!(encoder, "h264_nvenc" | "hevc_nvenc")
}

/// 真的跑一遍才敢用：拿 lavfi 的小图让这个编码器吃一次 `-pix_fmt rgba`，成功才返回 true。
///
/// 用户可以在设置里手填任意编码器（`customEncoder`），而不同 ffmpeg 构建的 NVENC 支持的
/// 输入格式并不一致；这里失败只是**退回** `-pix_fmt yuv420p`（也就是老行为），不会让渲染挂掉。
pub(crate) fn encoder_accepts_rgba_input(ffmpeg: &String, encoder: &str) -> bool {
    crate::console!("[高性能模式] 探测编码器 {} 能否直接吃 RGBA…", encoder);
    let output = Command::new(ffmpeg)
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=1920x1080:rate=5:duration=1",
            "-pix_fmt",
            "rgba",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ])
        .args(["-loglevel", "warning"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .output();
    matches!(output, Ok(output) if output.status.success())
}

/// 把整帧 RGB 打包成 `yuv420p` 字节流的顶点着色器。
///
/// 全屏矩形摆在裁剪空间里（`Camera2D` 的 zoom 取 1、target 取 0 时世界坐标就是裁剪坐标），
/// 这样片元里的 `uv` 正好就是「本片元在打包贴图里的位置」。`color0` 只是为了让 GPU 的
/// 顶点格式（position / texcoord / color0）对得上，片元侧不读它。
pub(crate) const YUV_VERTEX_SHADER: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;

// uv 必须 highp：它要乘上帧宽再取整，`lowp` 只有 8 位，1920 列会被压成 256 段。
varying highp vec2 uv;
varying lowp vec4 color;

uniform mat4 Model;
uniform mat4 Projection;

void main() {
    gl_Position = Projection * Model * vec4(position, 1);
    uv = texcoord;
    color = color0 / 255.0;
}"#;

/// 把整帧 RGB 打包成 `yuv420p` 字节流的片元着色器，见 [`YUV_VERTEX_SHADER`] 与
/// `render` 里创建打包贴图的那段注释。每个片元写 4 个字节，字节流按
/// `[Y: w×h][U: (w/2)×(h/2)][V: (w/2)×(h/2)]` 排，所以贴图行数 = ceil(高 × 3 / 8)。
///
/// 两个必须注意的地方：
/// - **行序**：源贴图是自下而上存的（GL 行 0 是画面最底行），而 `yuv420p` 的字节流自上而下。
///   这里取样时把行号倒过来（`screenSize.y - 1 - y`），ffmpeg 那一侧就不必再挂 `-vf vflip`，
///   连同「先在显存里 blit 翻一遍」也可以省掉。
/// - **精度**：字节位置最大到 `宽 × 高 × 1.5`，`highp float` 能精确表示的整数上限是 2^24
///   （约 1670 万），也就是 4K 以内的分辨率都安全；再大就该改成按行分段传参。
pub(crate) const YUV_FRAGMENT_SHADER: &str = r#"#version 100
#ifdef GL_ES
precision highp float;
#endif

varying highp vec2 uv;

uniform sampler2D screenTexture;
/// 渲染分辨率（打包之前那一帧的宽高）
uniform vec2 screenSize;

/// 取画面自左向上数第 y 行、第 x 列那个像素。`+0.5` 取像素中心（不取会落到四个像素之间）。
vec3 getPixel(float x, float y) {
    return texture2D(
        screenTexture,
        (vec2(x, screenSize.y - 1.0 - y) + 0.5) / screenSize
    ).rgb;
}

/// 2×2 平均后再取色度：与 swscale 把 RGB 转 4:2:0 的做法一致。
vec3 getPixel2x2(float cx, float cy) {
    float x = cx * 2.0;
    float y = cy * 2.0;
    return (getPixel(x, y) + getPixel(x + 1.0, y) + getPixel(x, y + 1.0) + getPixel(x + 1.0, y + 1.0)) * 0.25;
}

// BT.601 + 有限范围（tv range），与 swscale 默认的 RGB→YUV420P 一致。
float rgb2y(vec3 c) {
    return 16.0 / 255.0 + (65.738 * c.r + 129.057 * c.g + 25.064 * c.b) / 256.0;
}
float rgb2u(vec3 c) {
    return 128.0 / 255.0 + (-37.945 * c.r - 74.494 * c.g + 112.439 * c.b) / 256.0;
}
float rgb2v(vec3 c) {
    return 128.0 / 255.0 + (112.439 * c.r - 94.154 * c.g - 18.285 * c.b) / 256.0;
}

/// 字节流里第 b 个字节该填什么。b 落进哪个平面就按哪个平面算坐标。
float byteAt(float b, float w, float h, float yBytes, float cBytes) {
    if (b < yBytes) {
        // Y：一字节一像素，行宽 w
        float y = floor(b / w);
        float x = b - y * w;
        return rgb2y(getPixel(x, y));
    }
    b = b - yBytes;
    if (b < cBytes) {
        // U：一字节一个 2×2 块，行宽 w/2
        float cw = w * 0.5;
        float cy = floor(b / cw);
        return rgb2u(getPixel2x2(b - cy * cw, cy));
    }
    // V：同 U
    b = b - cBytes;
    float cw = w * 0.5;
    float cy = floor(b / cw);
    return rgb2v(getPixel2x2(b - cy * cw, cy));
}

void main() {
    float w = screenSize.x;
    float h = screenSize.y;
    // 打包贴图的行数（宽与高都是整数，除法在这里是精确的）
    float th = ceil(h * 3.0 / 8.0);
    float idx = (floor(uv.y * th) * w + floor(uv.x * w)) * 4.0;

    float yBytes = w * h;
    float cBytes = (w * 0.5) * (h * 0.5);
    if (idx >= yBytes + 2.0 * cBytes) {
        // 打包贴图比字节流多出来的尾巴：写 0，ffmpeg 不读这些字节
        gl_FragColor = vec4(0.0);
        return;
    }
    gl_FragColor = vec4(
        byteAt(idx, w, h, yBytes, cBytes),
        byteAt(idx + 1.0, w, h, yBytes, cBytes),
        byteAt(idx + 2.0, w, h, yBytes, cBytes),
        byteAt(idx + 3.0, w, h, yBytes, cBytes)
    );
}"#;

/// 编码器探测结果的缓存文件：`<配置目录>/encoder_cache.json`。
///
/// 探测一次要起最多 4 个 ffmpeg 子进程（每个都编一段 1 秒的 1080p 测试片）。
/// 渲染页每次点预览 / 渲染、队列里每个任务都会走 `get_encoder`，不缓存的话每次都白等十几秒。
/// 结果按「ffmpeg 路径 + 文件大小 + 修改时间」分组：换了 ffmpeg 或更新驱动（ffmpeg 文件变了）
/// 就整组重测；条目本身也记时间，超过 7 天再测一次（有的驱动更新不改 exe 文件本身）。
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct EncoderProbeCache {
    #[serde(default)]
    ffmpeg: FxHashMap<String, EncoderProbeEntry>,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct EncoderProbeEntry {
    /// 最后一次完整探测的 unix 秒（0 = 还没测过）
    #[serde(default)]
    checked_at: u64,
    #[serde(default)]
    encoders: FxHashMap<String, bool>,
}

/// 探测结果的保质期（秒）
pub(crate) const ENCODER_CACHE_TTL: u64 = 7 * 24 * 60 * 60;

pub(crate) fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// ffmpeg 的身份：路径 + 大小 + 修改时间。`get_encoder` 拿它当缓存的分组键。
pub(crate) fn ffmpeg_fingerprint(ffmpeg: &str) -> String {
    match std::fs::metadata(ffmpeg) {
        Ok(meta) => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("{ffmpeg}|{}|{mtime}", meta.len())
        }
        // 读不到元数据（网络盘、被占用…）就直接用路径当键
        Err(_) => ffmpeg.to_string(),
    }
}

pub(crate) fn encoder_cache_path() -> Option<PathBuf> {
    Some(crate::common::CONFIG_DIR.get()?.join("encoder_cache.json"))
}

pub(crate) fn load_encoder_cache() -> EncoderProbeCache {
    encoder_cache_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// 写缓存：先写临时文件再改名，渲染进程可能同时在写，不能让它读到半截 JSON。
/// 顺手清掉过期的分组（换过好几次 ffmpeg 时文件不会无限长）。
pub(crate) fn save_encoder_cache(cache: &mut EncoderProbeCache) {
    let Some(path) = encoder_cache_path() else {
        return;
    };
    let now = now_unix_secs();
    cache.ffmpeg.retain(|_, entry| {
        entry.checked_at == 0 || now.saturating_sub(entry.checked_at) <= ENCODER_CACHE_TTL
    });
    let Ok(text) = serde_json::to_string_pretty(cache) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

pub fn get_encoder(
    ffmpeg: &String,
    config: &RenderConfig,
    encoder_list: [&str; 4],
    use_global_config: bool,
) -> Option<String> {
    if let Some(custom_encoder) = &config.custom_encoder {
        return Some(custom_encoder.to_string());
    };

    if config.mpeg4 {
        return Some("mpeg4".to_string());
    };

    if !config.hardware_accel {
        if config.hevc {
            return Some("libx265".to_string());
        } else {
            return Some("libx264".to_string());
        }
    }

    if use_global_config {
        let global_config = read_config().unwrap_or_default();
        if let Some(encoder_avc) = global_config.encoder_avc {
            if !config.hevc && !config.mpeg4 {
                return Some(encoder_avc);
            }
        }
        if let Some(encoder_hevc) = global_config.encoder_hevc {
            if config.hevc && !config.mpeg4 {
                return Some(encoder_hevc);
            }
        }
    }

    let now = now_unix_secs();
    let mut cache = load_encoder_cache();
    let mut dirty = false;
    let mut found = None;
    {
        let entry = cache.ffmpeg.entry(ffmpeg_fingerprint(ffmpeg)).or_default();
        if entry.checked_at > 0 && now.saturating_sub(entry.checked_at) > ENCODER_CACHE_TTL {
            entry.encoders.clear();
        }
        for encoder in encoder_list {
            let available = match entry.encoders.get(encoder).copied() {
                Some(available) => available,
                None => {
                    let available = test_encoder(ffmpeg, encoder);
                    if !available {
                        warn!("[编码器] {} 不可用", encoder);
                    }
                    entry.encoders.insert(encoder.to_string(), available);
                    dirty = true;
                    available
                }
            };
            if available {
                found = Some(encoder.to_string());
                break;
            }
        }
        entry.checked_at = now;
    }
    // 只有真的测过才落盘，命中缓存时不动文件
    if dirty {
        save_encoder_cache(&mut cache);
    }
    found
}

pub fn test_encoder(ffmpeg: &String, encoder: &str) -> bool {
    crate::console!("[编码器] 测试 {}", encoder);
    let output = Command::new(ffmpeg)
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=1920x1080:rate=5:duration=1",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ])
        .args(["-loglevel", "warning"])
        // .arg("-hide_banner")
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .output()
        .with_context(|| tl!("run-ffmpeg-failed"))
        .expect("failed test encoder");
    output.status.success()
}