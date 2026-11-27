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
  };

  // ---------- boot ----------
  async function boot() {
    const [map, game] = await Promise.all([
      fetch('/api/map').then(r => r.json()),
      fetch('/api/state').then(r => r.json()),
    ]);
    S.map = map; S.game = game;
    buildSvg();
    applyLeague();
    const target = hashStep() ?? game.steps.length;
    S.owner = game.initial.slice();
    S.step = 0;
    paintAll();
    goTo(target, { animate: false });
    connectLive();
    bindControls();
  }

  function hashStep() {
    const m = location.hash.match(/step=(\d+)/);
    return m ? +m[1] : null;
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
    $('title').textContent = `${g.league.name} ${g.league.season} Imperialism Map`.trim();
    document.title = `${g.league.name} Imperialism Map`;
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
    for (const [c, , to] of s.transfers) { S.owner[c] = to; paint(c); }
    if (fx) effects(s, true);
  }
  function backward(idx, fx) {
    const s = S.game.steps[idx];
    for (const [c, from] of s.transfers) { S.owner[c] = from; paint(c); }
    if (fx) effects(s, false);
  }

  function goTo(target, { animate = true } = {}) {
    const n = S.game.steps.length;
    target = Math.max(0, Math.min(n, target));
    const dist = Math.abs(target - S.step);
    const gC = $('counties');
    const fx = animate && dist === 1;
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
    history.replaceState(null, '', S.step === n ? location.pathname : `#step=${S.step}`);
    $('b-first').disabled = $('b-prev').disabled = S.step === 0;
    $('b-next').disabled = $('b-last').disabled = S.step === n;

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
    for (const [c] of step.transfers) {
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
    $('b-first').onclick = () => { stop(); goTo(0); };
    $('b-prev').onclick = () => { stop(); goTo(S.step - 1); };
    $('b-next').onclick = () => { stop(); goTo(S.step + 1); };
    $('b-last').onclick = () => { stop(); goTo(S.game.steps.length); };
    $('b-play').onclick = () => (S.playing ? stop() : play());
    $('slider').oninput = (e) => { stop(); goTo(+e.target.value); };
    $('newresults').onclick = () => { applyPending(); goTo(S.game.steps.length, { animate: false }); };
    document.addEventListener('keydown', (e) => {
      if (e.target.tagName === 'SELECT' || e.target.tagName === 'INPUT') return;
      if (e.key === 'ArrowRight') { stop(); goTo(S.step + 1); }
      else if (e.key === 'ArrowLeft') { stop(); goTo(S.step - 1); }
      else if (e.key === 'Home') { stop(); goTo(0); }
      else if (e.key === 'End') { stop(); goTo(S.game.steps.length); }
      else if (e.key === ' ') { e.preventDefault(); S.playing ? stop() : play(); }
      else if (e.key === 'Escape' && S.selected !== null) select(S.selected);
    });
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
    goTo(S.step + 1);
    S.timer = setTimeout(tick, +$('speed').value);
  }
  function stop() {
    S.playing = false; clearTimeout(S.timer);
    $('b-play').classList.remove('playing'); $('b-play').textContent = '▶';
  }

  // ---------- live updates (SSE) ----------
  function connectLive() {
    const live = $('live');
    const es = new EventSource('/api/events');
    es.onopen = () => { live.textContent = 'live'; live.className = 'badge live'; };
    es.onerror = () => { live.textContent = 'reconnecting'; live.className = 'badge off'; };
    es.onmessage = async (e) => {
      const msg = JSON.parse(e.data);
      if (msg.type !== 'update') return;
      const fresh = await fetch('/api/state').then(r => r.json());
      onUpdate(fresh);
    };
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
    const extension = sameTeams(old, fresh) && fresh.steps.length >= old.steps.length && samePrefix(old, fresh);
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
    S.game = fresh; $('slider').max = fresh.steps.length;
    $('sample').hidden = !fresh.sample;
    if (atEnd && !S.playing) {
      // Walk through the new results one at a time with full animation.
      const walk = () => {
        if (S.step < S.game.steps.length) { goTo(S.step + 1); setTimeout(walk, 1400); }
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

  function esc(s) { return String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c])); }

  boot().catch((e) => {
    document.body.innerHTML = `<pre style="padding:20px;color:#f87171">Failed to load: ${esc(e.message || e)}</pre>`;
    console.error(e);
  });
})();
