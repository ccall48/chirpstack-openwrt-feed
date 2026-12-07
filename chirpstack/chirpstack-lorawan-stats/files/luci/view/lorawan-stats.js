'use strict';
'require view';
'require rpc';
'require uci';
'require poll';
'require dom';

const callGet = rpc.declare({
	object: 'lorawan-stats',
	method: 'get',
	params: ['instance', 'span'],
});

const SPANS = [
	[3600, _('1 hour')],
	[2 * 3600, _('2 hours')],
	[6 * 3600, _('6 hours')],
	[12 * 3600, _('12 hours')],
	[24 * 3600, _('24 hours')],
];

const HEAT_SCALES = [1, 5, 10, 25, 50, 100];

// Data-rate tables (LoRaWAN Regional Parameters), modulation key -> DR.
function drTables(region) {
	const r = (region || '').toUpperCase();
	const lora = (sfs, bw, first) => {
		const m = {};
		sfs.forEach((sf, i) => (m['SF' + sf + 'BW' + bw] = first + i));
		return m;
	};
	const sf12to7 = [12, 11, 10, 9, 8, 7];

	if (r.startsWith('US915')) {
		const up = lora([10, 9, 8, 7], 125, 0);
		up['SF8BW500'] = 4;
		return { up: up, down: lora(sf12to7, 500, 8) };
	}
	if (r.startsWith('AU915')) {
		const up = lora(sf12to7, 125, 0);
		up['SF8BW500'] = 6;
		return { up: up, down: lora(sf12to7, 500, 8) };
	}
	if (r.startsWith('ISM2400')) {
		const t = lora([12, 11, 10, 9, 8, 7, 6, 5], 812, 0);
		return { up: t, down: t };
	}

	const t = lora(sf12to7, 125, 0);
	if (r.startsWith('KR920')) {
		// DR0 - DR5 only.
	} else if (r.startsWith('IN865')) {
		t['FSK50'] = 7;
	} else if (r.startsWith('CN470')) {
		t['SF7BW500'] = 6;
	} else {
		// EU868, EU433, RU864, AS923, CN779.
		t['SF7BW250'] = 6;
		t['FSK50'] = 7;
	}
	return { up: t, down: t };
}

const UP_COLORS = ['#7b3fbf', '#5b5fd6', '#3b6fc4', '#2f9fd0', '#22a39a', '#2e9e5b', '#c2c934', '#e0a526'];
const DOWN_COLORS = ['#e4572e', '#c8344b', '#a12a5e', '#e88aa0', '#7a2e3b', '#3d1a24'];
const OTHER_COLORS = ['#8a8a8a', '#5f6b7a', '#a0896b', '#6b8a7a'];
const SNR_COLORS = ['#c62828', '#ef6c00', '#f0a030', '#d9d930', '#2fb0a0', '#3b8fd9', '#7b2d8e', '#f08aa0'];
const RSSI_COLORS = ['#c62828', '#e4572e', '#f0a030', '#1e9e4a', '#2fb0a0', '#3b8fd9', '#7b2d8e'];

const SVG_NS = 'http://www.w3.org/2000/svg';

function S(tag, attrs, children) {
	const el = document.createElementNS(SVG_NS, tag);
	for (const k in attrs || {}) el.setAttribute(k, attrs[k]);
	(children || []).forEach((c) => {
		if (c != null) el.appendChild(typeof c === 'string' ? document.createTextNode(c) : c);
	});
	return el;
}

