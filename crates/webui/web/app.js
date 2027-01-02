// The phone page: a session list, one transcript, one input line.
// Contract: crates/client/src/render_wire.rs (frames, intents); docs/notes/webui-web.md.

// ------------------------------------------------------------------ transport

const queue = [];
let socket = null;
let linked = false;

function send(intent) {
  const text = JSON.stringify(intent);
  if (socket !== null && socket.readyState === WebSocket.OPEN) socket.send(text);
  else queue.push(text);
}

function connect() {
  const scheme = location.protocol === 'https:' ? 'wss://' : 'ws://';
  socket = new WebSocket(scheme + location.host + '/ws');
  socket.addEventListener('open', () => {
    linked = true;
    for (const text of queue) socket.send(text);
    queue.length = 0;
    if (state.forming) send({ intent: 'choices' });
    renderChrome();
  });
  socket.addEventListener('message', (event) => {
    if (typeof event.data !== 'string') return;
    let frame;
    try {
      frame = JSON.parse(event.data);
    } catch {
      return;
    }
    if (frame !== null && typeof frame === 'object') applyFrame(frame);
  });
  socket.addEventListener('close', (event) => {
    linked = false;
    socket = null;
    resetWindows();
    toast(event.reason || '连接断开，正在重连…');
    renderViews();
    setTimeout(connect, 1500);
  });
  socket.addEventListener('error', () => {});
}

// ---------------------------------------------------------------------- state

const state = {
  listed: [],
  shown: [],
  marks: [],
  sticky: null,
  server: null,
  status: '',
  windows: new Map(),
  open: null,
  // The new-session form is the view, and the choices its two selects draw.
  forming: false,
  choices: null,
  // The session this page asked for and has not seen listed yet.
  creating: null,
};

function windowOf(name) {
  let w = state.windows.get(name);
  if (!w) {
    w = { run: new Map(), live: new Map(), seq: 0 };
    state.windows.set(name, w);
  }
  return w;
}

function resetWindows() {
  state.windows = new Map();
  lastView = null;
  lastRoom = 0;
  lastColumns = 0;
}

// One frame that draws becomes one item; the page draws five kinds and drops the rest.
function lineItem(index, kind, text) {
  let variant = null;
  if (kind === 'user') variant = 'user';
  else if (kind === 'error' || kind === 'tool_error') variant = 'error';
  else if (kind === 'warning') variant = 'warning';
  if (variant === null) return null;
  return { type: 'line', variant, index, text: text || '' };
}

function documentItem(index, key, kind, rows, codeBlocks, text) {
  if (kind !== 'assistant') return null;
  return {
    type: 'assistant',
    index,
    key,
    rows: rows || [],
    codeBlocks: codeBlocks || [],
    text: text || '',
  };
}

function callItem(index, key, head, tag, streamed) {
  return { type: 'call', index, key, head: head || {}, tag: tag || '', streamed: !!streamed };
}

function fromPastRow(row) {
  if (row.row === 'line') return lineItem(row.index, row.kind, row.text);
  if (row.row === 'block')
    return documentItem(row.index, row.key, row.kind, row.rows, row.code_blocks, row.text);
  if (row.row === 'call') return callItem(row.index, row.key, row.head, '', row.streamed);
  return null;
}

function putRow(w, item, number) {
  if (number > 0) {
    if (item.key) w.live.delete(item.key);
    w.run.set(number, item);
  } else if (item.key) {
    w.live.set(item.key, item);
  } else {
    w.live.set('~' + ++w.seq, item);
  }
  dirty();
}

