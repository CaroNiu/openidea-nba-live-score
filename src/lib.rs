//! NBA Live Score for OpenIDEA。
//!
//! 界面是沙箱里的网页（`web/index.html`），通过 `postMessage` 向这里要数据，这里回一条 JSON；
//! 取数与解析在 `data.rs`。口径沿用 JetBrains 版：比分按**美东日期**查询，关注球队的比赛由
//! 定时唤醒轮询并发通知。

mod data;

use openidea_plugin::views::{View, ViewEvent, Viewport, Views};
use openidea_plugin::{
    Context, Error, Event, Invocation, NotificationAction, NotificationLevel, Plugin, StatusItem, host,
    register_plugin,
};
use serde_json::{Value, json};

use data::Game;

const VIEW: &str = "nba";
const STATUS: &str = "nba";
/// 关注比赛进行中时的 30 秒轮询定时器（`on-schedule` 最小粒度是 60 秒）
const POLL: &str = "nba-poll";
const LIVE_BLOCKS: usize = 6;
/// 分享图里的二维码指向这里
const HOME: &str = "https://github.com/CaroNiu/openidea-nba-live-score";
const DANMU_PAGES: usize = 8;

type R = Result<Value, Error>;

fn failed(msg: impl Into<String>) -> Error {
    Error::Failed(msg.into())
}

fn followed() -> Vec<String> {
    host::storage::get("followed")
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default()
}

fn notify_on() -> bool {
    host::storage::get("notify").ok().flatten().map(|v| v != "0").unwrap_or(true)
}

/// 网页可以修改的选项（关注球队和通知开关各有自己的存储项）
const PREF_KEYS: &[&str] = &["onboarded", "shareTheme", "watermark", "scheduleFollowOnly"];

fn prefs() -> Value {
    host::storage::get("prefs").ok().flatten().and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_else(|| json!({}))
}

fn set_pref(key: &str, value: &Value) {
    if !PREF_KEYS.contains(&key) {
        return;
    }
    let mut p = prefs();
    p[key] = value.clone();
    let _ = host::storage::set("prefs", &p.to_string());
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `days_from_civil` 风格的「今天」：用户本地日期（时区由网页上报）
fn local_today(tz_min: i32) -> i64 {
    (now_secs() + i64::from(tz_min) * 60).div_euclid(86400)
}

fn field(msg: &Value, key: &str) -> String {
    msg[key].as_str().unwrap_or("").trim().to_string()
}

/// 状态栏文本上限 128 字节，按字符截断以免切坏多字节字符
fn clip(text: &str, max_bytes: usize) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if out.len() + ch.len_utf8() > max_bytes {
            break;
        }
        out.push(ch);
    }
    out
}

#[derive(Default)]
struct Nba {
    /// 网页上报的本地时区（相对 UTC 的分钟，东八区 480）：沙箱里读不到系统时区
    tz_min: i32,
    /// 直播吧首页（取转播频道标注用）及其取回时刻；首页有几百 KB，10 分钟内不重复取
    homepage: Option<(i64, String)>,
}

impl Nba {
    // ---------------- 网页发来的请求 ----------------

    fn hello(&mut self, msg: &Value) -> R {
        if let Some(tz) = msg["tz"].as_i64() {
            self.tz_min = tz as i32;
            let _ = host::storage::set("tz", &tz.to_string());
        }
        Ok(json!({ "followed": followed(), "notify": notify_on(), "prefs": prefs() }))
    }

    /// 网页改一个选项（如「已跳过选队」「分享图主题」），返回改后的全部选项
    fn set_pref_op(&mut self, msg: &Value) -> R {
        set_pref(&field(msg, "key"), &msg["value"]);
        Ok(json!({ "prefs": prefs() }))
    }