// 24x24 stroke icons for the counter cards (drawn with currentColor).
const ICONS = {
	// Arrow down into a tray.
	rx: ['M12 3v11', 'M7.5 9.5L12 14l4.5-4.5', 'M4 15v4a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-4'],
	// Arrow up out of a tray.
	tx: ['M12 14V3', 'M7.5 7.5L12 3l4.5 4.5', 'M4 15v4a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-4'],
	// Stopwatch (airtime); the colour tells uplink from downlink.
	air: ['M10 2h4', 'M12 14V9.5', 'M18 7l1.5-1.5', 'M12 22a8 8 0 1 0 0-16 8 8 0 0 0 0 16z'],
	// Sensor with radio waves.
	active: ['M9 10h6v10H9z', 'M12 17h.01', 'M8.5 6.5a5 5 0 0 1 7 0', 'M6 4a8.5 8.5 0 0 1 12 0'],
	// Pulse.
	busy: ['M3 12h4l2.5-6 5 12 2.5-6h4'],
	// Clock with a history arrow.
	day: ['M3.5 12a8.5 8.5 0 1 0 2.5-6', 'M3 3v4h4', 'M12 7.5V12l3 2'],
	// Question mark in a circle (section help).
	help: ['M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z', 'M9.5 9.5a2.5 2.5 0 1 1 3.5 2.3c-.6.3-1 .9-1 1.6v.6', 'M12 17h.01'],
};

function svgIcon(name) {
	return S('svg', { viewBox: '0 0 24 24', fill: 'none', stroke: 'currentColor', 'stroke-width': 2, 'stroke-linecap': 'round', 'stroke-linejoin': 'round' },
		ICONS[name].map((d) => S('path', { d: d })));
}

function icon(name, color) {
	return E('span', { class: 'lws-icon', style: 'color:' + color }, [svgIcon(name)]);
}

function niceMax(v) {
	if (!(v > 0)) return 1;
	const exp = Math.pow(10, Math.floor(Math.log10(v)));
	const f = v / exp;
	// Divisible by 4 grid lines: 0.25, 0.5, 1, 1.5, 2, 2.5 (x exp)
	return [1, 2, 4, 6, 8, 10].find((v) => f <= v) * exp;
}

function fmtNum(v) {
	if (v >= 1e6) return (v / 1e6).toFixed(1) + 'M';
	if (v >= 1e4) return (v / 1e3).toFixed(0) + 'K';
	if (v >= 1e3) return (v / 1e3).toFixed(1) + 'K';
	if (v === 0 || v >= 10) return String(Math.round(v * 10) / 10);
	return String(Math.round(v * 1000) / 1000);
}

function fmtTime(ts, withDate) {
	const d = new Date(ts * 1000);
	const p = (n) => String(n).padStart(2, '0');
	const t = p(d.getHours()) + ':' + p(d.getMinutes());
	return withDate ? p(d.getDate()) + '/' + p(d.getMonth() + 1) + ' ' + t : t;
}

function fmtStep(step) {
	return step >= 3600 ? _('%d h').format(step / 3600) : _('%d min').format(step / 60);
}

function empty(msg) {
	return E('div', { class: 'lws-empty' }, msg || _('No data yet'));
}

