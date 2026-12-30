'use strict';
// Every message carries the whole picture, so there is only one thing to draw
// and nothing can arrive out of order. Names come from the network, so text is
// only ever set with textContent.

const $ = id => document.getElementById(id);
const SVG = 'http://www.w3.org/2000/svg';
const STALE_AFTER = 6000;

let picture = null;      // the last snapshot
let heardAt = 0;         // when it arrived, by this browser's clock
let open = null;         // id of the device in the dialog
let target = null;       // the address the dialog pings
const marks = new Map(); // id -> { button, tag }
const rows = new Map();  // id -> button in the list

function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  Object.assign(node, props);
  node.append(...children);
  return node;
}

function svg(tag, attrs, text) {
  const node = document.createElementNS(SVG, tag);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
  if (text !== undefined) node.textContent = text;
  return node;
}

const has = v => v !== null && v !== undefined;
const ms = v => !has(v) ? 'not measured' : v < 1 ? '<1 ms' : (v < 10 ? v.toFixed(1) : Math.round(v)) + ' ms';
const clock = t => new Date(t).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });

function ago(then, now) {
  const s = Math.max(0, Math.round((now - then) / 1000));
  if (s < 5) return 'just now';
  if (s < 90) return s + ' s ago';
  if (s < 5400) return Math.round(s / 60) + ' min ago';
  return Math.round(s / 3600) + ' h ago';
}

function nameOf(d) {
  if (d.name) return d.name;
  if (d.kind === 'router') return 'Router';
  if (d.kind === 'laptop') return 'This laptop';
  return d.maker ? 'Unnamed, made by ' + d.maker : 'Unnamed device';
}

const statusWords = { here: 'here', quiet: 'not confirmed', left: 'gone' };

// ---- the chart ----

const BANDS = [
  { label: 'under 5 ms', r: 0.40 },
  { label: '5 to 20 ms', r: 0.60 },
  { label: 'over 20 ms', r: 0.80 },
  { label: 'no ping reply', r: 1.00 },
];
const bandOf = d => !has(d.rtt_ms) ? 3 : d.rtt_ms < 5 ? 0 : d.rtt_ms < 20 ? 1 : 2;

// Where each device goes. Angle follows the chart number, so a device stays put
// as others come and go; the ring follows its delay.
function layout(devices, width) {
  const small = width < 560;
  const others = devices.filter(d => d.kind !== 'router');
  const height = Math.max(small ? 440 : 560, Math.min(900, 360 + others.length * (small ? 10 : 6)));
  const cx = width / 2;
  const cy = height / 2 + 30;
  const rx = width / 2 - 22;
  const ry = height / 2 - 62;
  const slots = Math.max(1, others.reduce((n, d) => Math.max(n, d.num), 0) - 1);
  const order = [...others].sort((a, b) => a.num - b.num);
  const tight = slots > others.length * 2;
  // Radians kept clear each side of the top, for the route out and ring names.
  const gap = small ? 0.9 : 0.55;
  const spots = order.map((d, i) => {
    const slot = tight ? i : d.num - 2;
    const count = tight ? order.length : slots;
    const angle = -Math.PI / 2 + gap + (slot + 0.5) * (2 * Math.PI - 2 * gap) / count;
    const r = BANDS[bandOf(d)].r;
    return { d, x: cx + Math.cos(angle) * rx * r, y: cy + Math.sin(angle) * ry * r };
  });
  // Push overlapping marks apart.
  for (let pass = 0; pass < 60; pass++) {
    for (const a of spots) {
      for (const b of spots) {
        if (a === b) continue;
        const dx = b.x - a.x || 0.1;
        const dy = b.y - a.y || 0.1;
        const dist = Math.hypot(dx, dy);
        if (dist < 36) {
          const push = (36 - dist) / 2 / dist;
          a.x -= dx * push; a.y -= dy * push;
          b.x += dx * push; b.y += dy * push;
        }
      }
      const fromCentre = Math.hypot(a.x - cx, a.y - cy) || 1;
      if (fromCentre < 50) {
        a.x = cx + (a.x - cx) * 50 / fromCentre;
        a.y = cy + (a.y - cy) * 50 / fromCentre;
      }
      a.x = Math.min(width - 20, Math.max(20, a.x));
      a.y = Math.min(height - 22, Math.max(52, a.y));
    }
  }
  return { height, cx, cy, rx, ry, spots, small };
}