    fn scores(&mut self, msg: &Value) -> R {
        let offset = msg["offset"].as_i64().unwrap_or(0);
        let et_days = data::eastern_date_of_local(local_today(self.tz_min) + offset, self.tz_min);
        let games = data::scoreboard(et_days, self.tz_min)?;
        Ok(json!({ "et": data::ymd(et_days), "games": games }))
    }

    /// 直播吧 id：比分里已带就直接用；否则按美东日期 + 两队队名反查
    fn zid(&self, msg: &Value) -> Result<String, Error> {
        let zid = field(msg, "zid");
        if !zid.is_empty() {
            return Ok(zid);
        }
        let days = data::days_from_civil(
            field(msg, "et").get(0..4).unwrap_or("").parse().unwrap_or(0),
            field(msg, "et").get(5..7).unwrap_or("").parse().unwrap_or(0),
            field(msg, "et").get(8..10).unwrap_or("").parse().unwrap_or(0),
        );
        data::find_zid(days, &field(msg, "home"), &field(msg, "away"))?
            .ok_or_else(|| failed("直播吧暂无这场比赛的数据"))
    }

    fn live(&mut self, msg: &Value) -> R {
        let zid = self.zid(msg)?;
        let blocks = msg["blocks"].as_u64().map(|b| b as usize).unwrap_or(LIVE_BLOCKS);
        Ok(json!({ "plays": data::live(&zid, blocks, self.tz_min)? }))
    }

    fn danmu(&mut self, msg: &Value) -> R {
        let zid = self.zid(msg)?;
        let year = field(msg, "bj").get(0..4).unwrap_or("").to_string();
        let after = msg["after"].as_u64().unwrap_or(0);
        let pages = msg["pages"].as_u64().map(|p| p as usize).unwrap_or(DANMU_PAGES);
        let (total, items) = data::danmu(&zid, &year, after, pages, self.tz_min)?;
        Ok(json!({ "total": total, "items": items }))
    }

    fn boxscore(&mut self, msg: &Value) -> R {
        Ok(data::boxscore(&self.zid(msg)?)?)
    }

    fn standings(&mut self) -> R {
        data::standings()
    }

    /// 某支球队最近 5 场与未来 5 场
    fn team_schedule(&mut self, msg: &Value) -> R {
        let team = field(msg, "team");
        if data::team_name(&team).is_empty() {
            return Err(failed("不是 NBA 球队"));
        }
        data::team_schedule(&team)
    }

    /// 比分页当天起 7 天的赛程
    fn schedule(&mut self) -> R {
        let from = data::eastern_date_of_local(local_today(self.tz_min), self.tz_min);
        Ok(json!({ "games": data::schedule(from, 7, self.tz_min)? }))
    }

