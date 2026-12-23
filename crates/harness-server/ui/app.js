'use strict';
// Text from models, tools, files, and websites is only ever inserted as text, never as HTML:
// this page can approve commands, so nothing it displays may become part of it.

const $ = id => document.getElementById(id);

/** Creates an element. Children that are strings become text nodes. */
function h(tag, attrs, ...children) {
  const el = document.createElement(tag);
  for (const [name, value] of Object.entries(attrs || {})) {
    if (value == null || value === false) continue;
    if (name.startsWith('on')) el.addEventListener(name.slice(2), value);
    else el.setAttribute(name, value === true ? '' : value);
  }
  el.append(...children.flat().filter(child => child != null && child !== false));
  return el;
}

/** Removes terminal colours, and shows characters that could disguise a command. */
function clean(text) {
  return String(text ?? '')
    .replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, '')
    .replace(/\r\n/g, '\n')
    .replace(/[\0-\x08\x0b-\x1f\x7f-\x9f\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff]/g,
      c => `\\u{${c.codePointAt(0).toString(16)}}`);
}

const COMMANDS = [
  ['/model', 'Pick a model, or /model <name>', arg => arg ? setModel(arg) : openModels()],
  ['/effort', 'Set reasoning effort: none…xhigh, or default', setEffort],
  ['/key', 'Set the endpoint’s API key for this run', openKey],
  ['/tools', 'List available tools', () => openPanel('tools')],
  ['/session', 'Show session and setup details', () => openPanel('setup')],
  ['/changes', 'Review every file changed in this session', () => openPanel('changes')],
  ['/events', 'Show the audit log', () => openPanel('events')],
  ['/verify', 'Verify the session’s hash chain', () => openPanel('events').then(verify)],
  ['/new', 'Start a new session', () => showNew()],
  ['/help', 'Show commands and keys', () => $('help').showModal()],
];
const KEYS = [
  ['enter', 'Send. While a turn runs, queue the message'],
  ['shift+enter', 'New line'],
  ['↑ ↓', 'Earlier messages, when the box is empty'],
  ['esc', 'Stop the turn'],
  ['y  a  n', 'Allow once, allow for this session, or deny, when you are not typing'],
];
const LABELS = {
  read_file: 'read', write_file: 'write', edit_file: 'edit', list_dir: 'list',
  grep_search: 'grep', bash: 'run', web_fetch: 'fetch', web_search: 'search',
};
const APPROVER = 'browser-operator';

let info = {};
let sessions = [];
let running = new Set();
let draftModel = null;
let view = newView(null);
/** Per session: standing approvals and unsent text. Closing the page forgets them. */
const memory = new Map();
const shownProblems = new Set();

function newView(id) {
  return {
    id, model: null, busy: false, stopping: false, started: 0, doing: '', tokens: 0,
    calls: new Map(), reply: null, thinking: null, gate: null, ended: null, lastId: null,
    lastError: '', queue: [], history: [], recall: 0, changes: [], abort: new AbortController(),
  };
}
function remembered(id) {
  if (!memory.has(id)) memory.set(id, { grants: new Set(), draft: '' });
  return memory.get(id);
}

// ---------------------------------------------------------------- API

async function request(method, path, body, options = {}) {
  let response;
  try {
    response = await fetch(path, {
      method,
      headers: { ...(body !== undefined && { 'content-type': 'application/json' }), ...options.headers },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: options.signal,
    });
  } catch (err) {
    if (err.name === 'AbortError') throw err;
    $('offline').hidden = false;
    throw new Error('Can’t reach 4Harness.');
  }
  $('offline').hidden = true;
  if (response.status === 401) {
    $('signed-out').hidden = false;
    throw new Error('Not signed in.');
  }
  if (!response.ok) {
    const detail = await response.json().catch(() => ({}));
    throw Object.assign(new Error(detail.error || `The request failed (${response.status}).`),
      { status: response.status });
  }
  return response;
}
const get = async path => (await request('GET', path)).json();
const at = (id, rest = '') => `/v1/sessions/${encodeURIComponent(id)}${rest}`;

/** Yields the messages of a server-sent event stream. */
async function* messages(response) {
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffer = '';
  try {
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return;
      buffer += value;
      let end;
      while ((end = buffer.indexOf('\n\n')) >= 0) {
        const message = { event: 'message', data: '' };
        for (const line of buffer.slice(0, end).split('\n')) {
          const [, field, text] = /^(\w+): ?(.*)$/.exec(line) || [];
          if (field) message[field] = text;
        }
        buffer = buffer.slice(end + 2);
        if (message.data) yield message;
      }
    }
  } finally {
    reader.cancel().catch(() => {});
  }
}

let toastTimer;
function toast(text) {
  $('toast').textContent = clean(text);
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => $('toast').textContent = '', 5000);
}
const report = err => { if (err.name !== 'AbortError') toast(err.message); };

// ---------------------------------------------------------------- Markdown