function applyFrame(frame) {
  switch (frame.type) {
    case 'layout':
      state.listed = frame.layout.listed || [];
      state.shown = frame.layout.shown || [];
      state.marks = frame.layout.marks || [];
      if (state.creating !== null && state.listed.some((row) => row.name === state.creating)) {
        const name = state.creating;
        state.creating = null;
        createButton.disabled = false;
        location.hash = '#/s/' + encodeURIComponent(name);
        break;
      }
      renderViews();
      break;
    case 'status':
      state.status = frame.text || '';
      renderChrome();
      break;
    case 'note':
      // A refusal is the only answer the form gets: the client notes it, and the
      // name is free to try again.
      if (frame.kind === 'error' && state.creating !== null) {
        state.creating = null;
        createButton.disabled = false;
      }
      toast(frame.text);
      break;
    case 'choices':
      state.choices = frame;
      fillForm();
      break;
    case 'server':
      state.server = frame;
      // A server that has just joined is the one that knows the roster: a form
      // opened before it was asked again, not answered from the empty one.
      if (state.forming && frame.label) send({ intent: 'choices' });
      renderChrome();
      break;
    case 'sticky_session':
      state.sticky = frame.name;
      break;
    case 'replace': {
      const w = windowOf(frame.window);
      w.run = new Map();
      for (const key of [...w.live.keys()]) {
        if (!w.live.get(key).key) w.live.delete(key);
      }
      for (const row of frame.rows) {
        const item = fromPastRow(row);
        if (item && item.index > 0) w.run.set(item.index, item);
      }
      dirty();
      break;
    }
    case 'insert': {
      const w = windowOf(frame.window);
      for (const row of frame.rows) {
        const item = fromPastRow(row);
        if (item && item.index > 0) {
          if (item.key) w.live.delete(item.key);
          w.run.set(item.index, item);
        }
      }
      dirty();
      break;
    }
    case 'trim': {
      const w = state.windows.get(frame.window);
      if (!w) break;
      for (const index of [...w.run.keys()]) {
        if (index < frame.lo || index > frame.hi) w.run.delete(index);
      }
      dirty();
      break;
    }
    case 'clear':
    case 'forget':
      state.windows.delete(frame.window);
      dirty();
      break;
    case 'line': {
      const item = lineItem(frame.index, frame.kind, frame.text);
      if (item) putRow(windowOf(frame.window), item, frame.index);
      break;
    }
    case 'tool_call':
      putRow(
        windowOf(frame.window),
        callItem(frame.index, frame.key, frame.head, '', frame.streamed),
        frame.index,
      );
      break;
    case 'document': {
      if (!frame.done) break; // no streaming: a body is drawn once its row is done
      const item = documentItem(
        frame.index,
        frame.key,
        frame.kind,
        frame.rows,
        frame.code_blocks,
        frame.text,
      );
      if (item) putRow(windowOf(frame.window), item, frame.index);
      break;
    }
    case 'relabel': {
      const w = state.windows.get(frame.window);
      if (!w) break;
      let item = w.live.get(frame.key) || null;
      if (!item) {
        for (const candidate of w.run.values()) {
          if (candidate.key === frame.key) {
            item = candidate;
            break;
          }
        }
      }
      if (item && item.type === 'call') {
        item.tag = frame.tag || '';
        item.streamed = false;
        dirty();
      }
      break;
    }
    case 'stopped':
      toast((frame.failed ? '会话出错停止：' : '会话已停止：') + frame.session);
      break;
    case 'draft':
      input.value = frame.text || '';
      autoGrow();
      break;
    case 'repoint':
      resetWindows();
      renderViews();
      break;
    default:
      // stream, rewrite, outline, jump, completion, vocabulary, path chunks and
      // evolve handoffs are TUI work the phone page does not draw.
      break;
  }
}

// --------------------------------------------------------------------- drawing

const list = document.getElementById('list');
const pane = document.getElementById('transcript');
const compose = document.getElementById('compose');
const input = document.getElementById('input');
const sendButton = document.getElementById('send');
const stopButton = document.getElementById('stop');
const backButton = document.getElementById('back');
const addButton = document.getElementById('add');
const nameLabel = document.getElementById('name');
const noteLabel = document.getElementById('note');
const dot = document.getElementById('dot');
const toastBox = document.getElementById('toast');
const form = document.getElementById('form');
const formName = document.getElementById('form-name');
const formCwd = document.getElementById('form-cwd');
const formCwdOwnRow = document.getElementById('form-cwd-own-row');
const formCwdOwn = document.getElementById('form-cwd-own');
const formModel = document.getElementById('form-model');
const formThinkingRow = document.getElementById('form-thinking-row');
const formThinking = document.getElementById('form-thinking');
const formSkills = document.getElementById('form-skills');
const createButton = document.getElementById('form-create');

// The skills the form offers to state in a new session's first message. The list
// is the page's own: the harness resolves a name where the session stands.
const COMMON_SKILLS = ['web-search', 'multimodal', 'browser'];

let pending = false;

function dirty() {
  if (pending) return;
  pending = true;
  requestAnimationFrame(() => {
    pending = false;
    renderTranscript();
    renderChrome();
    scheduleViewport();
  });
}

function renderViews() {
  renderList();
  renderTranscript();
  renderCompose();
  renderChrome();
  scheduleViewport();
}

