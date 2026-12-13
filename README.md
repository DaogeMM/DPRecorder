# DPRecorder

**Phigros / RPE 谱面渲染器**

> [!WARNING]
> **本项目是 vibe coding 的产物。** 代码、文档、重构与整合大量由 AI 生成 —— 用的是 **DeepSeek V4.1 Flash**（DeepSeek 官方 API，模型 id `deepseek-flash`），人类作者负责提需求、做决定与验收。AI 输出**可能包含错误、过时或不安全的内容**，一切以仓库里的代码和你在本机的实测结果为准；构建、提交、再分发之前请自行审查与测试。完整声明见 [`NOTICE`](NOTICE) 第 1 节。

| 路径 | 作用 |
| --- | --- |
| `DPS/` | 引擎与播放器，5 个 crate：`dps`（核心库）、`dps-ui`、`dps-main`（瘦入口 exe）、`prpr-avc`（音视频编解码）、`prpr-pbc`（谱面转换 CLI） |
| `DPR/` | Tauri 2 桌面端：`DPR/src/` 是 Vue 3 + Vuetify 界面（顶部 `Render` / `Editor` 切换），`DPR/src-tauri/` 是 Rust 后端（crate `dpr`，exe `DPRecorder.exe`；编辑器的预览窗口也由它拉起，代码在 `src/dpe/`） |
| `assets/` | 随仓库分发的运行资源（默认皮肤、字体、音效、图标） |
| `Cargo.toml` | 工作区根，6 个成员：`DPS/` 的 5 个 + `DPR/src-tauri` |

## fork 网络

```text
Phigros（Pigeon Games，闭源游戏）—— 谱面格式与素材被非官方引用
└─ Phira（TeamFlos，GPL-3.0，prpr 引擎）
   ├─ phira-render（TeamFlos，Apache-2.0，Phira 谱面渲染器）
   │  └─ Phi-Recorder（2278535805，GPL-3.0）
   │     └─ DPR/   ← 本仓库的桌面渲染器，整个目录是它的 fork
   ├─ phire（2278535805，GPL-3.0；crate 原名 phire / phire-ui）
   │  └─ DPS/   ← 本仓库的引擎，整个目录是它的 fork
   └─ Phira-Pro（Phira-Pro，GPL-3.0）
      └─ DPS/dps/src/core/block_area/   ← 噪域（blockArea）实现，逐字移植

RE:CH-RZL-RUST（CHCAT1320，MIT，Rizline 播放器 / 离线渲染器，不在这条谱系上）
└─ DPS/dps/src/rizline/   ← Rizline 谱面的判定线、按键与演出，逐行移植

Mil-Recorder（Maturing-Etern，GPL-3.0，基于 easy-phi 的 Milthm 渲染器，不在上面这条谱系上）
└─ DPS/dps/src/scene/game.rs 的 Milthm UI   ← HUD、判定线、命中特效与背景处理照它改写
```