    /// 球员资料卡；页面只发得来数字 id。参数名用 pid：消息里的 id 是请求序号
    fn player(&mut self, msg: &Value) -> R {
        let id = field(msg, "pid");
        if id.is_empty() || id.len() > 12 || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(failed("球员 id 不合法"));
        }
        data::player(&id)
    }

    /// 球队资料：阵容、球员数据、伤病
    fn team_info(&mut self, msg: &Value) -> R {
        let team = field(msg, "team");
        if data::team_name(&team).is_empty() {
            return Err(failed("不是 NBA 球队"));
        }
        data::team_info(&team)
    }

    /// 某场比赛由哪家平台转播（直播吧首页的频道标注）
    fn watch(&mut self, msg: &Value) -> R {
        let zid = self.zid(msg)?;
        if self.homepage.as_ref().is_none_or(|(at, _)| now_secs() - at > 600) {
            self.homepage = Some((now_secs(), data::homepage()?));
        }
        let html = self.homepage.as_ref().map(|(_, h)| h.as_str()).unwrap_or("");
        let channel = data::homepage_channel(html, &zid, &field(msg, "home"), &field(msg, "away"));
        Ok(json!({ "channel": channel }))
    }

    fn follow(&mut self, msg: &Value) -> R {
        let team = data::normalize(&field(msg, "team"));
        let mut teams = followed();
        teams.retain(|t| *t != team);
        if msg["on"].as_bool().unwrap_or(false) && data::abbr(&team) != "" {
            teams.push(team);
        }
        let _ = host::storage::set("followed", &json!(teams).to_string());
        // 关注一取消就没有要盯的比赛：停掉定时器并复位状态栏
        if teams.is_empty() {
            host::cancel_schedule(POLL);
            host::set_status_item(STATUS, &StatusItem {
                text: "🏀 NBA".into(),
                tooltip: Some("NBA Live Score".into()),
                command: Some("show".into()),
            });
        }
        Ok(json!({ "followed": teams }))
    }

    fn set_notify(&mut self, msg: &Value) -> R {
        let on = msg["on"].as_bool().unwrap_or(true);
        let _ = host::storage::set("notify", if on { "1" } else { "0" });
        Ok(json!({ "notify": on }))
    }

    // ---------------- 关注球队的轮询与通知 ----------------

    fn poll_followed(&mut self) {
        let teams = followed();
        if teams.is_empty() {
            return;
        }
        // 网络请求可能超过单次调用 5 秒的预算：开一个后台任务把上限提到 60 秒
        let _task = host::begin_task("NBA Live Score：刷新关注比赛", false);
        let et_days = data::eastern_date_of_local(local_today(self.tz_min), self.tz_min);
        let games = match data::followed_board(et_days, self.tz_min) {
            Ok(games) => games,
            Err(e) => {
                host::log(openidea_plugin::LogLevel::Warn, &format!("关注比赛轮询失败: {e}"));
                return;
            }
        };
        let mine: Vec<&Game> = games.iter().filter(|g| teams.contains(&g.home) || teams.contains(&g.away)).collect();
        announce(&mine);
        update_status(&mine);
        if mine.iter().any(|g| g.status == "in_progress") {
            let _ = host::schedule(POLL, 30_000);
        } else {
            host::cancel_schedule(POLL);
        }
    }
}

/// 首次见到的比赛按当前状态预填已通知项，避免打开 IDE 就补发一串旧状态
fn initial_announced(game: &Game) -> Vec<String> {
    match game.status.as_str() {
        "finished" => vec!["start".into(), "finish".into()],
        "in_progress" => vec!["start".into()],
        _ => vec![],
    }
}