function renderChrome() {
  const open = state.open;
  backButton.hidden = open === null && !state.forming;
  addButton.hidden = state.forming || open !== null;
  nameLabel.textContent = state.forming ? '新会话' : open === null ? 'gongga' : open;
  const row = state.listed.find((entry) => entry.name === open);
  dot.className = 'dot ' + (open === null ? '' : (row ? row.status : ''));
  const parts = [];
  if (open !== null && row) parts.push(row.status);
  if (state.status) parts.push(state.status);
  if (state.server && state.server.label) parts.push(state.server.label);
  if (!linked) parts.push('连接断开');
  noteLabel.textContent = parts.join(' · ');
}

function renderCompose() {
  const open = state.open;
  list.hidden = state.forming || open !== null;
  form.hidden = !state.forming;
  pane.hidden = state.forming || open === null;
  compose.hidden = state.forming || open === null;
  const row = state.listed.find((entry) => entry.name === open);
  const busy = !!row && (row.status === 'running' || row.status === 'wait');
  stopButton.hidden = !busy;
}

// ------------------------------------------------------------- new session

function defaultName() {
  const now = new Date();
  const two = (value) => String(value).padStart(2, '0');
  return 'phone-' + two(now.getMonth() + 1) + two(now.getDate()) + '-' + two(now.getHours()) + two(now.getMinutes());
}

function option(value, label) {
  const node = document.createElement('option');
  node.value = value;
  node.textContent = label === undefined ? value : label;
  return node;
}

function levelsOf(model) {
  const row = state.choices && state.choices.models.find((entry) => entry.model === model);
  return row ? row.thinking : [];
}

function fillThinking(model, keep) {
  const levels = levelsOf(model);
  formThinkingRow.hidden = levels.length === 0;
  const wanted = keep !== undefined && levels.includes(keep) ? keep : levels.includes('default') ? 'default' : levels[0];
  formThinking.replaceChildren(...levels.map((level) => option(level)));
  if (wanted !== undefined) formThinking.value = wanted;
}

function fillModels() {
  const models = state.choices ? state.choices.models : [];
  const held = formModel.value;
  formModel.replaceChildren(...models.map((entry) => option(entry.model)));
  if (models.length === 0) {
    fillThinking('');
    return;
  }
  const preferred = state.choices.default_model;
  formModel.value = models.some((entry) => entry.model === held)
    ? held
    : models.some((entry) => entry.model === preferred)
      ? preferred
      : models[0].model;
  fillThinking(formModel.value);
}

// The directories are the harness's list: each is spelled as `new_session` states a
// workspace directory. The one entry of the page's own hands the directory to the text
// field, so a place no session has worked in yet is still typeable.
function fillCwd() {
  const cwds = state.choices && state.choices.cwds ? state.choices.cwds : [];
  const held = formCwd.value;
  const nodes = cwds.map((cwd) => option(cwd));
  nodes.push(option('', '其他目录…'));
  formCwd.replaceChildren(...nodes);
  formCwd.value = cwds.includes(held) ? held : cwds.length > 0 ? cwds[0] : '';
  syncCwdOwn();
}

// The text field is the directory only when the select says "其他目录…".
function syncCwdOwn() {
  formCwdOwnRow.hidden = formCwd.value !== '';
}

function fillSkills() {
  const boxes = COMMON_SKILLS.map((skill) => {
    const label = document.createElement('label');
    const box = document.createElement('input');
    box.type = 'checkbox';
    box.value = skill;
    label.appendChild(box);
    label.appendChild(document.createTextNode(skill));
    return label;
  });
  formSkills.replaceChildren(...boxes);
}

function fillForm() {
  fillModels();
  fillCwd();
}

function openForm() {
  state.forming = true;
  state.open = null;
  if (!formName.value) formName.value = defaultName();
  fillForm();
  renderViews();
  // The roster is the server's: ask again each time the form opens, so a model
  // renamed since the last visit is not offered.
  send({ intent: 'choices' });
}

function create() {
  const name = formName.value.trim();
  if (!name) {
    toast('先给会话起个名字');
    return;
  }
  let model = formModel.value;
  if (!model) {
    toast('没有可选的模型，先检查服务端的 provider roster');
    return;
  }
  const thinking = formThinkingRow.hidden ? null : formThinking.value || null;
  const cwd = formCwd.value || formCwdOwn.value.trim();
  if (!cwd) {
    toast('先写下工作目录');
    return;
  }
  const skills = [...formSkills.querySelectorAll('input:checked')].map((box) => box.value);
  state.creating = name;
  createButton.disabled = true;
  send({ intent: 'new_session', name, model, thinking, cwd, skills });
}

function marked(name) {
  return state.marks.some((mark) => name === mark || name.startsWith(mark + '/'));
}