| 本仓库 | 直接上游 | 许可证 |
| --- | --- | --- |
| `DPR/`（渲染器，crate `dpr`） | [2278535805/Phi-Recorder](https://github.com/2278535805/Phi-Recorder)（旧名 `phigros-recorder`、`Not-Phira-render`，旧地址会重定向），再往上 [TeamFlos/phira-render](https://github.com/TeamFlos/phira-render) | GPL-3.0（含按 Apache-2.0 提供的上游代码，单向兼容） |
| `DPS/`（引擎，crate `dps` / `dps-ui` / `dps-main` / `prpr-avc` / `prpr-pbc`） | [2278535805/phire](https://github.com/2278535805/phire)，再往上 [TeamFlos/phira](https://github.com/TeamFlos/phira) 的 `prpr` 引擎 | GPL-3.0 |
| `DPS/dps/src/core/block_area/`（噪域） | [Phira-Pro/Phira-Pro](https://github.com/Phira-Pro/Phira-Pro) | GPL-3.0 |
| `DPS/dps/src/rizline/`（Rizline 谱面渲染） | [CHCAT1320/re-ch-rzl-rust](https://github.com/CHCAT1320/re-ch-rzl-rust)（RE:CH-RZL-RUST，Rizline 播放器与离线渲染器）—— 只去掉音频播放、按本仓库的 macroquad fork 调了文字接口，绘制逻辑原样移植 | MIT（`LICENSES/MIT-ch-rzl-rust.txt`；与 GPL-3.0 兼容，并入后整体按 GPL-3.0 分发） |
| `DPS/dps/src/scene/game.rs` 的 Milthm UI、`appendant.milthm.zip` 的素材整理 | [Maturing-Etern/Mil-Recorder](https://github.com/Maturing-Etern/Mil-Recorder)（基于 easy-phi 的 Milthm 自制谱渲染器）—— HUD 布局、判定线与判定圈、打击特效（命中圈 + 散射粒子）、背景压暗糊化、按键音与长条都照它的实现改写（Rust 重写，非逐行拷贝） | GPL-3.0 |

上游依赖里还有几个自定义 fork，都在 `github.com/2278535805/` 下：[`prpr-macroquad`](https://github.com/2278535805/prpr-macroquad)、[`prpr-miniquad`](https://github.com/2278535805/prpr-miniquad)、[`sasa`](https://github.com/2278535805/sasa)、[`oboe-rs`](https://github.com/2278535805/oboe-rs) —— 它们对应的上游项目（macroquad / miniquad / sasa / oboe-rs）版权归各自作者。逐项出处与致谢见 [`NOTICE`](NOTICE)。

## 能做什么

- **渲染**：图形界面单张 / 排队批量渲染，也可走命令行：`--render` 单张、`--batch <目录>` 渲完一轮、`--watch <目录>` 常驻监视新谱面；另有 `--preview` / `--play` / `--tweakoffset`。
- **编辑与转谱**：导入 Malody / PJSK / Berry / Rizline 等谱面，统一排版后修改、预览、导出。
- **Rizline**：渲染页可以直接打开 Rizline 谱面包（`chart.json` + `info` + 音乐 + 曲绘），判定线、按键与演出由移植自 RE:CH-RZL-RUST 的渲染器原样绘制，不走 Phigros 那一套；谱面元数据从包里读，界面上那组「谱面」配置对 Rizline 谱面隐藏。
- **Milthm UI**：「配置 → 谱面 → 更多」里的开关，把游玩 HUD、按键、判定线、打击特效与背景换成 Milthm 的样子；素材取自带皮肤包 `appendant.milthm.zip`，实现参考 [Maturing-Etern/Mil-Recorder](https://github.com/Maturing-Etern/Mil-Recorder)。
- **预设分享**：渲染配置存成预设后，可在配置页「导出到剪贴板 / 从剪贴板导入」互相传。
- **更新提示**：启动时查一次 GitHub 最新 release，有新版本在标题栏提示并链接到 release 页（只提示，不自动安装）。

## 构建方式

需要 Windows 10/11 (x64)、Rust（MSVC target）、Microsoft C++ Build Tools、WebView2 Runtime、Node.js 20.19+ 或 22.12+ + pnpm。**出片**用的 `ffmpeg.exe` 不用预装：程序没检测到时会提示「尝试下载 FFmpeg」，自动放进程序目录的 `ffmpeg\`（也可以自己放到程序目录、`PATH`，或在设置里指定路径）。

初次构建按顺序走：

1. **FFmpeg 静态库**（`prpr-avc` 链接用，仓库不带）：到 [prpr-avc-ffmpeg](https://github.com/TeamFlos/prpr-avc-ffmpeg/releases/latest) 下载 `x86_64-pc-windows-msvc.tar.gz`，把里面的 `libavcodec.a`、`libavformat.a`、`libavutil.a`、`libswresample.a`、`libswscale.a` 解压到 `DPS\prpr-avc\static-lib\x86_64-pc-windows-msvc\`。这个预编译包不用 FFmpeg 源码，直接用即可；它不含 zlib，仓库在该目录放了 `z.lib`（缺了链接器会报 `LNK1181: 无法打开输入文件 z.lib`）。想换自己编的一套就设 `PRPR_AVC_LIBS` 指向那个目录。
2. **前端依赖**：`pnpm --dir DPR install`（只需一次）。
3. **网页版引擎**（编辑器预览用，产物不进仓库）：`powershell -NoProfile -ExecutionPolicy Bypass -File DPR\public\player\build.ps1`。需要 `rustup target add wasm32-unknown-unknown`，以及 `cargo install wasm-bindgen-cli --version 0.2.129`（版本要与 `Cargo.lock` 里的 `wasm-bindgen` 一致，脚本从 `%USERPROFILE%\.cargo\bin` 或 `PATH` 找它）。

```powershell
cd <仓库根>

.\run_recorder.bat              # 开发模式启动记录器（等价于在 DPR\ 里 cargo tauri dev）
.\run_simulator.bat             # 开发模式启动 DPSimulator（cargo run -p dps-main）

cd DPR
cargo tauri build               # 出安装包 → <仓库根>\target\release\bundle\
```

- 只编 Rust 后端：`cargo build -p dpr` → `target\debug\DPRecorder.exe`；无界面渲染：`DPRecorder.exe --render -i <谱面.pez|.json> -o <输出目录>`；批量 / 监视：`--batch <目录>` / `--watch <目录>`（可加 `-o` / `-c` 透传给每张谱面）；另有 `--preview` / `--play` / `--tweakoffset`。
- 预览窗口：`cargo build -p dpr` 之后由界面里的「预览」拉起（入口是 `DPRecorder.exe dpe-preview --input <谱面>`，用法见 `DPRecorder.exe dpe-preview --help`）。
- 只要引擎：`cargo build -p dps-main` → `target\debug\DPSimulator.exe`；谱面格式转换：`cargo run -p prpr-pbc -- <输入> <输出.pbc>`。
- Android APK：`DPS\android\` 是 Gradle 工程。先 `cargo build -p dps-ui --release --target aarch64-linux-android`（需 `rustup target add` 该 target 与 Android NDK），把 `libdps_ui.so` 与 NDK 的 `libc++_shared.so` 放进 `app\src\main\jniLibs\arm64-v8a\`，再在 `DPS\android` 里 `gradlew assembleDebug`；SDK 路径写 `local.properties` 的 `sdk.dir`。`.so`、`local.properties`、`build/` 都不进仓库。
- `cargo build -p dpr` 默认是 dev 形态（不把前端打进 exe，加载 `devUrl`，要配合 `pnpm dev`）；正式形态带 `--features custom-protocol`，`cargo tauri build` 就是。改过前端要先 `pnpm build` 才会进 exe。
- `prpr-avc` 需要的 FFmpeg 静态库**不在仓库里**（见上面第 1 步，`DPS/prpr-avc/static-lib/<TARGET>/`，可用 `PRPR_AVC_LIBS` 覆盖），缺了编不过。
- `macroquad`、`miniquad`、`sasa` 三个 fork 的上游仓库已不可访问，源码随仓库放在 `DPS/vendor/`，根 `Cargo.toml` 用 `[patch]` 指过去（来源与 commit 见 `DPS/vendor/README.md`）。各子 crate 不用改依赖写法；升级这几个库时替换 `DPS/vendor/` 内容并更新 `Cargo.lock`。
- `target/` 默认在仓库根、已被 `.gitignore` 排除；用 `CARGO_TARGET_DIR` 或 `.cargo/config.toml` 改到别处也可以，构建脚本会按这两处找产物。DPR 的运行时工作目录跟着 exe 走（`assets/`、`config.toml`、`appendant/`、`output/`、`logs/` 等都在 exe 旁边）。

## 许可与出处

- 整体以 [GNU GPL-3.0](LICENSE) 发布；逐项出处、版权与致谢见 [`NOTICE`](NOTICE)，第三方组件与依赖的许可证见 [`LICENSES/`](LICENSES/)、[`Cargo.lock`](Cargo.lock)、[`DPR/pnpm-lock.yaml`](DPR/pnpm-lock.yaml)。
- **非官方**：与 Pigeon Games（Phigros）、TeamFlos（Phira）均无任何隶属、授权或赞助关系；相关游戏名与商标归各自权利人。请勿用它伪造游玩成绩或官方内容。

界面与配置项仍在变动，细节一律以代码与实测为准。问题与建议直接联系作者（DaogeMM）。