function drawSheet(at, width, s) {
  const lines = $('lines');
  lines.replaceChildren();
  lines.setAttribute('viewBox', `0 0 ${width} ${at.height}`);
  for (let i = BANDS.length - 1; i >= 0; i--) {
    lines.append(svg('ellipse', { cx: at.cx, cy: at.cy, rx: at.rx * BANDS[i].r, ry: at.ry * BANDS[i].r, class: i === 3 ? 'ring none' : 'ring' }));
  }
  lines.append(svg('circle', { cx: at.cx, cy: at.cy, r: 36, class: 'land' }));
  for (const spot of at.spots) {
    if (spot.d.status === 'here') lines.append(svg('line', { x1: at.cx, y1: at.cy, x2: spot.x, y2: spot.y, class: 'leader' }));
  }
  BANDS.forEach((band, i) => {
    // At the top, where no device is placed, beside the route out.
    lines.append(svg('text', { x: at.cx - 7, y: at.cy - at.ry * band.r - 3, class: 'ringname', 'text-anchor': 'end' }, band.label));
  });
  // The route out to sea.
  const net = s.internet;
  lines.append(svg('path', { d: `M ${at.cx} ${at.cy - 36} L ${at.cx} 32`, class: 'route ' + net.state }));
  const word = net.state === 'down' ? 'no answer' : net.state === 'unknown' ? 'measuring' : net.state === 'silent' ? 'ignores ping' : ms(net.median_ms);
  lines.append(svg('text', { x: at.cx + 8, y: 46, class: 'routename ' + net.state }, word));
}

function drawMarks(at, width, s) {
  const box = $('marks');
  if (!box.firstChild) box.append(el('div', { className: 'internet', textContent: 'The internet' }));
  const seen = new Set();
  const router = s.devices.find(d => d.kind === 'router');
  const spots = [...at.spots];
  if (router) spots.push({ d: router, x: at.cx, y: at.cy });
  spots.sort((a, b) => a.d.num - b.d.num);
  const named = !at.small && s.devices.length <= 40;
  const taken = [];

  for (const { d, x, y } of spots) {
    seen.add(d.id);
    let m = marks.get(d.id);
    if (!m) {
      const button = el('button', { type: 'button', className: 'mark' });
      button.dataset.id = d.id;
      const tag = el('span', { className: 'tag' });
      tag.setAttribute('aria-hidden', 'true');
      m = { button, tag, fresh: s.events.some(e => e.id === d.id && s.now - e.at < 8000) };
      marks.set(d.id, m);
      box.append(button, tag);
    }
    const { button, tag } = m;
    button.className = ['mark', d.status, d.kind, d.kind === 'router' ? s.router.state : '', m.fresh ? 'arrived' : ''].join(' ');
    button.textContent = d.num;
    const label = `${d.num}: ${nameOf(d)}, ${statusWords[d.status]}, ${d.kind === 'laptop' ? 'this laptop' : has(d.rtt_ms) ? 'answers in ' + ms(d.rtt_ms) : 'no ping reply'}`;
    button.setAttribute('aria-label', label);
    button.title = nameOf(d);
    button.style.left = x + 'px';
    button.style.top = y + 'px';

    // A name beside the mark, only where it does not collide.
    tag.textContent = d.kind === 'router' || !named ? '' : d.name || (d.kind === 'laptop' ? 'This laptop' : d.maker || '');
    tag.className = 'tag ' + d.status;
    tag.style.visibility = 'hidden';
    if (tag.textContent) {
      const w = tag.offsetWidth;
      const rightSide = x >= at.cx ? x + 22 + w < width : x - 22 - w < 0;
      const left = rightSide ? x + 20 : x - 20 - w;
      const hit = r => left < r.x + r.w && left + w > r.x && y - 9 < r.y + 18 && y + 9 > r.y;
      const overMark = spots.some(o => o.d.id !== d.id && left < o.x + 15 && left + w > o.x - 15 && Math.abs(o.y - y) < 20);
      if (!taken.some(hit) && !overMark && left >= 0 && left + w <= width) {
        taken.push({ x: left, y: y - 9, w });
        tag.style.left = left + 'px';
        tag.style.top = y + 'px';
        tag.style.visibility = 'visible';
      }
    }
  }
  for (const [id, m] of marks) {
    if (!seen.has(id)) {
      m.button.remove();
      m.tag.remove();
      marks.delete(id);
    }
  }
}

