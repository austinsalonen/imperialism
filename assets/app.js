/* Imperialism map client: builds the SVG, replays history, animates transfers, follows live updates.
   All ownership math is done server-side (Rust); this file only applies the step diffs. */
(() => {
  const SVG = 'http://www.w3.org/2000/svg';
  const $ = (id) => document.getElementById(id);
  const el = (tag, attrs = {}, parent) => {
    const n = document.createElementNS(SVG, tag);
    for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
    if (parent) parent.appendChild(n);
    return n;
  };
  const FIPS = {'01':'AL','02':'AK','04':'AZ','05':'AR','06':'CA','08':'CO','09':'CT','10':'DE','11':'DC','12':'FL','13':'GA','15':'HI','16':'ID','17':'IL','18':'IN','19':'IA','20':'KS','21':'KY','22':'LA','23':'ME','24':'MD','25':'MA','26':'MI','27':'MN','28':'MS','29':'MO','30':'MT','31':'NE','32':'NV','33':'NH','34':'NJ','35':'NM','36':'NY','37':'NC','38':'ND','39':'OH','40':'OK','41':'OR','42':'PA','44':'RI','45':'SC','46':'SD','47':'TN','48':'TX','49':'UT','50':'VT','51':'VA','53':'WA','54':'WV','55':'WI','56':'WY'};

  const S = {
    map: null, game: null,
    owner: [], step: 0, counts: [], areas: [],
    paths: [], labels: [], rows: [],
    playing: false, timer: null, selected: null,
    pending: null, // newer game state waiting to be applied
    live: [], liveSeason: null, // games in progress (server push), mapped to team indexes
    contested: [], // county indexes currently animating toward a leader's color
  };

  // ---------- boot ----------
  // Data embedded in the page as gzip+base64 (<script id="state-gz">, <script id="map-gz">);
  // falls back to the JSON API when a blob is absent.
  async function inflate(id) {
    const node = document.getElementById(id);
    const b64 = node && node.textContent.trim();
    if (!b64) return null;
    const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'));
    return JSON.parse(await new Response(stream).text());
  }
  async function load(id, url) {
    try { const d = await inflate(id); if (d) return d; } catch (e) { console.warn('embedded', id, 'unreadable, fetching', e); }
    return fetch(url).then(r => r.json());
  }

  async function boot() {
    let [map, game] = await Promise.all([load('map-gz', '/api/map'), load('state-gz', '/api/state')]);
    if (!map.neighbors) map = await fetch('/api/map', { cache: 'reload' }).then(r => r.json()); // stale pre-ETag cache
    S.map = map; S.game = game;
    buildSvg();
    const wanted = hashSeason();
    if (wanted && wanted !== game.season && (game.seasons || []).includes(wanted)) {
      S.game = game; applyLeague();
      await loadSeason(wanted);
      if (hashStep() !== null) goTo(hashStep(), { animate: false });
    } else {
      applyLeague();
      const target = hashStep() ?? game.steps.length;
      S.owner = game.initial.slice();
      S.step = 0;
      paintAll();
      goTo(target, { animate: false });
    }
    if (window.IMPERIALISM_STATIC) {
      const live = $('live'); live.textContent = 'static snapshot'; live.className = 'badge';
      $('dl').hidden = true;
    } else {
      connectLive();
    }
    bindControls();
    bindSheet();
  }

  function hashStep() {
    const m = location.hash.match(/step=(\d+)/);
    return m ? +m[1] : null;
  }
  function hashSeason() {
    const m = location.hash.match(/season=([^&]+)/);
    return m ? decodeURIComponent(m[1]) : null;
  }
  function setHash() {
    const n = S.game.steps.length;
    const parts = [];
    if (S.game.season !== S.game.seasons[0]) parts.push(`season=${encodeURIComponent(S.game.season)}`);
    if (S.step !== n) parts.push(`step=${S.step}`);
    history.replaceState(null, '', parts.length ? '#' + parts.join('&') : location.pathname);
  }

  // Switch seasons: embedded blob first (static export), then the API.
  async function loadSeason(season) {
    let data = null;
    try { data = await inflate(`state-gz-${season}`); } catch (e) { /* fall through */ }
    if (!data) data = await fetch(`/api/state?season=${encodeURIComponent(season)}`).then(r => { if (!r.ok) throw new Error(`season ${season}: ${r.status}`); return r.json(); });
    stop();
    S.game = data; S.pending = null; S.selected = null; $('counties').classList.remove('dim');
    applyLeague();
    S.owner = data.initial.slice(); S.step = 0;
    paintAll();
    goTo(data.steps.length, { animate: false });
  }
  function fillSeasons() {
    const sel = $('season');
    const list = S.game.seasons || [S.game.season];
    sel.innerHTML = list.map(x => `<option value="${esc(x)}"${x === S.game.season ? ' selected' : ''}>${esc(x)}</option>`).join('');
    sel.hidden = list.length < 2;
    if (!sel.dataset.bound) {
      sel.dataset.bound = '1';
      sel.addEventListener('change', () => loadSeason(sel.value).catch(e => { console.error(e); sel.value = S.game.season; }));
    }
  }

  // ---------- svg construction ----------
  function buildSvg() {
    const svg = $('map');
    svg.innerHTML = '';
    svg.setAttribute('viewBox', `0 0 ${S.map.width} ${S.map.height}`);
    const gC = el('g', { id: 'counties' }, svg);
    S.paths = S.map.counties.map((c, i) => {
      const p = el('path', { class: 'county', d: c.d, 'data-i': i }, gC);
      return p;
    });
    const gS = el('g', { id: 'states' }, svg);
    for (const st of S.map.states) el('path', { class: 'state', d: st.d }, gS);
    el('g', { id: 'fx' }, svg);
    el('g', { id: 'seats' }, svg);
    el('g', { id: 'labels' }, svg);

    // tooltip
    const tip = $('tip');
    gC.addEventListener('mousemove', (e) => {
      const i = e.target.dataset?.i;
      if (i === undefined) { tip.hidden = true; return; }
      const c = S.map.counties[i], t = S.game.teams[S.owner[i]];
      const home = S.game.teams.filter(x => x.home === +i).map(x => x.name);
      tip.innerHTML = `<b>${esc(c.name)}, ${FIPS[c.state] || c.state}</b>` +
        `<span class="sw" style="display:inline-block;width:9px;height:9px;border-radius:2px;background:${t.fill};margin-right:5px"></span>${esc(t.name)}` +
        (home.length ? `<div class="muted">home of ${esc(home.join(', '))}</div>` : '');
      tip.hidden = false;
      const r = $('mapwrap').getBoundingClientRect();
      tip.style.left = (e.clientX - r.left + 14) + 'px';
      tip.style.top = (e.clientY - r.top + 14) + 'px';
    });
    gC.addEventListener('mouseleave', () => { tip.hidden = true; });
    gC.addEventListener('click', (e) => {
      const i = e.target.dataset?.i;
      if (i !== undefined) select(S.owner[i]);
    });
  }

  function applyLeague() {
    const g = S.game;
    $('title').childNodes[0].textContent = `${g.league.name} ${g.season} Imperialism Map `;
    document.title = `${g.league.name} ${g.season} Imperialism Map`;
    fillSeasons();
    $('dl').href = `/map.svg?season=${encodeURIComponent(g.season)}`;
    $('subtitle').textContent = g.league.description || `${g.teams.length} teams · ${S.map.counties.length} counties · beat a team, take its land`;
    $('sample').hidden = !g.sample;
    $('counties-total').textContent = `${S.map.counties.length} counties`;

    const gSeat = $('seats'); gSeat.innerHTML = '';
    $('labels').innerHTML = '';
    S.labels = g.teams.map((t) => {
      el('circle', { class: 'seat', cx: t.x.toFixed(1), cy: t.y.toFixed(1) }, gSeat);
      return []; // label pool per team, grown on demand (one label per connected region)
    });

    const ol = $('standings'); ol.innerHTML = '';
    S.rows = g.teams.map((t, i) => {
      const li = document.createElement('li');
      li.innerHTML = `<span class="rank"></span><span class="sw" style="background:${t.color}">${esc(t.abbr)}</span>` +
        `<span class="name" title="${esc(t.name)}">${esc(t.name)}</span><span class="count"></span><div class="bar" style="background:${t.fill}"></div>`;
      li.addEventListener('click', () => select(i));
      ol.appendChild(li);
      return li;
    });
    $('slider').max = g.steps.length;
  }

  // ---------- stepping ----------
  function paint(i) {
    S.paths[i].style.fill = S.game.teams[S.owner[i]].fill;
  }
  function paintAll() {
    const gC = $('counties');
    gC.classList.add('instant');
    S.paths.forEach((_, i) => paint(i));
    requestAnimationFrame(() => gC.classList.remove('instant'));
  }

  function forward(idx, fx) {
    const s = S.game.steps[idx];
    for (const c of s.transfers) { S.owner[c] = s.winner; paint(c); }
    if (fx && s.transfers.length) effects(s, true);
  }
  function backward(idx, fx) {
    const s = S.game.steps[idx];
    for (const c of s.transfers) { S.owner[c] = s.loser; paint(c); }
    if (fx && s.transfers.length) effects(s, false);
  }

  // Steps where nothing could change hands (ties, landless losers) are kept in the history and
  // on the slider, but playback and the arrow keys jump straight over them.
  function moved(i) { return S.game.steps[i].transfers.length > 0; }
  function nextKey(step) {
    const steps = S.game.steps;
    for (let i = step; i < steps.length; i++) if (moved(i)) return i + 1;
    return steps.length;
  }
  function prevKey(step) {
    for (let i = step - 2; i >= 0; i--) if (moved(i)) return i + 1;
    return 0;
  }

  function goTo(target, { animate = true } = {}) {
    const n = S.game.steps.length;
    target = Math.max(0, Math.min(n, target));
    const gC = $('counties');
    let crossed = 0;
    for (let i = Math.min(S.step, target); i < Math.max(S.step, target); i++) if (moved(i)) crossed++;
    const fx = animate && crossed <= 1;
    if (!fx) gC.classList.add('instant');
    while (S.step < target) { forward(S.step, fx); S.step++; }
    while (S.step > target) { S.step--; backward(S.step, fx); }
    if (!fx) requestAnimationFrame(() => gC.classList.remove('instant'));
    render();
  }

  function render() {
    const g = S.game, n = g.steps.length;
    $('slider').value = S.step;
    $('stepinfo').textContent = `step ${S.step} / ${n}`;
    setHash();
    $('b-first').disabled = $('b-prev').disabled = S.step === 0;
    $('b-next').disabled = $('b-last').disabled = S.step === n;
    if (!S.playing) {
      const atEnd = S.step === n && n > 0;
      $('b-play').textContent = atEnd ? '↻' : '▶';
      $('b-play').title = atEnd ? 'Replay from the opening map (space)' : 'Play / pause (space)';
    }

    // counts & areas
    S.counts = new Array(g.teams.length).fill(0);
    S.areas = new Array(g.teams.length).fill(0);
    S.map.counties.forEach((c, i) => {
      const o = S.owner[i];
      S.counts[o]++; S.areas[o] += c.area;
    });
    placeLabels();

    // event panel
    const step = S.step ? g.steps[S.step - 1] : null;
    if (!step) {
      $('ev-label').textContent = 'Opening map';
      $('ev-main').textContent = 'Every county starts with the nearest team.';
      $('ev-note').textContent = n ? 'Step forward to replay the season.' : 'No results yet.';
    } else {
      const w = g.teams[step.winner], l = g.teams[step.loser];
      const score = step.score ? ` ${step.score[0]}–${step.score[1]}` : '';
      $('ev-label').textContent = [step.label, step.date].filter(Boolean).join(' · ') || `Game ${step.i}`;
      $('ev-main').innerHTML = step.tie
        ? `<span class="sw" style="background:${w.fill}"></span>${esc(w.name)} tied <span class="sw" style="background:${l.fill}"></span>${esc(l.name)}${score}`
        : `<span class="sw" style="background:${w.fill}"></span>${esc(w.name)} beat <span class="sw" style="background:${l.fill}"></span>${esc(l.name)}${score}`;
      const k = step.transfers.length;
      $('ev-note').textContent = step.tie ? 'Nothing changes hands.' :
        k ? `${w.name} took ${k} ${k === 1 ? 'county' : 'counties'} from ${l.name}.${step.note ? ' ' + step.note : ''}`
          : `${l.name} had no land left to lose.${step.note ? ' ' + step.note : ''}`;
    }

    // standings
    const order = g.teams.map((_, i) => i).sort((a, b) => S.counts[b] - S.counts[a] || S.areas[b] - S.areas[a]);
    const total = S.map.counties.length;
    const delta = new Array(g.teams.length).fill(0);
    if (step && !step.tie) { delta[step.winner] = step.transfers.length; delta[step.loser] = -step.transfers.length; }
    order.forEach((ti, rank) => {
      const li = S.rows[ti];
      li.style.transform = `translateY(${rank * 32}px)`;
      li.querySelector('.rank').textContent = rank + 1;
      const d = delta[ti];
      li.querySelector('.count').innerHTML = `${S.counts[ti]}` + (d ? `<span class="delta ${d > 0 ? 'up' : 'down'}">${d > 0 ? '+' : '−'}${Math.abs(d)}</span>` : '');
      li.querySelector('.bar').style.width = (100 * S.counts[ti] / total) + '%';
      li.classList.toggle('dead', S.counts[ti] === 0);
    });
    $('standings').style.height = (order.length * 32 + 8) + 'px';
    applyLive();
  }

  // ---------- labels: one per connected region ----------
  const MIN_LABEL_AREA = 150; // map px^2; smaller regions are labelled only if they are a team's largest
  function regions() {
    const { counties, neighbors } = S.map;
    const seen = new Uint8Array(counties.length);
    const out = [];
    for (let start = 0; start < counties.length; start++) {
      if (seen[start]) continue;
      const team = S.owner[start];
      const stack = [start]; seen[start] = 1;
      let area = 0, sx = 0, sy = 0; const members = [];
      while (stack.length) {
        const c = stack.pop(); members.push(c);
        const k = counties[c]; area += k.area; sx += k.x * k.area; sy += k.y * k.area;
        for (const n of neighbors[c]) if (!seen[n] && S.owner[n] === team) { seen[n] = 1; stack.push(n); }
      }
      const cx = area ? sx / area : counties[start].x, cy = area ? sy / area : counties[start].y;
      // Anchor on an owned county so the label never floats over someone else's land.
      let best = members[0], bd = Infinity;
      for (const c of members) { const d = (counties[c].x - cx) ** 2 + (counties[c].y - cy) ** 2; if (d < bd) { bd = d; best = c; } }
      out.push({ team, area, x: counties[best].x, y: counties[best].y });
    }
    return out;
  }
  function labelFor(ti, k) {
    const pool = S.labels[ti];
    if (!pool[k]) {
      const t = S.game.teams[ti];
      const grp = el('g', { class: 'label hidden', transform: `translate(${t.x},${t.y})` }, $('labels'));
      const tx = el('text', { 'font-size': 9, y: 3 }, grp);
      tx.textContent = t.abbr;
      grp.addEventListener('click', () => select(ti));
      pool[k] = { g: grp, t: tx };
    }
    return pool[k];
  }
  function placeLabels() {
    const byTeam = S.game.teams.map(() => []);
    for (const r of regions()) byTeam[r.team].push(r);
    byTeam.forEach((list, ti) => {
      list.sort((a, b) => b.area - a.area);
      let k = 0;
      list.forEach((r, idx) => {
        if (idx > 0 && r.area < MIN_LABEL_AREA) return;
        const L = labelFor(ti, k++);
        L.g.classList.remove('hidden');
        L.g.setAttribute('transform', `translate(${r.x.toFixed(1)},${r.y.toFixed(1)})`);
        L.t.setAttribute('font-size', Math.min(26, 6 + Math.sqrt(r.area / 400)).toFixed(1));
      });
      for (; k < S.labels[ti].length; k++) S.labels[ti][k].g.classList.add('hidden');
    });
  }

  // ---------- svg animations ----------
  function effects(step, fwd) {
    const fx = $('fx');
    const w = S.game.teams[step.winner], l = S.game.teams[step.loser];
    const cls = fwd ? 'taken' : 'lost';
    for (const c of step.transfers) {
      const p = S.paths[c];
      p.classList.remove('taken', 'lost');
      void p.offsetWidth; // restart animation
      p.classList.add(cls);
    }
    if (step.tie) {
      ring(fx, w.x, w.y, '#fff', 14);
      ring(fx, l.x, l.y, '#fff', 14);
      return;
    }
    const from = fwd ? w : l, to = fwd ? l : w;
    // Strike: a curved bolt from the attacker's seat to the victim's seat, drawn with SMIL.
    const dx = to.x - from.x, dy = to.y - from.y;
    const mx = (from.x + to.x) / 2 - dy * 0.22, my = (from.y + to.y) / 2 + dx * 0.22;
    const path = el('path', {
      class: 'strike', d: `M${from.x},${from.y} Q${mx},${my} ${to.x},${to.y}`,
      stroke: fwd ? (w.fill !== w.color ? w.color2 : (w.color2 && w.color2 !== '#ffffff' ? w.color2 : '#ffffff')) : '#9aa6b2',
      pathLength: 1, 'stroke-dasharray': '1 1', 'stroke-dashoffset': 1,
    }, fx);
    el('animate', { attributeName: 'stroke-dashoffset', from: 1, to: 0, dur: '0.55s', fill: 'freeze', calcMode: 'spline', keySplines: '.2 .7 .3 1' }, path);
    el('animate', { attributeName: 'opacity', from: 1, to: 0, begin: '0.8s', dur: '0.5s', fill: 'freeze' }, path);
    const ringColor = fwd ? w.fill : l.fill;
    setTimeout(() => ring(fx, to.x, to.y, ringColor, step.transfers.length ? 18 + Math.min(40, Math.sqrt(step.transfers.length) * 6) : 10), 450);
    ring(fx, from.x, from.y, '#fff', 8);
    setTimeout(() => path.remove(), 1500);
  }

  function ring(parent, x, y, color, r) {
    const c = el('circle', { class: 'ring', cx: x, cy: y, r: 1, stroke: color }, parent);
    el('animate', { attributeName: 'r', from: 1, to: r, dur: '0.9s', fill: 'freeze', calcMode: 'spline', keySplines: '.1 .8 .3 1' }, c);
    el('animate', { attributeName: 'stroke-opacity', from: 1, to: 0, dur: '0.9s', fill: 'freeze' }, c);
    el('animate', { attributeName: 'stroke-width', from: 3, to: 0.5, dur: '0.9s', fill: 'freeze' }, c);
    setTimeout(() => c.remove(), 1000);
  }

  // ---------- selection ----------
  function select(i) {
    const gC = $('counties');
    if (S.selected === i) { S.selected = null; gC.classList.remove('dim'); }
    else { S.selected = i; gC.classList.add('dim'); }
    S.paths.forEach((p, ci) => p.classList.toggle('sel', S.selected !== null && S.owner[ci] === S.selected));
    S.rows.forEach((r, ti) => r.classList.toggle('sel', ti === S.selected));
  }
  function refreshSelection() {
    if (S.selected === null) return;
    S.paths.forEach((p, ci) => p.classList.toggle('sel', S.owner[ci] === S.selected));
  }

  // ---------- controls ----------
  function bindControls() {
    // Buttons drop focus after a click so the space bar always means play/pause and never
    // re-activates the last button pressed (which made "space" after ⏮ jump back to the start).
    const bind = (id, fn) => { $(id).addEventListener('click', (e) => { fn(); e.currentTarget.blur(); }); };
    bind('b-first', () => { stop(); goTo(0); });
    bind('b-prev', () => { stop(); goTo(prevKey(S.step)); });
    bind('b-next', () => { stop(); goTo(nextKey(S.step)); });
    bind('b-last', () => { stop(); goTo(S.game.steps.length); });
    bind('b-play', () => (S.playing ? stop() : play()));
    $('slider').oninput = (e) => { const v = +e.target.value; stop(); goTo(v); };
    $('slider').addEventListener('change', (e) => e.target.blur());
    $('newresults').onclick = () => { applyPending(); goTo(S.game.steps.length, { animate: false }); };
    document.addEventListener('keydown', (e) => {
      if (e.target.tagName === 'SELECT' || (e.target.tagName === 'INPUT' && e.key !== ' ')) return;
      if (e.key === 'ArrowRight') { stop(); goTo(nextKey(S.step)); }
      else if (e.key === 'ArrowLeft') { stop(); goTo(prevKey(S.step)); }
      else if (e.key === 'Home') { stop(); goTo(0); }
      else if (e.key === 'End') { stop(); goTo(S.game.steps.length); }
      else if (e.key === ' ') { e.preventDefault(); S.playing ? stop() : play(); }
      else if (e.key === 'Escape' && S.selected !== null) select(S.selected);
    });
    document.addEventListener('keyup', (e) => { if (e.key === ' ' && e.target.tagName === 'BUTTON') e.preventDefault(); });
    const obs = new MutationObserver(refreshSelection);
    obs.observe($('counties'), { attributes: true, subtree: true, attributeFilter: ['style'] });
  }
  function play() {
    if (S.step >= S.game.steps.length) goTo(0, { animate: false });
    S.playing = true; $('b-play').classList.add('playing'); $('b-play').textContent = '❚❚';
    tick();
  }
  function tick() {
    if (!S.playing) return;
    if (S.step >= S.game.steps.length) { stop(); return; }
    goTo(nextKey(S.step));
    S.timer = setTimeout(tick, +$('speed').value);
  }
  function stop() {
    S.playing = false; clearTimeout(S.timer);
    $('b-play').classList.remove('playing'); $('b-play').textContent = '▶';
    render();
  }

  // ---------- live updates (SSE) ----------
  function connectLive() {
    const live = $('live');
    const es = new EventSource('/api/events');
    es.onopen = () => { live.textContent = 'live'; live.className = 'badge live'; };
    es.onerror = () => { live.textContent = 'reconnecting'; live.className = 'badge off'; };
    es.onmessage = async (e) => {
      const msg = JSON.parse(e.data);
      if (msg.type === 'hello') {
        const snap = await fetch('/api/live').then(r => r.ok ? r.json() : null).catch(() => null);
        if (snap) setLive(snap);
      } else if (msg.type === 'live') {
        setLive(msg);
      } else if (msg.type === 'update') {
        // Any change reloads whichever season is on screen (season files or league.toml may have changed).
        const fresh = await fetch(`/api/state?season=${encodeURIComponent(S.game.season)}`).then(r => r.ok ? r.json() : null);
        if (fresh) onUpdate(fresh);
      }
    };
  }

  // ---------- games in progress ----------
  // The server polls the scoreboard while games are on and pushes {season, games:[{id,label,detail,teams:[idA,idB],score:[a,b]}]}.
  // At the latest step, every county of a trailing team slowly alternates between its own color and the
  // leader's: that is the land about to change hands if the score holds. Ties and landless trailers show
  // only in the panel.
  function setLive(snap) {
    S.liveSeason = snap.season;
    S.live = (snap.games || []).map(g => ({ ...g, idx: g.teams.map(id => S.game.teams.findIndex(t => t.id === id)) }));
    applyLive();
  }
  function liveGames() {
    if (S.liveSeason !== S.game.season) return [];
    return S.live.filter(g => g.idx[0] >= 0 && g.idx[1] >= 0);
  }
  function applyLive() {
    for (const c of S.contested) {
      const p = S.paths[c];
      p.classList.remove('contested'); p.style.removeProperty('--own'); p.style.removeProperty('--to');
    }
    S.contested = [];
    const games = liveGames();
    const atEnd = S.step === S.game.steps.length && !S.playing;
    const badge = $('live');
    if (badge.classList.contains('live')) badge.textContent = games.length ? `live · ${games.length} in progress` : 'live';
    renderLivePanel(games, atEnd);
    if (!games.length || !atEnd) return;
    const target = new Array(S.game.teams.length).fill(-1); // trailer -> leader
    for (const g of games) {
      if (g.score[0] === g.score[1]) continue;
      const [l, t] = g.score[0] > g.score[1] ? g.idx : [g.idx[1], g.idx[0]];
      target[t] = l;
    }
    const T = S.game.teams;
    S.owner.forEach((o, i) => {
      const l = target[o];
      if (l < 0) return;
      const p = S.paths[i];
      p.style.setProperty('--own', T[o].fill); p.style.setProperty('--to', T[l].fill);
      p.classList.add('contested');
      S.contested.push(i);
    });
  }
  function renderLivePanel(games, atEnd) {
    const box = $('livebox');
    box.hidden = !games.length;
    if (!games.length) return;
    const T = S.game.teams;
    $('livelist').innerHTML = games.map(g => {
      const [a, b] = g.idx, [sa, sb] = g.score;
      const sw = (t) => `<span class="sw" style="background:${T[t].fill}"></span>`;
      const side = (t, sc, lead) => `${sw(t)}<span class="${lead ? 'lead' : ''}">${esc(T[t].abbr)} ${sc}</span>`;
      let risk;
      if (sa === sb) risk = 'Tied: nothing would change hands.';
      else {
        const [l, t] = sa > sb ? [a, b] : [b, a];
        const k = S.counts[t];
        risk = k ? `<b>${esc(T[t].name)}</b> would lose ${k} ${k === 1 ? 'county' : 'counties'} to ${esc(T[l].name)}${atEnd ? '' : ' (shown at the latest step)'}.`
                 : `${esc(T[t].name)} has no land to lose.`;
      }
      return `<div class="livegame"><div class="score">${side(a, sa, sa > sb)} – ${side(b, sb, sb > sa)}</div>` +
        `<div class="clock">${esc(g.detail || g.label)}</div><div class="risk">${risk}</div></div>`;
    }).join('');
  }

  function sameTeams(a, b) {
    return a.teams.length === b.teams.length && a.teams.every((t, i) => t.id === b.teams[i].id && t.fill === b.teams[i].fill && t.x === b.teams[i].x);
  }
  function samePrefix(a, b) {
    return a.steps.every((s, i) => {
      const o = b.steps[i];
      return o && o.winner === s.winner && o.loser === s.loser && o.tie === s.tie && o.transfers.length === s.transfers.length;
    });
  }

  function onUpdate(fresh) {
    const old = S.game;
    const extension = fresh.season === old.season && sameTeams(old, fresh) && fresh.steps.length >= old.steps.length && samePrefix(old, fresh);
    if (!extension) {
      // History or league changed: rebuild from scratch, keep the viewer's position.
      const keep = S.step;
      S.game = fresh; S.pending = null;
      applyLeague();
      S.owner = fresh.initial.slice(); S.step = 0;
      paintAll();
      goTo(Math.min(keep, fresh.steps.length), { animate: false });
      return;
    }
    const atEnd = S.step === old.steps.length;
    S.game = fresh; $('slider').max = fresh.steps.length; fillSeasons();
    $('sample').hidden = !fresh.sample;
    if (atEnd && !S.playing) {
      // Walk through the new results one at a time with full animation.
      const walk = () => {
        if (S.step < S.game.steps.length) { goTo(nextKey(S.step)); setTimeout(walk, 1400); }
      };
      walk();
    } else {
      const n = fresh.steps.length - S.step;
      const b = $('newresults');
      b.textContent = `${n} new ${n === 1 ? 'result' : 'results'} → jump to live`;
      b.hidden = false;
      render();
    }
  }
  function applyPending() { $('newresults').hidden = true; }

  // Hook for tests and external scripts (e.g. feeding a static export live scores): same payload as /api/live.
  window.imperialism = { setLive: (snap) => { setLive(snap); return S.contested.length; } };

  // ---------- bottom sheet (narrow screens) ----------
  // The sheet's collapsed height is everything above the standings list; drag the top
  // of the sheet (grip, result, standings header) to slide it, or tap to toggle.
  const narrow = matchMedia('(max-width: 900px)');
  function bindSheet() {
    const side = $('side'), grip = $('grip'), list = $('standings');
    // Set on #main so both the sheet and the map's bottom padding see it.
    const ro = new ResizeObserver(() => $('main').style.setProperty('--peek', list.offsetTop + 'px'));
    for (const n of [grip, $('event'), $('livebox'), side.querySelector('.standings-hdr')]) ro.observe(n);
    const setOpen = (open) => {
      side.classList.toggle('open', open);
      grip.setAttribute('aria-expanded', open);
      grip.setAttribute('aria-label', open ? 'Hide standings' : 'Show standings');
    };
    grip.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); e.stopPropagation(); setOpen(!side.classList.contains('open')); }
    });
    let drag = null;
    side.addEventListener('pointerdown', (e) => {
      if (!narrow.matches || list.contains(e.target) || e.target.closest('a, button, select')) return;
      const r = side.getBoundingClientRect();
      drag = { id: e.pointerId, y0: e.clientY, t0: e.timeStamp, open: side.classList.contains('open'),
               closed: r.height - list.offsetTop, dy: 0 };
      side.setPointerCapture(e.pointerId);
      side.classList.add('dragging');
    });
    side.addEventListener('pointermove', (e) => {
      if (!drag || e.pointerId !== drag.id) return;
      drag.dy = e.clientY - drag.y0;
      const y = Math.min(drag.closed, Math.max(0, (drag.open ? 0 : drag.closed) + drag.dy));
      side.style.transform = `translateY(${y}px)`;
    });
    const end = (e) => {
      if (!drag || e.pointerId !== drag.id) return;
      const { dy, open, t0 } = drag; drag = null;
      side.classList.remove('dragging');
      side.style.transform = '';
      const fling = Math.abs(dy) / Math.max(1, e.timeStamp - t0) > 0.4;
      if (Math.abs(dy) < 8) setOpen(!open); // a tap
      else if (fling || Math.abs(dy) > 60) setOpen(dy < 0);
      else setOpen(open);
    };
    side.addEventListener('pointerup', end);
    side.addEventListener('pointercancel', end);
    // Picking a team on a phone means "show me its empire": drop the sheet so the map shows.
    list.addEventListener('click', () => { if (narrow.matches) setTimeout(() => setOpen(false), 150); });
  }

  function esc(s) { return String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c])); }

  boot().catch((e) => {
    document.body.innerHTML = `<pre style="padding:20px;color:#f87171">Failed to load: ${esc(e.message || e)}</pre>`;
    console.error(e);
  });
})();