function inline(text) {
  const out = [];
  const pattern = /`([^`\n]+)`|\*\*(?=\S)(.+?)\*\*|\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)|(https?:\/\/[^\s<>()\]]+[^\s<>()\].,;:!?'"])|(?<![\w*])\*(?=\S)([^*\n]+?)\*(?!\w)/g;
  let from = 0;
  for (const m of text.matchAll(pattern)) {
    out.push(text.slice(from, m.index));
    from = m.index + m[0].length;
    if (m[1]) out.push(h('code', {}, m[1]));
    else if (m[2]) out.push(h('strong', {}, inline(m[2])));
    else if (m[6]) out.push(h('em', {}, inline(m[6])));
    else {
      const url = m[4] || m[5];
      out.push(h('a', { href: url, title: url, target: '_blank', rel: 'noopener noreferrer' }, m[3] || url));
    }
  }
  out.push(text.slice(from));
  return out;
}

function codeBox(text) {
  const copy = h('button', {
    type: 'button', class: 'copy',
    onclick: () => navigator.clipboard.writeText(text).then(
      () => { copy.textContent = 'Copied'; setTimeout(() => copy.textContent = 'Copy', 1500); },
      () => toast('The browser did not allow copying.')),
  }, 'Copy');
  return h('div', { class: 'box' }, h('pre', { tabindex: 0 }, text), copy);
}

function markdown(source) {
  const lines = clean(source).split('\n');
  const out = [];
  const cells = line => line.trim().replace(/^\||\|$/g, '').split(/(?<!\\)\|/).map(c => c.trim().replace(/\\\|/g, '|'));
  const starts = /^\s*(```|~~~|#{1,6}\s|[-*+]\s|\d+[.)]\s|>|(-{3,}|\*{3,})\s*$)/;
  for (let i = 0; i < lines.length;) {
    const line = lines[i];
    let m;
    if (!line.trim()) { i++; continue; }
    if ((m = /^\s*(`{3,}|~{3,})/.exec(line))) {
      const body = [];
      for (i++; i < lines.length && !lines[i].trim().startsWith(m[1]); i++) body.push(lines[i]);
      i++;
      out.push(codeBox(body.join('\n')));
    } else if ((m = /^\s*(#{1,6})\s+(.*)/.exec(line))) {
      out.push(h(m[1].length < 3 ? 'h2' : 'h3', {}, inline(m[2])));
      i++;
    } else if (/^\s*(-{3,}|\*{3,})\s*$/.test(line)) {
      out.push(h('hr'));
      i++;
    } else if ((m = /^\s*(?:[-*+]|(\d+)[.)])\s+/.exec(line))) {
      const ordered = m[1];
      const list = h(ordered ? 'ol' : 'ul', ordered && { start: ordered });
      while (i < lines.length && (m = /^(\s*)(?:[-*+]|(\d+)[.)])\s+(.*)/.exec(lines[i])) && (m[1].length > 1 || !m[2] === !ordered)) {
        let text = m[3];
        for (i++; i < lines.length && lines[i].trim() && !starts.test(lines[i]); i++) text += ' ' + lines[i].trim();
        list.append(h('li', { class: m[1].length > 1 && 'in' }, inline(text)));
        if (i + 1 < lines.length && !lines[i].trim() && /^\s*([-*+]|\d+[.)])\s/.test(lines[i + 1])) i++;
      }
      out.push(list);
    } else if (/^\s*>/.test(line)) {
      const body = [];
      for (; i < lines.length && /^\s*>/.test(lines[i]); i++) body.push(lines[i].replace(/^\s*> ?/, ''));
      out.push(h('blockquote', {}, inline(body.join(' '))));
    } else if (line.includes('|') && /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/.test(lines[i + 1] || '') && lines[i + 1].includes('|')) {
      const head = cells(line);
      const rows = [];
      for (i += 2; i < lines.length && lines[i].includes('|'); i++) rows.push(cells(lines[i]));
      out.push(h('div', { class: 'wide-table' }, h('table', {},
        h('thead', {}, h('tr', {}, head.map(c => h('th', {}, inline(c))))),
        h('tbody', {}, rows.map(row => h('tr', {}, row.map(c => h('td', {}, inline(c)))))))));
    } else {
      const body = [line];
      for (i++; i < lines.length && lines[i].trim() && !starts.test(lines[i]); i++) body.push(lines[i]);
      out.push(h('p', {}, inline(body.join('\n'))));
    }
  }
  return out;
}

// ---------------------------------------------------------------- Conversation

function step(kind, label, ...content) {
  const body = h('div', {}, ...content);
  const el = h('div', { class: `step ${kind}` }, h('b', {}, label), body);
  keepUp(() => $('log').append(el));
  return Object.assign(el, { body });
}

/** Changes the conversation, and stays at the bottom if that is where the reader is. */
function keepUp(change) {
  const box = $('scroll');
  const follow = box.scrollHeight - box.scrollTop - box.clientHeight < 90;
  change();
  if (follow) box.scrollTop = box.scrollHeight;
}

function addUser(text) {
  endText();
  view.history.push(text);
  view.recall = view.history.length;
  step('you', 'you', clean(text));
  if ($('title').dataset.empty) setTitle(text);
}

function endText() {
  if (view.reply) drawReply(view.reply);
  view.reply = null;
  view.thinking = null;
}

function addText(text) {
  if (view.thinking) view.thinking = null;
  if (!view.reply) {
    if (!text.trim()) return;
    view.reply = Object.assign(step('reply', '4h'), { text: '' });
    view.reply.body.className = 'md';
  }
  view.reply.text += text;
  if (!view.reply.pending) {
    const reply = view.reply;
    reply.pending = requestAnimationFrame(() => drawReply(reply));
  }
}
function drawReply(reply) {
  cancelAnimationFrame(reply.pending);
  reply.pending = 0;
  keepUp(() => reply.body.replaceChildren(...markdown(reply.text)));
}

function addThinking(text) {
  if (!view.thinking) {
    if (!text.trim()) return;
    const body = h('div');
    step('say', 'think', h('details', { class: 'think' }, h('summary', {}, 'Reasoning'), body));
    view.thinking = { body, text: '' };
  }
  view.thinking.text += text;
  view.thinking.body.textContent = clean(view.thinking.text);
  view.doing = clean(view.thinking.text).trim().split('\n').pop().replace(/\*\*/g, '');
}

function argumentsOf(call) {
  try {
    const parsed = JSON.parse(call.arguments || '{}');
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) return parsed;
  } catch { /* shown as written */ }
  return null;
}
function summary(call) {
  const args = argumentsOf(call) || {};
  const main = ['command', 'pattern', 'url', 'query', 'path'].map(k => args[k]).find(v => typeof v === 'string');
  return clean(main ?? call.arguments ?? '').replace(/\s*\n\s*/g, ' ');
}
const asText = value => clean(typeof value === 'string' ? value : JSON.stringify(value, null, 2));

/** Adds a card for a tool call, or returns the one it already has. */
function toolCard(call) {
  const known = view.calls.get(call.id);
  if (known && !known.done) return known;
  endText();
  const mcp = call.name.startsWith('mcp__');
  const label = LABELS[call.name] || (mcp ? 'mcp' : 'tool');
  const status = h('small', {}, 'waiting');
  const extra = h('span', { class: 'sr' });
  const body = h('div');
  const details = h('details', { class: 'tool' },
    h('summary', {}, !LABELS[call.name] && h('code', { class: 'name' }, clean(call.name)),
      h('code', {}, summary(call)), extra, status), body);
  const card = { call, status, extra, body, details, done: false, step: step('', label, details) };
  view.calls.set(call.id, card);
  return card;
}

function toolStarted(id, name) {
  const card = view.calls.get(id) || toolCard({ id, name, arguments: '' });
  card.step.classList.add('live');
  card.status.className = 'busy';
  card.status.textContent = 'running';
}

function toolDone(result) {
  const card = view.calls.get(result.tool_call_id) || toolCard({ id: result.tool_call_id, name: result.name, arguments: '' });
  card.done = true;
  const output = clean(result.output).replace(/\n$/, '');
  const count = output ? output.split('\n').length : 0;
  keepUp(() => {
    card.step.classList.remove('live');
    card.status.className = '';
    const time = result.duration_ms >= 1000 ? `, ${(result.duration_ms / 1000).toFixed(1)}s` : '';
    if (result.is_error) {
      card.step.querySelector('b').className = 'bad';
      card.status.className = 'bad';
      card.status.textContent = `failed${time}`;
      card.details.open = true;
    } else {
      card.status.textContent = (count === 0 ? 'no output' : count === 1 ? '1 line' : `${count} lines`) + time;
    }
    const args = argumentsOf(card.call);
    const parts = [];
    if (result.diff) {
      const { el, added, removed } = drawDiff(result.diff);
      card.extra.className = '';
      card.extra.replaceChildren(h('span', { class: 'plus' }, `+${added}`), ' ', h('span', { class: 'minus' }, `-${removed}`));
      if (!result.is_error) card.status.textContent = time.replace(', ', '');
      card.details.open = true;
      parts.push(el);
      view.changes.push({ path: String(args?.path ?? result.name), diff: result.diff, added, removed });
      if (openTab === 'changes' && !$('panel').hidden) showTab('changes');
    } else {
      if (args && (Object.keys(args).length > 1 || summary(card.call).length > 60)) {
        parts.push(codeBox(Object.entries(args).map(([k, v]) => `${clean(k)}: ${asText(v)}`).join('\n')));
      }
      if (output) parts.push(codeBox(output));
    }
    if (result.is_error && result.diff && output) parts.push(codeBox(output));
    if (result.redactions_applied) {
      const n = result.redactions_applied;
      parts.push(h('p', { class: 'note' }, `${n} ${n === 1 ? 'secret' : 'secrets'} redacted`));
    }
    card.body.replaceChildren(...parts);
  });
}

function drawDiff(text) {
  const rows = clean(text).split('\n').filter(l => !l.startsWith('+++') && !l.startsWith('---'));
  if (rows.at(-1) === '') rows.pop();
  let added = 0, removed = 0, before = 0, after = 0;
  const all = rows.map(line => {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(line);
    if (hunk) {
      before = +hunk[1]; after = +hunk[2];
      return ['h', '', line];
    }
    if (line[0] === '+') return added++, ['a', after++ || '', line];
    if (line[0] === '-') return removed++, ['d', before++ || '', line];
    before && before++;
    return ['', after ? after++ : '', line];
  });
  const LIMIT = 1500;
  const draw = part => part.map(([kind, number, line]) => h('div', { class: kind }, h('i', {}, String(number)), line));
  const el = h('div', { class: 'diff', tabindex: 0, role: 'region', 'aria-label': 'Diff' }, draw(all.slice(0, LIMIT)));
  if (all.length > LIMIT) {
    const more = h('button', { class: 'icon', onclick: () => more.replaceWith(...draw(all.slice(LIMIT))) },
      `Show ${all.length - LIMIT} more lines`);
    el.append(more);
  }
  return { el, added, removed };
}

// ---------------------------------------------------------------- Approvals

/** What a session-wide approval covers. Matches the terminal UI: the tool and the reason, or
    only this exact call when the reason does not say what the command does. */
function grantKey(approval) {
  const vague = approval.reason.includes('can run anything');
  return JSON.stringify([approval.tool_call.name, approval.reason, vague ? approval.tool_call.arguments : null]);
}

function showGate(approval) {
  endText();
  const card = toolCard(approval.tool_call);
  card.status.textContent = 'needs approval';
  view.gate = { approval, ready: false };
  if (info.auto_approve || remembered(view.id).grants.has(grantKey(approval))) return;
  const args = argumentsOf(approval.tool_call);
  const vague = approval.reason.includes('can run anything');
  const button = (label, key, choice, quiet) => h('button', {
    type: 'button', class: `btn ${quiet ? 'quiet' : ''}`, disabled: true, title: `Shortcut: ${key}`,
    onclick: () => decide(choice),
  }, label);
  view.gate.buttons = [
    button('Allow once', 'y', 'once'),
    button(vague ? 'Allow this exact call for this session' : 'Allow for this reason, this session', 'a', 'always', true),
    button('Deny', 'n', 'deny', true),
  ];
  view.gate.step = step('gate', 'gate', h('div', { class: 'ask', role: 'group', 'aria-label': 'Approval request' },
    h('h2', {}, `${clean(approval.tool_call.name)} needs your approval`),
    h('p', {}, clean(approval.reason)),
    h('dl', {}, args
      ? Object.entries(args).map(([k, v]) => h('div', {}, h('dt', {}, clean(k)), h('dd', { tabindex: 0 }, asText(v))))
      : h('dd', {}, clean(approval.tool_call.arguments))),
    h('div', { class: 'row' }, view.gate.buttons)));
}

/** The request is saved and can be answered. */
function gateReady() {
  const { gate } = view;
  gate.ready = true;
  if (!gate.buttons) return resolveGate(true);
  gate.buttons.forEach(b => b.disabled = false);
  drawState();
}

function decide(choice) {
  if (!view.gate?.ready) return;
  const { approval } = view.gate;
  if (choice === 'always') remembered(view.id).grants.add(grantKey(approval));
  resolveGate(choice !== 'deny', { once: 'Allowed once', always: 'Allowed for this session', deny: 'Denied' }[choice]);
}

async function resolveGate(approved, said = 'Allowed automatically') {
  const { gate } = view;
  view.gate = null;
  const old = gate.step;
  const note = step('say', 'gate', `${said}: ${clean(gate.approval.reason)}`);
  if (old) old.replaceWith(note);
  await runTurn(at(view.id, `/approvals/${encodeURIComponent(gate.approval.approval_id)}/stream`),
    { approved, approver: APPROVER }).catch(async err => {
    if (err.name === 'AbortError') return;
    toast(err.message);
    // Answered elsewhere, or never received: show what the daemon has.
    if (view.gate === null) await openSession(view.id).catch(report);
  });
}

// ---------------------------------------------------------------- Turns

/** Applies one live event. */
function apply(event) {
  switch (event.type) {
    case 'reasoning_delta': addThinking(event.delta); break;
    case 'text_delta': addText(event.delta); view.doing = 'writing'; break;
    case 'tool_call_started': endText(); view.doing = `preparing ${clean(event.name)}`; break;
    case 'tool_call_ready': toolCard(event.tool_call); break;
    case 'policy_evaluated': if (event.decision.verdict === 'deny') addBlocked(event); break;
    case 'tool_execution_started': toolStarted(event.tool_call_id, event.tool_name); view.doing = clean(event.tool_name); break;
    case 'tool_execution_completed': toolDone(event.result); view.doing = 'waiting on model'; break;
    case 'usage_updated': view.tokens += event.usage.total_tokens; break;
    case 'approval_required': view.ended = 'gate'; showGate(event.approval); break;
    case 'turn_completed': {
      endText();
      view.ended = 'done';
      const u = event.usage, n = x => x.toLocaleString();
      const seconds = Math.round((Date.now() - view.started) / 1000);
      step('end', '', `${seconds}s, ${n(u.input_tokens)} tokens in (${n(u.cached_input_tokens)} cached), ${n(u.output_tokens)} out`);
      break;
    }
    case 'turn_cancelled': endText(); view.ended = 'stopped'; interrupted(); step('fail', 'stop', 'Turn stopped'); break;
    case 'error':
      endText();
      view.ended = 'failed';
      // The engine and the daemon can both report the same failure.
      if (!view.lastError || !event.message.includes(view.lastError)) step('fail', 'error', clean(event.message));
      view.lastError = event.message;
      break;
  }
  drawState();
}
function addBlocked(event) {
  step('fail', 'block', `${clean(event.tool_name)}: ${clean(event.decision.reason)}`);
}
/** Calls that will never get a result. */
function interrupted() {
  for (const card of view.calls.values()) {
    if (card.done) continue;
    card.done = true;
    card.step.classList.remove('live');
    card.status.className = '';
    card.status.textContent = 'interrupted';
  }
}

async function runTurn(path, body) {
  const mine = view;
  Object.assign(mine, { busy: true, started: Date.now(), doing: 'waiting on model', lastId: null, lastError: '' });
  drawState();
  let response;
  try {
    response = await request('POST', path, body, { signal: mine.abort.signal });
  } catch (err) {
    mine.busy = false;
    if (view === mine) drawState();
    throw err;
  }
  refreshSessions();
  follow(response, mine).catch(report);
}

/** Shows a turn until it ends, rejoining it if the connection drops. */
async function follow(response, mine, first) {
  mine.ended = null;
  let source = first || messages(response);
  for (let attempt = 0; ;) {
    try {
      for await (const message of source) {
        if (view !== mine) return;
        attempt = 0;
        if (message.id) mine.lastId = message.id;
        if (message.event === 'message') apply(JSON.parse(message.data));
      }
    } catch (err) {
      if (view !== mine || err.name === 'AbortError') return;
    }
    if (mine.ended) break;
    if (++attempt > 8) throw new Error('Lost the connection to this turn. Reload the page to rejoin it.');
    await new Promise(resolve => setTimeout(resolve, Math.min(250 * 2 ** attempt, 5000)));
    if (view !== mine) return;
    try {
      const headers = mine.lastId ? { 'last-event-id': mine.lastId } : {};
      const again = await request('GET', at(mine.id, '/stream'), undefined, { headers, signal: mine.abort.signal });
      if (again.status === 204 || !mine.lastId) return openSession(mine.id);
      source = messages(again);
    } catch { source = []; }
  }
  mine.busy = mine.stopping = false;
  refreshSessions();
  refreshInfo();
  if (openTab === 'events' && !$('panel').hidden) showTab('events');
  if (mine.gate) gateReady();
  else if (mine.ended === 'stopped') restoreQueue();
  else if (mine.queue.length) {
    const next = mine.queue.shift();
    drawQueue();
    send(next).catch(report);
  }
  drawState();
}

async function send(text) {
  const mine = view;
  if (!mine.id) {
    mine.busy = true;
    drawState();
    try {
      const body = draftModel ? { model: draftModel } : {};
      const created = await (await request('POST', '/v1/sessions', body)).json();
      if (view !== mine) return;
      mine.id = created.session_id;
      mine.model = created.session.model;
      history.pushState(null, '', `#${mine.id}`);
      $('log').replaceChildren();
    } catch (err) {
      mine.busy = false;
      drawState();
      if (view === mine) setDraft(text);
      throw err;
    }
  }
  addUser(text);
  try {
    await runTurn(at(mine.id, '/turns/stream'), { prompt: text });
  } catch (err) {
    if (view === mine && err.name !== 'AbortError') {
      $('log').lastElementChild?.remove();
      setDraft(text);
    }
    throw err;
  }
}

async function stop() {
  if (view.gate?.ready) return decide('deny');
  if (!view.busy || !view.id || view.stopping) return;
  view.stopping = true;
  drawState();
  try { await request('POST', at(view.id, '/cancel')); }
  catch (err) { view.stopping = false; report(err); }
}

/** Puts queued messages back in the box instead of losing or sending them. */
function restoreQueue() {
  if (!view.queue.length) return;
  setDraft([...view.queue, $('prompt').value].filter(Boolean).join('\n\n'));
  view.queue = [];
  drawQueue();
}

// ---------------------------------------------------------------- Sessions

function setTitle(text) {
  const title = text ? clean(text).trim().split('\n')[0].slice(0, 160) : 'New session';
  $('title').textContent = title;
  document.title = text ? `${title} · 4Harness` : '4Harness';
  if (text) delete $('title').dataset.empty; else $('title').dataset.empty = '1';
}

/** Leaves the current session. Its turn keeps running in the daemon. */
function leave(id) {
  restoreQueue();
  if (view.id) remembered(view.id).draft = $('prompt').value;
  view.abort.abort();
  view = newView(id);
  $('log').replaceChildren();
  $('side').classList.remove('open');
  $('menu').setAttribute('aria-expanded', 'false');
  setDraft(id ? remembered(id).draft : '');
  setTitle('');
  drawQueue();
}

function showNew() {
  leave(null);
  if (location.hash) history.pushState(null, '', location.pathname);
  const ideas = ['Explain how this project is organized', 'Find and fix a failing test', 'Review my uncommitted changes'];
  $('log').append(h('div', { class: 'hello' },
    h('h2', {}, 'What should change?'),
    h('p', {}, 'Reading the project happens straight away. Commands that could change something ask you first, and every step goes into the audit log.'),
    h('div', {}, ideas.map(idea => h('button', { class: 'btn quiet', type: 'button', onclick: () => { setDraft(idea); $('prompt').focus(); } }, idea)))));
  drawState();
  drawSessions();
  if (!$('panel').hidden) showTab(openTab);
  if (matchMedia('(hover:hover)').matches) $('prompt').focus();
}

async function openSession(id) {
  if (view.id !== id || !view.busy) leave(id); else { view.abort.abort(); view = Object.assign(newView(id), { queue: view.queue }); $('log').replaceChildren(); }
  const mine = view;
  mine.busy = true;
  mine.doing = 'opening';
  if (location.hash.slice(1) !== id) history.pushState(null, '', `#${id}`);
  drawState();
  drawSessions();
  try {
    // Joined first, so nothing falls between the stored log and the live stream.
    const live = await request('GET', at(id, '/stream'), undefined, { signal: mine.abort.signal });
    let source, before = Infinity;
    if (live.status === 200) {
      source = messages(live);
      const { value } = await source.next();
      if (value?.event === 'attached') before = JSON.parse(value.data).events_before;
    }
    const [session, { events }, { approvals }] = await Promise.all([get(at(id)), get(at(id, '/events')), get(at(id, '/approvals'))]);
    if (view !== mine) return;
    mine.model = session.model;
    setTitle(session.title || '');
    const later = new Set(['user_message', 'approval_resolved']);
    const pending = source ? undefined : approvals[0];
    replay(events.filter(e => e.seq <= before || later.has(e.event.kind)), pending);
    $('scroll').scrollTop = $('scroll').scrollHeight;
    if (source) {
      mine.started = Date.now();
      mine.doing = 'working';
      drawState();
      follow(null, mine, source).catch(report);
      return;
    }
    mine.busy = false;
    if (pending) { showGate(pending); gateReady(); } else interrupted();
    drawState();
    if (!$('panel').hidden) showTab(openTab);
  } catch (err) {
    if (view !== mine || err.name === 'AbortError') return;
    mine.busy = false;
    drawState();
    step('fail', 'error', err.status === 404 ? 'This session is not in this project.' : err.message);
  }
}

/** Draws a stored log. */
function replay(events, pending) {
  const gates = new Map();
  for (const { event } of events) {
    switch (event.kind) {
      case 'user_message': interrupted(); addUser(event.content); break;
      case 'assistant_response':
        for (const item of event.reasoning_items || []) {
          for (const part of item.summary || []) addThinking(part.text + '\n');
        }
        view.thinking = null;
        if (event.content) { addText(event.content); endText(); }
        event.tool_calls.forEach(toolCard);
        view.tokens += event.usage.total_tokens;
        break;
      case 'policy_checked': if (event.decision.verdict === 'deny') addBlocked(event); break;
      case 'tool_executed': toolDone(event.result); break;
      case 'approval_requested': gates.set(event.approval.approval_id, event.approval); break;
      case 'approval_resolved': {
        const asked = gates.get(event.approval_id);
        const said = `${event.approved ? 'Allowed' : 'Denied'} by ${clean(event.approver)}`;
        const why = event.note || asked?.reason;
        step('say', 'gate', why ? `${said}: ${clean(why)}` : said);
        break;
      }
      case 'turn_stopped': interrupted(); step('fail', 'stop', `Turn stopped by ${clean(event.stopped_by)}`); break;
    }
  }
  if (pending) {
    // The log has secrets masked; approve what will really run.
    const card = view.calls.get(pending.tool_call.id);
    if (card) card.call = pending.tool_call;
  }
}

let listTimer;
async function refreshSessions() {
  clearTimeout(listTimer);
  try {
    const list = await get('/v1/sessions');
    sessions = list.sessions;
    running = new Set(list.running);
    drawSessions();
  } catch { /* the banner says so */ }
  listTimer = setTimeout(refreshSessions, running.size || !$('offline').hidden ? 3000 : 20000);
}

function ago(time) {
  const minutes = Math.floor((Date.now() - new Date(time)) / 60000);
  if (minutes < 1) return 'just now';
  if (minutes < 60) return `${minutes} min ago`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)} h ago`;
  return new Date(time).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
}

function drawSessions() {
  const words = $('find').value.trim().toLowerCase();
  // The terminal UI creates its session before the first message; skip the unused ones.
  const shown = sessions.filter(s => (s.title || s.session_id === view.id)
    && (!words || `${s.title} ${s.model} ${s.session_id}`.toLowerCase().includes(words)));
  const focused = document.activeElement?.dataset?.session;
  $('sessions').replaceChildren(...shown.map(s => h('button', {
    type: 'button', 'data-session': s.session_id, 'aria-current': String(s.session_id === view.id),
    onclick: () => { if (s.session_id !== view.id) openSession(s.session_id); else leaveMenu(); },
  },
  h('span', {}, clean(s.title || 'New session').split('\n')[0]),
  running.has(s.session_id) ? h('i', {}, 'running')
    : s.status === 'awaiting_approval' ? h('i', { class: 'wait' }, 'needs you') : null,
  h('small', {}, `${ago(s.updated_at)}, ${clean(s.model)}`))));
  if (!shown.length) $('sessions').append(h('p', {}, words ? 'No session matches.' : 'Your sessions in this project will be listed here.'));
  if (focused) $('sessions').querySelector(`[data-session="${CSS.escape(focused)}"]`)?.focus();
}
function leaveMenu() { $('side').classList.remove('open'); $('menu').setAttribute('aria-expanded', 'false'); }

// ---------------------------------------------------------------- Status and settings

const currentModel = () => view.model || draftModel || info.default_model || '';

function drawState() {
  const { busy, gate } = view;
  const waiting = gate?.ready;
  $('state').textContent = waiting ? 'Waiting on you' : busy ? 'Busy' : 'Ready';
  $('state').className = waiting ? 'badge wait' : 'badge';
  const seconds = Math.floor((Date.now() - view.started) / 1000);
  $('doing').textContent = waiting ? 'answer the request above'
    : view.stopping ? 'stopping' : busy ? `${view.started ? `${seconds}s ` : ''}${view.doing}`
    : info.key?.kind === 'key' && !info.key.masked ? 'no API key set, type /key' : '';
  $('stop').hidden = !busy || !view.id;
  $('stop').disabled = view.stopping;
  $('send').textContent = busy ? 'Queue' : 'Send';
  $('send').disabled = !!waiting;
  $('model').textContent = clean(currentModel());
  $('model').disabled = busy;
  $('effort').disabled = busy;
  $('tokens').textContent = view.tokens ? `${view.tokens.toLocaleString()} tokens` : '';
}

async function refreshInfo() {
  try { info = await get('/v1/info'); } catch { return; }
  const path = clean(info.workspace);
  $('root').textContent = path.split(/[\\/]/).filter(Boolean).pop() || path;
  $('root').title = path;
  $('effort').value = info.reasoning_effort || '';
  $('open-gate').hidden = !info.auto_approve;
  for (const problem of info.mcp_problems || []) {
    if (shownProblems.has(problem)) continue;
    shownProblems.add(problem);
    toast(problem);
  }
  drawState();
}

let models = [], picked = 0;
async function openModels() {
  if (view.busy) return;
  models = [];
  $('model-find').value = '';
  $('model-list').replaceChildren(h('p', { class: 'note' }, 'Fetching the list…'));
  $('models').showModal();
  try {
    models = (await get('/v1/models')).models;
    picked = Math.max(0, models.indexOf(currentModel()));
    drawModels();
  } catch (err) {
    $('model-list').replaceChildren(h('p', { class: 'bad' }, `Could not list models: ${clean(err.message)}`),
      h('p', { class: 'note' }, 'You can still type a name.'));
  }
}
const matchingModels = () => models.filter(m => m.toLowerCase().includes($('model-find').value.trim().toLowerCase()));
function drawModels() {
  const found = matchingModels();
  picked = Math.min(picked, Math.max(0, found.length - 1));
  $('model-list').replaceChildren(...found.map((m, i) => h('button', {
    type: 'button', role: 'option', 'aria-selected': String(i === picked),
    onclick: () => { $('models').close(); setModel(m); },
  }, clean(m), m === currentModel() && h('span', {}, 'in use'))));
  if (!found.length) $('model-list').append(h('p', { class: 'note' }, 'No match. Use model takes the name as typed.'));
  $('model-list').querySelector('[aria-selected=true]')?.scrollIntoView({ block: 'nearest' });
}
async function setModel(model) {
  try {
    if (view.id) {
      await request('PUT', at(view.id, '/model'), { model });
      view.model = model;
    } else draftModel = model;
    toast(`Now on ${model}`);
    drawState();
  } catch (err) { report(err); }
}

async function setEffort(value) {
  const efforts = [...$('effort').options].map(o => o.value).filter(Boolean);
  if (value !== 'default' && !efforts.includes(value)) {
    toast(`Usage: /effort ${efforts.join('|')}|default`);
    return;
  }
  const effort = value === 'default' ? null : value;
  try {
    await request('PUT', '/v1/reasoning-effort', { effort });
    info.reasoning_effort = effort;
    toast(effort ? `Now using ${effort} effort` : 'Now using the model’s default effort');
  } catch (err) { report(err); }
  $('effort').value = info.reasoning_effort || '';
}

function openKey(typed) {
  const key = info.key || { kind: 'none' };
  if (key.kind !== 'key') {
    toast(key.kind === 'command' ? `This endpoint gets its tokens from ${key.program}` : 'This endpoint does not use an API key');
    return;
  }
  $('key-now').textContent = key.masked ? `Current key: ${clean(key.masked)}` : `No key is set for ${clean(info.endpoint)}.`;
  $('key-error').textContent = '';
  $('key-value').value = typeof typed === 'string' ? typed : '';
  $('key').showModal();
}

// ---------------------------------------------------------------- Details panel

let openTab = 'changes';
async function openPanel(tab = openTab) {
  $('panel').hidden = false;
  $('inspect').setAttribute('aria-expanded', 'true');
  await showTab(tab);
}
function closePanel() {
  $('panel').hidden = true;
  $('inspect').setAttribute('aria-expanded', 'false');
}
async function showTab(tab) {
  openTab = tab;
  for (const button of document.querySelectorAll('[data-tab]')) button.setAttribute('aria-selected', String(button.dataset.tab === tab));
  const mine = view;
  const draw = { changes: drawChanges, events: drawEvents, tools: drawTools, setup: drawSetup }[tab];
  try {
    const content = await draw();
    if (view === mine && openTab === tab) $('tab').replaceChildren(...content);
  } catch (err) { $('tab').replaceChildren(h('p', { class: 'bad' }, clean(err.message))); }
}

function drawChanges() {
  if (!view.changes.length) return [h('p', { class: 'note' }, 'Files the agent writes or edits in this session show up here. Changes made by commands do not.')];
  const files = Map.groupBy ? Map.groupBy(view.changes, c => c.path)
    : view.changes.reduce((all, c) => all.set(c.path, [...(all.get(c.path) || []), c]), new Map());
  return [...files].map(([path, changes]) => h('details', { class: 'file tool', open: true },
    h('summary', {}, h('code', { class: 'name' }, clean(path)),
      h('span', { class: 'plus' }, `+${changes.reduce((n, c) => n + c.added, 0)}`),
      h('span', { class: 'minus' }, `-${changes.reduce((n, c) => n + c.removed, 0)}`),
      changes.length > 1 && h('small', {}, `${changes.length} edits`)),
    h('div', {}, changes.map(c => drawDiff(c.diff).el))));
}

const NAMES = {
  session_created: 'Session created', user_message: 'Message', assistant_response: 'Model reply',
  policy_checked: 'Policy check', tool_executed: 'Tool result', approval_requested: 'Approval requested',
  approval_resolved: 'Approval answered', turn_stopped: 'Turn stopped',
};
function describe(event) {
  switch (event.kind) {
    case 'policy_checked': return `${event.tool_name}, ${event.decision.verdict.replace('_', ' ')}`;
    case 'tool_executed': return event.result.name + (event.result.is_error ? ', failed' : '');
    case 'approval_requested': return event.approval.tool_call.name;
    case 'approval_resolved': return `${event.approved ? 'allowed' : 'denied'} by ${event.approver}`;
    case 'turn_stopped': return `by ${event.stopped_by}`;
    default: return '';
  }
}
async function drawEvents() {
  if (!view.id) return [h('p', { class: 'note' }, 'The log starts with your first message.')];
  const { events } = await get(at(view.id, '/events'));
  return [
    h('div', { class: 'verify' }, h('button', { class: 'btn', type: 'button', onclick: verify }, 'Verify log'),
      h('span', { id: 'verified', role: 'status' }, `${events.length} events, each linked to the one before by its hash`)),
    h('div', { id: 'events' }, events.map(e => {
      const body = h('pre');
      const about = describe(e.event);
      return h('details', {
        class: 'event',
        ontoggle: () => body.textContent ||= clean(`${new Date(e.timestamp).toLocaleString()}\nhash     ${e.event_hash}\nprevious ${e.prev_hash}\n\n${JSON.stringify(e.event, null, 2)}`),
      }, h('summary', {}, h('code', {}, `#${e.seq}`), h('span', {}, (NAMES[e.event.kind] || clean(e.event.kind)) + (about && `: ${clean(about)}`)),
        h('code', {}, e.event_hash.slice(0, 8))), body);
    })),
  ];
}
async function verify() {
  if (!view.id || !$('verified')) return;
  const out = $('verified');
  try {
    const { event_count: n } = await get(at(view.id, '/verify'));
    out.className = 'good';
    out.textContent = `${n} events intact`;
  } catch (err) {
    out.className = 'bad';
    out.textContent = clean(err.message);
  }
}