function drawChart(s) {
  const chart = $('chart');
  const width = chart.clientWidth;
  if (width < 200) return; // not laid out yet
  const at = layout(s.devices, width);
  chart.style.height = at.height + 'px';
  drawSheet(at, width, s);
  drawMarks(at, width, s);
}

// ---- health ----

// Delay against time, with a labelled scale. A lost ping is a magenta tick on
// the floor and a break in the line, and so is a pause in measuring.
function trace(health, now) {
  const W = 300, H = 76, left = 40, right = 296, top = 8, floor = 58, span = 120000;
  const values = health.samples.map(s => s[1]).filter(has);
  const peak = Math.max(0, ...values);
  const scale = [5, 10, 20, 50, 100, 200, 500, 1000, 2000].find(v => v >= peak) || Math.ceil(peak);
  const x = t => right - (now - t) / span * (right - left);
  const y = v => floor - v / scale * (floor - top);
  const chart = svg('svg', { viewBox: `0 0 ${W} ${H}`, class: 'trace', role: 'img' });
  chart.setAttribute('aria-label', values.length ? `Delay over the last two minutes, between ${ms(Math.min(...values))} and ${ms(peak)}` : 'No replies in the last two minutes');
  chart.append(
    svg('line', { x1: left, y1: floor, x2: right, y2: floor, class: 'axis' }),
    svg('line', { x1: left, y1: top, x2: right, y2: top, class: 'axis', 'stroke-dasharray': '2 4' }),
    svg('text', { x: left - 4, y: top + 3, 'text-anchor': 'end' }, scale + ' ms'),
    svg('text', { x: left - 4, y: floor + 3, 'text-anchor': 'end' }, '0'),
    svg('text', { x: left, y: H - 3 }, '2 min ago'),
    svg('text', { x: right, y: H - 3, 'text-anchor': 'end' }, 'now'),
  );
  let path = '', last = null;
  for (const [t, v] of health.samples) {
    if (now - t > span) continue;
    if (!has(v)) {
      chart.append(svg('line', { x1: x(t), y1: floor, x2: x(t), y2: floor - 8, class: 'lost' }));
      last = null;
      continue;
    }
    path += `${last !== null && t - last < 6000 ? 'L' : 'M'}${x(t).toFixed(1)} ${y(v).toFixed(1)}`;
    chart.append(svg('circle', { cx: x(t), cy: y(v), r: 1.2 }));
    last = t;
  }
  chart.append(svg('path', { d: path, class: 'line' }));
  return chart;
}

function figure(name, value, text) {
  return el('div', {}, el('dt', { textContent: name }), el('dd', { className: has(value) ? '' : 'none', textContent: has(value) ? text : 'not measured' }));
}

function drawGauge(id, h, now) {
  const figures = el('dl', { className: 'figures' },
    figure('delay, median', h.median_ms, ms(h.median_ms)),
    figure('jitter', h.jitter_ms, ms(h.jitter_ms)),
    figure('lost', h.loss_pct, has(h.loss_pct) ? Math.round(h.loss_pct) + ' %' : ''),
  );
  $(id).replaceChildren(el('p', { className: 'verdict ' + h.state, textContent: h.words }), figures, trace(h, now));
}

function drawDns(s) {
  const rows = s.dns.map(l => el('tr', {},
    el('th', {}, l.who + ' ', el('small', { className: 'plain', textContent: l.server })),
    el('td', { className: has(l.ms) ? '' : 'bad', textContent: has(l.ms) ? ms(l.ms) : l.note }),
  ));
  $('dns').replaceChildren(...(rows.length ? rows : [el('tr', {}, el('td', { textContent: 'Not measured yet.' }))]));
}