// Stacked area chart. series: [{ name, color, values }]
function areaChart(d, series, yLabel, scale) {
	const n = d.points;
	if (!series.length) return empty();

	const W = 1000, H = 240, ml = 58, mr = 14, mt = 30, mb = 26;
	const iw = W - ml - mr, ih = H - mt - mb;
	const cum = new Array(n).fill(0);
	const layers = series.map((s) => {
		const lo = cum.slice();
		s.values.forEach((v, i) => (cum[i] += v * scale));
		return { s: s, lo: lo, hi: cum.slice() };
	});
	const max = niceMax(Math.max.apply(null, cum));
	const x = (i) => ml + (n > 1 ? (i * iw) / (n - 1) : iw / 2);
	const y = (v) => mt + ih - (v / max) * ih;

	const svg = S('svg', { viewBox: '0 0 ' + W + ' ' + H, class: 'lws-svg' });
	svg.appendChild(S('text', { x: 4, y: 14, class: 'lws-axis' }, [yLabel]));

	for (let k = 0; k <= 4; k++) {
		const v = (max * k) / 4;
		svg.appendChild(S('line', { x1: ml, x2: W - mr, y1: y(v), y2: y(v), class: 'lws-grid' }));
		if (k > 0) svg.appendChild(S('text', { x: ml - 6, y: y(v) + 4, class: 'lws-axis', 'text-anchor': 'end' }, [fmtNum(v)]));
	}

	const every = Math.max(1, Math.ceil(n / 8));
	const withDate = n * d.step > 12 * 3600;
	for (let i = 0; i < n; i += every) {
		svg.appendChild(S('text', { x: x(i), y: H - 6, class: 'lws-axis', 'text-anchor': 'middle' }, [fmtTime(d.start + i * d.step, withDate)]));
	}

	layers.forEach((l) => {
		const pts = [];
		for (let i = 0; i < n; i++) pts.push(x(i) + ',' + y(l.hi[i]));
		for (let i = n - 1; i >= 0; i--) pts.push(x(i) + ',' + y(l.lo[i]));
		svg.appendChild(S('polygon', { points: pts.join(' '), fill: l.s.color, 'fill-opacity': 0.75, stroke: l.s.color, 'stroke-width': 1 }));
	});

	// Hover targets with a tooltip per point.
	const cw = n > 1 ? iw / (n - 1) : iw;
	for (let i = 0; i < n; i++) {
		const lines = [fmtTime(d.start + i * d.step, true) + ' (' + fmtStep(d.step) + ')'];
		series.forEach((s) => {
			if (s.values[i]) lines.push(s.name + ': ' + fmtNum(s.values[i] * scale));
		});
		if (series.length > 1) lines.push(_('Total') + ': ' + fmtNum(cum[i]));
		svg.appendChild(S('rect', { x: x(i) - cw / 2, y: mt, width: cw, height: ih, class: 'lws-hover' }, [S('title', {}, [lines.join('\n')])]));
	}

	return svg;
}

function heatColor(t) {
	// green -> yellow -> red
	const stops = [[46, 158, 91], [230, 200, 40], [220, 53, 69]];
	const f = Math.min(Math.max(t, 0), 1) * 2;
	const i = Math.min(Math.floor(f), 1);
	const a = stops[i], b = stops[i + 1], u = f - i;
	return 'rgb(' + a.map((v, k) => Math.round(v + (b[k] - v) * u)).join(',') + ')';
}

function heatmap(d, scaleMax) {
	const freqs = Object.keys(d.channels || {}).sort((a, b) => a - b);
	if (!freqs.length) return empty();

	const n = d.points;
	const W = 560, ml = 46, mr = 8, mt = 8, mb = 34;
	const rh = Math.max(1, Math.min(8, Math.floor(300 / n)));
	const H = mt + n * rh + mb;
	const cw = (W - ml - mr) / freqs.length;
	const svg = S('svg', { viewBox: '0 0 ' + W + ' ' + H, class: 'lws-svg' });

	const withDate = n * d.step > 12 * 3600;
	const every = Math.max(1, Math.ceil(22 / rh));
	for (let i = 0; i < n; i += every) {
		svg.appendChild(S('text', { x: ml - 6, y: mt + i * rh + rh / 2 + 4, class: 'lws-axis', 'text-anchor': 'end' }, [fmtTime(d.start + i * d.step, withDate)]));
	}

	freqs.forEach((f, fi) => {
		const mhz = (f / 1e6).toFixed(1);
		svg.appendChild(S('text', { x: ml + fi * cw + cw / 2, y: H - 16, class: 'lws-axis', 'text-anchor': 'middle' }, [mhz]));
		d.channels[f].forEach((ms, i) => {
			const pct = ms / (d.step * 10);
			const attrs = { x: ml + fi * cw + 1, y: mt + i * rh, width: Math.max(cw - 2, 1), height: rh };
			if (pct > 0) attrs.fill = heatColor(pct / scaleMax);
			else attrs.class = 'lws-heat-empty';
			svg.appendChild(S('rect', attrs, [S('title', {}, [mhz + ' MHz, ' + fmtTime(d.start + i * d.step, true) + ': ' + pct.toFixed(2) + ' %'])]));
		});
	});
	svg.appendChild(S('text', { x: W - mr, y: H - 2, class: 'lws-axis', 'text-anchor': 'end' }, [_('Frequency (MHz)')]));

	return svg;
}