async function drawTools() {
  const { tools } = await get('/v1/tools');
  const source = t => t.source === 'native_rust' ? 'built in' : t.source?.mcp ? `MCP, ${t.source.mcp.server}` : 'remote worker';
  return tools.map(t => h('div', { class: 'fact' }, h('h2', {}, h('code', {}, clean(t.name)), ' ', h('span', { class: 'note' }, clean(source(t)))),
    h('p', {}, clean(t.description))));
}

async function drawSetup() {
  await refreshInfo();
  const fact = (name, value) => value && h('div', { class: 'fact' }, h('b', {}, name), h('span', {}, clean(value)));
  const key = info.key || {};
  return [
    fact('Session', view.id || 'starts with your first message'), fact('Model', currentModel()),
    fact('Endpoint', info.base_url && `${info.endpoint} (${info.base_url})`),
    fact('API key', { key: key.masked || 'not set', command: `from ${key.program}`, none: 'not needed' }[key.kind]),
    fact('Sandbox', info.sandbox_driver), fact('Workspace', info.workspace), fact('Database', info.database),
    fact('MCP servers', (info.mcp_servers || []).join(', ') || 'none'),
    ...(info.mcp_problems || []).map(p => h('p', { class: 'bad' }, clean(p))),
    fact('Version', info.version),
    h('div', { class: 'verify' },
      key.kind === 'key' && h('button', { class: 'btn', type: 'button', onclick: () => openKey() }, key.masked ? 'Replace API key' : 'Set API key'),
      h('button', { class: 'btn quiet', type: 'button', onclick: () => request('POST', '/v1/logout').then(() => $('signed-out').hidden = false, report) }, 'Sign out')),
  ].filter(Boolean);
}

