//! 数据层：日期/时区换算、HTTP、直播吧与新浪接口解析。
//!
//! 不持有 IDE 状态；解析与日期函数可用 `cargo test` 离线验证。
//! 约定沿用 JetBrains 版插件：比分按**美东日期**查询，直播吧/新浪的日期是**北京时间**。

use openidea_plugin::Error;
use openidea_plugin::HttpRequest;
use serde::Serialize;
use serde_json::{Value, json};

pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const ZB: &str = "https://www.zhibo8.com/";
const SINA: &str = "https://sports.sina.com.cn/";
/// 文字直播间的静态缓存域名（页面 JS 下发，双活互为容错）
const LIVE_HOSTS: [&str; 2] = ["dingshi145.qiumibao.com", "dingshi4pc.qiumibao.com"];

/// 中文队名别名 → 标准队名（各数据源写法不一）
const ALIASES: &[(&str, &str)] = &[
    ("快艇", "快船"),
    ("小牛", "独行侠"),
    ("遛马", "步行者"),
    ("灰狼", "森林狼"),
    ("木狼", "森林狼"),
    ("暴龙", "猛龙"),
    ("拓荒者", "开拓者"),
    ("巫师", "奇才"),
];

/// 30 队：缩写 ↔ 标准中文队名
pub const TEAMS: &[(&str, &str)] = &[
    ("ATL", "老鹰"), ("BOS", "凯尔特人"), ("BKN", "篮网"), ("CHA", "黄蜂"), ("CHI", "公牛"),
    ("CLE", "骑士"), ("DAL", "独行侠"), ("DEN", "掘金"), ("DET", "活塞"), ("GSW", "勇士"),
    ("HOU", "火箭"), ("IND", "步行者"), ("LAC", "快船"), ("LAL", "湖人"), ("MEM", "灰熊"),
    ("MIA", "热火"), ("MIL", "雄鹿"), ("MIN", "森林狼"), ("NOP", "鹈鹕"), ("NYK", "尼克斯"),
    ("OKC", "雷霆"), ("ORL", "魔术"), ("PHI", "76人"), ("PHX", "太阳"), ("POR", "开拓者"),
    ("SAC", "国王"), ("SAS", "马刺"), ("TOR", "猛龙"), ("UTA", "爵士"), ("WAS", "奇才"),
];

pub fn normalize(name: &str) -> String {
    ALIASES.iter().find(|(a, _)| *a == name).map(|(_, s)| *s).unwrap_or(name).to_string()
}

/// 标准中文队名 → 缩写；不是 NBA 球队返回空串
pub fn abbr(name: &str) -> &'static str {
    TEAMS.iter().find(|(_, n)| *n == name).map(|(a, _)| *a).unwrap_or("")
}

// ---------------- 日期与时间 ----------------

/// 公历日期 → 自 1970-01-01 的天数
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// 自 1970-01-01 的天数 → (年, 月, 日)
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m, d)
}

pub fn ymd(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// 某年 m 月的第 n 个周日（返回自 1970-01-01 的天数）；1970-01-01 是周四
fn nth_sunday(y: i64, m: i64, n: i64) -> i64 {
    let first = days_from_civil(y, m, 1);
    let weekday = (first + 4).rem_euclid(7); // 0 = 周日
    first + (7 - weekday) % 7 + 7 * (n - 1)
}

/// 美东时间与 UTC 的偏移（秒）。美国夏令时：3 月第二个周日 ～ 11 月第一个周日。
/// 只按日期判断（切换当天差一小时，不影响「比赛属于哪个美东日期」）
pub fn eastern_offset_secs(unix: i64) -> i64 {
    let (y, _, _) = civil_from_days(unix.div_euclid(86400));
    let day = unix.div_euclid(86400);
    if day >= nth_sunday(y, 3, 2) && day < nth_sunday(y, 11, 1) { -4 * 3600 } else { -5 * 3600 }
}

/// 一个时刻所属的美东日期
pub fn eastern_days(unix: i64) -> i64 {
    (unix + eastern_offset_secs(unix)).div_euclid(86400)
}

/// 北京时间文本 → Unix 时刻；"2026-12-26 09:00" 或日期+时间分开传入
pub fn beijing_unix(date: &str, time: &str) -> Option<i64> {
    let dp: Vec<&str> = date.split('-').collect();
    let tp: Vec<&str> = time.split(':').collect();
    if dp.len() < 3 || tp.len() < 2 {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (dp[0].parse().ok()?, dp[1].parse().ok()?, dp[2].parse().ok()?);
    let (h, mi): (i64, i64) = (tp[0].parse().ok()?, tp[1].parse().ok()?);
    Some(days_from_civil(y, m, d) * 86400 + h * 3600 + mi * 60 - 8 * 3600)
}

/// 用户本地某个日期 → 对应的美东日期。
/// 本地日期的零点换算到美东后所在的日期（本地午夜时美东还是前一天）。
/// `tz_min`：本地相对 UTC 的偏移分钟（东八区 480）
pub fn eastern_date_of_local(local_days: i64, tz_min: i32) -> i64 {
    eastern_days(local_days * 86400 - i64::from(tz_min) * 60)
}

/// Unix 时刻 → 用户本地 "HH:mm"
pub fn local_hm(unix: i64, tz_min: i32) -> String {
    let secs = (unix + i64::from(tz_min) * 60).rem_euclid(86400);
    format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60)
}

fn cn_num(q: u32) -> String {
    match q {
        1 => "一".into(),
        2 => "二".into(),
        3 => "三".into(),
        4 => "四".into(),
        n => n.to_string(),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ---------------- HTTP ----------------

/// GET 并返回正文；非 200 视为失败
pub fn get(url: &str, referer: &str) -> Result<String, Error> {
    let res = openidea_plugin::host::fetch(&HttpRequest {
        method: "GET".into(),
        url: url.into(),
        headers: vec![
            ("User-Agent".into(), UA.into()),
            ("Referer".into(), referer.into()),
            ("Accept".into(), "*/*".into()),
        ],
        body: None,
        timeout_ms: Some(6000),
    })?;
    if res.status != 200 {
        return Err(Error::Failed(format!("HTTP {}", res.status)));
    }
    Ok(String::from_utf8_lossy(&res.body).into_owned())
}

fn get_json(url: &str, referer: &str) -> Result<Value, Error> {
    serde_json::from_str(&get(url, referer)?).map_err(|e| Error::Failed(format!("响应不是合法 JSON（{e}）")))
}

/// 取标量字段的文本：各接口同一字段时而是字符串、时而是数字（如新浪的 quarter），null 返回空串
fn s(v: &Value, k: &str) -> String {
    let v = &v[k];
    match v {
        Value::String(x) => x.trim().to_string(),
        Value::Number(x) => x.to_string(),
        Value::Bool(x) => x.to_string(),
        _ => String::new(),
    }
}

fn n(v: &Value, k: &str) -> u32 {
    s(v, k).parse().unwrap_or(0)
}

// ---------------- 比赛模型 ----------------

#[derive(Serialize, Clone, Debug, Default)]
pub struct Game {
    /// 新浪 mid（比分骨架来自新浪）
    pub id: String,
    /// 直播吧 saishi_id（文字直播 / 弹幕 / 技术统计都用它）
    pub zid: String,
    /// 比赛所属的美东日期 yyyy-MM-dd
    pub et: String,
    /// 开球的北京日期 yyyy-MM-dd（弹幕文件按它归档）
    pub bj: String,
    /// scheduled / in_progress / finished
    pub status: String,
    /// 展示用节次：「第三节」「中场」「完赛」；未开赛为空
    pub period: String,
    /// 节次数字：1-4 常规节，5 加时，0 未知
    pub q: u32,
    pub clock: String,
    pub home: String,
    pub away: String,
    pub habbr: String,
    pub aabbr: String,
    pub home_score: u32,
    pub away_score: u32,
    /// 用户本地开球时刻 HH:mm
    pub start: String,
    pub source: String,
    #[serde(skip)]
    pub unix: i64,
}

fn finish(mut g: Game, tz_min: i32) -> Game {
    g.start = local_hm(g.unix, tz_min);
    g
}

// ---------------- 新浪赛程（比分骨架） ----------------

/// 剥掉 JSONP 外壳（`try{dayCallback({...});}catch(e){};`）并解析
pub fn parse_jsonp(body: &str) -> Option<Value> {
    // 外壳形如 `try{dayCallback({...});}catch(e){};`：第一个 `{` 属于 try 块，所以要跳到第一个 `(` 之后，
    // 再按括号深度找到 JSON 的结尾（忽略字符串里的花括号）
    let open = body[body.find('(')?..].find('{')? + body.find('(')?;
    let mut depth = 0usize;
    let (mut in_str, mut escaped) = (false, false);
    for (i, ch) in body[open..].char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return serde_json::from_str(&body[open..open + i + ch.len_utf8()]).ok();
                }
            }
            _ => {}
        }
    }
    None
}

pub fn parse_sina(body: &str) -> Vec<Game> {
    let root = match parse_jsonp(body) {
        Some(v) => v,
        None => return vec![],
    };
    root["result"]["data"]["matchs"]
        .as_array()
        .map(|a| a.iter().filter_map(sina_game).collect())
        .unwrap_or_default()
}

fn sina_game(m: &Value) -> Option<Game> {
    let id = s(m, "mid");
    if id.is_empty() {
        return None;
    }
    let unix = beijing_unix(&s(m, "date"), &s(m, "time"))?;
    let home = normalize(&s(&m["home"], "name"));
    let away = normalize(&s(&m["away"], "name"));
    let (status, period, clock, q) = match s(m, "status").as_str() {
        "inprogress" => {
            let q = n(m, "quarter");
            let p = if q > 4 { format!("加时{}", q - 4) } else { format!("第{}节", cn_num(q)) };
            ("in_progress", p, s(m, "clock"), q)
        }
        "halftime" => ("in_progress", "中场".to_string(), String::new(), 0),
        "closed" => ("finished", "完赛".to_string(), String::new(), 0),
        _ => ("scheduled", String::new(), String::new(), 0),
    };
    Some(Game {
        id,
        et: ymd(eastern_days(unix)),
        bj: s(m, "date"),
        status: status.into(),
        period,
        q,
        clock,
        home: home.clone(),
        away: away.clone(),
        habbr: abbr(&home).into(),
        aabbr: abbr(&away).into(),
        home_score: n(&m["home"], "score"),
        away_score: n(&m["away"], "score"),
        source: "sina".into(),
        unix,
        ..Default::default()
    })
}

fn sina_games(d0: &str, d1: &str) -> Result<Vec<Game>, Error> {
    let mut games = Vec::new();
    for d in [d0, d1] {
        let url = format!("https://slamdunk.sports.sina.com.cn/api?p=radar&s=schedule&a=day&date={d}&callback=dayCallback");
        games.extend(parse_sina(&get(&url, SINA)?));
    }
    Ok(games)
}

// ---------------- 直播吧比分列表（已开赛的比赛） ----------------

pub fn parse_bifen(body: &str) -> Vec<Game> {
    let root: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) => return vec![],
    };
    root["list"].as_array().map(|a| a.iter().filter_map(bifen_game).collect()).unwrap_or_default()
}