function radioRow(label, value) {
  return has(value) ? el('tr', {}, el('th', { textContent: label }), el('td', { textContent: value })) : '';
}

function drawWifi(wifi) {
  if (!wifi) return $('wifi').replaceChildren(el('p', { textContent: 'Reading...' }));
  const parts = [];
  const link = wifi.link;
  if (link) {
    parts.push(el('table', {},
      radioRow('Network', link.ssid),
      radioRow('Band', link.band),
      radioRow('Channel', link.channel),
      radioRow('Signal', link.signal),
      radioRow('Receiving at up to', has(link.rx_mbps) ? link.rx_mbps + ' Mbps' : null),
      radioRow('Sending at up to', has(link.tx_mbps) ? link.tx_mbps + ' Mbps' : null),
      radioRow('Standard', link.standard),
    ));
  }
  if (wifi.note) parts.push(el('p', { className: 'plain', textContent: wifi.note }));
  if (wifi.nearby.length) {
    const radios = [...wifi.nearby].sort((a, b) => (a.channel || 0) - (b.channel || 0));
    parts.push(el('h3', { className: 'plain', textContent: 'Access points it can hear' }), el('table', {}, ...radios.map(r => el('tr', {},
      el('th', { textContent: r.ssid || 'name hidden' }),
      el('td', { textContent: [has(r.channel) ? 'ch ' + r.channel : '', r.signal || ''].filter(Boolean).join(', ') }),
    ))));
  }
  if (wifi.nearby_note) parts.push(el('p', { className: 'plain', textContent: wifi.nearby_note }));
  $('wifi').replaceChildren(...parts);
}

function drawLog(events, devices) {
  const items = events.map(e => {
    const d = e.what && devices.find(d => d.id === e.id);
    return el('li', {}, el('time', { textContent: clock(e.at) }), d ? `${e.what}: ${nameOf(d)} (number ${d.num})` : e.text);
  });
  $('log').replaceChildren(...(items.length ? items : [el('li', { textContent: 'Nothing has come or gone since you opened it.' })]));
}

// ---- diagnosis and the DNS fix ----

// The key in the address the program opened. Without it, changes are refused.
const key = new URLSearchParams(location.hash.slice(1)).get('key') || '';
let diagnosisDrawn = '';
let choicesDrawn = '';
let chosen = null; // the choice the dialog is about
let told = null; // the program's last message, so it does not wipe a newer one

function post(path) {
  return fetch(path, { method: 'POST', headers: { 'X-Healer': '1', 'X-Healer-Key': key } })
    .then(async r => {
      if (!r.ok) throw new Error(await r.text());
      return r;
    });
}

const say = text => { $('fix-message').textContent = text; };
const fail = e => say(e instanceof TypeError ? 'The program did not answer. Is it still running?' : e.message);

function finding(f) {
  return el('li', { className: 'finding ' + f.confidence },
    el('h3', { textContent: f.title }),
    el('p', { textContent: f.evidence }),
    el('p', { className: 'plain' }, el('b', { textContent: f.confidence[0].toUpperCase() + f.confidence.slice(1) + ' confidence. ' }), f.why),
    el('p', { textContent: f.advice }),
  );
}

function drawDiagnosis(s) {
  const d = s.diagnosis;
  const now = JSON.stringify(d);
  if (now !== diagnosisDrawn) {
    diagnosisDrawn = now;
    const n = d.findings.length;
    // Never "all is well": only that what was measured is within its limit.
    $('verdict').textContent = n ? `${n} thing${n > 1 ? 's' : ''} to look at.`
      : d.ok.length ? 'Nothing measured is over its limit. See below for what was not checked.'
      : 'Nothing has been judged yet.';
    $('findings').replaceChildren(...d.findings.map(finding));
    for (const part of ['ok', 'unchecked']) {
      $(part).replaceChildren(...d[part].map(t => el('li', { textContent: t })));
    }
    $('ok-title').textContent = `Checked and within limits (${d.ok.length})`;
    $('unchecked-title').textContent = `Not checked, or cannot tell (${d.unchecked.length})`;
  }
  drawFix(s);
}