function heatLegend(scaleMax) {
	const stops = [0, 0.25, 0.5, 0.75, 1].map((t) => heatColor(t) + ' ' + t * 100 + '%').join(',');
	return E('div', { class: 'lws-legend' }, [
		E('span', {}, '0 %'),
		E('span', { class: 'lws-gradient', style: 'background: linear-gradient(to right,' + stops + ')' }),
		E('span', {}, '≥ ' + scaleMax + ' %'),
	]);
}

function histogram(counts, bounds, colors, unit) {
	const labels = bounds.map((b) => '≤ ' + b).concat(['> ' + bounds[bounds.length - 1]]);
	const total = counts.reduce((a, b) => a + b, 0);
	if (!total) return empty();

	const W = 460, H = 200, ml = 44, mr = 8, mt = 12, mb = 32;
	const iw = W - ml - mr, ih = H - mt - mb;
	const max = niceMax(Math.max.apply(null, counts));
	const bw = iw / counts.length;
	const y = (v) => mt + ih - (v / max) * ih;
	const bars = S('svg', { viewBox: '0 0 ' + W + ' ' + H, class: 'lws-svg lws-bars' });

	for (let k = 0; k <= 4; k++) {
		const v = (max * k) / 4;
		bars.appendChild(S('line', { x1: ml, x2: W - mr, y1: y(v), y2: y(v), class: 'lws-grid' }));
		bars.appendChild(S('text', { x: ml - 6, y: y(v) + 4, class: 'lws-axis', 'text-anchor': 'end' }, [fmtNum(v)]));
	}
	counts.forEach((c, i) => {
		const title = labels[i] + ' ' + unit + ': ' + c + ' (' + ((c * 100) / total).toFixed(1) + ' %)';
		bars.appendChild(S('rect', { x: ml + i * bw + 3, y: y(c), width: bw - 6, height: mt + ih - y(c), fill: colors[i] }, [S('title', {}, [title])]));
		bars.appendChild(S('text', { x: ml + i * bw + bw / 2, y: H - 12, class: 'lws-axis', 'text-anchor': 'middle' }, [labels[i]]));
	});
	bars.appendChild(S('text', { x: W - mr, y: H, class: 'lws-axis', 'text-anchor': 'end' }, [unit]));

	const pie = S('svg', { viewBox: '-1.05 -1.05 2.1 2.1', class: 'lws-pie' });
	let a0 = -Math.PI / 2;
	counts.forEach((c, i) => {
		if (!c) return;
		const title = S('title', {}, [labels[i] + ' ' + unit + ': ' + ((c * 100) / total).toFixed(1) + ' %']);
		if (c === total) {
			pie.appendChild(S('circle', { r: 1, fill: colors[i] }, [title]));
			return;
		}
		const a1 = a0 + (c / total) * 2 * Math.PI;
		const large = a1 - a0 > Math.PI ? 1 : 0;
		const path = 'M0,0 L' + Math.cos(a0) + ',' + Math.sin(a0) + ' A1,1 0 ' + large + ' 1 ' + Math.cos(a1) + ',' + Math.sin(a1) + ' Z';
		pie.appendChild(S('path', { d: path, fill: colors[i] }, [title]));
		a0 = a1;
	});

	return E('div', { class: 'lws-hist' }, [bars, pie]);
}