/// 每场关注比赛每类通知只发一次（快照存在 storage，重启 IDE 不补发）：
/// 开赛 / 进入新一节 / 关键分（分差 ≤5）/ 完赛
fn announce(games: &[&Game]) {
    if !notify_on() {
        return;
    }
    let mut live: Vec<String> = Vec::new();
    for g in games {
        let key = format!("snap:{}", g.id);
        live.push(key.clone());
        let diff = g.home_score.abs_diff(g.away_score);
        let old: Value = host::storage::get(&key).ok().flatten().and_then(|v| serde_json::from_str(&v).ok()).unwrap_or(Value::Null);
        let mut done = if old.is_object() {
            old["a"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
        } else {
            initial_announced(g)
        };
        let has = |done: &[String], item: &str| done.iter().any(|d| d == item);
        if old.is_object() {
            let (old_status, old_q, old_diff) = (
                old["s"].as_str().unwrap_or(""),
                old["q"].as_u64().unwrap_or(0),
                old["d"].as_u64().unwrap_or(0),
            );
            let mut notes = Vec::new();
            if old_status == "scheduled" && g.status == "in_progress" && !has(&done, "start") {
                done.push("start".into());
                notes.push((NotificationLevel::Info, "比赛开始".to_string(), format!("{} vs {} 已开赛", g.away, g.home)));
            }
            // 第一节不单独提示：「比赛开始」已经说明了
            if g.status == "in_progress" && u64::from(g.q) > old_q && g.q >= 2 && !has(&done, &format!("q{}", g.q)) {
                done.push(format!("q{}", g.q));
                notes.push((
                    NotificationLevel::Info,
                    g.period.clone(),
                    format!("{} {}-{} {}", g.away, g.away_score, g.home_score, g.home),
                ));
            }
            if g.status == "in_progress" && diff <= 5 && old_diff > 5 && !has(&done, "clutch") {
                done.push("clutch".into());
                notes.push((
                    NotificationLevel::Info,
                    format!("关键分时刻（分差 {diff}）"),
                    format!("{} {}-{} {}，比赛胶着", g.away, g.away_score, g.home_score, g.home),
                ));
            }
            if old_status != "finished" && g.status == "finished" && !has(&done, "finish") {
                done.push("finish".into());
                notes.push((
                    NotificationLevel::Info,
                    "比赛结束".to_string(),
                    format!("最终比分：{} {}-{} {}", g.away, g.away_score, g.home_score, g.home),
                ));
            }
            let action = NotificationAction::new("打开直播", "open-game").argument(format!("{}|{}", g.id, g.et));
            for (level, title, body) in notes {
                let _ = host::notify_with_actions(level, &title, &body, &[action.clone()]);
            }
        }
        let _ = host::storage::set(&key, &json!({ "s": g.status, "q": g.q, "d": diff, "a": done }).to_string());
    }
    // 今天列表里已经没有的比赛（过了零点）不再保留快照
    if let Ok(keys) = host::storage::keys("snap:") {
        for key in keys {
            if !live.contains(&key) {
                let _ = host::storage::delete(&key);
            }
        }
    }
}

/// 状态栏：有比赛进行中显示实时比分，否则显示今天下一场的开球时刻
fn update_status(games: &[&Game]) {
    let (text, tip) = if let Some(g) = games.iter().find(|g| g.status == "in_progress") {
        let clock = if g.clock.is_empty() { g.period.clone() } else { g.clock.clone() };
        (
            format!("🏀 {} {}-{} {} {}", g.aabbr, g.away_score, g.home_score, g.habbr, clock),
            format!("{} {}-{} {} · {}", g.away, g.away_score, g.home_score, g.home, g.period),
        )
    } else if let Some(g) = games.iter().find(|g| g.status == "scheduled") {
        (format!("🏀 {}", g.start), format!("今天 {} {} vs {}", g.start, g.away, g.home))
    } else {
        ("🏀 NBA".to_string(), "NBA Live Score".to_string())
    };
    host::set_status_item(STATUS, &StatusItem {
        text: clip(&text, 128),
        tooltip: Some(clip(&tip, 1024)),
        command: Some("show".into()),
    });
}

impl Plugin for Nba {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        // 实例闲置 5 分钟会被回收，每次唤醒都要重新读回设置
        self.tz_min = host::storage::get("tz")?.and_then(|v| v.parse().ok()).unwrap_or(480);
        Ok(())
    }

    fn run_command(&mut self, id: &str, _ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        match id {
            "show" => host::reveal_view(VIEW)?,
            "open-game" => {
                // 通知按钮：参数是「比赛 id|美东日期」，让网页切到那天的直播页
                host::reveal_view(VIEW)?;
                if let Some(key) = arg {
                    let _ = host::post_view_message(VIEW, &json!({ "op": "open-game", "key": key }).to_string());
                }
            }
            _ => return Err(Error::NotFound(id.into())),
        }
        Ok(None)
    }

    fn handle_events(&mut self, events: &[Event], _ctx: &Invocation) {
        if events.iter().any(|e| matches!(e, Event::Scheduled | Event::Timer(_))) {
            self.poll_followed();
        }
    }
}

impl Views for Nba {
    fn render(&mut self, _view: &str, _viewport: Option<Viewport>, _ctx: &Invocation) -> Result<View, Error> {
        Ok(View::message("NBA Live Score"))
    }