function drawFix(s) {
  const fix = s.fix;
  const wanted = s.diagnosis.findings.some(f => f.dns_fix);
  $('fix').hidden = !wanted && !fix.record && !fix.message;
  const blocked = fix.why_not || (key ? '' : 'To change settings from here, open the address printed in the terminal.');

  $('record').hidden = !fix.record;
  if (fix.record) {
    const r = fix.record;
    $('record-text').textContent = `Changed ${new Date(r.at).toLocaleString()} on ${r.adapter}: was ${r.before}, set to ${r.after}.`;
  }
  $('undo').disabled = fix.busy || !!blocked;

  $('choose').hidden = !wanted || !!fix.record;
  const list = JSON.stringify(fix.choices);
  if (list !== choicesDrawn) { // once, so that a tick is not lost
    choicesDrawn = list;
    $('choices').replaceChildren(...fix.choices.map((c, i) => el('label', {},
      el('input', { type: 'radio', name: 'dns', value: c.id, checked: i === 0 }),
      el('span', {}, el('b', { textContent: c.name }), ` ${c.servers}`, el('small', { textContent: c.note })),
    )));
  }
  $('plan').disabled = fix.busy || !!blocked;
  if (blocked && wanted) say(blocked);
  else if (fix.message && fix.message !== told) say(fix.message);
  told = fix.message;
}

$('plan').addEventListener('click', () => {
  chosen = document.querySelector('input[name=dns]:checked').value;
  say('Reading the current settings...');
  post('/fix/plan/' + chosen).then(r => r.json()).then(p => {
    say('');
    const facts = [['Adapter', p.adapter], ['DNS now', p.now], ['DNS after', p.new]];
    $('c-facts').replaceChildren(...facts.flatMap(([k, v]) => [el('dt', { textContent: k }), el('dd', { textContent: v })]));
    $('c-command').textContent = p.command;
    $('c-undo').textContent = p.undo_command;
    $('confirm').showModal();
  }).catch(fail);
});

$('c-cancel').addEventListener('click', () => $('confirm').close());
$('c-apply').addEventListener('click', () => {
  $('confirm').close();
  say('Asking for permission...');
  post('/fix/apply/' + chosen).catch(fail);
});
$('undo').addEventListener('click', () => {
  say('Undoing...');
  post('/fix/undo').catch(fail);
});

// ---- privacy and exposure ----

let privacyShown = null; // the time of the result on screen

function table(t) {
  const row = (cells, tag) => el('tr', {}, ...cells.map(c => el(tag, { textContent: c })));
  // Scrolls sideways by itself on a narrow screen.
  const box = el('div', { className: 'wide', tabIndex: 0 }, el('table', {}, el('thead', {}, row(t.head, 'th')), el('tbody', {}, ...t.rows.map(r => row(r, 'td')))));
  return el('div', {}, el('h3', { textContent: t.title }), box);
}

function showPrivacy(r, at) {
  const n = r.findings.length;
  $('privacy-result').hidden = false;
  $('privacy-verdict').textContent = `Checked at ${clock(at)}. ${n ? `${n} thing${n > 1 ? 's' : ''} to look at.` : 'Nothing found in what could be read.'}`;
  $('privacy-findings').replaceChildren(...r.findings.map(finding));
  $('privacy-tables').replaceChildren(...r.tables.map(table));
  for (const part of ['ok', 'unchecked']) {
    $('privacy-' + part).replaceChildren(...r[part].map(t => el('li', { textContent: t })));
  }
  $('privacy-ok-title').textContent = `Checked, nothing to report (${r.ok.length})`;
  $('privacy-unchecked-title').textContent = `Not measured (${r.unchecked.length})`;
}

