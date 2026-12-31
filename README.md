# NBA Live Score for OpenIDEA

在 OpenIDEA 里看 NBA：实时比分、文字直播 + 直播吧弹幕、球员技术统计、关注球队通知、状态栏比分。

Live NBA scores, play-by-play with fan comments, box scores and notifications for the teams you follow, in a tool window. All network access is read-only and goes to the sports data hosts listed under [权限说明](#权限说明).

这是 [NBA Live Score（JetBrains 版）](https://github.com/CaroNiu/NBA-Live-Score-IdeaPlugin)（Kotlin + Swing）在 OpenIDEA 上的对应实现，两边各自演进。

## 功能

- **比分**：按美东日期查看每天赛程，可切换前一天 / 后一天，每 30 秒自动刷新；卡片上显示状态、节次与剩余时间、两队比分，点 ☆ 关注球队。休赛日会预告最近一个比赛日的赛程
- **排名**：东西部排名（ESPN），按季后赛区、附加赛区分组，显示胜负、胜率与连胜；点一支球队看它最近 5 场和未来 5 场的赛程、阵容与球员数据、伤病名单
- **球员资料卡**：在技术统计、榜单、球队阵容里点球员名，查看基本信息和生涯、季后赛、最近 5 场的数据
- **数据王**：赛季榜（得分、篮板、助攻、抢断、盖帽的场均前 10）、今日榜（比分页当天各场比赛的得分、篮板、助攻前 10）和未来 7 天的赛程（可只看关注球队）
- **资讯**：直播吧的 NBA 资讯，按日期分组，点开直接在插件里读正文；正文里的图片要到浏览器里看
- **赛后战报**：比赛结束后，直播页的「战报」显示直播吧的战报：标题、叙述和两队球员数据，各队得分最高的球员高亮
- **转播入口**：比分卡片上的「在哪看」显示这场比赛由哪家平台转播，并只跳转到持权方的官方页面（CCTV5、腾讯体育、咪咕、NBA League Pass）。不提供任何直播流
- **分享图**：比分卡片上的「分享图」生成一张 1000×520 的比分卡，可复制到剪贴板或保存为图片；三套主题（圣诞大战自动用圣诞主题），水印可自定义，右下角的二维码指向项目主页。比赛结束且战报已发布时，分享图自动变成带战报的卡片。复制成功后偶尔会提示去 GitHub 点个星（最多 3 次，点过就不再提示）
- **文字直播**：每 15 秒刷新，得分事件高亮
- **弹幕**：直播吧球迷弹幕，只读，增量刷新
- **技术统计**：每节比分、两队球员数据（★ 首发、● 在场上）
- **关注球队**：开赛、节次、关键分、完赛时发 IDE 通知，点通知直接打开那场比赛；状态栏显示进行中比赛的实时比分。第一次打开时会让你点选关注的球队，之后可以在右上角的设置里修改
- **每日提醒**：每天给关注球队发一条晨间简报（今日赛程 + 昨日战报）；连胜或连败到 5 场时提醒一次
- **圣诞大战提醒**：面向所有用户。比赛日前一天 15:00 后提醒「明日开打」，当天提醒「今日赛程」，之后的第一个比赛日推送战报
- **通知开关**：以上通知都受比分页「通知」开关控制，关掉后一条都不发

## 安装

从 [Releases](https://github.com/CaroNiu/openidea-nba-live-score/releases) 下载 `caro.nba-live-score-<版本>.oiplugin`，然后 **Settings › Plugins › 齿轮菜单 › Install Plugin from Package File…**。首次安装会列出下面的权限，确认后才生效。

## 权限说明

插件是运行在沙箱里的 WebAssembly 组件，能力全部来自下表的权限。没有读写项目文件、执行进程的权限，也不读取剪贴板（只在复制分享图时写入）；不上报任何数据，网络请求都是拉取下面这些站点的公开数据。

| 权限 | 用途 |
|---|---|
| `storage` | 保存关注的球队、通知开关和已发过的通知记录，只在本机 |
| `net:*.qiumibao.com` | 直播吧：每日比分（`bifen.qiumibao.com`）、文字直播（`dingshi*.qiumibao.com`）、技术统计（`s` / `dc4pc` / `bifen4pc2.qiumibao.com`） |
| `net:dan.zhibo8.cc` | 直播吧弹幕，只读 |
| `net:slamdunk.sports.sina.com.cn` | 新浪 NBA 每日赛程，作为比分页的骨架；直播吧缺数据时由它兜底 |
| `net:site.web.api.espn.com` | ESPN 的东西部排名 |
| `net:site.api.espn.com` | ESPN 的备用域名，主域名不可达时使用 |
| `net:www.zhibo8.com` | 直播吧首页的赛程，用来查看每场比赛由哪家官方平台转播。只读取频道标注，不访问任何直播流 |
| `clipboard`（可选） | 把生成的分享图复制到剪贴板；拒绝后仍可保存图片 |
| `net:m.zhibo8.com` | 直播吧的 NBA 资讯列表和文章正文（只读正文，不涉及评论） |
| `net:news.zhibo8.com` | 比赛结束后的直播吧战报文章（标题、叙述和两队球员数据） |
| `net:data.zhibo8.cc` | 直播吧的球队资料（阵容、球员数据、伤病名单）和球员资料卡 |

English summary of the capabilities: `storage` keeps the followed teams and settings on this machine; the `net:` grants only fetch public NBA data (scores, play-by-play, box scores and read-only fan comments from zhibo8.com / qiumibao.com, the daily schedule from sina.com.cn, and the conference standings from espn.com). The optional `clipboard` capability is only used to copy a generated share image; the clipboard is never read. The plugin sends no telemetry.

## 数据来源

直播吧（比分、文字直播、弹幕、技术统计、转播标注）、新浪 NBA（赛程与比分）、ESPN（排名）。全部是公开的只读接口。

## 开发

需要 Rust stable（含 `wasm32-wasip2` 目标）和 [`openidea-plugin`](https://github.com/l0ng-ai/openidea) 工具：

```sh
cargo install --locked --git https://github.com/l0ng-ai/openidea ide-host --bin openidea-plugin

cargo test                 # 数据层与插件逻辑：用 SDK 的 mock host，不需要 IDE
openidea-plugin build      # → dist/plugin.wasm，并做与安装时相同的校验
openidea-plugin link       # 把当前目录登记进 IDE；之后改完代码只需 Settings › Plugins › Reload
```

```
src/lib.rs         插件主体：命令、定时事件、网页消息分发、关注轮询与通知
src/data.rs        数据层：日期时区换算、HTTP、直播吧 / 新浪接口解析
src/testdata/      真实接口响应样本，供离线回归测试
web/               工具窗口里的网页（原生 HTML/JS/CSS，无构建步骤）
dist/plugin.wasm   构建产物（不入库）
```

## 发布

推送 `oi-vX.Y.Z` 标签（版本号与 `plugin.toml` 一致）后，[发布流水线](.github/workflows/release-openidea.yml)会测试、构建、校验，用发布者密钥签名打包，并建一个草稿 Release；确认后在 Release 页发布。

流水线做的事等同于：

```sh
openidea-plugin build                                                   # → dist/plugin.wasm，并做与安装时相同的校验
openidea-plugin pack . --key <发布者私钥> --publisher caro              # → caro.nba-live-score-<版本>.oiplugin
openidea-plugin check caro.nba-live-score-<版本>.oiplugin
```

发布后向 [l0ng-ai/openidea-plugins](https://github.com/l0ng-ai/openidea-plugins) 提 PR，登记这个版本的下载地址和 SHA-256。

## 许可证

[MIT](LICENSE)