function rank(status) {
  if (status === 'running' || status === 'wait') return 0;
  if (status === 'error') return 1;
  return 2;
}

function renderList() {
  const rows = state.listed.map((row, at) => ({ row, at }));
  rows.sort((a, b) => rank(a.row.status) - rank(b.row.status) || a.at - b.at);
  const nodes = rows.map(({ row }) => {
    const item = document.createElement('div');
    item.className = 'item';
    const stateDot = document.createElement('span');
    stateDot.className = 'dot ' + (row.status || '');
    item.appendChild(stateDot);
    const name = document.createElement('span');
    name.className = 'nm';
    name.textContent = (marked(row.name) ? '★ ' : '') + row.name;
    item.appendChild(name);
    const status = document.createElement('span');
    status.className = 'st';
    status.textContent = row.status || '';
    item.appendChild(status);
    const title = document.createElement('span');
    title.className = 'ti';
    title.textContent = row.title || '';
    item.appendChild(title);
    item.addEventListener('click', () => {
      location.hash = '#/s/' + encodeURIComponent(row.name);
    });
    return item;
  });
  list.replaceChildren(...nodes);
}

let nodeOf = new Map();
let nodeOfIndex = new Map();
let drawnKey = '';

function idOf(item) {
  return item.index > 0 ? 'r' + item.index : 'l' + item.key;
}

function buildItem(item) {
  const el = document.createElement('div');
  if (item.type === 'line') {
    el.className = 'msg ' + item.variant;
    el.textContent = item.text;
    return el;
  }
  if (item.type === 'call') {
    el.className = 'call';
    const head = item.head || {};
    const mark =
      item.tag ||
      (head.kind === 'ok' ? '✓' : head.kind === 'failed' ? '✗' : item.streamed ? '…' : '');
    const body = [head.name, head.description].filter(Boolean).join(' ');
    el.textContent = '⚙ ' + body + (mark ? ' · ' + mark : '');
    el.title = body;
    return el;
  }
  el.className = 'doc';
  const rows = item.rows && item.rows.length ? item.rows : [[{ text: item.text, class: 'text' }]];
  for (const spans of rows) {
    const line = document.createElement('div');
    line.className = 'row';
    let codeblock = false;
    for (const span of spans) {
      const cls = 's-' + (span.class || 'text');
      if (span.class === 'code_block') codeblock = true;
      const target = span.target;
      if (target && target.kind === 'url') {
        const link = document.createElement('a');
        link.className = cls;
        link.href = target.url;
        link.target = '_blank';
        link.rel = 'noopener noreferrer';
        link.textContent = span.text;
        line.appendChild(link);
        continue;
      }
      const piece = document.createElement('span');
      piece.className = cls;
      piece.textContent = span.text;
      if (target && target.kind === 'path') piece.title = target.path;
      line.appendChild(piece);
    }
    if (codeblock) line.classList.add('codeblock');
    el.appendChild(line);
  }
  return el;
}

function renderTranscript() {
  const open = state.open;
  if (open === null) {
    nodeOf = new Map();
    nodeOfIndex = new Map();
    drawnKey = '';
    pane.replaceChildren();
    return;
  }
  const w = state.windows.get(open);
  const items = [];
  if (w) {
    for (const index of [...w.run.keys()].sort((a, b) => a - b)) items.push(w.run.get(index));
    for (const item of w.live.values()) items.push(item);
  }
  const key = items.map(idOf).join(',');
  if (key !== drawnKey) {
    drawnKey = key;
    const keep = pane.scrollTop;
    nodeOf = new Map();
    nodeOfIndex = new Map();
    const fragment = document.createDocumentFragment();
    for (const item of items) {
      const el = buildItem(item);
      nodeOf.set(idOf(item), { item, el });
      if (item.index > 0) nodeOfIndex.set(item.index, el);
      fragment.appendChild(el);
    }
    pane.replaceChildren(fragment);
    if (follows) pane.scrollTop = pane.scrollHeight;
    else pane.scrollTop = keep;
  }
  if (follows) pane.scrollTop = pane.scrollHeight;
}

// -------------------------------------------------------------------- viewport

let follows = true;
let lastView = null;
let lastRoom = 0;
let lastColumns = 0;
let viewportPending = false;

function scheduleViewport() {
  if (viewportPending) return;
  viewportPending = true;
  requestAnimationFrame(() => {
    viewportPending = false;
    reportViewport();
  });
}

let measureEl = null;