function drawPrivacy(s) {
  $('privacy-run').disabled = !key || s.privacy_progress !== null;
  if (!key) $('privacy-message').textContent = 'To run this, open the address printed in the terminal.';
  else if (s.privacy_progress !== null) $('privacy-message').textContent = s.privacy_progress;
  if (s.privacy_at !== null && s.privacy_at !== privacyShown && key) {
    privacyShown = s.privacy_at;
    $('privacy-message').textContent = '';
    post('/privacy/show').then(r => r.json()).then(r => showPrivacy(r, s.privacy_at))
      .catch(e => { $('privacy-message').textContent = e.message; });
  }
}

$('privacy-run').addEventListener('click', () => {
  $('privacy-run').disabled = true;
  post('/privacy/run').catch(e => { $('privacy-message').textContent = e.message; });
});

// A button, not a link: a link would replace the key in the address.
$('skip').addEventListener('click', () => $('index').focus());

// ---- the list and the details ----

function drawList(s) {
  const list = $('list');
  const seen = new Set();
  for (const d of s.devices) {
    seen.add(d.id);
    let button = rows.get(d.id);
    if (!button) {
      button = el('button', { type: 'button' });
      button.dataset.id = d.id;
      rows.set(d.id, button);
      list.append(el('li', {}, button));
    }
    button.className = d.status;
    const role = d.kind === 'router' ? 'router' : d.kind === 'laptop' ? 'this laptop' : '';
    button.replaceChildren(
      el('span', { className: 'num', textContent: d.num }),
      el('span', {}, el('span', { className: 'name', textContent: nameOf(d) }), el('small', { textContent: [d.ip, role, d.status === 'here' ? '' : statusWords[d.status]].filter(Boolean).join(' · ') })),
      el('span', { textContent: d.kind === 'laptop' ? '' : has(d.rtt_ms) ? ms(d.rtt_ms) : 'silent' }),
    );
  }
  for (const [id, button] of rows) {
    if (!seen.has(id)) {
      button.parentElement.remove();
      rows.delete(id);
    }
  }
  const makers = $('makers');
  makers.hidden = s.makers > 0 || s.demo;
  $('makers-text').textContent = s.makers_note || 'Maker names need IEEE\'s public list (about 4 MB). Fetching it asks IEEE for one file and sends nothing about your network.';
}

function drawDetail() {
  if (!picture || !$('detail').open) return;
  drawPing();
  if (!open) return;
  const d = picture.devices.find(d => d.id === open);
  if (!d) {
    $('d-facts').replaceChildren(el('dt', { textContent: 'Status' }), el('dd', { textContent: 'No longer on the chart.' }));
    return;
  }
  const maker = d.private_mac ? 'Hidden: this device uses a private (made-up) address' : d.maker || (picture.makers ? 'Not in the list' : 'List not downloaded');
  const facts = [
    ['Status', statusWords[d.status] + (d.status === 'quiet' ? ': in the address table, but nothing has confirmed it lately' : '')],
    ['Role', d.kind === 'router' ? 'Your router' : d.kind === 'laptop' ? 'This laptop' : 'A device on your network'],
    ['Name', d.name ? `${d.name} (from ${d.name_from})` : 'It gave none'],
    ['Maker', maker],
    ['IP address', d.ip],
    ['MAC address', d.mac || 'not known'],
    ['Delay', has(d.rtt_ms) ? ms(d.rtt_ms) + (d.answered_last ? '' : ' (no reply to the last ping)') : 'not measured: it has not answered a ping'],
    ['First seen', `${clock(d.first_seen)}, ${ago(d.first_seen, picture.now)}`],
    ['Last seen', has(d.last_seen) ? `${clock(d.last_seen)}, ${ago(d.last_seen, picture.now)}` : 'never confirmed'],
  ];
  $('d-name').textContent = `${d.num}. ${nameOf(d)}`;
  $('d-facts').replaceChildren(...facts.flatMap(([k, v]) => [el('dt', { textContent: k }), el('dd', { textContent: v })]));
}