fn bifen_game(g: &Value) -> Option<Game> {
    if s(g, "type") != "basketball" || s(g, "leagueid") != "924" {
        return None;
    }
    let zid = s(g, "id");
    let home = normalize(&s(g, "home_team"));
    let away = normalize(&s(g, "visit_team"));
    if zid.is_empty() || (abbr(&home).is_empty() && abbr(&away).is_empty()) {
        return None;
    }
    let (date, time) = {
        let start = s(g, "start");
        (start.get(..10).unwrap_or("").to_string(), start.get(11..16).unwrap_or("").to_string())
    };
    let unix = beijing_unix(&date, &time)?;
    let pc: Vec<String> = s(g, "period_cn").split('\n').map(|x| x.trim().to_string()).collect();
    let first = pc.first().cloned().unwrap_or_default();
    // 节次数字：pid「第N节」直接取；加时记 5
    let q = first.split(['第', '节']).nth(1).and_then(|x| x.parse().ok())
        .unwrap_or(if first.contains("加时") { 5 } else { 0 });
    let (status, period, clock) = match s(g, "state").as_str() {
        "2" => ("in_progress", first, pc.get(1).cloned().unwrap_or_default()),
        "3" => ("finished", "完赛".to_string(), String::new()),
        _ => ("scheduled", String::new(), String::new()),
    };
    Some(Game {
        zid,
        et: ymd(eastern_days(unix)),
        bj: date,
        status: status.into(),
        period,
        q,
        clock,
        habbr: abbr(&home).into(),
        aabbr: abbr(&away).into(),
        home,
        away,
        home_score: n(g, "home_score"),
        away_score: n(g, "visit_score"),
        source: "zhibo8".into(),
        unix,
        ..Default::default()
    })
}

fn bifen_games(d0: &str, d1: &str) -> Result<Vec<Game>, Error> {
    let mut games = Vec::new();
    for d in [d0, d1] {
        let url = format!("https://bifen.qiumibao.com/json/{d}/list.htm");
        games.extend(parse_bifen(&get(&url, ZB)?));
    }
    Ok(games)
}

/// 美东日期 `et_days` 的比赛：以新浪为骨架（含未开赛），用直播吧的同场比赛覆盖比分并补上直播吧 id。
/// 新浪失败时退回只用直播吧（只有已开赛的）；两边都失败才报错。
pub fn scoreboard(et_days: i64, tz_min: i32) -> Result<Vec<Game>, Error> {
    let (d0, d1) = (ymd(et_days), ymd(et_days + 1));
    let et = d0.as_str();
    let sina = sina_games(&d0, &d1).map(|gs| gs.into_iter().filter(|g| g.et == et).collect::<Vec<_>>());
    let zb = bifen_games(&d0, &d1).map(|gs| gs.into_iter().filter(|g| g.et == et).collect::<Vec<_>>());

    let mut games = match (sina, zb) {
        (Ok(mut games), Ok(z)) => {
            for g in &mut games {
                if let Some(zg) = z.iter().find(|zg| zg.home == g.home && zg.away == g.away) {
                    g.zid = zg.zid.clone();
                    g.status = zg.status.clone();
                    g.period = zg.period.clone();
                    g.clock = zg.clock.clone();
                    g.home_score = zg.home_score;
                    g.away_score = zg.away_score;
                    g.source = "zhibo8".into();
                }
            }
            games
        }
        (Err(_), Ok(z)) => z,
        (Ok(games), Err(_)) => games,
        (Err(_), Err(e)) => return Err(e),
    };
    games.sort_by_key(|g| g.unix);
    Ok(games.into_iter().map(|g| finish(g, tz_min)).collect())
}

/// 轮询用：只要比分和状态，走新浪（响应小）；新浪不可用时退回直播吧列表
pub fn followed_board(et_days: i64, tz_min: i32) -> Result<Vec<Game>, Error> {
    let (d0, d1) = (ymd(et_days), ymd(et_days + 1));
    let games = match sina_games(&d0, &d1) {
        Ok(games) => games,
        Err(e) => bifen_games(&d0, &d1).map_err(|_| e)?,
    };
    Ok(games.into_iter().filter(|g| g.et == d0).map(|g| finish(g, tz_min)).collect())
}

/// 按美东日期 + 两队队名找直播吧 id（比分骨架来自新浪、直播吧又没覆盖到时用）
pub fn find_zid(et_days: i64, home: &str, away: &str) -> Result<Option<String>, Error> {
    let zb = bifen_games(&ymd(et_days), &ymd(et_days + 1))?;
    Ok(zb.into_iter().find(|g| g.home == home && g.away == away).map(|g| g.zid))
}

// ---------------- 文字直播（直播吧 dingshi） ----------------

#[derive(Serialize, Debug, Default)]
pub struct Play {
    pub text: String,
    /// 用户本地时刻 HH:mm
    pub time: String,
    pub period: String,
    pub hs: u32,
    pub vs: u32,
    /// 比分相对上一条上涨 = 得分事件
    pub score: bool,
}

/// 文字直播消息（任意顺序）→ 按 live_sid 升序的条目，含节次继承与得分标记
pub fn build_plays(msgs: &[Value], tz_min: i32) -> Vec<Play> {
    let mut msgs: Vec<&Value> = msgs.iter().collect();
    msgs.sort_by_key(|m| m["live_sid"].as_u64().unwrap_or(0));
    let mut seen = std::collections::HashSet::new();
    let mut plays = Vec::new();
    let (mut prev, mut last_period) = (None::<(u32, u32)>, String::new());
    for m in msgs {
        let text = s(m, "live_text");
        if text.is_empty() || !seen.insert(s(m, "live_id")) {
            continue;
        }
        let pid = s(m, "pid_text");
        let period = if pid.contains("第") || pid.contains("加时") || pid.contains("结束") || pid.contains("中场") {
            pid.clone()
        } else {
            last_period.clone()
        };
        last_period = period.clone();
        let (vs, hs) = (n(m, "visit_score"), n(m, "home_score"));
        let score = prev.is_some_and(|(pv, ph)| vs >= pv && hs >= ph && (vs > pv || hs > ph));
        prev = Some((vs, hs));
        let time = s(m, "live_time").get(11..16).unwrap_or("").to_string();
        // 接口给的是北京时间，换算到用户本地
        let time = match time.split(':').collect::<Vec<&str>>()[..] {
            [h, mi] => beijing_unix("2000-01-01", &format!("{h}:{mi}"))
                .map(|u| local_hm(u, tz_min))
                .unwrap_or(time),
            _ => time,
        };
        plays.push(Play { text, time, period, hs, vs, score });
    }
    plays
}

fn live_from(host: &str, zid: &str, blocks: usize, tz_min: i32) -> Result<Vec<Play>, Error> {
    let base = format!("https://{host}/livetext/data/cache/livetext/{zid}/0");
    let max_sid = get_json(&format!("{base}/max_sid.json?_={}", now_ms()), ZB)?["max_sid"]
        .as_u64()
        .filter(|sid| *sid > 0)
        .ok_or_else(|| Error::Failed("该比赛暂无文字直播".into()))?;
    let mut top = ((max_sid + 9) / 10) * 10;
    let mut msgs: Vec<Value> = Vec::new();
    let mut missing = 0;
    for _ in 0..blocks {
        if top < 10 || missing >= 2 {
            break;
        }
        match get_json(&format!("{base}/page_10/{top}.htm?_={}", now_ms()), ZB) {
            Ok(Value::Array(arr)) => {
                missing = 0;
                msgs.extend(arr);
            }
            _ => missing += 1,
        }
        top -= 10;
    }
    if msgs.is_empty() {
        return Err(Error::Failed("该比赛暂无文字直播".into()));
    }
    Ok(build_plays(&msgs, tz_min))
}

/// 最近 `blocks * 10` 条文字直播（升序）；两个缓存域名互为容错
pub fn live(zid: &str, blocks: usize, tz_min: i32) -> Result<Vec<Play>, Error> {
    let mut last = Error::Failed("没有可用的文字直播域名".into());
    for host in LIVE_HOSTS {
        match live_from(host, zid, blocks, tz_min) {
            Ok(p) => return Ok(p),
            Err(e) => last = e,
        }
    }
    Err(last)
}

// ---------------- 弹幕（dan.zhibo8.cc，只读） ----------------

#[derive(Serialize, Debug, Default)]
pub struct Danmu {
    pub id: u64,
    pub text: String,
    /// 用户本地时刻 HH:mm
    pub time: String,
    pub user: String,
    /// 1 = 彩民房间，2 = 球迷房间
    pub room: u32,
}

/// `order_id` 大于 `after` 的弹幕，最多 `pages` 页（每页 5 条）。返回 (总数, 条目)
pub fn danmu(zid: &str, year: &str, after: u64, pages: usize, tz_min: i32) -> Result<(u64, Vec<Danmu>), Error> {
    let base = format!("https://dan.zhibo8.cc/data/{year}/nba/match{zid}v");
    let cnt = get_json(&format!("{base}_count.htm?rand={}", now_ms()), ZB)?;
    let total = s(&cnt, "num").parse::<u64>().unwrap_or(0);
    let per = s(&cnt, "per_page").parse::<u64>().unwrap_or(5).max(1);
    if total == 0 || pages == 0 {
        return Ok((total, vec![]));
    }
    let last = (total - 1) / per;
    // 第一次（还没有游标）取最新的几页；之后从游标所在页往后取
    let first = if after == 0 { last.saturating_sub(pages as u64 - 1) } else { ((after + 1) / per).min(last) };
    let mut items = Vec::new();
    for page in first..=last {
        if let Ok(Value::Array(arr)) = get_json(&format!("{base}_{page}.htm?rand={}", now_ms()), ZB) {
            items.extend(parse_danmu(&arr, after, tz_min));
        }
    }
    items.sort_by_key(|d| d.id);
    items.dedup_by_key(|d| d.id);
    Ok((total, items))
}

/// 一页弹幕（每页 5 条）→ `order_id` 大于 `after` 的条目
pub fn parse_danmu(page: &[Value], after: u64, tz_min: i32) -> Vec<Danmu> {
    page.iter()
        .filter_map(|o| {
            let (id, text) = (o["order_id"].as_u64()?, s(o, "content"));
            (id > after && !text.is_empty()).then(|| Danmu {
                id,
                text,
                // 接口给的是北京时间，换算到用户本地
                time: beijing_unix("2000-01-01", &s(o, "createtime").get(11..16).unwrap_or(""))
                    .map(|u| local_hm(u, tz_min))
                    .unwrap_or_default(),
                user: s(o, "username"),
                room: n(o, "room"),
            })
        })
        .collect()
}

// ---------------- 技术统计（直播吧 dc4pc） ----------------

/// 球员一行：[姓名, 号码, 位置, 首发, 在场, 出场时间, 投篮, 三分, 罚球, 前篮板, 后篮板, 篮板, 助攻, 抢断, 盖帽, 失误, 犯规, +/-, 得分]
fn player_row(p: &Value) -> Value {
    let raw = |k: &str| s(p, k);
    // position 字段对首发是「首发」而不是位置，真实位置在 pos（首发球员的 pos 也可能写成「首发」）
    let mut pos = raw("pos");
    if pos == "首发" {
        pos.clear();
    }
    json!([
        raw("player_name_cn"), raw("shirt_number"),
        pos,
        raw("position") == "首发", raw("on_court") == "1",
        raw("minutes"), raw("field"), raw("three"), raw("free"),
        raw("off"), raw("def"), raw("off+def"), raw("ass"), raw("ste"), raw("blo"), raw("turn"), raw("fouls"),
        raw("plusMinus"), raw("points"),
    ])
}