const CSS = `
.lws-grid2 { display: grid; grid-template-columns: repeat(auto-fit, minmax(420px, 1fr)); gap: 0 1.5em; }
/* Themes pad sections differently (Argon only pads the heading and drops the
   margin of the last section), so the dashboard sets its own. */
.cbi-section.lws-section { margin: 0 0 1.5rem !important; padding: 0 !important; }
.cbi-section.lws-section > h3 { margin: 0 !important; padding: 1rem 1.25rem .5rem !important; border: 0 !important; }
.lws-section > .lws-body { padding: 0 1.25rem 1.25rem; }
.lws-cards { display: grid; grid-template-columns: repeat(var(--cols, 3), minmax(0, 1fr)); gap: 1.25em 1.5em; padding: .5em 0 1em; }
.lws-card { display: flex; align-items: center; gap: .75em; }
.lws-icon { position: relative; flex: 0 0 2.75em; width: 2.75em; height: 2.75em; border-radius: 50%; display: flex; align-items: center; justify-content: center; }
.lws-icon::before { content: ''; position: absolute; inset: 0; border-radius: 50%; background: currentColor; opacity: .14; }
.lws-icon svg { position: relative; width: 1.5em; height: 1.5em; }
.lws-card .lws-value { font-size: 2.2em; font-weight: 300; line-height: 1.2; }
.lws-card .lws-label { font-size: .75em; letter-spacing: .12em; text-transform: uppercase; opacity: .65; }
.lws-controls { display: flex; flex-wrap: wrap; align-items: center; gap: .5em 1.25em; margin-bottom: .75em; font-size: .9em; }
.lws-controls select { width: auto; min-width: 7em; }
.lws-chip { cursor: pointer; user-select: none; white-space: nowrap; }
.lws-chip i { display: inline-block; width: .7em; height: .7em; border-radius: 50%; margin-right: .3em; }
.lws-chip.off { opacity: .35; text-decoration: line-through; }
.lws-svg { width: 100%; height: auto; display: block; }
.lws-svg .lws-axis { font-size: 11px; fill: currentColor; opacity: .7; }
.lws-svg .lws-grid { stroke: currentColor; stroke-opacity: .12; }
.lws-svg .lws-hover { fill: transparent; }
.lws-svg .lws-hover:hover { fill: currentColor; fill-opacity: .06; }
.lws-heat-empty { fill: currentColor; fill-opacity: .05; }
.lws-legend { display: flex; align-items: center; gap: .5em; font-size: .85em; }
.lws-gradient { display: inline-block; width: 10em; height: .6em; border-radius: .3em; }
.lws-hist { display: flex; align-items: center; gap: 1em; }
.lws-hist .lws-bars { flex: 1 1 auto; min-width: 0; }
.lws-pie { flex: 0 0 7.5em; width: 7.5em; height: 7.5em; }
.lws-empty { padding: 2em 0; text-align: center; opacity: .6; }
.lws-sub { font-size: .8em; opacity: .65; font-weight: normal; margin-left: .5em; }
.lws-help { display: inline-flex; vertical-align: middle; cursor: help; opacity: .45; margin-left: .4em; }
.lws-help:hover { opacity: .9; }
.lws-help svg { width: .95em; height: .95em; }
`;