function columnCount() {
  if (measureEl === null) {
    measureEl = document.createElement('span');
    measureEl.className = 'measure';
    measureEl.textContent = '0000000000';
    document.body.appendChild(measureEl);
  }
  const width = measureEl.getBoundingClientRect().width;
  const character = width / 10;
  const usable = Math.max(120, pane.clientWidth - 24);
  if (!(character > 0)) return 40;
  return Math.max(20, Math.floor(usable / character));
}

function reportViewport() {
  const name = state.open;
  if (name === null || !linked) return;
  const w = state.windows.get(name);
  const ordinals = w ? [...w.run.keys()].sort((a, b) => a - b) : [];
  const box = pane.getBoundingClientRect();
  let first = -1;
  let lastVisible = -1;
  let visible = 0;
  for (let at = 0; at < ordinals.length; at++) {
    const el = nodeOfIndex.get(ordinals[at]);
    if (!el) continue;
    const rect = el.getBoundingClientRect();
    if (rect.bottom <= box.top || rect.top >= box.bottom) continue;
    if (first < 0) first = at;
    lastVisible = at;
    visible++;
  }
  if (first < 0) first = 0;
  let last = lastVisible < 0 ? 0 : lastVisible + 1;
  if (follows) last = ordinals.length;

  // What one page of the past is sized by: the pane's height in whole items.
  const unit =
    pane.childElementCount > 0 && pane.scrollHeight > 0
      ? Math.max(16, pane.scrollHeight / pane.childElementCount)
      : 24;
  const room = Math.max(1, Math.floor(pane.clientHeight / unit));
  if (room !== lastRoom) {
    lastRoom = room;
    send({ intent: 'room', windows: [[name, room]] });
  }
  const columns = columnCount();
  if (columns !== lastColumns) {
    lastColumns = columns;
    send({ intent: 'columns', windows: [[name, columns]] });
  }
  if (
    lastView !== null &&
    lastView.name === name &&
    lastView.follows === follows &&
    Math.floor(lastView.first / room) === Math.floor(first / room) &&
    Math.floor(lastView.last / room) === Math.floor(last / room)
  ) {
    return;
  }
  lastView = { name, first, last, follows };
  send({ intent: 'viewport', windows: [[name, first, last, follows]] });
}

pane.addEventListener(
  'scroll',
  () => {
    const atBottom = pane.scrollHeight - pane.scrollTop - pane.clientHeight <= 8;
    follows = atBottom;
    scheduleViewport();
  },
  { passive: true },
);

window.addEventListener('resize', () => scheduleViewport());

// ------------------------------------------------------------- list and input

let toastTimer = null;

function toast(text) {
  if (!text) return;
  toastBox.textContent = text;
  toastBox.hidden = false;
  if (toastTimer !== null) clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    toastBox.hidden = true;
    toastTimer = null;
  }, 4000);
}

function autoGrow() {
  input.style.height = 'auto';
  input.style.height = Math.min(input.scrollHeight, Math.round(window.innerHeight * 0.4)) + 'px';
}

input.addEventListener('input', autoGrow);

function submit() {
  const line = input.value;
  if (!line.trim()) return;
  input.value = '';
  autoGrow();
  follows = true;
  send({ intent: 'submit', line });
  pane.scrollTop = pane.scrollHeight;
  scheduleViewport();
}

sendButton.addEventListener('click', submit);

stopButton.addEventListener('click', () => {
  if (state.open === null) return;
  send({ intent: 'submit', line: '/interrupt_session ' + state.open });
});

backButton.addEventListener('click', () => {
  location.hash = '#/';
});

addButton.addEventListener('click', () => {
  location.hash = '#/new';
});

formCwd.addEventListener('change', syncCwdOwn);

formModel.addEventListener('change', () => fillThinking(formModel.value));

createButton.addEventListener('click', create);

// ---------------------------------------------------------------------- route

function selectSession(name) {
  send({
    intent: 'operate',
    operation: {
      op: 'select_session',
      session: name,
      gesture: 'plain',
      visible: state.listed.map((row) => row.name),
    },
  });
}

function route() {
  const forming = location.hash === '#/new';
  const match = forming ? null : location.hash.match(/^#\/s\/(.+)$/);
  const name = match === null ? null : decodeURIComponent(match[1]);
  if (forming === state.forming && name === state.open) return;
  state.forming = forming;
  state.open = name;
  follows = true;
  if (forming) {
    openForm();
    return;
  }
  if (name !== null) selectSession(name);
  renderViews();
}

window.addEventListener('hashchange', route);

document.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'visible' && socket === null) connect();
});

fillSkills();
fillCwd();
route();
connect();