    /// 网页的每条 postMessage 在这里处理，统一回 `{op, id, ok, data | error}`
    fn handle(&mut self, view: &str, event: ViewEvent, _ctx: &Invocation) -> Result<(), Error> {
        let ViewEvent::Message(text) = event else { return Ok(()) };
        let msg: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };
        let (id, op) = (msg["id"].clone(), msg["op"].as_str().unwrap_or("").to_string());
        // 取数要联网，可能超过单次调用 5 秒的预算：开一个后台任务把上限提到 60 秒（纯设置的读写不开，免得状态栏闪一下）
        let needs_network = matches!(op.as_str(), "scores" | "live" | "danmu" | "box" | "standings" | "watch" | "leaders" | "news" | "article" | "recap" | "schedule" | "team-schedule" | "team-info" | "player");
        let _task = needs_network.then(|| host::begin_task("NBA Live Score", false));
        let reply: R = match op.as_str() {
            "hello" => self.hello(&msg),
            "scores" => self.scores(&msg),
            "standings" => self.standings(),
            "watch" => self.watch(&msg),
            "qr" => Ok(json!({ "rows": data::qr_rows(HOME) })),
            "leaders" => data::season_leaders(data::season_year(local_today(self.tz_min))),
            "news" => data::news(),
            // 只取站内的文章路径，页面发来的链接先校验
            "article" => data::article(data::news_path(&field(&msg, "url")).ok_or_else(|| failed("不是本站的文章链接"))?),
            "recap" => data::recap(&self.zid(&msg)?),
            "schedule" => self.schedule(),
            "team-schedule" => self.team_schedule(&msg),
            "team-info" => self.team_info(&msg),
            "player" => self.player(&msg),
            "live" => self.live(&msg),
            "danmu" => self.danmu(&msg),
            "box" => self.boxscore(&msg),
            "follow" => self.follow(&msg),
            "notify" => self.set_notify(&msg),
            "pref" => self.set_pref_op(&msg),
            // 网页没有网络也不能跳转：转播入口这类外链交给 IDE 用系统浏览器打开
            "open-url" => {
                let url = field(&msg, "url");
                if url.starts_with("https://") { host::open_url(&url)?; }
                Ok(json!({}))
            }
            _ => Err(Error::NotFound(op.clone())),
        };
        let payload = match reply {
            Ok(data) => json!({ "op": op, "id": id, "ok": true, "data": data }),
            Err(e) => json!({ "op": op, "id": id, "ok": false, "error": e.to_string() }),
        };
        host::post_view_message(view, &payload.to_string())
    }
}