// Open the panel for a device on the chart, or for a typed address.
function pick(id, address) {
  open = id;
  target = address;
  const ping = picture.ping;
  if (ping && ping.running && ping.address !== address) stopPing();
  $('ping-message').textContent = key ? '' : 'To ping, open the address printed in the terminal.';
  if (!id) {
    $('d-name').textContent = address;
    $('d-facts').replaceChildren(el('dt', { textContent: 'On the chart' }), el('dd', { textContent: 'No' }));
  }
  drawPing(); // before opening, so the focus can land on an enabled button
  $('detail').showModal();
  drawDetail();
  $('ping-start').focus();
}

document.addEventListener('click', e => {
  const button = e.target.closest('button[data-id]');
  if (!button) return;
  const d = picture.devices.find(d => d.id === button.dataset.id);
  if (d) pick(d.id, d.ip);
});

// ---- ping on demand ----

function stopPing() {
  if (!key) return;
  if (picture.ping) picture.ping.running = false; // ahead of the next message
  post('/ping/stop').catch(() => {});
}

$('ping-start').addEventListener('click', () => {
  $('ping-message').textContent = 'Starting...';
  post('/ping/start/' + encodeURIComponent(target))
    .then(() => { $('ping-stop').disabled = false; $('ping-stop').focus(); })
    .catch(e => { $('ping-message').textContent = e.message; });
});
$('ping-stop').addEventListener('click', () => {
  stopPing();
  drawPing();
  $('ping-start').focus();
});
$('detail').addEventListener('close', () => {
  if (picture.ping && picture.ping.running) stopPing();
});

// A typed address is checked by the program, which starts the first ping.
$('ping-typed').addEventListener('submit', e => {
  e.preventDefault();
  const address = $('ping-address').value.trim();
  if (!key) return void ($('ping-refused').textContent = 'To ping, open the address printed in the terminal.');
  post('/ping/start/' + encodeURIComponent(address)).then(() => {
    $('ping-refused').textContent = '';
    const d = picture.devices.find(d => d.ip === address);
    picture.ping = null; // the next message brings the new run
    pick(d ? d.id : null, address);
  }).catch(e => { $('ping-refused').textContent = e.message; });
});

// Sixty slots, so the chart fills from the left. A lost ping is a magenta tick.
function pingChart(samples, limit) {
  const W = 300, H = 66, left = 40, right = 296, top = 8, floor = 58;
  const replies = samples.filter(has);
  const peak = Math.max(0, ...replies);
  const scale = [5, 10, 20, 50, 100, 200, 500, 1000, 2000].find(v => v >= peak) || Math.ceil(peak);
  const x = i => left + (i + 0.5) / limit * (right - left);
  const y = v => floor - v / scale * (floor - top);
  const chart = svg('svg', { viewBox: `0 0 ${W} ${H}`, class: 'trace', role: 'img' });
  chart.setAttribute('aria-label', `${replies.length} replies and ${samples.length - replies.length} lost`);
  chart.append(
    svg('line', { x1: left, y1: floor, x2: right, y2: floor, class: 'axis' }),
    svg('line', { x1: left, y1: top, x2: right, y2: top, class: 'axis', 'stroke-dasharray': '2 4' }),
    svg('text', { x: left - 4, y: top + 3, 'text-anchor': 'end' }, scale + ' ms'),
    svg('text', { x: left - 4, y: floor + 3, 'text-anchor': 'end' }, '0'),
  );
  let path = '', joined = false;
  samples.forEach((v, i) => {
    if (!has(v)) {
      chart.append(svg('line', { x1: x(i), y1: floor, x2: x(i), y2: top + 18, class: 'lost' }));
      joined = false;
      return;
    }
    path += `${joined ? 'L' : 'M'}${x(i).toFixed(1)} ${y(v).toFixed(1)}`;
    chart.append(svg('circle', { cx: x(i), cy: y(v), r: 1.6 }));
    joined = true;
  });
  chart.append(svg('path', { d: path, class: 'line' }));
  return chart;
}

// What silence means, with what else is known about the device.
function silence() {
  const d = picture.devices.find(d => d.ip === target);
  const seen = d && has(d.last_seen) ? ` The scan last confirmed it was on your network ${ago(d.last_seen, picture.now)}.` : '';
  return 'No reply: the device may block ping or be asleep.' + seen;
}