// ---------------------------------------------------------------- Composer

function setDraft(text) {
  $('prompt').value = text;
  resize();
  drawCommands();
}
function resize() {
  const box = $('prompt');
  box.style.height = 'auto';
  box.style.height = `${box.scrollHeight}px`;
}

function drawQueue() {
  $('queue').replaceChildren(...view.queue.map((text, i) => h('div', {}, 'next', h('span', {}, clean(text)),
    h('button', { class: 'icon', type: 'button', 'aria-label': 'Remove queued message', onclick: () => { view.queue.splice(i, 1); drawQueue(); } }, 'Remove'))));
}

let choice = 0;
const matchingCommands = () => /^\/\S*$/.test($('prompt').value) ? COMMANDS.filter(([name]) => name.startsWith($('prompt').value)) : [];
function drawCommands() {
  const found = matchingCommands();
  choice = Math.min(choice, Math.max(0, found.length - 1));
  $('commands').hidden = !found.length;
  $('commands').replaceChildren(...found.map(([name, about], i) => h('button', {
    type: 'button', role: 'option', 'aria-selected': String(i === choice), tabindex: -1,
    onclick: () => { setDraft(name); submit(); },
  }, h('code', {}, name), about)));
}

function submit() {
  let text = $('prompt').value.trim();
  if (!text) return;
  if (text.startsWith('/')) {
    const found = matchingCommands();
    if (found.length) text = found[choice][0];
    const [, name, arg] = /^(\S+)\s*([^]*)$/.exec(text);
    const command = COMMANDS.find(c => c[0] === name);
    // Anything else that starts with a slash is probably a path or a typo; do not send it.
    if (!command) return toast(`There is no command ${name}. Type /help for the list.`);
    if (view.busy && ['/model', '/effort', '/key'].includes(name)) return toast('Wait for the turn to end, or stop it first.');
    setDraft('');
    if (name === '/effort' && !arg) return $('effort').focus();
    return command[2](arg);
  }
  if (view.gate) return toast('Answer the approval request first.');
  setDraft('');
  if (view.busy) {
    view.queue.push(text);
    drawQueue();
  } else {
    $('scroll').scrollTop = $('scroll').scrollHeight;
    send(text).catch(report);
  }
}