register_plugin!(Nba, views);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::HttpResponse;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::views::ViewEvent;
    use std::sync::{Arc, Mutex};

    /// 新浪「当天没有比赛」的应答
    const EMPTY: &str = r#"try{dayCallback({"result":{"data":{"matchs":[]}}});}catch(e){};"#;

    /// 新浪赛程的模拟应答：单场，猛龙主场对鹈鹕，`__DATE__` 在请求时替换成请求里的日期
    fn sina_game(status: &str, quarter: u32, hs: u32, vs: u32) -> String {
        let game = json!({"mid": "m1", "date": "__DATE__", "time": "08:30", "status": status, "quarter": quarter,
            "clock": "05:21", "home": {"name": "猛龙", "score": hs}, "away": {"name": "鹈鹕", "score": vs}});
        format!("try{{dayCallback({{\"result\":{{\"status\":200,\"data\":{{\"matchs\":[{game}]}}}}}});}}catch(e){{}};")
    }

    /// 让接下来的 HTTP 请求按顺序拿到 `bodies`，用完后一律回「没有比赛」
    fn answer_with(host: &MockHost, bodies: Vec<String>) {
        let bodies = Arc::new(Mutex::new(bodies));
        host.on_fetch(move |req| {
            let mut bodies = bodies.lock().unwrap();
            let body = if bodies.is_empty() { EMPTY.to_string() } else { bodies.remove(0) };
            drop(bodies);
            let date = req.url.split("date=").nth(1).map(|d| d.split('&').next().unwrap_or("")).unwrap_or("");
            Ok(HttpResponse { status: 200, headers: vec![], body: body.replace("__DATE__", date).into_bytes() })
        });
    }

    /// 发一条网页消息并解析插件的应答
    fn ask(plugin: &mut Nba, host: &MockHost, op: &str, rest: Value) -> Value {
        let mut msg = rest;
        msg["op"] = op.into();
        msg["id"] = 1.into();
        plugin.handle(VIEW, ViewEvent::Message(msg.to_string()), &host.invocation()).unwrap();
        serde_json::from_str(&host.view_messages().pop().expect("应有应答").1).unwrap()
    }

    #[test]
    fn scores_merge_zhibo8_onto_the_sina_skeleton() {
        let host = MockHost::install().with_capabilities(&["storage", "net:*.qiumibao.com", "net:slamdunk.sports.sina.com.cn"]);
        let fixture = |name: &str| std::fs::read_to_string(format!("{}/src/testdata/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let (bifen, sina) = (fixture("bifen.json"), fixture("sina.jsonp"));
        host.on_fetch(move |req| {
            // 样本是北京 2026-12-29 的；别的日期当作没有比赛
            let wanted = req.url.contains("2026-12-29");
            let body = if req.url.contains("bifen.qiumibao.com") {
                if wanted { bifen.clone() } else { r#"{"list":[]}"#.to_string() }
            } else if wanted { sina.clone() } else { EMPTY.to_string() };
            Ok(HttpResponse { status: 200, headers: vec![], body: body.into_bytes() })
        });
        let mut plugin = Nba { tz_min: 480, ..Default::default() };
        // 样本是美东 12-28 的比赛：按今天的美东日期算出偏移，测试在任何一天跑都成立
        let offset = data::days_from_civil(2026, 12, 28) - data::eastern_date_of_local(local_today(480), 480);
        let reply = ask(&mut plugin, &host, "scores", json!({ "offset": offset }));
        assert_eq!(reply["ok"], true, "{reply}");
        let games = reply["data"]["games"].as_array().unwrap();
        assert!(games.len() >= 3);
        let merged: Vec<&Value> = games.iter().filter(|g| g["source"] == "zhibo8").collect();
        assert!(merged.len() >= 3, "直播吧的比分应覆盖到同场比赛上：{games:?}");
        for g in merged {
            assert!(g["zid"].as_str().unwrap().starts_with("21441"), "{g}");
            assert_eq!(g["status"], json!("finished"));
            assert_eq!(g["period"], json!("完赛"));
            // 东八区用户的本地开球时刻（样本里是 08:30 / 09:00 / 10:00）
            assert!(["08:30", "09:00", "10:00"].contains(&g["start"].as_str().unwrap()), "{g}");
        }
    }

    #[test]
    fn followed_game_is_announced_once_per_transition() {
        let host = MockHost::install().with_capabilities(&["storage", "net:*.qiumibao.com", "net:slamdunk.sports.sina.com.cn"]);
        // 每次轮询请求两天（美东今天与明天）：第二天才给比赛，正好落在请求的美东日期上
        answer_with(&host, vec![
            EMPTY.into(), sina_game("", 0, 0, 0),          // 未开赛：只存快照
            EMPTY.into(), sina_game("inprogress", 1, 20, 10), // 开赛
            EMPTY.into(), sina_game("inprogress", 2, 50, 47), // 新的一节 + 关键分
            EMPTY.into(), sina_game("closed", 4, 108, 105),   // 完赛
            EMPTY.into(), sina_game("closed", 4, 108, 105),   // 没有变化，不再通知
        ]);
        host::storage::set("followed", r#"["猛龙"]"#).unwrap();
        let mut plugin = Nba { tz_min: 480, ..Default::default() };

        let titles = || host.notifications_with_actions().iter().map(|n| n.notification.title.clone()).collect::<Vec<_>>();

        plugin.handle_events(&[Event::Scheduled], &host.invocation());
        assert!(titles().is_empty(), "第一次见到未开赛的比赛不补发旧状态");
        assert!(!host.timers().contains_key(POLL));

        plugin.handle_events(&[Event::Timer(POLL.into())], &host.invocation());
        assert_eq!(titles(), vec!["比赛开始"]);
        assert_eq!(host.timers().get(POLL), Some(&30_000), "进行中时加 30 秒定时器");
        assert!(host.status_items()[STATUS].text.contains("NOP 10-20 TOR"));

        plugin.handle_events(&[Event::Timer(POLL.into())], &host.invocation());
        assert_eq!(titles(), vec!["比赛开始", "第二节", "关键分时刻（分差 3）"]);

        plugin.handle_events(&[Event::Scheduled], &host.invocation());
        let notes = host.notifications_with_actions();
        assert_eq!(notes.iter().map(|n| n.notification.title.as_str()).collect::<Vec<_>>(), vec!["比赛开始", "第二节", "关键分时刻（分差 3）", "比赛结束"]);
        assert_eq!(notes[3].notification.body, "最终比分：鹈鹕 105-108 猛龙");
        assert_eq!(notes[3].actions[0].command, "open-game");
        assert!(notes[3].actions[0].argument.as_deref().unwrap().starts_with("m1|"));
        assert!(!host.timers().contains_key(POLL), "完赛后撤掉定时器");
        assert_eq!(host.status_items()[STATUS].text, "🏀 NBA");

        plugin.handle_events(&[Event::Scheduled], &host.invocation());
        assert_eq!(host.notifications_with_actions().len(), 4, "同类通知只发一次");
    }

    #[test]
    fn poll_without_followed_teams_makes_no_request() {
        let host = MockHost::install().with_capabilities(&["storage", "net:slamdunk.sports.sina.com.cn"]);
        Nba { tz_min: 480, ..Default::default() }.handle_events(&[Event::Scheduled], &host.invocation());
        assert_eq!(host.fetches(), 0);
    }

    #[test]
    fn follow_and_settings_round_trip_through_storage() {
        let host = MockHost::install().with_capabilities(&["storage", "net:slamdunk.sports.sina.com.cn", "net:*.qiumibao.com"]);
        let mut plugin = Nba::default();
        // 网页上报时区（东九区），并读回设置
        let reply = ask(&mut plugin, &host, "hello", json!({ "tz": 540 }));
        assert_eq!(&reply["ok"], &json!(true));
        assert_eq!(&reply["data"], &json!({ "followed": [], "notify": true, "prefs": {} }));
        assert_eq!(host.storage()["tz"], "540");

        let reply = ask(&mut plugin, &host, "follow", json!({ "team": "拓荒者", "on": true }));
        assert_eq!(reply["data"]["followed"], json!(["开拓者"]), "别名归一成标准队名");
        let reply = ask(&mut plugin, &host, "follow", json!({ "team": "曼联", "on": true }));
        assert_eq!(reply["data"]["followed"], json!(["开拓者"]), "不是 NBA 球队就不关注");

        let reply = ask(&mut plugin, &host, "pref", json!({ "key": "onboarded", "value": true }));
        assert_eq!(reply["data"]["prefs"], json!({ "onboarded": true }));
        ask(&mut plugin, &host, "pref", json!({ "key": "tz", "value": 0 }));
        assert_eq!(prefs()["tz"], Value::Null, "不在允许列表里的键不会被保存");

        ask(&mut plugin, &host, "notify", json!({ "on": false }));
        // 新实例（闲置回收后重新激活）从存储读回设置
        let mut revived = Nba::default();
        revived.activate(&Context::default()).unwrap();
        let reply = ask(&mut revived, &host, "hello", json!({}));
        assert_eq!(reply["data"], json!({ "followed": ["开拓者"], "notify": false, "prefs": { "onboarded": true } }));
    }
}
