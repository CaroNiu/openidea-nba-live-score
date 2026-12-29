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
    followed: [], notify: true, auto: true,
    danmuOn: false, boxOn: false, danmuAfter: 0,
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
  };
  const isFollowed = (name) => state.followed.includes(name);
  const findGame = (id) => state.games.find((g) => g.id === id);

  // ---------- 比分 ----------
  async function loadScores(quiet) {
    if (!quiet) setStatus('加载中…');
    try {
      const data = await rpc('scores', { offset: state.offset });
      state.et = data.et;
      state.games = data.games;
      renderScores(data.games);
      const sources = [...new Set(data.games.map((g) => g.source === 'zhibo8' ? '直播吧' : '新浪'))].join(' + ');
      setStatus(`${data.et} · ${data.games.length} 场${sources ? ' · ' + sources : ''}`);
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
    for (const [act, label] of [['live', '📺 文字直播'], ['box', '📊 技术统计']]) {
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
    $('#games').replaceChildren(
      ...(games.length ? games.map(gameCard) : [el('div', 'empty', '这一天没有比赛')]),
    );
  }

  async function toggleFollow(team) {
    try {
      const data = await rpc('follow', { team, on: !isFollowed(team) });
      state.followed = data.followed || [];
      renderScores(state.games);
    } catch (e) {
      setStatus('关注失败：' + e.message, true);
    }
  }

  // ---------- 直播 ----------
  async function openGame(game) {
    state.game = game;
    state.danmuAfter = 0;
    $('#plays').replaceChildren();
    $('#danmu').replaceChildren();
    $('#box').replaceChildren();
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
    await Promise.all([refreshDanmu(), refreshBox()]);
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
    (stats.players || []).forEach((p) => {
      const [name, jersey, pos, starter, onCourt, ...rest] = p;
      const row = el('tr');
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

  function bind() {
    document.querySelectorAll('.tab').forEach((button) => button.addEventListener('click', () => showTab(button.dataset.tab)));
    $('#prev').addEventListener('click', () => { state.offset -= 1; loadScores(); });
    $('#next').addEventListener('click', () => { state.offset += 1; loadScores(); });
    $('#today').addEventListener('click', () => { state.offset = 0; loadScores(); });
    $('#refresh').addEventListener('click', () => loadScores());
    $('#back').addEventListener('click', () => showTab('scores'));

    const toggle = (button, flag, on, off) => button.addEventListener('click', async () => {
      state[flag] = !state[flag];
      button.classList.toggle('on', state[flag]);
      document.getElementById(flag === 'danmuOn' ? 'danmu' : 'box').classList.toggle('hidden', !state[flag]);
      if (state[flag]) { await on(); } else { off(); }
    });
    toggle($('#danmuBtn'), 'danmuOn', refreshDanmu, () => { $('#danmu').replaceChildren(); state.danmuAfter = 0; });
    toggle($('#boxBtn'), 'boxOn', refreshBox, () => $('#box').replaceChildren());

    $('#games').addEventListener('click', (event) => {
      const target = event.target.closest('button');
      if (!target) return;
      if (target.classList.contains('star')) { toggleFollow(target.dataset.team); return; }
      const game = findGame(target.dataset.id);
      if (game && target.dataset.act === 'live') openGame(game);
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
    } catch { /* 插件没应答时按默认设置继续 */ }
    $('#notify').checked = state.notify;
    $('#auto').checked = state.auto;
    await loadScores();
    state.todayEt = state.et;
  }

  init();
})();