function drawPing() {
  const p = picture.ping && picture.ping.address === target ? picture.ping : null;
  $('ping-start').disabled = !key || (p !== null && p.running);
  $('ping-stop').disabled = !key || p === null || !p.running;
  $('ping-result').hidden = !p || !p.sent;
  if (!p) {
    if (key && $('ping-message').textContent !== 'Starting...') $('ping-message').textContent = '';
    return;
  }
  const last = p.sent ? p.samples[p.sent - 1] : undefined;
  const state = p.running ? '' : p.sent >= p.limit ? `Finished: ${p.limit} pings sent. ` : 'Stopped. ';
  const text = !p.sent ? (p.running ? 'Waiting for the first reply...' : state) : state + (last === null ? silence() : '');
  if ($('ping-message').textContent !== text) $('ping-message').textContent = text;
  const share = has(p.loss_pct) ? Math.round(p.loss_pct) + ' %' : '';
  $('ping-figures').replaceChildren(
    figure('sent / lost', p.sent, `${p.sent} / ${p.lost}`),
    figure('loss', p.loss_pct, share),
    figure('jitter', p.jitter_ms, ms(p.jitter_ms)),
    figure('lowest', p.min_ms, ms(p.min_ms)),
    figure('median', p.median_ms, ms(p.median_ms)),
    figure('highest', p.max_ms, ms(p.max_ms)),
  );
  $('ping-chart').replaceChildren(pingChart(p.samples, p.limit));
  const top = $('ping-replies').scrollTop;
  $('ping-replies').replaceChildren(...p.samples.map((v, i) =>
    el('li', { className: has(v) ? '' : 'bad', textContent: `${i + 1}: ${has(v) ? ms(v) : 'lost'}` })).reverse());
  $('ping-replies').scrollTop = top;
}

// Arrow keys step through the marks in chart order.
$('marks').addEventListener('keydown', e => {
  const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
  if (!step) return;
  const all = [...marks.values()].map(m => m.button).sort((a, b) => a.textContent - b.textContent);
  const i = all.indexOf(document.activeElement);
  if (i < 0) return;
  e.preventDefault();
  all[(i + step + all.length) % all.length].focus();
});

$('get-makers').addEventListener('click', () => {
  fetch('/makers', { method: 'POST', headers: { 'X-Healer': '1' } })
    .then(r => { if (!r.ok) throw new Error(r.status); })
    .catch(() => { $('makers-text').textContent = 'The program did not accept the request. Is it still running?'; });
});

// ---- the live stream ----

function draw() {
  const s = picture;
  $('headline').dataset.mood = s.mood;
  if ($('headline').textContent !== s.headline) $('headline').textContent = s.headline;
  $('demo').hidden = !s.demo;
  const n = s.network;
  const here = s.devices.filter(d => d.status === 'here').length;
  $('where').textContent = !n ? '' : s.swept_at === null ? 'Looking around...' : `${here} here on ${n.address}/${n.prefix}${n.swept > n.prefix ? `, only a /${n.swept} of it searched` : ''}`;
  drawDiagnosis(s);
  drawPrivacy(s);
  drawChart(s);
  drawGauge('router', s.router, s.now);
  drawGauge('internet', s.internet, s.now);
  drawDns(s);
  drawWifi(s.wifi);
  drawLog(s.events, s.devices);
  drawList(s);
  drawDetail();
}

// Old news must not look current.
function age() {
  if (!heardAt) return;
  const quiet = Date.now() - heardAt;
  const stale = quiet > STALE_AFTER;
  document.body.classList.toggle('stale', stale);
  $('age').textContent = stale ? `Out of date: nothing heard for ${Math.round(quiet / 1000)} s. Is the program still running?` : 'Live, as of ' + clock(picture.now);
  if (stale) {
    $('headline').textContent = 'This picture is old.';
    $('headline').dataset.mood = 'unknown';
  }
}

new EventSource('/events').onmessage = e => {
  picture = JSON.parse(e.data);
  heardAt = Date.now();
  draw();
  age();
};
setInterval(age, 1000);
addEventListener('resize', () => picture && drawChart(picture));
