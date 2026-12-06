import { createReadStream, copyFileSync, existsSync, mkdirSync, statSync } from 'node:fs';
import { fileURLToPath, URL } from 'node:url';

import { defineConfig, loadEnv, searchForWorkspaceRoot, type Plugin } from 'vite';
import vue from '@vitejs/plugin-vue';
import vuetify from 'vite-plugin-vuetify';

import VueI18nPlugin from '@intlify/unplugin-vue-i18n/vite';

import { dirname, extname, resolve } from 'node:path';

/** 本项目目录（`DPR/`）：既是 Vite 的 root，也是它的工作区根（`pnpm-workspace.yaml` 就在这里） */
const root = dirname(fileURLToPath(import.meta.url));

/** 仓库根 `assets/`：运行时资源唯一的一份（引擎、wasm 播放器与界面字体都从这里来） */
const repoAssets = resolve(root, '../assets');

/** `/player/assets/…` 在 `public/` 里的落点（`public/player/build.ps1` 用 robocopy /MIR 从仓库根同步过来） */
const playerAssets = resolve(root, 'public', 'player', 'assets');

const MIME: Record<string, string> = {
  '.ttf': 'font/ttf',
  '.otf': 'font/otf',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.webp': 'image/webp',
  '.ogg': 'audio/ogg',
  '.mp3': 'audio/mpeg',
  '.wav': 'audio/wav',
  '.json': 'application/json',
  '.txt': 'text/plain; charset=utf-8',
};

/**
 * 开发服务器上的 `/player/assets/*`。
 *
 * 这些文件平时由 `public/player/build.ps1` 镜像进 `public/player/assets/`（gitignored，跑一次
 * build.ps1 才有）。界面字体 `font.ttf` 与 wasm 播放器共用这个 URL，所以没有镜像时也得能取到：
 * 先看 public 里那份，没有就回落到仓库根 `assets/`，页面侧行为与打包后一致。
 */
function servePlayerAssets(): Plugin {
  let outDir = resolve(root, 'dist');
  return {
    name: 'dpr-player-assets',
    configResolved(config) {
      outDir = resolve(config.root, config.build.outDir);
    },
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const url = (req.url ?? '').split('?')[0];
        const prefix = '/player/assets/';
        if (!url.startsWith(prefix)) return next();
        let rel: string;
        try {
          rel = decodeURIComponent(url.slice(prefix.length));
        } catch {
          return next();
        }
        if (!rel || rel.includes('..')) return next();
        const file = [resolve(playerAssets, rel), resolve(repoAssets, rel)].find(
          (p) => existsSync(p) && statSync(p).isFile(),
        );
        if (!file) return next();
        res.setHeader('Content-Type', MIME[extname(file).toLowerCase()] ?? 'application/octet-stream');
        res.setHeader('Cache-Control', 'no-cache');
        createReadStream(file).pipe(res);
      });
    },
    // `public/player/assets/` 没同步过（没跑过 build.ps1）时，产物里至少要有界面字体。
    // 放在 closeBundle：public 目录的复制由 Vite 内部完成，那时才知道缺不缺。
    closeBundle() {
      const dest = resolve(outDir, 'player/assets/font.ttf');
      if (!existsSync(dest) && existsSync(resolve(repoAssets, 'font.ttf'))) {
        mkdirSync(dirname(dest), { recursive: true });
        copyFileSync(resolve(repoAssets, 'font.ttf'), dest);
      }
    },
  };
}

/**
 * `@mdi/font` 的 CSS 同时引用了 eot / woff2 / woff / ttf 四种格式，Vite 会把它们全部复制进产物
 * （实测 ttf 1.2 MB + woff 574 KB + woff2 394 KB）。WebView2 一定支持 woff2，所以只保留 woff2
 * 一种来源，其余 `url()` 在 Vite 处理之前就删掉，产物里就不会再多出两份字体。
 */
function mdiWoff2Only(): Plugin {
  return {
    name: 'dpr-mdi-woff2-only',
    enforce: 'pre',
    transform(code, id) {
      if (!id.includes('@mdi/font') || !id.endsWith('.css')) return null;
      return code
        // 单独一行的 IE eot 回退：整条声明删掉。
        .replace(/src:\s*url\([^)]*\.eot[^)]*\)\s*;/g, '')
        .replace(/\s*,?\s*url\([^)]*\.eot[^)]*\)\s*(format\("embedded-opentype"\))?\s*,?/g, '')
        .replace(/\s*,?\s*url\([^)]*\.woff(?:\?[^)]*)?\)\s*format\("woff"\)\s*,?/g, '')
        .replace(/\s*,?\s*url\([^)]*\.ttf(?:\?[^)]*)?\)\s*format\("truetype"\)\s*,?/g, '');
    },
  };
}

// https://vitejs.dev/config/
export default defineConfig(({ mode }) => {
  process.env = { ...process.env, ...loadEnv(mode, process.cwd()) };
  return {
    plugins: [
      vue(),
      // 按需引入：模板里用到的 Vuetify 组件才会进包。不再在 `main.ts` 里全量注册
      // （`import * as components from 'vuetify/components'` 会把所有组件都打进去）。
      vuetify({ autoImport: true }),
      mdiWoff2Only(),
      servePlayerAssets(),
      VueI18nPlugin({
        defaultSFCLang: 'yml',
        include: resolve(root, './src/locales/**'),
      }),
    ],
    resolve: {
      alias: {
        '@': fileURLToPath(new URL('./src', import.meta.url)),
        // 仓库根 `assets/`：编辑器噪点预览的三张图从这里取（见 `src/editor/noise-preview/renderer.ts`）。
        '@repo-assets': fileURLToPath(new URL('../assets', import.meta.url)),
      },
    },
    server: {
      fs: {
        // 上面那个别名在 dev 下由浏览器经 `/@fs/…` 取文件，走的是这张白名单，不在名单里就 403。
        // `fs.allow` 是**整体替换**默认值（默认恰好就是下面第一项），所以工作区根要自己写上。
        allow: [searchForWorkspaceRoot(root), '..'],
      },
    },
  };
});
