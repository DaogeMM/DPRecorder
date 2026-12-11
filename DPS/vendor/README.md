# DPS/vendor

DPS 与 DPR 用到的三个库是上游仓库的 fork，原来的地址
`https://github.com/2278535805/{prpr-macroquad,prpr-miniquad,sasa}` 已经不可访问
（账号与仓库都返回 404），`Cargo.lock` 里钉的却是这几个地址上的 commit。
为了让新 clone 不依赖那个账号，把对应 commit 的源码原样放进了这个目录，
根 `Cargo.toml` 末尾的 `[patch]` 按原 git 源把它们指到这里 —— 各 member 的
`Cargo.toml` 仍然写着 `git = "…"`，不需要改。

| 目录 | 原地址 | commit |
| --- | --- | --- |
| `prpr-macroquad/` | `https://github.com/2278535805/prpr-macroquad` | `60ded48293ae93b7d17b2cf614a9c3f5abc7e61d` |
| `prpr-miniquad/` | `https://github.com/2278535805/prpr-miniquad` | `82ec3d4f789ad4158644e321dd99239f76f2a6a5` |
| `sasa/` | `https://github.com/2278535805/sasa` | `95f14a9853278c6acd69422db2eb546763422575` |

- 来源是 cargo 的 git 缓存（`%USERPROFILE%\.cargo\git\checkouts\`）里与
  `Cargo.lock` 钉住的 commit 一致的那份 checkout；只去掉了 `.git`、`.github`
  和 cargo 自己的 `.cargo-ok`，文件内容没有改动。
- 这些目录**是仓库的一部分**，不是构建产物，改依赖版本时要连 `Cargo.lock` 一起提交。
- `prpr-macroquad` 里 `macroquad_macro` 是它的 path 依赖，必须跟着一起留；
  `prpr-miniquad` 的 `build.rs` 也要留。
- 许可：macroquad / miniquad 是 MIT 或 Apache-2.0，两个 `LICENSE-*` 文件都在各自目录里；
  `sasa` 的上游 checkout 里没有许可文件，按 MIT 处理。与仓库整体的 GPL-3.0 不冲突
  （MIT/Apache-2.0 与 GPL 兼容）。
