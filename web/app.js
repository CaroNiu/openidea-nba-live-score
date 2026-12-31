// NBA Live Score 的界面逻辑。页面跑在沙箱里没有网络：所有数据通过 openidea.postMessage 向插件代码要，
// 插件回一条 {op, id, ok, data | error}。所有动态内容用 textContent 写入，不拼 HTML。
(() => {
  'use strict';
  const $ = (sel) => document.querySelector(sel);
  const bridge = window.openidea || { postMessage() {}, onMessage() {} };
  // JS 的 getTimezoneOffset 是「UTC − 本地」，插件要的是「本地 − UTC」
  const TZ = -new Date().getTimezoneOffset();
  const LIVE_INTERVAL_MS = 15000;
  const DANMU_MAX = 200;
  const HOME = 'https://github.com/CaroNiu/openidea-nba-live-score';

  // ---------- 请求 / 应答 ----------
  let seq = 0;
  const pending = new Map();
  bridge.onMessage((text) => {
    let msg;
    try { msg = JSON.parse(text); } catch { return; }
    // 通知按钮：插件让页面直接打开某场比赛
    if (msg.op === 'open-game') { openGameKey(msg.key); return; }
    const p = pending.get(msg.id);
    if (!p) return;
    pending.delete(msg.id);
    clearTimeout(p.timer);
    if (msg.ok) p.resolve(msg.data); else p.reject(new Error(msg.error || '请求失败'));
  });
  function rpc(op, params = {}) {
    return new Promise((resolve, reject) => {
      const id = ++seq;
      const timer = setTimeout(() => { pending.delete(id); reject(new Error('请求超时')); }, 30000);
      pending.set(id, { resolve, reject, timer });
      bridge.postMessage(JSON.stringify(Object.assign({ op, id }, params)));
    });
  }

  // ---------- 状态 ----------
  const state = {
    offset: 0, todayEt: '', et: '', games: [], game: null,
    followed: [], notify: true, auto: true, prefs: {},
    danmuOn: false, boxOn: false, recapOn: false, danmuAfter: 0,
  };
  // 30 队按分区排列：选队时每行一个分区
  const DIVISIONS = [
    ['大西洋', '凯尔特人', '篮网', '尼克斯', '76人', '猛龙'],
    ['中部', '公牛', '骑士', '活塞', '步行者', '雄鹿'],
    ['东南', '老鹰', '黄蜂', '热火', '魔术', '奇才'],
    ['西北', '掘金', '森林狼', '雷霆', '开拓者', '爵士'],
    ['太平洋', '勇士', '快船', '湖人', '太阳', '国王'],
    ['西南', '独行侠', '火箭', '灰熊', '鹈鹕', '马刺'],
  ];
  const WEEKDAYS = ['周日', '周一', '周二', '周三', '周四', '周五', '周六'];
  const monthDay = (et) => {
    const [y, m, d] = et.split('-').map(Number);
    return `${m}月${d}日 ${WEEKDAYS[new Date(Date.UTC(y, m - 1, d)).getUTCDay()]}`;
  };
  /** 插件定位一场比赛需要的字段（直播吧 id 为空时它会按日期 + 队名反查） */
  const ref = (g) => ({ zid: g.zid, et: g.et, bj: g.bj, home: g.home, away: g.away });
  const el = (tag, cls, text) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  };
  const setStatus = (text, err) => {
    const node = $('#status');
    node.textContent = text;
    node.classList.toggle('err', !!err);
  };
  const showTab = (name) => {
    document.querySelectorAll('.tab').forEach((b) => b.classList.toggle('on', b.dataset.tab === name));
    document.querySelectorAll('.panel').forEach((p) => p.classList.toggle('on', p.id === name));
    if (name === 'standings') loadStandings(false);
    if (name === 'leaders') loadLeaders(false);
    if (name === 'news') loadNews(false);
  };
  const isFollowed = (name) => state.followed.includes(name);
  const findGame = (id) => state.games.find((g) => g.id === id);

  // ---------- 比分 ----------
  async function loadScores(quiet) {
    const offset = state.offset;
    if (!quiet) setStatus('加载中…');
    try {
      const data = await rpc('scores', { offset });
      if (offset !== state.offset) return; // 等待期间用户又翻了日期
      state.et = data.et;
      state.games = data.games;
      renderScores(data.games);
      const sources = [...new Set(data.games.map((g) => g.source === 'zhibo8' ? '直播吧' : '新浪'))].join(' + ');
      setStatus(`${data.et} · ${data.games.length} 场${sources ? ' · ' + sources : ''}`);
      if (!data.games.length) {
        const next = await nextGameDay(offset).catch(() => null);
        if (offset === state.offset) renderOffDay(next);
      }
    } catch (e) {
      setStatus('加载失败：' + e.message, true);
      $('#games').replaceChildren(el('div', 'empty', '加载失败：' + e.message));
    }
  }

  function teamRow(game, side) {
    const home = side === 'home';
    const name = game[side];
    const row = el('div', 'row');
    row.append(
      el('span', 'abbr', (home ? game.habbr : game.aabbr) || '·'),
      el('span', 'name', name),
    );
    const star = el('button', 'star' + (isFollowed(name) ? ' on' : ''), isFollowed(name) ? '★' : '☆');
    star.title = (isFollowed(name) ? '取消关注 ' : '关注 ') + name;
    star.dataset.team = name;
    row.append(star);
    if (game.status !== 'scheduled') {
      const mine = game[home ? 'home_score' : 'away_score'];
      if (mine > game[home ? 'away_score' : 'home_score']) row.classList.add('winner');
      row.append(el('span', 'score', String(mine)));
    } else {
      row.append(el('span', 'score', ''));
    }
    return row;
  }

  function gameCard(game) {
    const card = el('div', 'game');
    const meta = el('div', 'meta');
    const left = game.status === 'in_progress'
      ? el('span', 'live', '● 进行中')
      : el('span', '', game.status === 'finished' ? '完赛' : (game.start ? game.start + ' 开赛' : '未开始'));
    meta.append(left, el('span', '', [game.period, game.clock].filter(Boolean).join(' ')));
    const actions = el('div', 'actions');
    for (const [act, label] of [['live', '💬 文字直播'], ['box', '📊 技术统计'], ['watch', '📺 在哪看'], ['share', '📸 分享图']]) {
      const button = el('button', '', label);
      button.dataset.act = act;
      button.dataset.id = game.id;
      actions.append(button);
    }
    card.append(meta, teamRow(game, 'away'), teamRow(game, 'home'), actions);
    return card;
  }

  function renderScores(games) {
    const names = { 0: '美东今天', '-1': '美东昨天', 1: '美东明天' };
    $('#dateLabel').textContent = names[state.offset] || '';
    const nodes = [];
    // 还没有关注球队、也没有点「暂不选择」时，先让用户选队
    if (!state.followed.length && !state.prefs.onboarded) nodes.push(onboardCard());
    nodes.push(...(games.length ? games.map(gameCard) : [offDay()]));
    $('#games').replaceChildren(...nodes);
  }

  function teamGrid() {
    const grid = el('div', 'grid');
    DIVISIONS.forEach(([division, ...teams]) => {
      const row = el('div', 'div-row');
      row.append(el('span', 'div-name', division));
      teams.forEach((name) => {
        const button = el('button', 'team' + (isFollowed(name) ? ' on' : ''), name);
        button.addEventListener('click', () => toggleFollow(name));
        row.append(button);
      });
      grid.append(row);
    });
    return grid;
  }

  function onboardCard() {
    const card = el('div', 'game onboard');
    const head = el('div', 'meta');
    head.append(el('span', '', '选择你关注的球队，开赛和比分提醒会通知你'));
    const skip = el('button', 'link', '暂不选择');
    skip.addEventListener('click', async () => {
      try {
        state.prefs = (await rpc('pref', { key: 'onboarded', value: true })).prefs;
        renderScores(state.games);
      } catch { /* 存不下就下次再问 */ }
    });
    head.append(skip);
    card.append(head, teamGrid());
    return card;
  }

  // 休赛日：提示没有比赛，下面留一块位置放最近一个比赛日的预告
  function offDay() {
    const box = el('div', 'offday');
    const preview = el('div', 'preview');
    preview.id = 'preview';
    box.append(el('div', 'empty', '这一天没有比赛'), preview);
    return box;
  }

  async function nextGameDay(from) {
    for (let offset = from + 1; offset <= from + 5; offset += 1) {
      const data = await rpc('scores', { offset });
      if (data.games.length) return data;
    }
    return null;
  }

  function renderOffDay(next) {
    const preview = $('#preview');
    if (!preview) return;
    if (!next) {
      preview.append(el('div', 'empty', '近几天都没有赛程'));
      return;
    }
    const christmas = next.et.endsWith('-12-25'); // 美东 12 月 25 日的比赛就是圣诞大战
    const card = el('div', 'game preview');
    card.append(el('div', 'meta', `${christmas ? '🎄 圣诞大战 · ' : ''}下一场比赛日 ${monthDay(next.et)} · ${next.games.length} 场`));
    next.games.forEach((g) => {
      const row = el('div', 'prow');
      row.append(el('span', 't', g.start), teamRow(g, 'away'), el('span', 'at', '@'), teamRow(g, 'home'));
      card.append(row);
    });
    preview.append(card);
  }

  async function toggleFollow(team) {
    try {
      const data = await rpc('follow', { team, on: !isFollowed(team) });
      state.followed = data.followed || [];
      renderScores(state.games);
      // 设置页打开着时，同步那里的球队网格
      const grid = $('#followGrid');
      if (grid && $('#settings').classList.contains('on')) renderFollowGrid();
    } catch (e) {
      setStatus('关注失败：' + e.message, true);
    }
  }

  function renderFollowGrid() {
    const fresh = teamGrid();
    fresh.id = 'followGrid';
    $('#followGrid').replaceWith(fresh);
  }

  // ---------- 转播入口 ----------
  // 只列出持权方的官方页面。CCTV5 直播页只在直播吧标注了 CCTV5 转播本场时才出现。
  const WATCH_LINKS = [
    ['▶ CCTV5 直播页（央视转播本场）', 'https://tv.cctv.com/live/cctv5/', 'CCTV5'],
    ['CCTV5 节目单', 'https://tv.cctv.com/epg/', ''],
    ['腾讯体育（部分场次免费）', 'https://kbs.sports.qq.com/nba/', ''],
    ['咪咕视频', 'https://www.miguvideo.com/', ''],
    ['NBA League Pass（官方国际版）', 'https://watch.nba.com/', ''],
  ];

  function renderWatchLinks(channel) {
    const list = $('#watchLinks');
    list.replaceChildren();
    WATCH_LINKS.filter(([, , only]) => !only || channel.includes(only)).forEach(([label, url]) => {
      const button = el('button', 'link', label);
      button.addEventListener('click', () => rpc('open-url', { url }).catch(() => {}));
      list.append(button);
    });
  }

  function openWatch(game) {
    $('#watchTitle').textContent = `在哪看：${game.away} vs ${game.home}`;
    const info = $('#watchInfo');
    info.classList.remove('err');
    info.textContent = '正在查询转播信息…';
    renderWatchLinks('');
    $('#watch').classList.remove('hidden');
    rpc('watch', ref(game)).then((data) => {
      info.textContent = data.channel ? `本场转播：${data.channel}` : '暂时查不到本场的转播信息，可以到下面的官方平台查看';
      renderWatchLinks(data.channel);
    }).catch((e) => {
      info.textContent = '转播信息查询失败：' + e.message;
      info.classList.add('err');
    });
  }

  // ---------- 分享图 ----------
  // 在网页里用 Canvas 画一张 1000×520 的比分卡。三套主题只有背景渐变不同；
  // 选「自动」时，圣诞大战（美东 12 月 25 日）的比赛用圣诞主题。
  const SHARE_THEMES = { night: ['#0F2027', '#2C5364'], sunset: ['#355C7D', '#C06C84'], christmas: ['#0B3D2E', '#7B1113'] };
  const DEFAULT_WATERMARK = 'NBA Live Score · OpenIDEA 插件   |   github.com/CaroNiu/openidea-nba-live-score';
  const CANVAS_FONT = '"Microsoft YaHei", "PingFang SC", system-ui, sans-serif';
  let qrRows = null;
  let shareGame = null;
  let shareRecap = null;

  const isChristmas = (game) => game.et.endsWith('-12-25');

  function pathRound(ctx, x, y, w, h, r) {
    ctx.beginPath();
    ctx.moveTo(x + r, y);
    ctx.arcTo(x + w, y, x + w, y + h, r);
    ctx.arcTo(x + w, y + h, x, y + h, r);
    ctx.arcTo(x, y + h, x, y, r);
    ctx.arcTo(x, y, x + w, y, r);
    ctx.closePath();
  }

  // 居中的一行文字放在圆角胶囊里
  function pill(ctx, text, font, centerX, top, height, fill, color) {
    ctx.font = font;
    const width = ctx.measureText(text).width + 48;
    pathRound(ctx, centerX - width / 2, top, width, height, height / 2);
    ctx.fillStyle = fill;
    ctx.fill();
    ctx.fillStyle = color;
    ctx.fillText(text, centerX, top + height / 2 + 9);
  }

  function drawQr(ctx, x, y, size) {
    const rows = qrRows || [];
    if (!rows.length) return;
    const cell = Math.floor(size / (rows.length + 2)); // 四周留一格静区
    const left = x + (size - cell * rows.length) / 2;
    const top = y + (size - cell * rows.length) / 2;
    pathRound(ctx, x - 8, y - 8, size + 16, size + 16, 12);
    ctx.fillStyle = 'rgba(255,255,255,.94)';
    ctx.fill();
    ctx.fillStyle = '#111';
    rows.forEach((row, r) => {
      for (let c = 0; c < row.length; c += 1) {
        if (row[c] === '#') ctx.fillRect(left + c * cell, top + r * cell, cell, cell);
      }
    });
  }

  // 按像素宽度折行：标点不放行首
  const NO_LINE_START = '，。、；：！？）》」』”’%…';
  function wrapText(ctx, text, maxWidth) {
    const lines = [];
    let line = '';
    for (const ch of text) {
      if (line && ctx.measureText(line + ch).width > maxWidth && !NO_LINE_START.includes(ch)) {
        lines.push(line);
        line = ch;
      } else {
        line += ch;
      }
    }
    if (line) lines.push(line);
    return lines;
  }

  // 战报卡：比分区下方加一块战报面板，画布高度随内容增长。
  // 先量出各行文字和总高度（量字宽不受画布尺寸影响），再按这个高度建画布
  const RECAP = { x: 48, pad: 28, top: 420, footer: 130 };
  function layoutRecap(ctx, recap, W) {
    const { x, pad, top } = RECAP;
    const innerW = W - 2 * (x + pad);
    const out = { title: [], paras: [], teams: [] };
    let y = top + pad + 34 + 18;
    ctx.textBaseline = 'top';
    ctx.textAlign = 'left';
    ctx.font = `bold 34px ${CANVAS_FONT}`;
    out.title = wrapText(ctx, recap.title, innerW).slice(0, 2);
    y += out.title.length * 49 + 16;
    let budget = 12; // 叙述最多 12 行，超出的截断
    ctx.font = `24px ${CANVAS_FONT}`;
    recap.paragraphs.forEach((paragraph, i) => {
      if (budget <= 0) return;
      const lines = wrapText(ctx, paragraph, innerW);
      const used = lines.slice(0, budget);
      if (used.length < lines.length) used[used.length - 1] += '…';
      out.paras.push(used);
      budget -= used.length;
      y += used.length * 37 + (i < recap.paragraphs.length - 1 || recap.teams.length ? 10 : 0);
    });
    if (recap.teams.length) {
      y += 6 + 28;
      recap.teams.forEach((team, i) => {
        const rows = [[]];
        let cx = x + pad;
        team.players.forEach((p) => {
          const text = `${p.name} ${p.stat}`;
          ctx.font = `${p.top ? 'bold 23px' : '22px'} ${CANVAS_FONT}`;
          const width = ctx.measureText(text).width + 22;
          if (cx + width > x + pad + innerW && rows[rows.length - 1].length) {
            rows.push([]);
            cx = x + pad;
          }
          rows[rows.length - 1].push({ text, top: p.top, x: cx });
          cx += width;
        });
        out.teams.push({ label: team.record ? `${team.name}（${team.record}）` : team.name, rows });
        y += 40 + rows.length * 34 + (i < recap.teams.length - 1 ? 14 : 0);
      });
    }
    out.height = y + pad + RECAP.footer;
    return out;
  }

  function drawRecap(ctx, recap, layout, W) {
    const { x, pad, top } = RECAP;
    pathRound(ctx, x, top, W - 2 * x, layout.height - RECAP.footer - top, 20);
    ctx.fillStyle = 'rgba(255,255,255,.1)';
    ctx.fill();
    ctx.textAlign = 'left';
    ctx.textBaseline = 'top';
    let y = top + pad;
    ctx.font = `bold 18px ${CANVAS_FONT}`;
    const tagWidth = ctx.measureText('赛后战报').width + 36;
    pathRound(ctx, x + pad, y, tagWidth, 34, 17);
    ctx.fillStyle = 'rgba(255,255,255,.16)';
    ctx.fill();
    ctx.fillStyle = 'rgba(255,255,255,.92)';
    ctx.fillText('赛后战报', x + pad + 18, y + 6);
    ctx.font = `16px ${CANVAS_FONT}`;
    ctx.fillStyle = 'rgba(255,255,255,.55)';
    ctx.fillText(`${recap.source} · ${recap.time}`, x + pad + tagWidth + 14, y + 9);
    y += 52;
    ctx.font = `bold 34px ${CANVAS_FONT}`;
    ctx.fillStyle = '#fff';
    layout.title.forEach((line) => {
      ctx.fillText(line, x + pad, y);
      y += 49;
    });
    y += 16;
    ctx.font = `24px ${CANVAS_FONT}`;
    ctx.fillStyle = 'rgba(255,255,255,.93)';
    layout.paras.forEach((lines, i) => {
      lines.forEach((line) => {
        ctx.fillText(line, x + pad, y);
        y += 37;
      });
      y += i < layout.paras.length - 1 || layout.teams.length ? 10 : 0;
    });
    if (layout.teams.length) {
      ctx.fillStyle = 'rgba(255,255,255,.2)';
      ctx.fillRect(x + pad, y + 6, W - 2 * (x + pad), 1);
      y += 34;
      layout.teams.forEach((team, i) => {
        ctx.font = `bold 26px ${CANVAS_FONT}`;
        ctx.fillStyle = '#fff';
        ctx.fillText(team.label, x + pad, y);
        y += 40;
        team.rows.forEach((row) => {
          row.forEach((entry) => {
            ctx.font = `${entry.top ? 'bold 23px' : '22px'} ${CANVAS_FONT}`;
            ctx.fillStyle = entry.top ? '#FFD166' : 'rgba(255,255,255,.86)';
            ctx.fillText(entry.text, entry.x, y + (entry.top ? 0 : 1));
          });
          y += 34;
        });
        y += i < layout.teams.length - 1 ? 14 : 0;
      });
    }
  }

  function drawShare(canvas, game, recap) {
    const ctx = canvas.getContext('2d');
    const W = canvas.width;
    const layout = recap ? layoutRecap(ctx, recap, W) : null;
    canvas.height = layout ? layout.height : 520; // 基础卡 520 高；带战报时随内容增长
    const H = canvas.height;
    const [top, bottom] = SHARE_THEMES[isChristmas(game) ? 'christmas' : state.prefs.shareTheme || 'night'];
    const gradient = ctx.createLinearGradient(0, 0, 0, H);
    gradient.addColorStop(0, top);
    gradient.addColorStop(1, bottom);
    ctx.fillStyle = gradient;
    ctx.fillRect(0, 0, W, H);
    ctx.textBaseline = 'alphabetic';

    ctx.fillStyle = 'rgba(255,255,255,.75)';
    ctx.font = `22px ${CANVAS_FONT}`;
    ctx.fillText(monthDay(game.et), 48, 70);
    ctx.textAlign = 'right';
    ctx.fillStyle = 'rgba(255,255,255,.47)';
    ctx.font = 'bold 20px Arial';
    ctx.fillText('NBA LIVE SCORE', W - 48, 70);
    ctx.textAlign = 'center';

    if (isChristmas(game)) pill(ctx, '圣诞大战  CHRISTMAS DAY', `bold 18px ${CANVAS_FONT}`, W / 2, 88, 38, 'rgba(255,255,255,.11)', '#FFD166');

    // 两队：缩写圆标代替队徽（网页没有网络，取不到图片）
    [[game.away, game.aabbr, 170], [game.home, game.habbr, W - 170]].forEach(([name, abbr, x]) => {
      ctx.beginPath();
      ctx.arc(x, 260, 72, 0, Math.PI * 2);
      ctx.fillStyle = 'rgba(255,255,255,.12)';
      ctx.fill();
      ctx.strokeStyle = 'rgba(255,255,255,.24)';
      ctx.lineWidth = 2;
      ctx.stroke();
      ctx.fillStyle = '#fff';
      ctx.font = `bold ${abbr.length > 3 ? 40 : 48}px Arial`;
      ctx.fillText(abbr, x, 277);
      ctx.font = `bold 34px ${CANVAS_FONT}`;
      ctx.fillText(name, x, 384);
    });

    ctx.font = 'bold 96px Arial';
    ctx.fillText(game.status === 'scheduled' ? 'VS' : `${game.away_score} - ${game.home_score}`, W / 2, 294);
    const status = game.status === 'finished' ? '终场'
      : game.status === 'in_progress' ? [game.period, game.clock].filter(Boolean).join(' ')
        : `未开始 · ${game.start}`;
    pill(ctx, status, `bold 24px ${CANVAS_FONT}`, W / 2, 338, 52, 'rgba(255,255,255,.14)', 'rgba(255,255,255,.9)');

    ctx.textAlign = 'left';
    ctx.fillStyle = 'rgba(255,255,255,.43)';
    // 水印不能伸到右下角的二维码下面：太长就逐级缩小字号
    const watermark = state.prefs.watermark || DEFAULT_WATERMARK;
    const maxWidth = W - 118 - 16 - 48 - 48;
    for (let size = 16; size > 11; size -= 1) {
      ctx.font = `${size}px ${CANVAS_FONT}`;
      if (ctx.measureText(watermark).width <= maxWidth) break;
    }
    ctx.fillText(watermark, 48, H - 28);
    drawQr(ctx, W - 118, H - 118, 100);
    if (recap && layout) drawRecap(ctx, recap, layout, W);
  }

  async function openShare(game) {
    shareGame = game;
    shareRecap = undefined;
    $('#shareTitle').textContent = `分享图：${game.away} vs ${game.home}`;
    $('#shareTheme').value = state.prefs.shareTheme || 'night';
    $('#shareWatermark').value = state.prefs.watermark || '';
    const note = $('#shareNote');
    note.classList.remove('err');
    note.textContent = '';
    $('#share').classList.remove('hidden');
    if (!qrRows) qrRows = (await rpc('qr').catch(() => ({ rows: [] }))).rows || [];
    // 比赛已结束：战报发布后分享图带上战报；取不到就只出终场比分卡
    if (game.status === 'finished') {
      note.textContent = '正在取战报…';
      shareRecap = await rpc('recap', ref(game)).catch(() => null);
      if (shareGame !== game) return;
      note.textContent = shareRecap ? '' : '战报还没有发布，当前是终场比分卡；战报发布后重新生成即可带上';
    }
    drawShare($('#shareCanvas'), game, shareRecap);
  }

  async function savePref(key, value) {
    state.prefs[key] = value;
    try {
      state.prefs = (await rpc('pref', { key, value })).prefs;
    } catch { /* 存不下就只在本次有效 */ }
  }

  // ---------- 排名 ----------
  // 排名变化很慢：10 分钟内切回这个标签页不重新请求
  const STANDINGS_TTL_MS = 10 * 60 * 1000;
  const standings = { data: null, at: 0, conf: 'west' };

  // ESPN 给的是 "W3" / "L11"，显示成「3 连胜」「11 连败」
  const streakText = (streak) => {
    const m = /^([WL])(\d+)$/.exec(streak || '');
    return m ? `${m[2]} 连${m[1] === 'W' ? '胜' : '败'}` : '-';
  };

  function renderStandings() {
    const rows = (standings.data && standings.data[standings.conf]) || [];
    const frag = document.createDocumentFragment();
    const head = el('div', 'shead');
    ['', '', '球队', '胜负', '胜率', '近况'].forEach((label) => head.append(el('span', '', label)));
    frag.append(head);
    let zone = null;
    rows.forEach((t) => {
      // 前 6 名直接进季后赛，7-10 名打附加赛
      const next = t.seed <= 6 ? '季后赛区' : t.seed <= 10 ? '附加赛区' : '';
      if (next !== zone) {
        zone = next;
        if (zone) frag.append(el('div', 'zone', zone));
      }
      const row = el('div', 'srow' + (t.seed > 10 ? ' out' : ''));
      row.title = `主场 ${t.home}　客场 ${t.away}　近 10 场 ${t.last10}${t.gb && t.gb !== '-' ? `　胜差 ${t.gb}` : ''}　（点开查看赛程）`;
      row.addEventListener('click', () => openTeam(t.abbr, t.name));
      row.append(
        el('span', 'rank', String(t.seed)),
        el('span', 'abbr', t.abbr),
        el('span', 'name', t.name + (t.clincher ? ' *' : '')),
        el('span', 'rec', `${t.wins}/${t.losses}`),
        el('span', 'rec', t.pct > 0 ? (t.pct * 100).toFixed(1) + '%' : '-'),
        el('span', 'streak ' + (t.streak[0] === 'W' ? 'w' : t.streak[0] === 'L' ? 'l' : ''), streakText(t.streak)),
      );
      frag.append(row);
    });
    $('#standingsBody').replaceChildren(frag);
  }

  async function loadStandings(force) {
    const status = $('#standingsStatus');
    if (!force && standings.data && Date.now() - standings.at < STANDINGS_TTL_MS) {
      renderStandings();
      return;
    }
    status.classList.remove('err');
    status.textContent = '加载中…';
    try {
      standings.data = await rpc('standings');
      standings.at = Date.now();
      renderStandings();
      status.textContent = `${standings.data.season} 赛季 · ESPN`;
    } catch (e) {
      $('#standingsBody').replaceChildren(el('div', 'empty', '加载失败：' + e.message));
      status.textContent = '加载失败';
      status.classList.add('err');
    }
  }

  // ---------- 数据王 ----------
  // 赛季榜半天内的变化可以忽略；今日榜跟着比分页当前显示的日期走
  const leadersState = { kind: 'season', season: null, at: 0, today: null, todayEt: '', schedule: null };

  // 赛程子页：未来 7 天的比赛，按美东日期分组，点一行就打开那场比赛
  function renderSchedule(games) {
    const body = $('#leadersBody');
    body.replaceChildren();
    if (!games.length) {
      body.append(el('div', 'empty', '这 7 天里没有比赛'));
      return;
    }
    let date = null;
    games.forEach((g) => {
      if (g.et !== date) {
        date = g.et;
        body.append(el('div', 'zone', monthDay(date)));
      }
      const row = el('div', 'sch');
      row.title = '点开查看这场比赛';
      row.append(el('span', 't', g.start), el('span', 'abbr', g.aabbr), el('span', 'name', g.away), el('span', 'at', '@'), el('span', 'abbr', g.habbr), el('span', 'name', g.home));
      row.append(el('span', 'score', g.status === 'scheduled' ? '' : `${g.away_score}-${g.home_score}`));
      row.addEventListener('click', () => openGameKey(`${g.id}|${g.et}`));
      body.append(row);
    });
  }

  const localDate = (unix) => {
    const d = new Date(unix * 1000);
    return `${d.getMonth() + 1}月${d.getDate()}日`;
  };
  const localTime = (unix) => {
    const d = new Date(unix * 1000);
    return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  };

  // 球队弹窗：赛程（最近 5 场已结束 + 未来 5 场）、阵容与数据、伤病
  const teamState = { team: '', name: '', tab: 'schedule', schedule: null, info: null };

  function openTeam(team, name) {
    Object.assign(teamState, { team, name, tab: 'schedule', schedule: null, info: null });
    $('#teamTitle').textContent = name;
    $('#team').classList.remove('hidden');
    renderTeamTab();
  }

  async function renderTeamTab() {
    document.querySelectorAll('#teamTabs .subtab').forEach((b) => b.classList.toggle('on', b.dataset.team === teamState.tab));
    const body = $('#teamBody');
    body.replaceChildren(el('div', 'empty', '加载中…'));
    try {
      if (teamState.tab === 'schedule') {
        teamState.schedule = teamState.schedule || await rpc('team-schedule', { team: teamState.team });
        body.replaceChildren();
        [['最近 5 场', teamState.schedule.recent], ['未来 5 场', teamState.schedule.upcoming]].forEach(([title, games]) => {
          body.append(el('h4', '', title));
          if (!games.length) body.append(el('div', 'muted small', '暂无'));
          games.forEach((g) => {
            const row = el('div', 'trow');
            row.append(el('span', 't', `${localDate(g.t)}${g.state === 'post' ? '' : ' ' + localTime(g.t)}`), el('span', 'match', `${g.home ? 'vs' : '@'} ${g.opp_name}`));
            if (g.state === 'post') row.append(el('span', 'score', `${g.my}-${g.opp}`), el('span', g.win ? 'w' : 'l', g.win ? '胜' : '负'));
            else if (g.state === 'in') row.append(el('span', 'w', '进行中'));
            body.append(row);
          });
        });
      } else {
        teamState.info = teamState.info || await rpc('team-info', { team: teamState.team });
        const info = teamState.info;
        body.replaceChildren();
        if (teamState.tab === 'roster') {
          body.append(el('h4', '', '阵容'), dataTable(info.roster.table, info.roster.pids), el('h4', '', '球员数据'), dataTable(info.stats.table, info.stats.pids));
        } else if (info.injuries.rows.length) {
          body.append(dataTable(info.injuries));
        } else {
          body.append(el('div', 'empty', '当前没有伤病名单'));
        }
      }
    } catch (e) {
      body.replaceChildren(el('div', 'empty', '加载失败：' + e.message));
    }
  }

  // ---------- 球员资料卡 ----------
  // 通用表格：{columns, rows}；给了 pids（和 rows 一一对应）时点一行打开球员资料卡
  function dataTable(table, pids) {
    const node = el('table', 'stats');
    const thead = el('thead');
    const head = el('tr');
    table.columns.forEach((name) => head.append(el('th', '', name)));
    thead.append(head);
    node.append(thead);
    table.rows.forEach((row, i) => {
      const tr = el('tr', pids && pids[i] ? 'link' : '');
      row.forEach((value) => tr.append(el('td', '', value || '-')));
      if (pids && pids[i]) tr.addEventListener('click', () => openPlayer(pids[i]));
      node.append(tr);
    });
    const wrap = el('div', 'scroll');
    wrap.append(node);
    return wrap;
  }

  async function openPlayer(pid) {
    const body = $('#playerBody');
    $('#playerTitle').textContent = '球员资料';
    $('#playerInfo').replaceChildren();
    body.replaceChildren(el('div', 'empty', '加载中…'));
    $('#player').classList.remove('hidden');
    try {
      // 参数不能叫 id：那是请求序号，重名会让应答对不上
      const data = await rpc('player', { pid });
      $('#playerTitle').textContent = `${data.name}${data.team ? ' · ' + data.team : ''}`;
      (data.info || []).forEach(([label, value]) => $('#playerInfo').append(el('span', 'chip', `${label} ${value}`)));
      body.replaceChildren();
      (data.tables || []).filter((t) => t.rows.length).forEach((t) => {
        body.append(el('h4', '', t.title), dataTable(t));
      });
      if (!body.childElementCount) body.append(el('div', 'empty', '暂无数据'));
    } catch (e) {
      body.replaceChildren(el('div', 'empty', '加载失败：' + e.message));
    }
  }

  function renderLeaders(cats, note) {
    const status = $('#leadersStatus');
    status.classList.remove('err');
    status.textContent = note;
    const body = $('#leadersBody');
    body.replaceChildren();
    cats.forEach(([name, rows]) => {
      const block = el('div', 'cat');
      block.append(el('h4', '', name));
      if (!rows.length) block.append(el('div', 'muted small', '暂无数据'));
      rows.forEach((r) => {
        const rank = Number(r.rank) || 0;
        const row = el('div', 'lrow');
        // 有直播吧 playerId 的可以点开球员资料卡
        if (r.pid) row.addEventListener('click', () => openPlayer(r.pid));
        row.title = r.pid ? '点开球员资料卡' : '';
        row.classList.toggle('link', !!r.pid);
        row.append(
          el('span', 'rank' + (rank <= 3 ? ` top${rank}` : ''), r.rank),
          el('span', 'name', r.name),
          el('span', 'team', r.team || ''),
          el('span', 'val', r.value),
        );
        block.append(row);
      });
      body.append(block);
    });
  }

  // 今日榜：对比分页当天每场已开赛的比赛取技术统计，跨场排出得分、篮板、助攻前三类的佼佼者
  async function todayLeaders() {
    const games = state.games.filter((g) => g.status !== 'scheduled');
    const boxes = (await Promise.all(games.map((g) => rpc('box', ref(g)).catch(() => null)))).filter(Boolean);
    const pool = [];
    boxes.forEach((box) => ['awayStats', 'homeStats'].forEach((side) => {
      const team = box[side === 'awayStats' ? 'away' : 'home'].name;
      box[side].players.forEach((p, i) => pool.push({ name: p[0], team, pid: (box[side].pids || [])[i] || '', pts: Number(p[18]) || 0, reb: Number(p[11]) || 0, ast: Number(p[12]) || 0 }));
    }));
    const top = (key) => pool.filter((p) => p[key] > 0).sort((a, b) => b[key] - a[key]).slice(0, 10)
      .map((p, i) => ({ rank: String(i + 1), name: p.name, team: p.team, value: String(p[key]), pid: p.pid }));
    return [['得分', top('pts')], ['篮板', top('reb')], ['助攻', top('ast')]];
  }

  async function loadLeaders(force) {
    const status = $('#leadersStatus');
    status.classList.remove('err');
    try {
      if (leadersState.kind === 'season') {
        if (force || !leadersState.season || Date.now() - leadersState.at > STANDINGS_TTL_MS) {
          status.textContent = '加载中…';
          leadersState.season = await rpc('leaders');
          leadersState.at = Date.now();
        }
        const data = leadersState.season;
        renderLeaders(data.cats.map((c) => [c.name, c.rows]), `${data.season} 赛季 · ${data.source}`);
      } else if (leadersState.kind === 'today') {
        if (force || leadersState.todayEt !== state.et) {
          status.textContent = '加载中…';
          leadersState.today = await todayLeaders();
          leadersState.todayEt = state.et;
        }
        renderLeaders(leadersState.today, `${state.et} · 直播吧`);
      } else {
        if (force || !leadersState.schedule || Date.now() - leadersState.at > STANDINGS_TTL_MS) {
          status.textContent = '加载中…';
          leadersState.schedule = (await rpc('schedule')).games;
          leadersState.at = Date.now();
        }
        const followedOnly = state.prefs.scheduleFollowOnly && state.followed.length;
        renderSchedule(leadersState.schedule.filter((g) => !followedOnly || isFollowed(g.home) || isFollowed(g.away)));
        status.textContent = '未来 7 天 · 北京时间 · 直播吧';
      }
    } catch (e) {
      $('#leadersBody').replaceChildren(el('div', 'empty', '加载失败：' + e.message));
      status.textContent = '加载失败';
      status.classList.add('err');
    }
  }

  // ---------- 资讯 ----------
  const NEWS_TTL_MS = 10 * 60 * 1000;
  const newsState = { items: null, at: 0, current: null };

  // 文章面板与列表二选一显示
  function showArticlePanel(item) {
    newsState.current = item || null;
    $('#newsBody').classList.toggle('hidden', !!item);
    $('#article').classList.toggle('hidden', !item);
    $('#newsBack').classList.toggle('hidden', !item);
    $('#newsOpen').classList.toggle('hidden', !item);
    if (!item && newsState.items) $('#newsStatus').textContent = `直播吧 · 共 ${newsState.items.length} 条`;
  }

  function renderNews() {
    const frag = document.createDocumentFragment();
    let date = null;
    newsState.items.forEach((item) => {
      if (item.date !== date) {
        date = item.date;
        frag.append(el('div', 'zone', /^\d{4}-\d{2}-\d{2}$/.test(date) ? monthDay(date) : ''));
      }
      // 标题按纯文本显示，不解析里面的 HTML
      const row = el('div', 'nrow', item.title);
      row.addEventListener('click', () => openArticle(item));
      frag.append(row);
    });
    $('#newsBody').replaceChildren(frag);
  }

  async function loadNews(force) {
    if (!force && newsState.items && Date.now() - newsState.at < NEWS_TTL_MS) {
      showArticlePanel(null);
      return;
    }
    const status = $('#newsStatus');
    status.classList.remove('err');
    status.textContent = '加载中…';
    try {
      newsState.items = (await rpc('news')).items;
      newsState.at = Date.now();
      renderNews();
      showArticlePanel(null);
    } catch (e) {
      $('#newsBody').replaceChildren(el('div', 'empty', '加载失败：' + e.message));
      status.textContent = '加载失败';
      status.classList.add('err');
    }
  }

  async function openArticle(item) {
    showArticlePanel(item);
    const box = $('#article');
    box.replaceChildren(el('div', 'empty', '加载中…'));
    try {
      const data = await rpc('article', { url: item.url });
      box.replaceChildren();
      box.append(el('h3', '', data.title || item.title), el('div', 'time', `直播吧 · ${data.time}`));
      data.paragraphs.forEach((text) => box.append(el('p', '', text)));
      // 网页没有网络，正文里的图片显示不了
      if (data.images) box.append(el('p', 'muted small', `正文有 ${data.images} 张图片，点右上角「在浏览器中打开」查看。`));
    } catch (e) {
      box.replaceChildren(el('div', 'empty', '加载失败：' + e.message));
    }
  }

  // ---------- 直播 ----------
  async function openGame(game) {
    state.game = game;
    state.danmuAfter = 0;
    $('#plays').replaceChildren();
    $('#danmu').replaceChildren();
    $('#box').replaceChildren();
    $('#recap').replaceChildren();
    // 战报只在比赛结束后才有
    $('#recapBtn').classList.toggle('hidden', game.status !== 'finished');
    showTab('live');
    renderLiveTitle();
    await Promise.all([refreshLive(), refreshExtras()]);
  }

  function liveHeadline(game, plays) {
    const latest = [...plays].reverse().find((p) => p.hs || p.vs);
    const away = latest ? latest.vs : game.away_score;
    const home = latest ? latest.hs : game.home_score;
    const tail = game.status === 'in_progress' ? [game.period, game.clock].filter(Boolean).join(' ') : game.period;
    return `${game.away} ${away} - ${home} ${game.home}${tail ? ' · ' + tail : ''}`;
  }

  function renderLiveTitle(plays) {
    $('#liveTitle').textContent = state.game ? liveHeadline(state.game, plays || []) : '';
  }

  async function refreshLive() {
    const game = state.game;
    if (!game) return;
    try {
      const data = await rpc('live', Object.assign(ref(game), { blocks: 6 }));
      if (state.game !== game) return;
      renderPlays(data.plays);
      renderLiveTitle(data.plays);
      return data.plays;
    } catch (e) {
      if (state.game === game) $('#plays').replaceChildren(el('div', 'empty', e.message));
      return [];
    }
  }

  function renderPlays(plays) {
    const frag = document.createDocumentFragment();
    let period = null;
    // 最新的在最上面；节次变化处插一行分隔
    [...plays].reverse().forEach((play) => {
      if (play.period && play.period !== period) {
        period = play.period;
        frag.append(el('div', 'play period', '—— ' + period + ' ——'));
      }
      const row = el('div', 'play' + (play.score ? ' score' : ''));
      row.append(el('span', 't', play.time), el('span', '', play.text));
      frag.append(row);
    });
    const box = $('#plays');
    box.replaceChildren(plays.length ? frag : el('div', 'empty', '暂无文字直播'));
    box.scrollTop = 0;
  }

  async function refreshExtras() {
    await Promise.all([refreshDanmu(), refreshBox(), refreshRecap()]);
  }

  function addDanmu(item) {
    const box = $('#danmu');
    const row = el('div', 'danmu');
    const user = item.user ? `${item.user}` : `球迷${item.id % 10000}`;
    row.append(el('span', 't', item.time), el('span', 'u', user), el('span', '', item.text));
    box.prepend(row);
    while (box.childElementCount > DANMU_MAX) box.lastElementChild.remove();
  }

  async function refreshDanmu() {
    const game = state.game;
    if (!state.danmuOn || !game) return;
    try {
      // 第一次取最新的几页，之后只取上次之后的
      const data = await rpc('danmu', Object.assign(ref(game), { after: state.danmuAfter, pages: state.danmuAfter ? 4 : 10 }));
      if (state.game !== game) return;
      const items = data.items || [];
      if (!state.danmuAfter) {
        [...items].reverse().forEach(addDanmu);
        if (!items.length) $('#danmu').replaceChildren(el('div', 'empty', '暂无弹幕'));
      } else {
        items.forEach(addDanmu);
      }
      state.danmuAfter = items.reduce((max, item) => Math.max(max, item.id), state.danmuAfter);
    } catch (e) {
      if (!state.danmuAfter) $('#danmu').replaceChildren(el('div', 'empty', e.message));
    }
  }

  // ---------- 技术统计 ----------
  const STAT_COLUMNS = ['球员', '位置', '时间', '投篮', '三分', '罚球', '前板', '后板', '篮板', '助攻', '抢断', '盖帽', '失误', '犯规', '+/-', '得分'];

  function statsTable(stats) {
    const table = el('table', 'stats');
    const head = el('tr');
    STAT_COLUMNS.forEach((name) => head.append(el('th', '', name)));
    // append 没有返回值：表头行要先放进 thead，再把 thead 放进 table
    const thead = el('thead');
    thead.append(head);
    table.append(thead);
    const body = el('tbody');
    (stats.players || []).forEach((p, i) => {
      const [name, jersey, pos, starter, onCourt, ...rest] = p;
      const row = el('tr');
      // 点球员名打开资料卡
      if (stats.pids && stats.pids[i]) {
        row.classList.add('link');
        row.title = '点开球员资料卡';
        row.addEventListener('click', () => openPlayer(stats.pids[i]));
      }
      const first = el('td');
      const badges = (starter ? '★' : '') + (onCourt ? '●' : '');
      if (badges) first.append(el('span', 'badge', badges));
      first.append(document.createTextNode(`${name}${jersey ? ' (#' + jersey + ')' : ''}`));
      row.append(first, el('td', '', pos || ''));
      rest.forEach((value) => row.append(el('td', '', value || '-')));
      body.append(row);
    });
    const total = el('tr', 'total');
    const first = el('td', '', '总计');
    first.colSpan = 2;
    total.append(first);
    stats.total.forEach((value) => total.append(el('td', '', value || '-')));
    body.append(total);
    table.append(body);
    return table;
  }

  function renderBox(box) {
    const node = $('#box');
    node.replaceChildren();
    const line = el('div', 'score-line');
    // 接口给的是字符串比分：按字典序 "95" > "108" 会判错胜方，要转成数值再比
    const awayScore = Number(box.away.score);
    const homeScore = Number(box.home.score);
    const away = el('span', awayScore > homeScore ? 'win' : '', `${box.away.name} ${box.away.score}`);
    const home = el('span', homeScore > awayScore ? 'win' : '', `${box.home.score} ${box.home.name}`);
    line.append(away, el('span', 's', '-'), home);
    node.append(line);

    const names = (box.home.q || []).map((q) => q[0]);
    if (names.length) {
      const table = el('table', 'stats');
      const head = el('tr');
      ['', ...names].forEach((name) => head.append(el('th', '', name)));
      const thead = el('thead');
      thead.append(head);
      table.append(thead);
      for (const side of ['away', 'home']) {
        const row = el('tr');
        row.append(el('td', '', box[side].abbr || box[side].name));
        (box[side].q || []).forEach((q) => row.append(el('td', '', q[1])));
        table.append(row);
      }
      node.append(table);
    }

    for (const side of ['away', 'home']) {
      node.append(el('h4', '', `${box[side].name} 球员数据`), statsTable(box[side + 'Stats']));
    }
    const hint = el('div', 'muted', '★ 首发　● 在场上');
    node.append(hint);
  }

  async function refreshBox() {
    const game = state.game;
    if (!state.boxOn || !game) return;
    try {
      const box = await rpc('box', ref(game));
      if (state.game !== game) return;
      renderBox(box);
    } catch (e) {
      $('#box').replaceChildren(el('div', 'empty', e.message));
    }
  }

  // ---------- 赛后战报 ----------
  function renderRecap(data) {
    const node = $('#recap');
    if (!data) {
      node.replaceChildren(el('div', 'empty', '战报还没有发布，稍后再点「战报」看看'));
      return;
    }
    node.replaceChildren(el('h3', '', data.title), el('div', 'time', `${data.source} · ${data.time}`));
    data.paragraphs.forEach((text) => node.append(el('p', '', text)));
    // 两队球员数据：各队得分最高的人高亮
    data.teams.forEach((team) => {
      node.append(el('h4', '', team.record ? `${team.name}（${team.record}）` : team.name));
      const chips = el('div', 'chips');
      team.players.forEach((p) => chips.append(el('span', 'chip' + (p.top ? ' top' : ''), `${p.name} ${p.stat}`)));
      node.append(chips);
    });
  }

  async function refreshRecap() {
    const game = state.game;
    if (!state.recapOn || !game) return;
    try {
      const data = await rpc('recap', ref(game));
      if (state.game === game) renderRecap(data);
    } catch (e) {
      if (state.game === game) $('#recap').replaceChildren(el('div', 'empty', e.message));
    }
  }

  // ---------- 定时刷新（每 15 秒一拍：直播页每拍刷新，比分页隔拍刷新） ----------
  let ticks = 0;
  async function tick() {
    ticks += 1;
    if ($('#live').classList.contains('on') && state.game) {
      const plays = await refreshLive();
      const lastPeriod = plays.length ? plays[plays.length - 1].period : '';
      const live = state.game.status === 'in_progress' && !/完赛|结束/.test(lastPeriod);
      // 比赛结束后弹幕和统计不再变化，只再取最后一次
      if (live || ticks % 2 === 0) await refreshExtras();
    } else if (state.auto && $('#scores').classList.contains('on') && ticks % 2 === 0) {
      await loadScores(true);
    }
  }

  // ---------- 入口 ----------
  function daysBetween(from, to) {
    const parse = (s) => { const [y, m, d] = s.split('-').map(Number); return Date.UTC(y, m - 1, d) / 86400000; };
    return parse(to) - parse(from);
  }

  async function openGameKey(key) {
    const [id, et] = String(key || '').split('|');
    if (!state.todayEt) await loadScores(true);
    if (state.todayEt && et && et !== state.et) {
      state.offset = daysBetween(state.todayEt, et);
      await loadScores(true);
    }
    const game = findGame(id);
    if (game) await openGame(game);
    else setStatus('没找到这场比赛，请手动刷新比分', true);
  }

  // 评分引导：分享成功后顺带提一句，最多 3 次，点过就不再提。
  // OpenIDEA 里评分要到插件的设置页，没有能直接跳过去的地址，所以这里链到项目主页
  function ratingNudge() {
    if (state.prefs.ratingClicked || (state.prefs.ratingPrompts || 0) >= 3) return;
    savePref('ratingPrompts', (state.prefs.ratingPrompts || 0) + 1);
    const link = el('button', 'link small', '觉得好用？去 GitHub 给项目点个星 ⭐');
    link.addEventListener('click', () => {
      link.remove();
      savePref('ratingClicked', true);
      rpc('open-url', { url: HOME }).catch(() => {});
    });
    $('#shareNote').append(' ', link);
  }

  function bind() {
    document.querySelectorAll('.tab').forEach((button) => button.addEventListener('click', () => showTab(button.dataset.tab)));
    $('#prev').addEventListener('click', () => { state.offset -= 1; loadScores(); });
    $('#next').addEventListener('click', () => { state.offset += 1; loadScores(); });
    $('#today').addEventListener('click', () => { state.offset = 0; loadScores(); });
    $('#refresh').addEventListener('click', () => loadScores());
    $('#back').addEventListener('click', () => showTab('scores'));
    $('#settingsBtn').addEventListener('click', () => { renderFollowGrid(); showTab('settings'); });
    $('#settingsBack').addEventListener('click', () => showTab('scores'));
    $('#homeLink').addEventListener('click', () => rpc('open-url', { url: HOME }).catch(() => {}));
    $('#watchClose').addEventListener('click', () => $('#watch').classList.add('hidden'));
    $('#watch').addEventListener('click', (event) => { if (event.target === event.currentTarget) event.currentTarget.classList.add('hidden'); });
    $('#shareClose').addEventListener('click', () => $('#share').classList.add('hidden'));
    $('#share').addEventListener('click', (event) => { if (event.target === event.currentTarget) event.currentTarget.classList.add('hidden'); });
    $('#shareTheme').addEventListener('change', (event) => {
      savePref('shareTheme', event.target.value);
      if (shareGame) drawShare($('#shareCanvas'), shareGame, shareRecap);
    });
    $('#shareWatermark').addEventListener('change', (event) => {
      savePref('watermark', event.target.value.trim());
      if (shareGame) drawShare($('#shareCanvas'), shareGame, shareRecap);
    });
    $('#shareCopy').addEventListener('click', async () => {
      const note = $('#shareNote');
      note.classList.remove('err');
      try {
        // 写剪贴板图片需要 clipboard 能力；沙箱不允许时会抛错，这时提示改用保存
        const blob = await new Promise((resolve) => $('#shareCanvas').toBlob(resolve, 'image/png'));
        await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
        note.textContent = '已复制，可以直接粘贴到微信、QQ 或微博。';
        ratingNudge();
      } catch (e) {
        note.textContent = `复制失败（${e.message}）。可以点「保存图片」，或在图片上点右键另存为。`;
        note.classList.add('err');
      }
    });
    $('#shareSave').addEventListener('click', () => {
      const link = document.createElement('a');
      link.download = shareGame ? `NBA ${shareGame.aabbr}-${shareGame.habbr}.png` : 'nba.png';
      link.href = $('#shareCanvas').toDataURL('image/png');
      link.click();
    });
    document.querySelectorAll('#standings .subtab').forEach((b) => b.addEventListener('click', () => {
      standings.conf = b.dataset.conf;
      document.querySelectorAll('#standings .subtab').forEach((x) => x.classList.toggle('on', x === b));
      renderStandings();
    }));
    $('#standingsRefresh').addEventListener('click', () => loadStandings(true));
    const setLeadersKind = (kind) => {
      leadersState.kind = kind;
      document.querySelectorAll('#leaders .subtab').forEach((x) => x.classList.toggle('on', x.dataset.leaders === kind));
      // 赛程子页是一列日期分组的列表，不是榜单网格
      $('#leadersBody').classList.toggle('schedule', kind === 'schedule');
      $('#followOnlyWrap').classList.toggle('hidden', kind !== 'schedule');
      $('#followOnly').checked = !!state.prefs.scheduleFollowOnly;
      loadLeaders(false);
    };
    document.querySelectorAll('#leaders .subtab').forEach((b) => b.addEventListener('click', () => setLeadersKind(b.dataset.leaders)));
    $('#followOnly').addEventListener('change', async (event) => {
      await savePref('scheduleFollowOnly', event.target.checked);
      loadLeaders(false);
    });
    $('#leadersRefresh').addEventListener('click', () => loadLeaders(true));
    $('#teamClose').addEventListener('click', () => $('#team').classList.add('hidden'));
    $('#team').addEventListener('click', (event) => { if (event.target === event.currentTarget) event.currentTarget.classList.add('hidden'); });
    document.querySelectorAll('#teamTabs .subtab').forEach((b) => b.addEventListener('click', () => {
      teamState.tab = b.dataset.team;
      renderTeamTab();
    }));
    $('#playerClose').addEventListener('click', () => $('#player').classList.add('hidden'));
    $('#player').addEventListener('click', (event) => { if (event.target === event.currentTarget) event.currentTarget.classList.add('hidden'); });
    $('#newsRefresh').addEventListener('click', () => loadNews(true));
    $('#newsBack').addEventListener('click', () => showArticlePanel(null));
    $('#newsOpen').addEventListener('click', () => {
      if (newsState.current) rpc('open-url', { url: newsState.current.url }).catch(() => {});
    });

    // 直播页的三个可开关面板：按钮 id 是「面板名 + Btn」
    const PANES = { boxOn: refreshBox, recapOn: refreshRecap, danmuOn: refreshDanmu };
    const setPane = (flag, on) => {
      // 左栏的「技术统计」和「战报」共用位置：打开一个就关掉另一个
      if (on && flag !== 'danmuOn') Object.keys(PANES).filter((k) => k !== 'danmuOn' && k !== flag).forEach((other) => setPane(other, false));
      state[flag] = on;
      const pane = document.getElementById(flag.slice(0, -2));
      $(`#${pane.id}Btn`).classList.toggle('on', on);
      pane.classList.toggle('hidden', !on);
      if (on) PANES[flag]();
      else pane.replaceChildren();
      if (!on && flag === 'danmuOn') state.danmuAfter = 0;
    };
    Object.keys(PANES).forEach((flag) => $(`#${flag.slice(0, -2)}Btn`).addEventListener('click', () => setPane(flag, !state[flag])));

    $('#games').addEventListener('click', (event) => {
      const target = event.target.closest('button');
      if (!target) return;
      if (target.classList.contains('star')) { toggleFollow(target.dataset.team); return; }
      const game = findGame(target.dataset.id);
      if (game && target.dataset.act === 'live') openGame(game);
      if (game && target.dataset.act === 'watch') openWatch(game);
      if (game && target.dataset.act === 'share') openShare(game);
      if (game && target.dataset.act === 'box') openGame(game).then(() => { if (!state.boxOn) $('#boxBtn').click(); });
    });

    $('#notify').addEventListener('change', (event) => rpc('notify', { on: event.target.checked }).catch(() => {}));
    $('#auto').addEventListener('change', (event) => { state.auto = event.target.checked; });
    setInterval(tick, LIVE_INTERVAL_MS);
  }

  async function init() {
    bind();
    try {
      const settings = await rpc('hello', { tz: TZ });
      state.followed = settings.followed || [];
      state.notify = settings.notify !== false;
      state.prefs = settings.prefs || {};
    } catch { /* 插件没应答时按默认设置继续 */ }
    $('#notify').checked = state.notify;
    $('#auto').checked = state.auto;
    await loadScores();
    state.todayEt = state.et;
  }

  init();
})();