/// 全队一行：与球员行去掉姓名/号码/位置/首发/在场后的 14 列一一对应（接口里全队的 +/- 为空）
fn total_row(t: &Value) -> Value {
    let raw = |k: &str| s(t, k);
    json!([raw("minutes"), raw("field"), raw("three"), raw("free"), raw("off"), raw("def"), raw("off+def"), raw("ass"), raw("ste"), raw("blo"), raw("turn"), raw("fouls"), raw("plusMinus"), raw("points")])
}

/// 每节比分：去掉尾部未打的 0；用 v2 的 header（「第1节」「加时」…）作节名
fn quarters(scores: &Value, header: &Value) -> Vec<(String, String)> {
    let names: Vec<String> = header.as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
    let vals: Vec<Option<u32>> = scores.as_array().map(|a| a.iter().map(|x| x.as_str().and_then(|v| v.parse().ok())).collect()).unwrap_or_default();
    let mut list: Vec<Option<u32>> = vals.into_iter().take_while(|v| v.is_some()).collect();
    while list.last() == Some(&Some(0)) {
        list.pop();
    }
    list.iter().enumerate().map(|(i, v)| {
        let name = names.get(i).cloned().unwrap_or_else(|| format!("第{}节", i + 1));
        (name, v.map(|x| x.to_string()).unwrap_or_else(|| "-".into()))
    }).collect()
}

/// 比赛详情：实时状态、每节比分、两队球员技术统计与总计
pub fn boxscore(zid: &str) -> Result<Value, Error> {
    let cache = format!("?_={}", now_ms());
    let meta = get_json(&format!("https://s.qiumibao.com/json/match/{zid}.htm{cache}"), ZB)?;
    let date = s(&meta, "match_date");
    if date.is_empty() {
        return Err(Error::Failed("该比赛暂无技术统计".into()));
    }
    let v2 = get_json(&format!("https://bifen4pc2.qiumibao.com/json/{date}/v2/{zid}.htm{cache}"), ZB)?;
    let player = get_json(&format!("https://dc4pc.qiumibao.com/dc/matchs/data/{date}/player_{zid}.htm{cache}"), ZB)?;
    build_boxscore(&meta, &v2, &player)
}

/// 由三个接口的响应组装比赛详情：实时状态、每节比分、两队球员技术统计与总计
pub fn build_boxscore(meta: &Value, v2: &Value, player: &Value) -> Result<Value, Error> {
    let home_id = s(meta, "home_id");
    let home = normalize(&s(meta, "home_team"));
    let away = normalize(&s(meta, "visit_team"));
    let pc: Vec<String> = s(&v2, "period_cn").split('\n').map(|x| x.trim().to_string()).collect();
    let state = match s(&v2, "state").as_str() {
        "2" => "in_progress",
        "3" => "finished",
        _ => "scheduled",
    };
    let (clock, period) = if state == "in_progress" {
        (pc.get(1).cloned().unwrap_or_default(), pc.first().cloned().unwrap_or_default())
    } else {
        (String::new(), String::new())
    };
    let header = &v2["header"];

    let data = &player["data"];
    // host/guest 同样按 team_id 对号入座；对不上时按实测惯例 host = 客队
    let (home_side, away_side) = if s(&data["guest"], "team_id") == home_id {
        (&data["guest"], &data["host"])
    } else if s(&data["host"], "team_id") == home_id {
        (&data["host"], &data["guest"])
    } else {
        (&data["guest"], &data["host"])
    };

    // left/right 是页面展示位：按元数据 home_id 对号入座；对不上时按实测惯例 right = 主队
    let left_is_home = !home_id.is_empty() && s(&v2["left"], "id") == home_id;
    let right_is_home = home_id.is_empty() || s(&v2["right"], "id") == home_id;
    let (home_v, away_v) = if right_is_home {
        (&v2["right"], &v2["left"])
    } else if left_is_home {
        (&v2["left"], &v2["right"])
    } else {
        (&v2["right"], &v2["left"])
    };
    let side_of = |v: &Value| (s(v, "score"), quarters(&v["scores"], header));
    let (home_score, home_q) = side_of(home_v);
    let (away_score, away_q) = side_of(away_v);

    let stat = |which: &Value| -> Value {
        json!({
            "players": which["on"].as_array().map(|a| a.iter().map(player_row).collect::<Vec<_>>()).unwrap_or_default(),
            // 和 players 一一对应的直播吧 playerId：网页点球员名打开资料卡用
            "pids": which["on"].as_array().map(|a| a.iter().map(|p| s(p, "player_id")).collect::<Vec<_>>()).unwrap_or_default(),
            "total": total_row(&which["total"]),
        })
    };

    Ok(json!({
        "status": state, "period": period, "clock": clock,
        "away": {"name": away, "abbr": abbr(&away), "score": away_score, "q": away_q},
        "home": {"name": home, "abbr": abbr(&home), "score": home_score, "q": home_q},
        "awayStats": stat(away_side), "homeStats": stat(home_side),
    }))
}

// ---------------- 排名（ESPN） ----------------

const ESPN_HOSTS: [&str; 2] = ["https://site.web.api.espn.com", "https://site.api.espn.com"];
/// ESPN 的球队缩写与本插件标准缩写不同的 5 队
const ESPN_ABBR: &[(&str, &str)] = &[("NO", "NOP"), ("GS", "GSW"), ("UTAH", "UTA"), ("SA", "SAS"), ("NY", "NYK")];

/// ESPN 的球队缩写 → 本插件的标准缩写
fn standard_abbr(raw: &str) -> String {
    ESPN_ABBR.iter().find(|(e, _)| *e == raw).map(|(_, a)| (*a).to_string()).unwrap_or_else(|| raw.to_string())
}

/// 标准缩写 → 中文队名；不是 NBA 球队返回空串
pub fn team_name(abbr: &str) -> &'static str {
    TEAMS.iter().find(|(a, _)| *a == abbr).map(|(_, n)| *n).unwrap_or("")
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Standing {
    pub abbr: String,
    pub name: String,
    pub wins: u32,
    pub losses: u32,
    /// 胜率 0~1
    pub pct: f64,
    /// 与分区第一的胜差；分区第一为 "-"
    pub gb: String,
    /// ESPN 原样给出，如 "W3"、"L11"
    pub streak: String,
    pub home: String,
    pub away: String,
    pub last10: String,
    /// 分区排名；赛季初 ESPN 给 0，这时用列表里的顺序
    pub seed: u32,
    /// 已锁定季后赛等标记（x / y / z / *），没有则为空
    pub clincher: String,
}

/// 解析 ESPN 排名：返回 (东部, 西部)，各按名次升序
pub fn parse_standings(root: &Value) -> (Vec<Standing>, Vec<Standing>) {
    let mut east = Vec::new();
    let mut west = Vec::new();
    for child in root["children"].as_array().into_iter().flatten() {
        let conference = match s(child, "name").as_str() {
            "Eastern Conference" => &mut east,
            "Western Conference" => &mut west,
            _ => continue,
        };
        for (i, entry) in child["standings"]["entries"].as_array().into_iter().flatten().enumerate() {
            let standard = standard_abbr(&s(&entry["team"], "abbreviation"));
            let name = team_name(&standard);
            if name.is_empty() {
                continue;
            }
            let stats = entry["stats"].as_array().into_iter().flatten().collect::<Vec<_>>();
            let stat = |k: &str| stats.iter().find(|x| x["name"] == k).map(|x| s(x, "displayValue")).unwrap_or_default();
            let pct = stats
                .iter()
                .find(|x| x["name"] == "winPercent")
                .and_then(|x| x["value"].as_f64())
                .unwrap_or(0.0);
            let seed = stat("playoffSeed").parse::<u32>().ok().filter(|v| (1..=30).contains(v)).unwrap_or(i as u32 + 1);
            conference.push(Standing {
                abbr: standard.clone(),
                name: name.into(),
                wins: stat("wins").parse().unwrap_or(0),
                losses: stat("losses").parse().unwrap_or(0),
                pct,
                gb: stat("gamesBehind"),
                streak: stat("streak"),
                home: stat("Home"),
                away: stat("Road"),
                last10: stat("Last Ten Games"),
                seed,
                clincher: stat("clincher"),
            });
        }
    }
    east.sort_by_key(|t| t.seed);
    west.sort_by_key(|t| t.seed);
    (east, west)
}

