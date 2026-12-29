# NBA Live Score for OpenIDEA

在 OpenIDEA 里看 NBA：实时比分、文字直播 + 直播吧弹幕、球员技术统计、关注球队通知、状态栏比分。

这是 [JetBrains 版](../../NBA-Live-Score-IdeaPlugin)（`main` 分支，Kotlin + Swing）在 OpenIDEA 上的对应实现，放在本仓库的独立分支 `openidea`，两边各自演进。迁移方案见 `main` 分支的 `workspace/game-plugin/2026-12-29-OpenIDEA插件迁移-技术方案.md`。

## 结构

```
plugin.toml        清单：id、能力、命令、状态栏项、工具窗口、激活条件
src/lib.rs         插件主体：命令、定时事件、网页消息分发、关注轮询与通知
src/data.rs        数据层：日期时区换算、HTTP、直播吧 / 新浪接口解析
src/testdata/      真实接口响应样本，供离线回归测试
web/               工具窗口里的网页（原生 HTML/JS/CSS，无构建步骤）
dist/plugin.wasm   构建产物（不入库）
```

插件是 WebAssembly 组件，界面是沙箱里的网页：网页没有网络，所有数据通过 `postMessage` 向插件代码要，插件经 `host::fetch` 取数后回一条 JSON。

## 开发

需要 Rust（含 `wasm32-wasip2` 目标）和 OpenIDEA 插件 SDK。SDK 目前按本地路径依赖 `../openidea-src/sdk/rust/openidea-plugin`（OpenIDEA 仓库的 sparse checkout，tag 与目标 IDE 的版本一致；本机是 `v0.1.63`）。

```sh
cargo test                                           # 数据层与插件逻辑（用 SDK 的 mock host，不需要 IDE）
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/nba_live_score.wasm dist/plugin.wasm
```

## 安装到 IDE

没有 `openidea-plugin link` 时：**Settings › Plugins › 齿轮菜单 › Install Plugin from Disk…**，选择本目录。首次安装会让你逐项授权网络能力。

## 数据来源

直播吧（比分、文字直播、弹幕、技术统计）、新浪 NBA（赛程与比分）、ESPN（备用）。全部是公开的只读接口；弹幕只读，不提供发送。