function promptKey(event) {
  if (event.isComposing) return;
  const found = matchingCommands();
  const { key } = event;
  const box = $('prompt');
  if (found.length && (key === 'ArrowUp' || key === 'ArrowDown')) {
    choice = (choice + (key === 'ArrowUp' ? found.length - 1 : 1)) % found.length;
    drawCommands();
  } else if (found.length && key === 'Tab' && !event.shiftKey) setDraft(`${found[choice][0]} `);
  else if (key === 'Enter' && event.altKey) {
    box.setRangeText('\n', box.selectionStart, box.selectionEnd, 'end');
    resize();
  } else if (key === 'Enter' && !event.shiftKey) submit();
  else if ((key === 'ArrowUp' || key === 'ArrowDown') && (!box.value || box.value === view.history[view.recall])) {
    const next = view.recall + (key === 'ArrowUp' ? -1 : 1);
    if (next < 0 || next > view.history.length) return;
    view.recall = next;
    setDraft(view.history[next] || '');
  } else return;
  event.preventDefault();
}

// ---------------------------------------------------------------- Wiring

$('composer').addEventListener('submit', e => { e.preventDefault(); submit(); });
$('prompt').addEventListener('keydown', promptKey);
$('prompt').addEventListener('input', () => { choice = 0; resize(); drawCommands(); });
$('stop').addEventListener('click', stop);
$('new').addEventListener('click', showNew);
$('find').addEventListener('input', drawSessions);
$('model').addEventListener('click', openModels);
$('effort').addEventListener('change', e => setEffort(e.target.value || 'default'));
$('inspect').addEventListener('click', () => $('panel').hidden ? openPanel() : closePanel());
$('close-panel').addEventListener('click', closePanel);
$('menu').addEventListener('click', () => $('menu').setAttribute('aria-expanded', String($('side').classList.toggle('open'))));
$('scroll').addEventListener('click', leaveMenu);
for (const button of document.querySelectorAll('[data-tab]')) button.addEventListener('click', () => showTab(button.dataset.tab));
for (const button of document.querySelectorAll('[data-close]')) button.addEventListener('click', () => button.closest('dialog').close());