/// 当前赛季的东西部排名 (东部, 西部, 赛季名)；主域名失败时换备用域名
pub fn standings_board() -> Result<(Vec<Standing>, Vec<Standing>, String), Error> {
    let mut last = Error::Failed("ESPN 排名暂不可用".into());
    for host in ESPN_HOSTS {
        match get_json(&format!("{host}/apis/v2/sports/basketball/nba/standings"), "https://www.espn.com/") {
            Ok(root) => {
                let (east, west) = parse_standings(&root);
                return Ok((east, west, s(&root["season"], "displayName")));
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// 网页用的排名
pub fn standings() -> Result<Value, Error> {
    let (east, west, season) = standings_board()?;
    Ok(json!({ "season": season, "east": east, "west": west }))
}

// ---------------- 球队赛程（ESPN）与未来赛程（直播吧） ----------------

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ScheduleGame {
    /// 开球时刻（Unix 秒）
    pub t: i64,
    /// 本队是否主场
    pub home: bool,
    pub opp_abbr: String,
    pub opp_name: String,
    /// 本队、对手的得分（没打完为 0）
    pub my: u32,
    pub opp: u32,
    /// pre / in / post
    pub state: String,
    /// 已结束的比赛：本队是否获胜
    pub win: Option<bool>,
}

/// ISO 时刻 "2027-04-12T00:30Z" → Unix 秒
pub fn iso_unix(text: &str) -> Option<i64> {
    let (date, time) = text.split_once('T')?;
    let d: Vec<&str> = date.split('-').collect();
    let (h, m) = time.get(..5)?.split_once(':')?;
    Some(days_from_civil(d[0].parse().ok()?, d[1].parse().ok()?, d[2].parse().ok()?) * 86400 + h.parse::<i64>().ok()? * 3600 + m.parse::<i64>().ok()? * 60)
}

/// 解析 ESPN 的球队赛程：返回 (最近 5 场已结束的，新的在前；未来 5 场，近的在前)
pub fn parse_team_schedule(root: &Value, abbr: &str) -> (Vec<ScheduleGame>, Vec<ScheduleGame>) {
    let mut games = Vec::new();
    for event in root["events"].as_array().into_iter().flatten() {
        let comps = event["competitions"][0]["competitors"].as_array().into_iter().flatten().collect::<Vec<_>>();
        let mine = |c: &Value| standard_abbr(&s(&c["team"], "abbreviation")) == abbr;
        let Some(me) = comps.iter().find(|c| mine(c)) else { continue };
        let Some(other) = comps.iter().find(|c| !mine(c)) else { continue };
        let Some(t) = iso_unix(&s(event, "date")) else { continue };
        let opp_abbr = standard_abbr(&s(&other["team"], "abbreviation"));
        let state = s(&event["competitions"][0]["status"]["type"], "state");
        games.push(ScheduleGame {
            t,
            home: s(me, "homeAway") == "home",
            opp_name: team_name(&opp_abbr).to_string(),
            opp_abbr,
            my: s(&me["score"], "displayValue").parse().unwrap_or(0),
            opp: s(&other["score"], "displayValue").parse().unwrap_or(0),
            win: (state == "post").then(|| me["winner"].as_bool().unwrap_or(false)),
            state,
        });
    }
    let mut past: Vec<_> = games.iter().filter(|g| g.state == "post").cloned().collect();
    past.sort_by_key(|g| std::cmp::Reverse(g.t));
    past.truncate(5);
    let mut upcoming: Vec<_> = games.into_iter().filter(|g| g.state != "post").collect();
    upcoming.sort_by_key(|g| g.t);
    upcoming.truncate(5);
    (past, upcoming)
}

/// 某支球队（标准缩写）的最近 5 场与未来 5 场；主域名失败时换备用域名
pub fn team_schedule(abbr: &str) -> Result<Value, Error> {
    let espn = ESPN_ABBR.iter().find(|(_, a)| *a == abbr).map(|(e, _)| *e).unwrap_or(abbr).to_lowercase();
    let mut last = Error::Failed("ESPN 球队赛程暂不可用".into());
    for host in ESPN_HOSTS {
        match get_json(&format!("{host}/apis/site/v2/sports/basketball/nba/teams/{espn}/schedule"), "https://www.espn.com/") {
            Ok(root) => {
                let (recent, upcoming) = parse_team_schedule(&root, abbr);
                return Ok(json!({ "team": { "abbr": abbr, "name": team_name(abbr) }, "recent": recent, "upcoming": upcoming }));
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// 只留美东日期落在 `from_days` 起 `days` 天之内的比赛，按开球时间排序并按直播吧 id 去重
pub fn within_days(mut games: Vec<Game>, from_days: i64, days: i64) -> Vec<Game> {
    games.retain(|g| {
        let et = eastern_days(g.unix);
        et >= from_days && et < from_days + days
    });
    games.sort_by_key(|g| g.unix);
    games.dedup_by(|a, b| a.zid == b.zid);
    games
}

/// 美东日期 `from_days` 起 `days` 天的赛程。直播吧的比分列表按北京日期组织，
/// 一个美东日期的比赛分布在北京日期当天和次日，所以要多取一天
pub fn schedule(from_days: i64, days: i64, tz_min: i32) -> Result<Vec<Game>, Error> {
    let (mut games, mut first_error) = (Vec::new(), None);
    for d in from_days..=from_days + days {
        match get(&format!("https://bifen.qiumibao.com/json/{}/list.htm", ymd(d)), ZB).map(|body| parse_bifen(&body)) {
            Ok(mut list) => games.append(&mut list),
            Err(e) => first_error = first_error.or(Some(e)),
        }
    }
    let games = within_days(games, from_days, days);
    if games.is_empty() {
        return Err(first_error.unwrap_or_else(|| Error::Failed("这几天没有赛程".into())));
    }
    Ok(games.into_iter().map(|g| finish(g, tz_min)).collect())
}

// ---------------- 球队与球员资料（直播吧数据） ----------------

/// 30 队在直播吧数据接口里的 teamId（由整季赛程里每场比赛的主客队 id 整理而来）
const ZB_TEAM_IDS: &[(&str, &str)] = &[
    ("ATL", "6916"), ("BOS", "6915"), ("BKN", "6902"), ("CHA", "6887"), ("CHI", "6912"), ("CLE", "6914"),
    ("DAL", "6911"), ("DEN", "6910"), ("DET", "6888"), ("GSW", "6909"), ("HOU", "6908"), ("IND", "6899"),
    ("LAC", "6907"), ("LAL", "6906"), ("MEM", "6890"), ("MIA", "6905"), ("MIL", "6904"), ("MIN", "6903"),
    ("NOP", "6913"), ("NYK", "6901"), ("OKC", "6893"), ("ORL", "6900"), ("PHI", "6898"), ("PHX", "6897"),
    ("POR", "6896"), ("SAC", "6895"), ("SAS", "6894"), ("TOR", "6892"), ("UTA", "6891"), ("WAS", "6889"),
];
const ZB_DATA: &str = "https://data.zhibo8.cc/manage/public/app.php?_url=";

/// 直播吧数据接口的响应：偶尔在 JSON 前带一段 PHP 提示，取最后一个 `<br />` 之后的部分
fn zb_data(text: &str, what: &str) -> Result<Value, Error> {
    let body = text.rfind("<br />").map_or(text, |i| &text[i + "<br />".len()..]);
    let root: Value = serde_json::from_str(body).map_err(|_| Error::Failed(format!("{what}暂不可用")))?;
    if s(&root, "status") != "1" {
        return Err(Error::Failed(if s(&root, "mesg").is_empty() { format!("{what}暂不可用") } else { s(&root, "mesg") }));
    }
    Ok(root["data"].clone())
}

/// 接口里的通用表格 `{items:[表头], list:[{中文键:值}]}` → `{columns, rows}`；
/// `drop` 里的表头不要，最多取 `max` 列
fn table(t: &Value, max: usize, drop: &[&str]) -> Value {
    let columns: Vec<&str> = t["items"].as_array().into_iter().flatten().map(|c| c.as_str().unwrap_or("")).filter(|c| !drop.contains(c)).take(max).collect();
    json!({
        "columns": columns,
        "rows": t["list"].as_array().into_iter().flatten().map(|row| columns.iter().map(|c| s(row, c)).collect::<Vec<_>>()).collect::<Vec<_>>(),
    })
}

/// 表格各行的 playerId，和 `rows` 一一对应（点球员名打开资料卡用）
fn row_ids(t: &Value) -> Vec<String> {
    t["list"].as_array().into_iter().flatten().map(|row| s(row, "playerId")).collect()
}

/// 球员资料卡：基本信息与生涯、季后赛、最近 5 场的表格
pub fn parse_player(text: &str) -> Result<Value, Error> {
    let d = zb_data(text, "球员资料")?;
    let p = &d["player"];
    let experience = s(p, "experience");
    let info: Vec<Value> = [
        ("号码", s(p, "jerseyNo")),
        ("位置", s(p, "position")),
        ("身高", s(p, "height")),
        ("体重", s(p, "weight")),
        ("国籍", s(p, "country")),
        ("选秀", s(p, "draftYear")),
        ("球龄", if experience.is_empty() { experience } else { format!("{experience} 年") }),
        ("薪资", s(p, "salary")),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
    .map(|(k, v)| json!([k, v]))
    .collect();
    let named = |title: &str, t: &Value, max: usize| {
        let mut v = table(t, max, &["球员"]);
        v["title"] = json!(title);
        v
    };
    Ok(json!({
        "name": s(p, "displayName"),
        "code": s(p, "playerCode"),
        "team": s(p, "teamName"),
        "info": info,
        "tables": [
            named("生涯场均", &d["career"]["average"], 17),
            named("生涯总计", &d["career"]["total"], 20),
            named("季后赛场均", &d["playoff"]["average"], 17),
            named("最近 5 场", &d["recent5Games"], 10),
        ],
    }))
}

/// 球队资料：阵容、球员数据、伤病名单
pub fn parse_team(text: &str) -> Result<Value, Error> {
    let d = zb_data(text, "球队资料")?;
    Ok(json!({
        "name": s(&d["team"], "teamName"),
        "city": s(&d["team"], "city"),
        "roster": { "table": table(&d["player"]["info"], 8, &[]), "pids": row_ids(&d["player"]["info"]) },
        "stats": { "table": table(&d["player"]["data"], 11, &[]), "pids": row_ids(&d["player"]["data"]) },
        "injuries": table(&d["teamInjuries"], 8, &[]),
    }))
}

/// 球员资料卡；`pid` 是直播吧的 playerId
pub fn player(pid: &str) -> Result<Value, Error> {
    parse_player(&get(&format!("{ZB_DATA}/nba_v2_player/player&playerId={pid}"), "https://data.zhibo8.cc/nbaData/player/")?)
}

/// 球队资料；`abbr` 是标准缩写
pub fn team_info(abbr: &str) -> Result<Value, Error> {
    let Some((_, id)) = ZB_TEAM_IDS.iter().find(|(a, _)| *a == abbr) else {
        return Err(Error::Failed("不是 NBA 球队".into()));
    };
    parse_team(&get(&format!("{ZB_DATA}/nba_v2/team&teamId={id}"), "https://data.zhibo8.cc/nbaData/team/")?)
}

// ---------------- 每日提醒：晨间简报与圣诞大战 ----------------

/// 通知里的一行比赛。未开赛：「08:30 鹈鹕 @ 猛龙」；进行中和已结束的带上比分
pub fn game_line(g: &Game) -> String {
    match g.status.as_str() {
        "scheduled" => format!("{} {} @ {}", g.start, g.away, g.home),
        "in_progress" => format!("进行中 {} {}-{} {}", g.away, g.away_score, g.home_score, g.home),
        _ => format!("{} {}-{} {}", g.away, g.away_score, g.home_score, g.home),
    }
}

/// 关注球队的晨间简报：(标题, 正文)。今天有比赛用「今日赛程」做标题，否则用「昨日战报」；
/// 两天都没有关注球队的比赛时返回 None
pub fn briefing(today: &[Game], yesterday: &[Game]) -> Option<(String, String)> {
    let mut sections: Vec<(&str, Vec<String>)> = Vec::new();
    if !today.is_empty() {
        sections.push(("今日赛程", today.iter().map(game_line).collect()));
    }
    let results: Vec<String> = yesterday.iter().filter(|g| g.status == "finished").map(game_line).collect();
    if !results.is_empty() {
        sections.push(("昨日战报", results));
    }
    let ((first, lines), _) = sections.split_first()?;
    let title = if *first == "今日赛程" { format!("🏀 今日赛程 · {} 场", lines.len()) } else { "🏀 昨日战报".to_string() };
    let body = sections.iter().map(|(name, lines)| format!("{name}：\n{}", lines.join("\n"))).collect::<Vec<_>>().join("\n\n");
    Some((title, body))
}

/// ESPN 的连胜字段：「W5」→ ('W', 5)；空串或格式不对 → (' ', 0)
pub fn streak(text: &str) -> (char, u32) {
    let dir = text.chars().next().unwrap_or(' ');
    (dir, text.get(1..).and_then(|rest| rest.parse().ok()).unwrap_or(0))
}

/// 圣诞大战提醒的三步：比赛日前一天发「明日开打」，当天发「今日赛程」，之后第一个比赛日发「战报」
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Xmas {
    Eve,
    Day,
    Results,
}

/// 今天（美东日期 `et_days`，用户当地时刻 `local_hm`）该发哪一步圣诞提醒；不到时候返回 None。
/// 圣诞大战固定在美东 12 月 25 日。「战报」那一步之后的比赛日不一定紧接着（可能休赛），
/// 所以 26 日到 30 日都返回 Results，由调用方确认当天确实有比赛后再发
pub fn christmas_step(et_days: i64, local_hm: &str) -> Option<Xmas> {
    let (_, m, d) = civil_from_days(et_days);
    match (m, d) {
        (12, 24) if local_hm >= "15:00" => Some(Xmas::Eve),
        (12, 25) => Some(Xmas::Day),
        (12, 26..=30) => Some(Xmas::Results),
        _ => None,
    }
}

/// 圣诞大战的提醒文案；`games` 是美东 12 月 25 日的比赛
pub fn christmas_notice(step: Xmas, games: &[Game]) -> Option<(String, String)> {
    if games.is_empty() {
        return None;
    }
    Some(match step {
        Xmas::Eve | Xmas::Day => {
            let when = if step == Xmas::Eve { "明日" } else { "今日" };
            let lines: Vec<String> = games.iter().map(|g| format!("{} {} @ {}", g.start, g.away, g.home)).collect();
            (format!("🎄 {when}圣诞大战 · {} 场", games.len()), lines.join("\n"))
        }
        Xmas::Results => ("🎄 圣诞大战战报".to_string(), games.iter().map(game_line).collect::<Vec<_>>().join("\n")),
    })
}

// ---------------- 转播渠道标注（直播吧首页赛程） ----------------

/// 直播吧首页赛程里某场比赛的转播频道标注，如「腾讯视频」「CCTV5 腾讯视频 全美直播」；找不到返回空串。
///
/// 只读取频道文字：这里不解析、也不提供任何直播流地址，插件只跳转持权方的官方页面。
/// 条目形如 `<li label="…" id="saishi{id}" …><time>08:00</time>…<a href="/zhibo/…" …>腾讯视频</a>`，
/// 第一个 /zhibo/ 链接的文字就是频道标注。优先按比赛 id 匹配；比分里没有直播吧 id 时（数据来自新浪）
/// 再按 `label` 里的两队队名匹配。
pub fn homepage_channel(html: &str, zid: &str, home: &str, away: &str) -> String {
    let (home, away) = (normalize(home), normalize(away));
    let mut by_name = String::new();
    let mut rest = html;
    while let Some(at) = rest.find("id=\"saishi") {
        let (Some(tag_open), Some(tag_len)) = (rest[..at].rfind("<li"), rest[at..].find('>')) else { break };
        let tag = &rest[tag_open..at + tag_len];
        let id: String = rest[at + "id=\"saishi".len()..].chars().take_while(|c| c.is_ascii_digit()).collect();
        let body_start = at + tag_len + 1;
        let body_end = rest[body_start..].find("</li>").map_or(rest.len(), |e| body_start + e);
        let channel = channel_text(&rest[body_start..body_end]);
        if !zid.is_empty() && id == zid {
            return channel;
        }
        let teams: Vec<&str> = attr(tag, "label").split(',').filter(|p| !abbr(&normalize(p)).is_empty()).collect();
        if by_name.is_empty() && teams.len() == 2 && [home.as_str(), away.as_str()].iter().all(|t| teams.contains(t)) {
            by_name = channel;
        }
        rest = &rest[body_end..];
    }
    by_name
}

/// 标签里的属性值：`name="…"`
fn attr<'a>(tag: &'a str, name: &str) -> &'a str {
    let needle = format!("{name}=\"");
    tag.find(&needle).map(|i| tag[i + needle.len()..].split('"').next().unwrap_or("")).unwrap_or("")
}

/// 条目正文里第一个 /zhibo/ 链接的文字
fn channel_text(body: &str) -> String {
    let Some(link) = body.find("<a href=\"/zhibo/") else { return String::new() };
    let Some(text_start) = body[link..].find('>') else { return String::new() };
    body[link + text_start + 1..].split("</a>").next().unwrap_or("").replace("&nbsp;", " ").replace("&amp;", "&").trim().to_string()
}

/// 直播吧首页（赛程里带每场比赛的转播频道标注）
pub fn homepage() -> Result<String, Error> {
    get(ZB, ZB)
}

// ---------------- 二维码（分享图右下角） ----------------

/// 文本的二维码：每行一个字符串，"#" 是深色模块、空格是浅色模块（不含四周的静区）
pub fn qr_rows(text: &str) -> Vec<String> {
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M).expect("一个网址放得进二维码");
    code.render::<char>()
        .quiet_zone(false)
        .dark_color('#')
        .light_color(' ')
        .build()
        .lines()
        .map(str::to_string)
        .collect()
}

// ---------------- 数据王（直播吧） ----------------

/// 赛季数据王的五个类目：接口的 `type` 参数与展示名
const LEADER_CATS: &[(&str, &str)] = &[("得分", "场均得分"), ("篮板", "场均篮板"), ("助攻", "场均助攻"), ("抢断", "场均抢断"), ("盖帽", "场均盖帽")];

/// 赛季年：休赛期 7 月起算新赛季（2026 年 7 月起是 2026-27 赛季，记作 2026）
pub fn season_year(local_days: i64) -> i64 {
    let (y, m, _) = civil_from_days(local_days);
    if m >= 7 { y } else { y - 1 }
}

/// 把文本编进 URL 的查询串（非 ASCII 字符按 UTF-8 逐字节转成 %XX）
fn urlencode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// 解析赛季榜一个类目的响应：取前 10 名
pub fn parse_leaders(body: &Value) -> Vec<Value> {
    body["data"][0]["list"]
        .as_array()
        .into_iter()
        .flatten()
        .take(10)
        .map(|r| json!({ "rank": s(r, "排名"), "name": s(r, "球员"), "team": s(r, "球队"), "value": s(r, "场均"), "pid": s(r, "playerId") }))
        .collect()
}

/// 赛季数据王：五个类目各请求一次。`year` 是赛季年（见 `season_year`）
pub fn season_leaders(year: i64) -> Result<Value, Error> {
    let mut cats = Vec::new();
    for (kind, name) in LEADER_CATS {
        let url = format!(
            "https://stats.qiumibao.com/shuju/public/index.php?_url=/data/index&year={year}&type={}&tab={}&league_id=924&league=NBA&_platform=web&_env=pc",
            urlencode(kind),
            urlencode("球员榜"),
        );
        cats.push(json!({ "name": name, "rows": parse_leaders(&get_json(&url, "https://data.zhibo8.cc/pc_main_data/")?) }));
    }
    Ok(json!({ "season": format!("{year}-{}", &format!("{:04}", year + 1)[2..]), "source": "直播吧", "cats": cats }))
}

// ---------------- 资讯（直播吧） ----------------

/// 资讯列表与文章都在这个目录下。页面上的链接写的是 `//m.zhibo8.cc/…`（会跳到 http），
/// 同一个页面在 `m.zhibo8.com` 上可以直接用 HTTPS 访问
const NEWS_ORIGIN: &str = "https://m.zhibo8.com";
const NEWS_DIR: &str = "/news/web/nba/";

/// 去掉 HTML 标签并还原常见实体
fn plain(html: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(ch),
            _ => {}
        }
    }
    // &amp; 放最后，免得把 &amp;lt; 还原成 <
    text.trim()
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// 文章链接是不是 `/news/web/nba/yyyy-MM-dd/xxx.htm` 这种站内路径（页面发来的链接只接受这种）
pub fn news_path(url: &str) -> Option<&str> {
    let path = url.strip_prefix(NEWS_ORIGIN)?.strip_prefix(NEWS_DIR)?;
    let date: String = path.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
    (date.len() == 10 && path[date.len()..].starts_with('/') && !path.contains("..")).then_some(path)
}

/// 资讯列表：`{date, url, title}`，按页面上出现的顺序（最新在前），按链接去重
pub fn parse_news(html: &str) -> Vec<Value> {
    const OPEN: &str = "<li class=\"lite\"><h2><a href=\"";
    let (mut out, mut seen): (Vec<Value>, Vec<String>) = (Vec::new(), Vec::new());
    let mut rest = html;
    while let Some(at) = rest.find(OPEN) {
        let start = at + OPEN.len();
        let Some(end) = rest[start..].find('"').map(|e| start + e) else { break };
        let Some(text_start) = rest[end..].find('>').map(|e| end + e + 1) else { break };
        let Some(text_end) = rest[text_start..].find("</a>").map(|e| text_start + e) else { break };
        let (href, title) = (&rest[start..end], plain(&rest[text_start..text_end]));
        rest = &rest[text_end..];
        let url = format!("{NEWS_ORIGIN}{NEWS_DIR}{}", href.split(NEWS_DIR).nth(1).unwrap_or(""));
        let Some(path) = news_path(&url) else { continue };
        if seen.iter().all(|u| u != &url) {
            seen.push(url.clone());
            out.push(json!({ "date": &path[..10], "url": url, "title": title }));
        }
    }
    out
}

/// 文章：标题、发布时间、正文段落。图片取不到（网页没有网络），只返回数量
pub fn parse_article(html: &str) -> Result<Value, Error> {
    const H1: &str = "<h1 class=\"title\">";
    const TIME: &str = "media-time\">";
    let title = html.find(H1).and_then(|i| html[i + H1.len()..].find("</h1>").map(|e| plain(&html[i + H1.len()..i + H1.len() + e]))).unwrap_or_default();
    // 正文在发布时间之后、页面脚本（#app）之前
    let body_start = html.find("media-time").unwrap_or(0);
    let body_end = html[body_start..].find("id=\"app\"").map_or(html.len(), |e| body_start + e);
    let body = &html[body_start..body_end];
    let time = body.find(TIME).and_then(|i| body[i + TIME.len()..].find('<').map(|e| body[i + TIME.len()..i + TIME.len() + e].trim().to_string())).unwrap_or_default();
    let paragraphs = paragraphs_in(body);
    if paragraphs.is_empty() {
        return Err(Error::Failed("文章正文解析为空".into()));
    }
    Ok(json!({ "title": title, "time": time, "paragraphs": paragraphs, "images": image_tags(body) }))
}

/// 一段 HTML 里所有 `<p>` 的文字（去标签、还原实体），跳过空段落
fn paragraphs_in(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find("<p").filter(|i| rest[i + 2..].starts_with(['>', ' '])) {
        let Some(tag_end) = rest[at..].find('>').map(|e| at + e) else { break };
        let text_end = rest[tag_end..].find("</p>").map_or(rest.len(), |e| tag_end + e);
        let text = plain(&rest[tag_end + 1..text_end]);
        if !text.is_empty() {
            out.push(text);
        }
        rest = &rest[text_end..];
    }
    out
}

/// 正文里的图片块数量：只数带图片地址的 `img_wrap` 标签，样式表里的同名样式规则不算
fn image_tags(html: &str) -> usize {
    let mut count = 0;
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        let Some(j) = rest[i..].find('>').map(|e| i + e) else { break };
        if rest[i..j].contains("img_wrap") && rest[i..j].contains("data=\"") {
            count += 1;
        }
        rest = &rest[j..];
    }
    count
}

/// 资讯列表
pub fn news() -> Result<Value, Error> {
    let items = parse_news(&get(&format!("{NEWS_ORIGIN}{NEWS_DIR}"), NEWS_ORIGIN)?);
    if items.is_empty() {
        return Err(Error::Failed("直播吧：资讯列表解析为空".into()));
    }
    Ok(json!({ "items": items }))
}

/// 一篇文章；`path` 是 `news_path` 校验过的站内路径
pub fn article(path: &str) -> Result<Value, Error> {
    parse_article(&get(&format!("{NEWS_ORIGIN}{NEWS_DIR}{path}"), NEWS_ORIGIN)?)
}

// ---------------- 赛后战报（直播吧） ----------------

/// 页面里第一个「yyyy-MM-dd HH:mm」形式的时间
fn first_datetime(html: &str) -> String {
    let b = html.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    (0..b.len().saturating_sub(15))
        .find(|&i| {
            digits(i..i + 4)
                && b[i + 4] == b'-'
                && digits(i + 5..i + 7)
                && b[i + 7] == b'-'
                && digits(i + 8..i + 10)
                && b[i + 10] == b' '
                && digits(i + 11..i + 13)
                && b[i + 13] == b':'
                && digits(i + 14..i + 16)
        })
        .map(|i| html[i..i + 16].to_string())
        .unwrap_or_default()
}

/// 球员条目里的得分（「巴雷特27分4板5助」→ 27）：后面紧跟「分」的数字里最大的那个
fn points_of(stat: &str) -> u32 {
    let chars: Vec<char> = stat.chars().collect();
    let mut best = 0;
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i < chars.len() && chars[i] == '分' {
                best = best.max(chars[start..i].iter().collect::<String>().parse().unwrap_or(0));
            }
        } else {
            i += 1;
        }
    }
    best
}

/// 球队数据行：「猛龙（13-19）：巴雷特27分4板5助、奎克利23分4板11助2断、…」。
/// 不是这种形式（没有冒号、少于两项、不含「分」）返回 None
fn team_line(text: &str) -> Option<Value> {
    let (label, rest) = text.split_once('：').or_else(|| text.split_once(':'))?;
    let label = label.trim();
    if label.chars().count() > 16 {
        return None;
    }
    let players: Vec<Value> = rest
        .split('、')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        // 条目形如「巴雷特27分4板5助」：开头不是数字的部分是球员名，其余是数据
        .map(|e| {
            let name = e.chars().take_while(|c| !c.is_ascii_digit()).collect::<String>();
            json!({ "name": name.trim(), "stat": e[name.len()..].trim(), "points": points_of(e) })
        })
        .collect();
    if players.len() < 2 || !rest.contains('分') {
        return None;
    }
    let top = players.iter().map(|p| p["points"].as_u64().unwrap_or(0)).max().unwrap_or(0);
    let (name, record) = match (label.find('（'), label.find('）')) {
        (Some(a), Some(b)) if b > a => (label[..a].trim().to_string(), label[a + '（'.len_utf8()..b].to_string()),
        _ => (label.to_string(), String::new()),
    };
    Some(json!({ "name": name, "record": record, "players": players.iter().map(|p| json!({ "name": p["name"], "stat": p["stat"], "top": p["points"].as_u64() == Some(top) && top > 0 })).collect::<Vec<_>>() }))
}

/// 解析战报文章：标题、发布时间、叙述段、两队球员数据（各队得分最高的球员带标记）
pub fn parse_recap(html: &str) -> Result<Value, Error> {
    let raw = html.find("<h1").and_then(|i| html[i..].find('>').and_then(|g| html[i + g..].find("</h1>").map(|e| plain(&html[i + g + 1..i + g + e])))).unwrap_or_default();
    // 标题开头的表情等符号不要
    let title = raw.trim_start_matches(|c: char| !c.is_alphanumeric()).to_string();
    let body = &html[html.find("tzhanbao").unwrap_or(0)..];
    let texts = paragraphs_in(body);
    // 「双方数据」或第一条球队数据行之前是叙述，之后是两队的数据
    let split = texts
        .iter()
        .position(|t| ["球员数据", "双方数据", "数据"].contains(&t.trim_end_matches(['：', ':']).trim()) || team_line(t).is_some())
        .unwrap_or(texts.len());
    let (paragraphs, teams) = (&texts[..split], texts[split..].iter().filter_map(|t| team_line(t)).collect::<Vec<_>>());
    if paragraphs.is_empty() && teams.is_empty() {
        return Err(Error::Failed("该比赛暂无战报".into()));
    }
    Ok(json!({ "title": if title.is_empty() { "赛后战报".to_string() } else { title }, "time": first_datetime(html), "paragraphs": paragraphs, "teams": teams, "source": "直播吧" }))
}

/// 比赛元数据里的战报路径（`zhanbao_url`）；没有或不是站内路径返回 None
pub fn recap_path(meta: &str) -> Option<String> {
    let rest = &meta[meta.find("\"zhanbao_url\"")?..];
    let after = &rest[rest.find(':')? + 1..];
    let a = after.find('"')? + 1;
    let b = after[a..].find('"')? + a;
    let path = after[a..b].replace("\\/", "/");
    (path.starts_with('/') && !path.contains("..")).then_some(path)
}

/// 赛后战报；比赛元数据里还没有战报地址（文章尚未发布）时返回 Null
pub fn recap(zid: &str) -> Result<Value, Error> {
    let meta = get(&format!("https://s.qiumibao.com/json/match/{zid}.htm"), ZB)?;
    match recap_path(&meta) {
        Some(path) => parse_recap(&get(&format!("https://news.zhibo8.com{path}"), ZB)?),
        None => Ok(Value::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BIFEN: &str = r#"{"list":[{"id":"2345333","sdate":"2026-12-08","type":"basketball","leagueid":"924","home_team":"鹈鹕","visit_team":"勇士","home_score":"119","visit_score":"120","period_cn":"完赛","state":"3","start":"2026-12-08 09:00"},{"id":"1","type":"football","leagueid":"1","home_team":"曼联","visit_team":"切尔西","state":"3","start":"2026-12-08 03:00"}]}"#;
    const SINA: &str = r#"try{dayCallback({"result":{"status":200,"data":{"matchs":[{"mid":"abc-1","date":"2026-12-26","time":"01:00","status":"inprogress","quarter":4,"clock":"09:37","home":{"name":"尼克斯","score":"112","tid":"1"},"away":{"name":"馬刺","score":"108","tid":"2"}},{"mid":"abc-2","date":"2026-12-26","time":"11:30","status":"","quarter":"","clock":"","home":{"name":"勇士","score":"","tid":"3"},"away":{"name":"拓荒者","score":"","tid":"4"}}]}}});}catch(e){};"#;

    #[test]
    fn civil_round_trip_and_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2026, 12, 26), 20813);
        assert_eq!(civil_from_days(20813), (2026, 12, 26));
    }

    #[test]
    fn beijing_morning_game_belongs_to_previous_eastern_date() {
        // 北京 12-26 09:00 = 美东 12-25 20:00（冬令时）
        let unix = beijing_unix("2026-12-26", "09:00").unwrap();
        assert_eq!(ymd(eastern_days(unix)), "2026-12-25");
        // 东八区的 12-26 → 查询美东 12-25
        assert_eq!(ymd(eastern_date_of_local(20813, 480)), "2026-12-25");
        // 夏令时：北京 6-10 08:00 = 美东 6-09 20:00；本地开球时刻 08:00
        let summer = beijing_unix("2026-06-10", "08:00").unwrap();
        assert_eq!(ymd(eastern_days(summer)), "2026-06-09");
        assert_eq!(local_hm(summer, 480), "08:00");
        // 冬令时切换日两侧
        assert_eq!(eastern_offset_secs(beijing_unix("2026-11-02", "12:00").unwrap()), -5 * 3600);
        assert_eq!(eastern_offset_secs(beijing_unix("2026-10-30", "12:00").unwrap()), -4 * 3600);
    }

    #[test]
    fn bifen_keeps_only_nba_games() {
        let games = parse_bifen(BIFEN);
        assert_eq!(games.len(), 1);
        let g = &games[0];
        assert_eq!((g.zid.as_str(), g.status.as_str(), g.home.as_str(), g.home_score), ("2345333", "finished", "鹈鹕", 119));
        assert_eq!(g.q, 0);
        assert_eq!(g.et, "2026-12-07"); // 北京 12-08 09:00 = 美东 12-07
    }

    #[test]
    fn sina_parsesjsonp_and_normalizes_team_names() {
        let games = parse_sina(SINA);
        assert_eq!(games.len(), 2);
        let (live, later) = (&games[0], &games[1]);
        assert_eq!((live.status.as_str(), live.period.as_str(), live.clock.as_str()), ("in_progress", "第四节", "09:37"));
        assert_eq!((live.habbr.as_str(), live.q), ("NYK", 4));
        assert_eq!(later.away, "开拓者"); // 「拓荒者」归一
        assert_eq!(later.aabbr, "POR");
        assert_eq!(later.status, "scheduled");
    }

    #[test]
    fn plays_are_sorted_deduped_and_mark_scoring() {
        let msgs: Vec<Value> = serde_json::from_str(
            r#"[{"live_id":"2","live_sid":20,"live_text":"库里三分命中","pid_text":"第4节","live_time":"2026-12-26 11:37:00","visit_score":"133","home_score":"126"},
                {"live_id":"1","live_sid":10,"live_text":"第4节开始","pid_text":"第4节","live_time":"2026-12-26 11:30:00","visit_score":"130","home_score":"126"},
                {"live_id":"2","live_sid":20,"live_text":"库里三分命中","pid_text":"第4节","live_time":"2026-12-26 11:37:00","visit_score":"133","home_score":"126"},
                {"live_id":"3","live_sid":30,"live_text":"","pid_text":"第4节","live_time":"2026-12-26 11:37:01"}]"#,
        ).unwrap();
        let plays = build_plays(&msgs, 480);
        assert_eq!(plays.len(), 2);
        assert_eq!(plays[0].score, false);
        assert_eq!((plays[1].score, plays[1].vs, plays[1].time.as_str()), (true, 133, "11:37"));
        // 东八区以外的用户：时刻随偏移移动
        assert_eq!(build_plays(&msgs, 0)[1].time, "03:37");
    }

    #[test]
    fn quarters_drop_unplayed_trailing_zeros() {
        let scores = serde_json::json!(["23", "31", "0", "0", "0", "0", "0", "0"]);
        let header = serde_json::json!(["第1节", "第2节", "第3节", "第4节", "加时"]);
        assert_eq!(quarters(&scores, &header), vec![("第1节".to_string(), "23".into()), ("第2节".to_string(), "31".into())]);
        // 进行中的 0 分节在中间，不截
        let mid = serde_json::json!(["20", "0", "18"]);
        assert_eq!(quarters(&mid, &header).len(), 3);
    }

    #[test]
    fn team_lookup() {
        assert_eq!(abbr(&normalize("拓荒者")), "POR");
        assert_eq!(abbr("湖人"), "LAL");
        assert_eq!(abbr("曼联"), "");
    }

    // ---------------- 用真实接口响应做回归（样本存放在 src/testdata，离线可跑） ----------------

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/src/testdata/{}", env!("CARGO_MANIFEST_DIR"), name)).unwrap()
    }

    fn fixture_json(name: &str) -> Value {
        serde_json::from_str(&fixture(name)).unwrap()
    }

    /// 网页离线检查用的应答样本：设置 `NBA_WEB_DUMP=<文件>` 后运行本用例，会把各操作码
    /// 用真实接口样本组装出的应答（与插件发给网页的格式一致）写成 JSON，供无头浏览器里的模拟桥使用。
    #[test]
    fn dump_wire_fixtures() {
        let Ok(path) = std::env::var("NBA_WEB_DUMP") else { return };
        let (east, west) = parse_standings(&fixture_json("espn_standings.json"));
        let (recent, upcoming) = parse_team_schedule(&fixture_json("espn_team_schedule.json"), "LAL");
        let out = json!({
            "scores": {"et": "2026-12-28", "games": parse_sina(&fixture("sina.jsonp"))},
            "plays": {"plays": build_plays(&fixture_json("dingshi_block.json").as_array().unwrap(), 480)},
            "box": build_boxscore(&fixture_json("meta.json"), &fixture_json("v2.json"), &fixture_json("player.json")).unwrap(),
            "danmu": parse_danmu(&fixture_json("danmu_page.json").as_array().unwrap(), 0, 480),
            "standings": {"season": "2026-27", "east": east, "west": west},
            "watch": {"channel": homepage_channel(&fixture("zhibo8_home.html"), "2144177", "猛龙", "奇才")},
            "qr": {"rows": qr_rows("https://github.com/CaroNiu/openidea-nba-live-score")},
            "leaders": {"season": "2026-27", "source": "直播吧", "cats": LEADER_CATS.iter().map(|(_, name)| json!({"name": name, "rows": parse_leaders(&fixture_json("zb_leaders.json"))})).collect::<Vec<_>>()},
            "news": {"items": parse_news(&fixture("zb_news.html"))},
            "article": parse_article(&fixture("zb_article.html")).unwrap(),
            "recap": parse_recap(&fixture("zb_recap.html")).unwrap(),
            "player": parse_player(&fixture("zb_player.txt")).unwrap(),
            "team-info": parse_team(&fixture("zb_team.txt")).unwrap(),
            "schedule": {"games": parse_bifen(&fixture("bifen.json")).into_iter().map(|g| finish(g, 480)).collect::<Vec<_>>()},
            "team-schedule": {"team": {"abbr": "LAL", "name": "湖人"}, "recent": recent, "upcoming": upcoming},
        });
        std::fs::write(path, out.to_string()).unwrap();
    }

    #[test]
    fn real_scoreboards_agree_on_the_same_matchup() {
        let zb = parse_bifen(&fixture("bifen.json"));
        let sina = parse_sina(&fixture("sina.jsonp"));
        assert!(!zb.is_empty() && !sina.is_empty());
        for g in &zb {
            assert!(!g.zid.is_empty() && !g.habbr.is_empty() && !g.aabbr.is_empty(), "{g:?}");
        }
        for g in &sina {
            assert!(!g.id.is_empty() && !g.habbr.is_empty() && !g.aabbr.is_empty(), "{g:?}");
        }
        // 同一场比赛两边的美东日期一致，且直播吧的比分能覆盖到新浪的骨架上
        let z = &zb[0];
        let same = sina.iter().find(|g| g.home == z.home && g.away == z.away).expect("新浪里应有同一场比赛");
        assert_eq!(same.et, z.et);
    }

    #[test]
    fn real_text_live_block_builds_plays() {
        let block: Vec<Value> = serde_json::from_str(&fixture("dingshi_block.json")).unwrap();
        let plays = build_plays(&block, 480);
        assert!(!plays.is_empty());
        let texts: std::collections::HashSet<&str> = plays.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts.len(), plays.len(), "同一条消息不应重复");
        assert!(plays.iter().all(|p| p.time.len() == 5), "时刻应为 HH:mm");
        assert!(plays.windows(2).all(|w| w[0].hs <= w[1].hs || w[0].vs <= w[1].vs), "比分不应回退");
    }

    #[test]
    fn real_danmu_page_only_returns_newer_items() {
        let page: Vec<Value> = serde_json::from_str(&fixture("danmu_page.json")).unwrap();
        let items = parse_danmu(&page, 0, 480);
        assert!(items.len() <= 5 && !items.is_empty());
        assert!(items.windows(2).all(|w| w[0].id < w[1].id), "按 order_id 升序");
        assert!(items.iter().all(|d| d.time.len() == 5 && (1..=2).contains(&d.room)));
        assert_eq!(parse_danmu(&page, items[items.len() - 1].id, 480).len(), 0, "游标之后没有新弹幕");
    }

    #[test]
    fn real_boxscore_sides_match_the_scoreboard() {
        let meta: Value = serde_json::from_str(&fixture("meta.json")).unwrap();
        let v2: Value = serde_json::from_str(&fixture("v2.json")).unwrap();
        let player: Value = serde_json::from_str(&fixture("player.json")).unwrap();
        let box_ = build_boxscore(&meta, &v2, &player).unwrap();

        // 展示位（v2 的 left/right）与主客队的对应：拿直播吧比分列表当独立参照
        let zb = parse_bifen(&fixture("bifen.json"));
        let z = zb.iter().find(|g| g.zid == s(&v2, "id")).or_else(|| zb.first()).unwrap();
        assert_eq!(box_["home"]["name"], z.home);
        assert_eq!(box_["away"]["name"], z.away);
        assert_eq!(box_["home"]["score"], z.home_score.to_string());
        assert_eq!(box_["away"]["score"], z.away_score.to_string());
        // 球员统计（host/guest）与主客队的对应：全队总得分应等于最终比分
        let points = |side: &str| box_[side]["total"][13].as_str().unwrap().parse::<u32>().unwrap();
        assert_eq!(points("homeStats"), z.home_score);
        assert_eq!(points("awayStats"), z.away_score);
        // 完赛时每节比分之和等于总分
        let sum = |side: &str| box_[side]["q"].as_array().unwrap().iter().map(|q| q[1].as_str().unwrap().parse::<u32>().unwrap()).sum::<u32>();
        if box_["status"] == "finished" {
            assert_eq!(sum("home"), z.home_score);
            assert_eq!(sum("away"), z.away_score);
        }
        let row = &box_["homeStats"]["players"][0];
        assert_eq!(row.as_array().unwrap().len(), 19);
        // 全队总计与球员行的 14 个数据列一一对应（网页两张表共用同一套列）
        assert_eq!(box_["homeStats"]["total"].as_array().unwrap().len(), row.as_array().unwrap().len() - 5);
    }

    #[test]
    fn espn_standings_are_split_ranked_and_renamed() {
        let root: Value = serde_json::from_str(&fixture("espn_standings.json")).unwrap();
        let (east, west) = parse_standings(&root);
        assert_eq!((east.len(), west.len()), (3, 3));
        assert_eq!(east.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["凯尔特人", "尼克斯", "雄鹿"]);
        let leader = &east[0];
        assert_eq!((leader.seed, leader.wins, leader.losses, leader.gb.as_str(), leader.streak.as_str()), (1, 24, 8, "-", "W12"));
        assert!((leader.pct - 0.75).abs() < 1e-9, "胜率取数值字段");
        assert_eq!((leader.home.as_str(), leader.away.as_str(), leader.last10.as_str()), ("14-2", "10-6", "10-0"));
        assert_eq!(east[2].streak, "L11");
        // 马刺在 ESPN 里的缩写是 SA，要换成标准缩写 SAS
        assert_eq!((west[0].abbr.as_str(), west[0].name.as_str()), ("SAS", "马刺"));
    }

    #[test]
    fn team_schedule_splits_recent_and_upcoming() {
        let (recent, upcoming) = parse_team_schedule(&fixture_json("espn_team_schedule.json"), "LAL");
        assert_eq!((recent.len(), upcoming.len()), (3, 2));
        let last = &recent[0];
        assert_eq!((last.opp_abbr.as_str(), last.opp_name.as_str(), last.home, last.my, last.opp, last.win), ("UTA", "爵士", false, 132, 123, Some(true)));
        assert_eq!((recent[1].opp_abbr.as_str(), upcoming[0].opp_abbr.as_str(), upcoming[0].opp_name.as_str()), ("LAC", "NOP", "鹈鹕"), "ESPN 的缩写换成标准缩写");
        assert_eq!((upcoming[0].t, upcoming[1].t), (iso_unix("2027-01-01T01:00Z").unwrap(), iso_unix("2027-01-03T01:00Z").unwrap()));
        assert_eq!(iso_unix("2026-12-31T16:00Z"), Some(beijing_unix("2027-01-01", "00:00").unwrap()), "同一时刻的两种写法");
    }

    #[test]
    fn schedule_keeps_only_the_requested_days() {
        // 样本是北京 12-29（= 美东 12-28）的 3 场比赛；贴两遍验证去重，再把日期改掉造出北京 12-31（= 美东 12-30）的 3 场
        let mut games = parse_bifen(&fixture("bifen.json"));
        assert_eq!(games.len(), 3);
        games.extend(parse_bifen(&fixture("bifen.json")));
        games.extend(parse_bifen(&fixture("bifen.json").replace("2026-12-29", "2026-12-31")));
        let et = days_from_civil(2026, 12, 28);
        let one_day = within_days(games.clone(), et, 1);
        assert_eq!(one_day.len(), 3, "只留美东 12-28 的那 3 场，并按 id 去重");
        assert!(one_day.iter().all(|g| g.et == "2026-12-28"));
        assert!(one_day.windows(2).all(|w| w[0].unix <= w[1].unix), "按开球时间排序");
        assert!(within_days(games.clone(), et + 1, 1).is_empty());
        assert_eq!(within_days(games, et, 3).len(), 6);
    }

    #[test]
    fn player_card_skips_php_notice_and_builds_tables() {
        let card = parse_player(&fixture("zb_player.txt")).unwrap();
        assert_eq!((card["name"].as_str(), card["code"].as_str(), card["team"].as_str()), (Some("卢卡·东契奇"), Some("Luka Doncic"), Some("湖人")));
        assert!(card["info"].as_array().unwrap().contains(&json!(["号码", "77"])));
        assert!(card["info"].as_array().unwrap().contains(&json!(["球龄", "8 年"])));
        assert!(!card["info"].to_string().contains("位置"), "接口没给位置时不显示这一项");
        let tables = card["tables"].as_array().unwrap();
        assert_eq!(tables.iter().map(|t| t["title"].as_str().unwrap_or("")).collect::<Vec<_>>(), ["生涯场均", "生涯总计", "季后赛场均", "最近 5 场"]);
        assert_eq!((tables[0]["columns"][0].as_str(), tables[0]["rows"].as_array().unwrap().len()), (Some("年度"), 2));
        assert!(!tables[0]["columns"].to_string().contains("球员"), "每行都是同一个球员，这一列不要");
        assert_eq!(tables[0]["rows"][0][0], "2026-2027");
        assert_eq!(tables[3]["columns"].as_array().unwrap().len(), 10, "最近 5 场只取前 10 列");
        assert_eq!(parse_player("<br />不是 JSON").unwrap_err().to_string(), "球员资料暂不可用");
        assert_eq!(parse_player(r#"{"status":"0","mesg":"查询失败"}"#).unwrap_err().to_string(), "查询失败");
    }

    #[test]
    fn team_info_lists_roster_with_player_ids() {
        let info = parse_team(&fixture("zb_team.txt")).unwrap();
        assert_eq!((info["name"].as_str(), info["city"].as_str()), (Some("湖人"), Some("洛杉矶")));
        assert_eq!(info["roster"]["table"]["columns"], json!(["球员", "位置", "身高", "体重", "球号", "经验", "国家/地区", "当赛季薪资"]));
        assert_eq!((info["roster"]["table"]["rows"].as_array().unwrap().len(), info["roster"]["pids"].as_array().unwrap().len()), (2, 2));
        assert_eq!(info["roster"]["pids"], json!(["750273", "86770"]), "接口里 playerId 有时是数字，统一成字符串");
        assert_eq!((info["stats"]["pids"][0].as_str(), info["stats"]["pids"].as_array().unwrap().len()), (Some("86764"), 2), "球员数据表里的东契奇是数字 id，也要统一成字符串");
        assert_eq!(info["stats"]["table"]["rows"][0][0], "卢卡·东契奇");
        assert_eq!(info["injuries"]["columns"], json!(["球员", "伤病", "日期", "状态"]));
        // 30 队都有直播吧 id，和队名表对得上
        assert_eq!(ZB_TEAM_IDS.len(), 30);
        assert!(ZB_TEAM_IDS.iter().all(|(a, _)| !team_name(a).is_empty()));
        assert_eq!(ZB_TEAM_IDS.iter().map(|(_, id)| *id).collect::<std::collections::HashSet<_>>().len(), 30);
    }

    #[test]
    fn briefing_lists_today_then_yesterday() {
        let g = |status: &str, start: &str, hs: u32, vs: u32| Game {
            status: status.into(), start: start.into(), home: "猛龙".into(), away: "鹈鹕".into(), home_score: hs, away_score: vs, ..Default::default()
        };
        assert_eq!(briefing(&[], &[]), None, "两天都没有比赛就不发");
        assert_eq!(briefing(&[], &[g("scheduled", "09:00", 0, 0)]), None, "昨天没打完的不算战报");
        let (title, body) = briefing(&[g("scheduled", "08:30", 0, 0), g("in_progress", "", 50, 47)], &[g("finished", "", 108, 105)]).unwrap();
        assert_eq!(title, "🏀 今日赛程 · 2 场");
        assert_eq!(body, "今日赛程：\n08:30 鹈鹕 @ 猛龙\n进行中 鹈鹕 47-50 猛龙\n\n昨日战报：\n鹈鹕 105-108 猛龙");
        let (title, body) = briefing(&[], &[g("finished", "", 108, 105)]).unwrap();
        assert_eq!((title.as_str(), body.as_str()), ("🏀 昨日战报", "昨日战报：\n鹈鹕 105-108 猛龙"));
        assert_eq!((streak("W5"), streak("L11"), streak("")), (('W', 5), ('L', 11), (' ', 0)));
    }

    #[test]
    fn christmas_notices_follow_the_calendar() {
        let y = 2026;
        let (eve, day, later, far) = (days_from_civil(y, 12, 24), days_from_civil(y, 12, 25), days_from_civil(y, 12, 27), days_from_civil(y, 11, 1));
        assert_eq!(christmas_step(eve, "14:59"), None, "前一天 15:00 之前先不发");
        assert_eq!(christmas_step(eve, "15:00"), Some(Xmas::Eve));
        assert_eq!(christmas_step(day, "01:00"), Some(Xmas::Day));
        assert_eq!(christmas_step(days_from_civil(y, 12, 26), "09:00"), Some(Xmas::Results));
        assert_eq!(christmas_step(later, "09:00"), Some(Xmas::Results), "之后的比赛日可能不紧接着");
        assert_eq!(christmas_step(days_from_civil(y, 12, 31), "09:00"), None);
        assert_eq!(christmas_step(far, "09:00"), None);
        let games = [
            Game { start: "01:00".into(), away: "马刺".into(), home: "尼克斯".into(), away_score: 95, home_score: 108, status: "finished".into(), ..Default::default() },
            Game { start: "03:30".into(), away: "热火".into(), home: "凯尔特人".into(), ..Default::default() },
        ];
        assert_eq!(christmas_notice(Xmas::Eve, &games), Some(("🎄 明日圣诞大战 · 2 场".to_string(), "01:00 马刺 @ 尼克斯\n03:30 热火 @ 凯尔特人".to_string())));
        assert_eq!(christmas_notice(Xmas::Day, &games).unwrap().0, "🎄 今日圣诞大战 · 2 场");
        assert_eq!(christmas_notice(Xmas::Results, &games).unwrap(), ("🎄 圣诞大战战报".to_string(), "马刺 95-108 尼克斯\n热火 0-0 凯尔特人".to_string()));
        assert_eq!(christmas_notice(Xmas::Day, &[]), None);
    }

    #[test]
    fn homepage_channel_matches_by_id_then_by_team_names() {
        let html = fixture("zhibo8_home.html");
        assert_eq!(homepage_channel(&html, "2144177", "猛龙", "奇才"), "腾讯视频");
        assert_eq!(homepage_channel(&html, "2144176", "鹈鹕", "活塞"), "互动直播");
        // 没有直播吧 id 时按两队队名找；WCBA 的条目不会被当成 NBA 比赛
        assert_eq!(homepage_channel(&html, "", "奇才", "猛龙"), "腾讯视频");
        assert_eq!(homepage_channel(&html, "", "湖人", "勇士"), "");
        let cctv = r#"<li label="湖人,勇士,NBA" id="saishi9" data-type="basketball"><time>11:00</time><a href="/zhibo/nba/x.htm">CCTV5&nbsp;腾讯视频 全美直播</a></li>"#;
        assert_eq!(homepage_channel(cctv, "9", "勇士", "湖人"), "CCTV5 腾讯视频 全美直播");
    }

    #[test]
    fn qr_rows_form_a_square_with_dark_modules() {
        let rows = qr_rows("https://github.com/CaroNiu/openidea-nba-live-score");
        assert!(rows.len() >= 21, "版本 1 的二维码是 21×21，网址更长时更大");
        assert!(rows.iter().all(|r| r.len() == rows.len()), "每行长度等于行数");
        assert!(rows.iter().any(|r| r.contains('#')));
    }

    #[test]
    fn season_leaders_take_the_top_rows_and_know_the_season_year() {
        let rows = parse_leaders(&fixture_json("zb_leaders.json"));
        assert_eq!(rows.len(), 4);
        assert_eq!((rows[0]["rank"].as_str(), rows[0]["name"].as_str(), rows[0]["team"].as_str(), rows[0]["value"].as_str()), (Some("1"), Some("东契奇"), Some("湖人"), Some("36.2")));
        assert_eq!(urlencode("得分"), "%E5%BE%97%E5%88%86");
        assert_eq!(urlencode("a-b_~. c"), "a-b_~.%20c");
        // 7 月起算新赛季
        assert_eq!(season_year(days_from_civil(2026, 12, 30)), 2026);
        assert_eq!(season_year(days_from_civil(2026, 7, 1)), 2026);
        assert_eq!(season_year(days_from_civil(2027, 6, 30)), 2026);
    }

    #[test]
    fn news_list_is_deduped_and_rewritten_to_https() {
        // 重复贴一遍验证去重，再补一条带 &amp; 的和一条站外链接
        let html = format!(
            "{}{}<li class=\"lite\"><h2><a href=\"//m.zhibo8.cc/news/web/nba/2026-12-30/zzz.htm\">A &amp; B</a></h2></li>\
             <li class=\"lite\"><h2><a href=\"https://evil.example/x.htm\">站外</a></h2></li>",
            fixture("zb_news.html"),
            fixture("zb_news.html"),
        );
        let items = parse_news(&html);
        assert_eq!(items.len(), 5, "同一链接只留一条，站外链接不要");
        assert_eq!(items[0]["url"], "https://m.zhibo8.com/news/web/nba/2026-12-31/6b35a6286226anative.htm");
        assert_eq!(items[0]["date"], "2026-12-31");
        assert_eq!((items[4]["date"].as_str(), items[4]["title"].as_str()), (Some("2026-12-30"), Some("A & B")));
        // 只接受站内文章路径
        assert_eq!(news_path("https://m.zhibo8.com/news/web/nba/2026-12-31/abc.htm"), Some("2026-12-31/abc.htm"));
        assert_eq!(news_path("http://m.zhibo8.com/news/web/nba/2026-12-31/abc.htm"), None);
        assert_eq!(news_path("https://m.zhibo8.com/news/web/nba/../x.htm"), None);
        assert_eq!(news_path("https://evil.example/news/web/nba/2026-12-31/abc.htm"), None);
    }

    #[test]
    fn article_extracts_title_time_and_paragraphs() {
        let article = parse_article(&fixture("zb_article.html")).unwrap();
        assert_eq!(article["title"], "还有一笔钱！追梦1年合同包含15%的交易保证金 约250万美元");
        assert_eq!(article["time"], "2026-12-30 20:43:33");
        assert_eq!(article["paragraphs"].as_array().unwrap().len(), 4);
        assert_eq!(article["images"], 1);
        assert!(parse_article("<html><body>什么都没有</body></html>").is_err(), "没有正文时报错");
        assert_eq!(plain(" a &amp;lt; b <b>粗</b> "), "a &lt; b 粗");
    }

    #[test]
    fn recap_splits_narrative_from_team_stats() {
        let recap = parse_recap(&fixture("zb_recap.html")).unwrap();
        assert_eq!(recap["title"], "猛龙送鹈鹕8连败 巴雷特27+5 奎克利23+11 锡安12分6犯");
        assert_eq!(recap["time"], "2026-12-29 11:01");
        assert_eq!(recap["paragraphs"].as_array().unwrap().len(), 2, "「双方数据」之前是叙述");
        let teams = recap["teams"].as_array().unwrap();
        assert_eq!((teams.len(), teams[0]["name"].as_str(), teams[0]["record"].as_str()), (2, Some("猛龙"), Some("13-19")));
        let players = teams[0]["players"].as_array().unwrap();
        assert_eq!((players[0]["name"].as_str(), players[0]["stat"].as_str(), players[0]["top"].as_bool()), (Some("巴雷特"), Some("27分4板5助"), Some(true)));
        assert_eq!(players[1]["top"], json!(false), "只有全队得分最高的人高亮");
        assert_eq!(teams[1]["name"], "鹈鹕");
        // 元数据里的战报地址
        assert_eq!(recap_path(r#"{"a":1,"zhanbao_url":"\/nba\/2026-12-29\/match1.htm","x":2}"#).as_deref(), Some("/nba/2026-12-29/match1.htm"));
        assert_eq!(recap_path(r#"{"zhanbao_url":""}"#), None);
        assert_eq!(recap_path(r#"{"home_id":"1"}"#), None);
        assert_eq!(recap_path(r#"{"zhanbao_url":"..\/x.htm"}"#), None);
        assert!(parse_recap(r#"<html><body><div class="tzhanbao"><h1>无</h1></div></body></html>"#).is_err(), "没有正文时报错");
        assert_eq!(points_of("克莱13分3板，三分5中2"), 13);
    }
}