return view.extend({
	instance: null,
	trafficSpan: 2 * 3600,
	heatSpan: 12 * 3600,
	heatScale: 10,
	hidden: { up: {}, down: {} },

	load() {
		return Promise.all([
			uci.load('chirpstack-concentratord').catch(() => null),
			this.fetch(),
		]);
	},

	fetch() {
		const traffic = callGet(this.instance, this.trafficSpan);
		const heat = this.heatSpan === this.trafficSpan ? traffic : callGet(this.instance, this.heatSpan);
		return Promise.all([traffic, heat]).catch((e) => ({ error: e }));
	},

	region() {
		const s = uci.sections('chirpstack-concentratord').find((s) => s.region);
		return s ? s.region : null;
	},

	section(title, help, controls, body) {
		return E('div', { class: 'cbi-section lws-section' }, [
			E('h3', {}, [title, help ? E('span', { class: 'lws-help', title: help, 'aria-label': help }, [svgIcon('help')]) : '']),
			E('div', { class: 'lws-body' }, [
				controls ? E('div', { class: 'lws-controls' }, controls) : '',
				body,
			]),
		]);
	},

	select(options, value, onChange) {
		return E('select', { class: 'cbi-input-select', change: (ev) => onChange(+ev.target.value) },
			options.map((o) => E('option', o[0] === value ? { value: o[0], selected: '' } : { value: o[0] }, o[1])));
	},

	series(dir, data) {
		const tables = drTables(this.region());
		const table = tables[dir];
		const colors = dir === 'up' ? UP_COLORS : DOWN_COLORS;
		const keys = Object.keys(data[dir] || {});
		keys.sort((a, b) => {
			const da = a in table ? table[a] : 100, db = b in table ? table[b] : 100;
			return da - db || a.localeCompare(b);
		});

		let other = 0;
		return keys.map((k) => {
			let name = k, color;
			if (k in table) {
				const dr = table[k];
				name = 'DR' + dr;
				color = colors[(dir === 'down' && dr >= 8 ? dr - 8 : dr) % colors.length];
			} else {
				color = OTHER_COLORS[other++ % OTHER_COLORS.length];
			}
			return { key: k, name: name, title: k, color: color, data: data[dir][k] };
		});
	},

	traffic(dir, d) {
		const all = this.series(dir, d);
		const hidden = this.hidden[dir];
		const visible = all.filter((s) => !hidden[s.key]);

		const chips = all.map((s) => E('span', {
			class: 'lws-chip' + (hidden[s.key] ? ' off' : ''),
			title: s.title,
			click: () => {
				hidden[s.key] = !hidden[s.key];
				this.redraw();
			},
		}, [E('i', { style: 'background:' + s.color }), s.name]));

		const step = fmtStep(d.step);
		const packets = visible.map((s) => ({ name: s.name + ' (' + s.title + ')', color: s.color, values: s.data.packets }));
		const airtime = visible.map((s) => ({ name: s.name + ' (' + s.title + ')', color: s.color, values: s.data.airtime }));

		return [
			chips.length ? E('div', { class: 'lws-controls' }, [E('span', { class: 'lws-label' }, _('Filter')), ...chips]) : '',
			all.length ? areaChart(d, packets, _('Packets / %s').format(step), 1) : empty(),
			all.length ? areaChart(d, airtime, _('Airtime (s) / %s').format(step), 0.001) : '',
		];
	},

	draw(res) {
		if (!res || res.error || !Array.isArray(res) || !res[0]) {
			return E('div', { class: 'alert-message warning' },
				_('Unable to load the LoRaWAN statistics (%s). Is the chirpstack-lorawan-stats service running?').format(res && res.error ? res.error.message || res.error : '?'));
		}
		const [t, h] = res;
		if (!t.instance) {
			return E('div', { class: 'alert-message notice' },
				_('No statistics yet. These are available after ChirpStack Concentratord has reported its first statistics (every 30 seconds).'));
		}

		const card = (ic, color, value, label, help) => E('div', { class: 'lws-card', title: help || '' }, [
			icon(ic, color),
			E('div', {}, [
				E('div', { class: 'lws-value' }, String(value == null ? '-' : value)),
				E('div', { class: 'lws-label' }, label),
			]),
		]);

		const UP = '#3b6fc4', DOWN = '#e4572e', DEV = '#2e9e5b', BUSY = '#e0a526', DAY = '#7b3fbf';
		const pct = (v) => (v == null ? '-' : v.toFixed(2) + ' %');
		const cards = E('div', { class: 'lws-grid2' }, [
			this.section(_('Packets'), _('Since the statistics service was started.'), null,
				E('div', { class: 'lws-cards', style: '--cols:2' }, [
					card('rx', UP, t.rx_packets_total, _('Received'), _('Uplinks received with a valid CRC.')),
					card('tx', DOWN, t.tx_packets_total, _('Transmitted'), _('Downlinks emitted by the gateway.')),
					card('air', UP, pct(t.rx_airtime_pct), _('Uplink airtime'), _('Percentage of time spent receiving (summed over all channels) during the last statistics interval.')),
					card('air', DOWN, pct(t.tx_airtime_pct), _('Downlink airtime'), _('Percentage of time spent transmitting during the last statistics interval.')),
				])),
			this.section(_('End devices'), [
				_('Active: shows the number of end devices that have sent data in the past hour.'),
				_('Busy: shows the number of end devices that have sent an average of 1 uplink packet every minute for the past 10 minutes.'),
				_('Last 24 h: shows the number of end devices that have sent data in the past 24 hours.'),
				_('End devices are counted by DevAddr, from data uplinks.'),
			].join('\n\n'), null,
				E('div', { class: 'lws-cards' }, [
					card('active', DEV, t.active_devices, _('Active'), _('End devices that have sent data in the past hour.')),
					card('busy', BUSY, t.busy_devices, _('Busy'), _('End devices that have sent an average of 1 uplink every minute for the past 10 minutes.')),
					card('day', DAY, t.active_devices_24h, _('Last 24 h'), _('End devices that have sent data in the past 24 hours.')),
				])),
		]);

		const heat = this.section(_('Channel usage'),
			_('Uplink airtime per channel, as percentage of time.'),
			[
				E('span', { class: 'lws-label' }, _('Timespan')),
				this.select(SPANS, this.heatSpan, (v) => { this.heatSpan = v; this.refresh(); }),
				E('span', { class: 'lws-label' }, _('Range')),
				this.select(HEAT_SCALES.map((v) => [v, '0 - ' + v + ' %']), this.heatScale, (v) => { this.heatScale = v; this.redraw(); }),
				heatLegend(this.heatScale),
			],
			heatmap(h, this.heatScale));

		const rf = this.section(_('SNR & RSSI'), _('Uplinks per SNR and RSSI range, within the traffic timespan.'), null,
			E('div', {}, [
				histogram(t.snr || [], t.snr_bounds || [], SNR_COLORS, _('SNR (dB)')),
				histogram(t.rssi || [], t.rssi_bounds || [], RSSI_COLORS, _('RSSI (dBm)')),
			]));

		const spanSelect = () => [
			E('span', { class: 'lws-label' }, _('Timespan')),
			this.select(SPANS, this.trafficSpan, (v) => { this.trafficSpan = v; this.refresh(); }),
		];

		const instances = (t.instances || []).length > 1
			? E('div', { class: 'lws-controls' }, [
				E('span', { class: 'lws-label' }, _('Concentratord')),
				this.select(t.instances.map((v, i) => [i, v]), t.instances.indexOf(t.instance), (i) => { this.instance = t.instances[i]; this.refresh(); }),
			])
			: '';

		const region = this.region();
		return E('div', {}, [
			instances,
			cards,
			E('div', { class: 'lws-grid2' }, [heat, rf]),
			this.section(_('Uplink traffic'), null, spanSelect(), E('div', {}, this.traffic('up', t))),
			this.section(_('Downlink traffic'), null, spanSelect(), E('div', {}, this.traffic('down', t))),
			E('div', { class: 'cbi-section-descr' }, [
				_('Gateway ID: %s').format(t.gateway_id || '-'),
				region ? ' · ' + _('Region: %s').format(region) : '',
				' · ' + _('Updated: %s').format(t.updated_at ? fmtTime(t.updated_at, true) : '-'),
			]),
		]);
	},

	redraw() {
		dom.content(this.root, this.draw(this.last));
	},

	refresh() {
		return this.fetch().then((res) => {
			this.last = res;
			this.redraw();
		});
	},

	render(data) {
		this.last = data[1];
		this.root = E('div', {}, this.draw(this.last));
		poll.add(() => this.refresh(), 30);

		return E([], [
			E('style', {}, CSS),
			E('h2', {}, _('LoRaWAN Statistics')),
			E('div', { class: 'cbi-map-descr' }, _('Traffic processed by ChirpStack Concentratord over the last 24 hours. The history is kept in memory and starts again when the gateway reboots.')),
			this.root,
		]);
	},

	handleSaveApply: null,
	handleSave: null,
	handleReset: null,
});
