// 构建 `.pez` 曲绘图标处理器（cdylib），并复制到 Tauri 资源目录。
//
// 必须在 `pnpm build` 之前跑：`tauri.conf.json` 的 `bundle.resources` 会把
// `src-tauri/pez-icon/pez_icon.dll` 打进安装包，安装后它与 exe 并排，
// `set_pez_default` 再把这份 DLL 注册成 `.pez` 的 IconHandler。
//
// 用 `stdio: 'inherit'` 而不是管道：本机沙箱下子进程管道会 EPERM。
import { copyFileSync, existsSync, mkdirSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const dpr = join(here, '..');
const repo = join(dpr, '..');
const windows = process.platform === 'win32';

// 构建目录不能假设是「仓库的上一级」：那是本机 .cargo/config.toml 把 target-dir
// 配到工作区根才有的布局，新 clone 的默认位置是 <仓库>\target。先看 CARGO_TARGET_DIR，
// 再依次试这两处，用实际产物定位 —— 构建成功却去别处找 dll 的报错很难查。
const targetCandidates = [
  process.env.CARGO_TARGET_DIR,
  join(repo, 'target'),
  join(repo, '..', 'target'),
].filter(Boolean);

function run(command, args, cwd) {
  const result = spawnSync(command, args, { cwd, stdio: 'inherit', shell: windows });
  if (result.status !== 0) {
    console.error(`[pez-icon] 失败：${command} ${args.join(' ')}（${result.status}）`);
    process.exit(result.status ?? 1);
  }
}

run('cargo', ['build', '-p', 'dpr-pez-icon', '--release'], repo);

const builtCandidates = targetCandidates.map((dir) => join(dir, 'release', 'dpr_pez_icon.dll'));
const built = builtCandidates.find((path) => existsSync(path));
if (!built) {
  console.error(`[pez-icon] 找不到 dpr_pez_icon.dll，试过：\n${builtCandidates.join('\n')}`);
  process.exit(1);
}
const dest = join(dpr, 'src-tauri', 'pez-icon', 'pez_icon.dll');
mkdirSync(dirname(dest), { recursive: true });
copyFileSync(built, dest);

run('pnpm', ['build'], dpr);