$('model-find').addEventListener('input', () => { picked = 0; drawModels(); });
$('model-find').addEventListener('keydown', e => {
  const move = { ArrowDown: 1, ArrowUp: -1 }[e.key];
  const n = matchingModels().length;
  if (!move || !n) return;
  e.preventDefault();
  picked = (picked + move + n) % n;
  drawModels();
});
$('models-form').addEventListener('submit', () => {
  const model = matchingModels()[picked] || $('model-find').value.trim();
  if (model && model !== currentModel()) setModel(model);
});
$('key-form').addEventListener('submit', async e => {
  e.preventDefault();
  try {
    await request('PUT', '/v1/key', { key: $('key-value').value });
    $('key').close();
    toast('API key set. It is not written to disk.');
    await refreshInfo();
    if (!$('panel').hidden) showTab(openTab);
  } catch (err) { $('key-error').textContent = clean(err.message); }
});
$('key').addEventListener('close', () => $('key-value').value = '');

document.addEventListener('keydown', e => {
  if (e.defaultPrevented || document.querySelector('dialog[open]')) return;
  const typing = e.target.closest?.('input,textarea,select');
  if (e.key === 'Escape') {
    if (!$('commands').hidden) setDraft('');
    else if (view.busy) stop();
    else if (!$('panel').hidden && !typing) closePanel();
  } else if (view.gate?.ready && !typing && !e.repeat && !e.metaKey && !e.ctrlKey && !e.altKey) {
    const picked = { y: 'once', a: 'always', n: 'deny' }[e.key];
    if (picked) { e.preventDefault(); decide(picked); }
  }
});
addEventListener('popstate', () => {
  const id = location.hash.slice(1);
  if (id && id !== view.id) openSession(id); else if (!id && view.id) showNew();
});
addEventListener('resize', resize);
setInterval(() => { if (view.busy) drawState(); }, 1000);

$('help-list').append(...[...COMMANDS, ...KEYS].flatMap(([name, about]) => [h('dt', {}, h('code', {}, name)), h('dd', {}, about)]));
refreshInfo().then(() => {
  if (location.hash.length > 1) openSession(location.hash.slice(1)); else showNew();
  refreshSessions();
  // MCP servers connect in the background and may report problems a little later.
  if (info.mcp_servers?.length) setTimeout(refreshInfo, 8000);
});
