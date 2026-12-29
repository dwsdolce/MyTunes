import { List, ROW } from "./list.js";
import { Albums } from "./albums.js";
import { QueuePanel } from "./queue.js";

const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

const FIELDS = {
  genre: ["Genre", "Genres"], composer: ["Composer", "Composers"], artist: ["Artist", "Artists"],
  album_artist: ["Album Artist", "Album Artists"], album: ["Album", "Albums"], year: ["Year", "Years"],
};
const time = (ms) => {
  if (ms == null) return "";
  const s = Math.round(ms / 1000), two = (n) => String(n).padStart(2, "0");
  return s >= 3600 ? `${Math.floor(s / 3600)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}` : `${Math.floor(s / 60)}:${two(s % 60)}`;
};
// `sort` is what the backend calls the order; `number` columns are right-aligned.
const COLUMNS = {
  track_no: { label: "Track #", width: 62, number: true },
  name: { label: "Name", width: 280 },
  time: { label: "Time", width: 62, number: true, text: (t) => time(t.duration_ms) },
  artist: { label: "Artist", width: 175 },
  album_artist: { label: "Album Artist", width: 170 },
  composer: { label: "Composer", width: 200, text: (t) => dates(t.composer) },
  album: { label: "Album", width: 215 },
  genre: { label: "Genre", width: 120 },
  year: { label: "Year", width: 54, number: true },
  disc: { label: "Disc #", width: 56, number: true },
  plays: { label: "Plays", width: 56, number: true, text: (t) => t.plays || "" },
  date_added: { label: "Date Added", width: 104, text: (t) => (t.date_added ? new Date(t.date_added).toLocaleDateString() : "") },
};

const defaults = {
  panes: ["genre", "composer", "artist", "album"],
  columns: ["name", "time", "artist", "composer", "album", "genre", "year"],
  layout: 2, widths: {}, sort: "artist", descending: false, height: 0.38, dates: true, volume: 100, levelling: "album",
  artwork: true, art: 160, show: "songs", sidebar: true, side: 180, albumSort: "album", listSorts: {}, listArtwork: true,
};
const stored = (() => {
  try { return JSON.parse(localStorage.getItem("view")) ?? {}; } catch { return {}; }
})();
const view = { ...defaults, ...stored };
// The first layout had no Artist pane.
if (stored.layout !== defaults.layout) Object.assign(view, { panes: defaults.panes, layout: defaults.layout });
view.panes = [...new Set(view.panes)].filter((p) => FIELDS[p]);
if (!view.panes.length) view.panes = defaults.panes;
view.columns = view.columns.filter((c) => COLUMNS[c]);
if (!view.columns.length) view.columns = defaults.columns;
if (!COLUMNS[view.sort]) view.sort = defaults.sort;
// What the sidebar offers. `names` is the field listed beside the albums.
const SHOWS = {
  artists: { label: "Artists", names: "album_artist", sort: "album_artist" },
  albums: { label: "Albums" },
  songs: { label: "Songs" },
  genres: { label: "Genres", names: "genre", sort: "album" },
};
const LIST = "playlist:"; // before the id of a playlist, in `view.show`
if (!SHOWS[view.show] && !view.show.startsWith(LIST)) view.show = defaults.show;
const ALBUM_SORTS = { album: "Album name", album_artist: "Album artist" };
if (!ALBUM_SORTS[view.albumSort]) view.albumSort = defaults.albumSort;
/** The id of the playlist that is shown, if any. */
const playlist = () => (view.show.startsWith(LIST) ? view.show.slice(LIST.length) : undefined);
/** What the current view is sorted by, and whether from high to low. */
const sorting = () => (playlist() ? view.listSorts[playlist()] ?? ["position", false] : view.show === "songs" ? [view.sort, view.descending]
  : [view.show === "albums" ? view.albumSort : SHOWS[view.show].sort, false]);
/** Sorts the track list by a column, or turns the order around. */
function sortTracks(c) {
  const [now, descending] = sorting(), next = [c, now === c && !descending];
  if (playlist()) view.listSorts[playlist()] = next;
  else [view.sort, view.descending] = next;
  save();
  drawColumns();
  refresh({ top: true });
}
const save = () => localStorage.setItem("view", JSON.stringify(view));

/** Leaves out dates such as "(1685-1750)" if the user has hidden them. */
function dates(s) {
  return view.dates ? s : s.replace(/\s*\((?:[^()]*\d{3,4}[^()]*|\?)\)/g, "");
}

// ---- column browser

/** A list of the values of a field. If `fixed`, it always shows that field. */
function makePane(field, fixed = false) {
  const root = document.createElement("div");
  root.className = "pane";
  const choose = document.createElement("select");
  choose.ariaLabel = "Browser column shows";
  for (const [f, [, many]] of Object.entries(FIELDS)) choose.add(new Option(many, f));
  const element = document.createElement("div");
  element.className = "list";
  element.tabIndex = 0;
  element.setAttribute("role", "listbox");
  element.ariaMultiSelectable = true;
  if (!fixed) root.append(choose);
  root.append(element);

  const pane = { root, field, values: [], selected: new Set() };
  pane.show = (f) => {
    pane.field = choose.value = f;
    element.ariaLabel = FIELDS[f][1];
    pane.values = [];
    pane.selected.clear();
    element.scrollTop = 0;
    pane.list.cursor = pane.list.anchor = 0;
    pane.list.setCount(1);
  };
  pane.list = new List(element, {
    draw(row, i) {
      const v = pane.values[i - 1];
      row.textContent = i ? label(pane, v) : all(pane);
      row.title = v ? `${v.label} — ${v.tracks.toLocaleString()} ${v.tracks === 1 ? "track" : "tracks"}` : "";
      row.classList.toggle("selected", i ? pane.selected.has(v.id) : !pane.selected.size);
    },
    select(i, { toggle, from }) {
      const before = [...pane.selected].join();
      const id = pane.values[i - 1]?.id;
      if (!i) pane.selected.clear();
      else if (toggle) pane.selected.delete(id) || pane.selected.add(id);
      else pane.selected = new Set(pane.values.slice(Math.max(0, Math.min(i, from) - 1), Math.max(i, from)).map((v) => v.id));
      if ([...pane.selected].join() !== before) refresh({ top: true });
    },
    type: (text) => pane.values.findIndex((v) => v.sort.startsWith(text)) + 1 || -1,
  });
  choose.addEventListener("change", () => {
    // A field is shown once, so choosing one that is already there swaps them.
    const other = panes.find((p) => p !== pane && p.field === choose.value), old = pane.field;
    pane.show(choose.value);
    other?.show(old);
    panesChanged();
  });
  pane.show(field);
  return pane;
}

let panes = view.panes.map(makePane);
$("browser").append(...panes.map((p) => p.root));
const names = Object.fromEntries(Object.entries(SHOWS).filter(([, s]) => s.names).map(([v, s]) => [v, makePane(s.names, true)]));
/** Whether the track list is shown: all songs or a playlist. */
const songs = () => view.show === "songs" || !!playlist();
/** The lists that narrow down what is shown now. */
const narrowing = () => (playlist() ? [] : songs() ? panes : names[view.show] ? [names[view.show]] : []);

function panesChanged() {
  view.panes = panes.map((p) => p.field);
  save();
  refresh({ top: true });
}

/** Adds a browser column in its usual place, or removes it. */
function togglePane(field) {
  const shown = panes.find((p) => p.field === field);
  if (shown) {
    if (panes.length === 1) return;
    panes = panes.filter((p) => p !== shown);
    shown.root.remove();
  } else {
    const order = Object.keys(FIELDS), pane = makePane(field);
    const at = panes.findIndex((p) => order.indexOf(p.field) > order.indexOf(field));
    panes.splice(at < 0 ? panes.length : at, 0, pane);
    $("browser").insertBefore(pane.root, at < 0 ? null : panes[at + 1].root);
  }
  panesChanged();
}

const label = (pane, v) => (pane.field === "composer" ? dates(v.label) : v.label);
function all(pane) {
  const [one, many] = FIELDS[pane.field], count = pane.values.length;
  return `All (${count.toLocaleString()} ${count === 1 ? one : many})`;
}

// ---- track list

const BLOCK = 100;
let version = 0, blocks = new Map(), total = 0;
let playing = { track: null, paused: false, position: 0, duration: 0 };
let picked = new Set(); // row numbers in the current list

function track(i) {
  const n = Math.floor(i / BLOCK);
  if (!blocks.has(n)) {
    const mine = blocks, v = version;
    mine.set(n, null);
    invoke("rows", { version: v, start: n * BLOCK, count: BLOCK })
      .then((rows) => {
        if (rows && mine === blocks) {
          mine.set(n, rows);
          if (songs()) tracks.schedule();
          else albumList.schedule();
        }
      })
      .catch((e) => { mine.delete(n); fail(e); });
  }
  return blocks.get(n)?.[i % BLOCK];
}

/** Plays from a row, going on to the end of the list or of a part of it. */
const play = (index, start = 0, count = total) => invoke("play", { version, index, start, count }).catch(playFailed);

// The number of a row, in playlists.
const NUMBER = { label: "#", width: 46, number: true };
const column = (c) => COLUMNS[c] ?? NUMBER;
/** Playlists have a switch of their own for the covers. */
const artworkSwitch = () => (playlist() ? "listArtwork" : "artwork");
const artwork = () => view[artworkSwitch()];
const shownColumns = () => (playlist() ? ["position", ...view.columns] : view.columns);
const width = (c) => view.widths[c] ?? column(c).width;

const coverLayer = document.createElement("div");
coverLayer.id = "covers";
const tracks = new List($("track-list"), {
  draw(row, i) {
    const t = track(i);
    row.classList.add("track");
    row.classList.toggle("selected", picked.has(i));
    row.classList.toggle("playing", !!t && t.id === playing.track);
    const columns = shownColumns();
    while (row.childElementCount > columns.length) row.lastChild.remove();
    columns.forEach((c, n) => {
      const cell = row.children[n] ?? row.appendChild(document.createElement("span"));
      cell.className = column(c).number ? "cell number" : "cell";
      cell.style.width = `${width(c)}px`;
      cell.textContent = c === "position" ? i + 1 : t ? (COLUMNS[c].text?.(t) ?? t[c] ?? "") : "";
    });
  },
  select(i, { toggle, from }) {
    if (toggle) picked.delete(i) || picked.add(i);
    else {
      picked = new Set();
      for (let n = Math.min(i, from); n <= Math.max(i, from); n++) picked.add(n);
    }
  },
  selected: (i) => picked.has(i),
  open: (i) => play(i),
  beside: drawCovers,
  menu(x, y) {
    const rows = [...picked].sort((a, b) => a - b);
    openMenu(trackItems(rows, () => play(tracks.cursor)), x, y);
  },
});
$("track-list").append(coverLayer);
$("track-list").addEventListener("scroll", () => ($("columns").scrollLeft = $("track-list").scrollLeft));

/** The menu for some rows of the current list. */
const trackItems = (rows, run) => [
  { label: "Play", run }, null,
  { label: "Play Next", run: () => queueRows(rows, true) }, { label: "Add to Up Next", run: () => queueRows(rows, false) },
];
const queueRows = (rows, first) => invoke("queue_rows", { version, rows, first }).then((done) => done && queue.added(), fail);

function drawColumns() {
  const bar = document.createElement("div"), [sort, descending] = sorting();
  if (artwork()) bar.append(...artTitle());
  for (const c of shownColumns()) {
    const b = document.createElement("button");
    b.className = column(c).number ? "column number" : "column";
    b.dataset.column = c;
    b.style.width = `${width(c)}px`;
    b.textContent = column(c).label;
    if (sort === c) {
      b.ariaSort = descending ? "descending" : "ascending";
      b.textContent += descending ? " ▾" : " ▴";
    }
    b.addEventListener("click", () => {
      if (!b.moved) sortTracks(c);
    });
    b.addEventListener("pointerdown", (e) => { if (!e.button && c !== "position") moveColumn(b, e); });
    b.addEventListener("keydown", (e) => {
      const step = e.altKey && c !== "position" && { ArrowLeft: -1, ArrowRight: 1 }[e.key];
      if (!step) return;
      e.preventDefault();
      const i = view.columns.indexOf(c);
      placeColumn(c, step < 0 ? i - 1 : i + 2);
      $("columns").querySelector(`[data-column="${c}"]`).focus();
    });
    const grip = document.createElement("span");
    grip.className = "grip";
    grip.title = "Drag to resize, double-click to fit";
    grip.addEventListener("dblclick", () => fitColumn(c));
    grip.addEventListener("pointerdown", (e) => {
      if (e.button) return;
      e.preventDefault();
      const start = e.clientX - width(c);
      drag(grip, e, (m) => {
        view.widths[c] = Math.max(36, m.clientX - start);
        b.style.width = `${view.widths[c]}px`;
        sizeTracks();
      });
    });
    bar.append(b, grip);
  }
  // Lets the header scroll as far as the list with its scroll bar does.
  const end = document.createElement("span");
  end.style.flex = "0 0 24px";
  bar.append(end);
  $("columns").replaceChildren(bar);
  sizeTracks();
  $("columns").scrollLeft = $("track-list").scrollLeft;
}

/** The title of the covers: sorts by album artist and then album. */
function artTitle() {
  const b = document.createElement("button"), grip = document.createElement("span");
  b.id = "art-title";
  b.textContent = "Album by Artist";
  const [sort, descending] = sorting();
  if (sort === "album_artist") b.ariaSort = descending ? "descending" : "ascending";
  b.addEventListener("click", () => sortTracks("album_artist"));
  grip.className = "grip";
  grip.title = "Drag to resize the covers";
  grip.addEventListener("pointerdown", (e) => {
    if (e.button) return;
    e.preventDefault();
    const start = e.clientX - view.art;
    drag(grip, e, (m) => {
      view.art = Math.max(60, Math.min(420, m.clientX - start));
      sizeTracks();
      tracks.setGroups(grouping());
    });
  });
  return [b, grip];
}

let albums = [];
/** Gives the list the albums, if covers are to be shown beside them. */
const grouping = () => ({
  starts: artwork() ? albums : [],
  // A cover has 4 pixels of space above and below it.
  least: Math.ceil((view.art - 12 + 8) / ROW),
  side: view.art,
});

function toggleArtwork() {
  view[artworkSwitch()] = !artwork();
  save();
  drawColumns();
  tracks.setGroups(grouping());
}

function sizeTracks() {
  const side = artwork() ? view.art : 0;
  $("tracks").style.setProperty("--art", `${side}px`);
  $("tracks").style.setProperty("--all", `${shownColumns().reduce((n, c) => n + width(c), side)}px`);
  tracks.schedule();
}

/** Makes a column just wide enough for its title and the rows on screen. */
function fitColumn(c) {
  const n = shownColumns().indexOf(c), box = $("track-list").getBoundingClientRect();
  const cells = [...tracks.rows.children].filter((row) => {
    const r = row.getBoundingClientRect();
    return r.bottom > box.top && r.top < box.bottom;
  }).map((row) => row.children[n]);
  const all = [$("columns").querySelector(`[data-column="${c}"]`), ...cells];
  all.forEach((e) => (e.style.width = "max-content"));
  view.widths[c] = Math.max(36, ...all.map((e) => Math.ceil(e.getBoundingClientRect().width)));
  save();
  drawColumns();
}

/** Moves a column to before the one that is at `to` now. */
function placeColumn(c, to) {
  const from = view.columns.indexOf(c);
  to = Math.max(0, Math.min(to, view.columns.length));
  if (to === from || to === from + 1) return;
  view.columns.splice(from, 1);
  view.columns.splice(to > from ? to - 1 : to, 0, c);
  save();
  drawColumns();
}

/** Lets a column title be dragged to another place. */
function moveColumn(b, e) {
  const start = e.clientX, mark = document.createElement("span");
  let to = null;
  mark.id = "drop-mark";
  b.moved = false;
  drag(b, e, (m) => {
    if (!b.moved && Math.abs(m.clientX - start) < 5) return;
    b.moved = true;
    b.classList.add("moving");
    const list = $("track-list"), box = $("columns").getBoundingClientRect();
    if (m.clientX < box.left + 20) list.scrollLeft -= 12;
    else if (m.clientX > box.right - 20) list.scrollLeft += 12;
    $("columns").scrollLeft = list.scrollLeft;
    const all = [...$("columns").querySelectorAll(".column:not([data-column=position])")].map((o) => o.getBoundingClientRect());
    to = all.filter((r) => m.clientX > r.left + r.width / 2).length;
    const x = to < all.length ? all[to].left : all.at(-1).right;
    mark.style.left = `${Math.max(0, x - b.parentElement.getBoundingClientRect().left - 1)}px`;
    b.parentElement.append(mark);
  }, (cancelled) => {
    mark.remove();
    b.classList.remove("moving");
    if (to !== null && !cancelled) placeColumn(b.dataset.column, to);
  });
}

/** Follows the mouse until the button is released. Escape cancels a move. */
function drag(element, e, move, done) {
  let cancelled = false;
  const cancel = () => { cancelled = true; };
  const key = (k) => {
    if (k.key !== "Escape") return;
    cancel();
    element.releasePointerCapture(e.pointerId);
  };
  element.setPointerCapture(e.pointerId);
  element.addEventListener("pointermove", move);
  element.addEventListener("pointercancel", cancel);
  addEventListener("keydown", key);
  element.addEventListener("lostpointercapture", () => {
    element.removeEventListener("pointermove", move);
    element.removeEventListener("pointercancel", cancel);
    removeEventListener("keydown", key);
    save();
    done?.(cancelled);
  }, { once: true });
}

// ---- asking the backend

// ---- albums, artists and genres

const albumList = new Albums($("album-list"), {
  track, play, time, cover,
  menu: (start, count, run, x, y) => openMenu(trackItems(Array.from({ length: count }, (_, n) => start + n), run), x, y),
  isPlaying: (t) => t.id === playing.track,
});
/** A picture of the album of a track; see `picture`. */
function cover(t, size, copy) {
  const p = picture(t, size, copy);
  askSoon([p]);
  return p && !p.failed ? p.image : noCover();
}
const scrolled = {}; // how far each view was scrolled

/** Switches to another view. */
function show(name) {
  if (name === view.show) return focusView();
  scrolled[view.show] = (songs() ? $("track-list") : $("album-list")).scrollTop;
  view.show = name;
  save();
  arrange();
  refresh({ scroll: scrolled[name] ?? 0 }).then(focusView);
}

/** Sorts the Albums view. */
function sortAlbums(by) {
  if (by === view.albumSort) return;
  view.albumSort = by;
  save();
  arrange();
  refresh({ top: true }).then(focusView);
}

const focusView = () => (songs() ? $("track-list") : $("album-list")).focus();

/** Puts the parts of the current view in the window, still empty. */
function arrange() {
  $("library").hidden = !songs();
  $("browser").hidden = $("splitter").hidden = !!playlist();
  drawColumns();
  $("album-view").hidden = songs();
  blocks = new Map();
  total = 0;
  picked = new Set();
  albums = [];
  Object.assign(tracks, grouping());
  tracks.setCount(0);
  albumList.clear(view.show === "albums", sorting()[0]);
  $("names").hidden = !names[view.show];
  $("names").replaceChildren(...(names[view.show] ? [names[view.show].root] : []));
  names[view.show]?.list.render();
  $(songs() ? "tracks" : "albums-box").append($("empty"));
  markView();
}

function markView() {
  for (const b of $("sidebar").querySelectorAll("button")) b.ariaCurrent = b.dataset.view === view.show ? "page" : null;
}

let playlists = [];

/** Lists the playlists in the sidebar. */
async function loadPlaylists() {
  let now;
  try { now = await invoke("playlists"); } catch (e) { return fail(e); }
  if (JSON.stringify(now) !== JSON.stringify(playlists)) {
    playlists = now;
    $("playlists-title").hidden = !now.length;
    $("playlists").replaceChildren(...now.map((p) => {
      const b = document.createElement("button"), name = document.createElement("span");
      b.innerHTML = '<svg viewBox="0 0 20 20"><path d="M3 4.5h9M3 8.5h9M3 12.5h5M13.5 15V7.5l4-1"/><ellipse cx="11.6" cy="15" rx="2" ry="1.7"/></svg>';
      b.dataset.view = LIST + p.id;
      b.title = `${p.name}\n${p.tracks.toLocaleString()} ${p.tracks === 1 ? "track" : "tracks"}`;
      name.textContent = p.name;
      b.append(name);
      return b;
    }));
    markView();
  }
  // It may have been deleted.
  if (playlist() && !now.some((p) => p.id === playlist())) show("songs");
}

let latest = 0;
let status = { phase: "connecting" };

/** Asks for the panes and tracks again. Only the newest answer is used. */
async function refresh({ top = false, scroll } = {}) {
  const mine = ++latest, shown = narrowing();
  const query = {
    panes: shown.map((p) => [p.field, [...p.selected]]), search: $("search").value,
    playlist: playlist(), sort: sorting()[0], descending: sorting()[1],
  };
  let r, first;
  try {
    r = await invoke("browse", { query });
    if (!songs() && mine === latest) first = await invoke("rows_at", { version: r.version, at: r.albums });
  } catch (e) { return fail(e); }
  if (mine !== latest || first === null) return;
  r.panes.forEach((values, n) => {
    shown[n].values = values;
    shown[n].selected = new Set(r.selected[n]);
    shown[n].list.setCount(values.length + 1);
  });
  version = r.version;
  total = r.tracks;
  blocks = new Map();
  picked = new Set();
  if (songs()) {
    albums = r.albums;
    Object.assign(tracks, grouping());
    tracks.setCount(r.tracks, { top });
    if (scroll !== undefined) $("track-list").scrollTop = scroll;
  } else {
    albumList.set(r.albums, first, r.tracks, top || scroll !== undefined);
    if (scroll) $("album-list").scrollTop = scroll;
  }
  const days = r.duration_ms / 86400000, hours = r.duration_ms / 3600000;
  const length = days >= 1 ? `${days.toFixed(1)} days` : hours >= 1 ? `${hours.toFixed(1)} hours` : `${Math.round(hours * 60)} ${Math.round(hours * 60) === 1 ? "minute" : "minutes"}`;
  const more = playlists.find((p) => p.id === playlist())?.others;
  const others = more ? ` (${more.toLocaleString()} ${more === 1 ? "entry isn’t" : "entries aren’t"} in your music library)` : "";
  const many = songs() ? "" : `${r.albums.length.toLocaleString()} ${r.albums.length === 1 ? "album" : "albums"}, `;
  $("summary").textContent = r.tracks ? `${many}${r.tracks.toLocaleString()} ${r.tracks === 1 ? "track" : "tracks"}, ${length}${others}` : "";
  drawEmpty();
}

function drawEmpty() {
  const filtered = $("search").value || narrowing().some((p) => p.selected.size);
  $("empty").hidden = total > 0;
  // Until the first load is done there is nothing to use, so show it clearly.
  const loading = !total && !filtered && !playlist() && !["signed_out", "failed", "up_to_date"].includes(status.phase);
  document.documentElement.classList.toggle("busy", loading);
  $("loading").hidden = !loading;
  showProgress($("loading"));
  const saving = status.total && status.done >= status.total;
  $("loading-count").textContent = !loading || !status.total ? "" : saving ? "Almost done…"
    : `${status.done.toLocaleString()} of ${status.total.toLocaleString()} tracks`;
  $("empty-text").textContent = filtered ? "No tracks match." : playlist() ? "This playlist is empty." : status.phase === "signed_out" ? "Sign in to load your library."
    : status.phase === "failed" ? "Your library hasn’t been loaded yet." : status.phase === "up_to_date" ? "Your library is empty."
    : status.phase === "connecting" ? "Connecting to Jellyfin…" : "Loading your library…";
}

/** Shows how far the current work is, or just that it is going on. */
function showProgress(bar) {
  if (status.total) {
    bar.max = status.total;
    bar.value = status.done;
  } else {
    bar.removeAttribute("value");
  }
}

function fail(e) {
  $("sync").textContent = String(e);
  $("sync").className = "error";
}

function showStatus(s) {
  const offline = (phase) => ["connecting", "failed", "signed_out"].includes(phase);
  if (offline(status.phase) && !offline(s.phase)) retryCovers();
  status = s;
  const n = s.total ? ` ${s.done.toLocaleString()} of ${s.total.toLocaleString()}` : "";
  $("sync").className = s.phase === "failed" ? "error" : "";
  $("sync").textContent = {
    connecting: "Connecting…", signed_out: s.message || "Not signed in", syncing: `Loading changes…${n}`,
    checking: `Checking all tracks…${n}`, up_to_date: "Up to date", failed: s.message, waiting: s.message,
  }[s.phase];
  $("sync").title = s.detail;
  $("sync-progress").hidden = !["connecting", "syncing", "checking"].includes(s.phase);
  showProgress($("sync-progress"));
  $("sign-in-again").hidden = s.phase !== "signed_out";
  drawEmpty();
}

// ---- playback

const control = (action) => invoke("control", { action }).catch(playFailed);

function playFailed(e) {
  $("title").textContent = "Can’t play";
  $("artist").textContent = String(e);
}

let seeking = false, queue;
function showPlaying(p) {
  const changed = p.track !== playing.track;
  playing = p;
  const t = p.details, on = !!p.track;
  $("title").textContent = t?.name ?? (p.error ? "Can’t play" : "");
  $("artist").textContent = p.error ?? (t ? [t.artist, t.album].filter(Boolean).join(" — ") : "");
  document.title = t ? `${t.name} – MyTunes` : "MyTunes";
  const pause = on && !p.paused;
  $("play-icon").setAttribute("d", pause ? "M4 3h4v14H4zM12 3h4v14h-4z" : "M4 2l14 8-14 8z");
  $("play").ariaLabel = $("play").title = pause ? "Pause" : "Play";
  $("previous").disabled = $("next").disabled = !on;
  $("seek").disabled = !on || !p.duration;
  $("seek").max = p.duration || 1;
  if (!seeking) $("seek").value = p.position;
  showTimes(seeking ? Number($("seek").value) : p.position);
  if (changed) {
    tracks.render();
    albumList.schedule();
    showCover(t);
  }
  queue?.playerChanged(p.queue);
}

// ---- artwork

const coverAddress = (id, size) => `${convertFileSrc("", "art")}${id}/${size}`;
const albumOf = (t) => t && [t.album_artist, t.album].join("\n");
let covered = null; // the track that the cover belongs to

function showCover(t) {
  // Between tracks of an album the picture stays until the next one is there.
  if (!t || albumOf(t) !== albumOf(covered)) hideCover();
  covered = t;
  if (!t) return;
  const image = new Image();
  image.onload = () => {
    if (covered !== t) return;
    const small = $("cover").firstChild;
    small.src = image.src;
    small.alt = `Cover of ${t.album || t.name}`;
    $("cover").hidden = false;
    if ($("artwork").open) enlarge();
  };
  image.onerror = () => { if (covered === t) hideCover(); };
  image.src = coverAddress(t.id, Math.ceil(56 * devicePixelRatio));
}

// Covers beside the track list, the most recently seen last. Reusing the
// pictures avoids asking for them again when scrolling back.
const COVERS = 300;
const pictures = new Map();
const waiting = new Set();
let asking;

/** The cover of a track's album, if it has one, to be shown `size` pixels large.
 *  An image can be in one place only, so a second one is another `copy`. */
function picture(t, size, copy = 0) {
  if (!t?.album) return undefined;
  const pixels = Math.ceil((size * devicePixelRatio) / 100) * 100, address = `${t.id}/${pixels}?${t.etag ?? ""}`, key = `${address}#${copy}`;
  let p = pictures.get(key);
  if (!p) {
    p = { address: `${convertFileSrc("", "art")}${address}`, image: document.createElement("img") };
    p.image.alt = "";
    p.image.draggable = false;
    p.image.onerror = () => { p.failed = true; p.image.replaceWith(noCover()); };
  }
  pictures.delete(key);
  pictures.set(key, p);
  while (pictures.size > COVERS) pictures.delete(pictures.keys().next().value);
  return p;
}

/** Asks for the pictures that are still in the window in a moment, so not for
 *  those that only fly past while scrolling. */
function askSoon(list) {
  for (const p of list) if (p && !p.failed && !p.image.src) waiting.add(p);
  clearTimeout(asking);
  asking = setTimeout(() => {
    for (const p of waiting) if (p.image.isConnected) p.image.src = p.address;
    waiting.clear();
  }, 80);
}

function drawCovers(groups) {
  const copies = new Map();
  const wanted = groups.map((g) => {
    const t = track(g.start);
    const copy = copies.get(t?.id) ?? 0;
    copies.set(t?.id, copy + 1);
    return { g, t, p: picture(t, view.art - 12, copy) };
  });
  coverLayer.replaceChildren(...wanted.map(({ g, t, p }) => {
    const album = document.createElement("div"), box = document.createElement("div");
    album.className = "album";
    album.style.top = `${g.line * ROW}px`;
    album.style.height = `${g.lines * ROW}px`;
    box.className = "art";
    if (p && !p.failed) box.append(p.image);
    else if (t) box.append(noCover());
    album.append(box);
    return album;
  }));
  askSoon(wanted.map(({ p }) => p));
}

function noCover() {
  const e = document.createElement("div");
  e.className = "no-cover";
  e.textContent = "♪";
  return e;
}

/** Tries covers again that couldn't be had, once there is a connection. */
function retryCovers() {
  for (const [key, p] of pictures) if (p.failed) pictures.delete(key);
  tracks.schedule();
  albumList.schedule();
}

function hideCover() {
  $("cover").hidden = true;
  $("artwork").close();
}

function enlarge() {
  const large = $("artwork").querySelector("img");
  // The small picture is shown until the large one is there.
  large.src = $("cover").firstChild.src;
  large.alt = $("cover").firstChild.alt;
  const image = new Image(), t = covered;
  image.onload = () => { if (covered === t) large.src = image.src; };
  image.src = coverAddress(t.id, 1600);
  if (!$("artwork").open) $("artwork").showModal();
}
$("cover").addEventListener("click", enlarge);
$("artwork").addEventListener("click", () => $("artwork").close());

function showTimes(position) {
  const known = playing.track && playing.duration;
  $("elapsed").textContent = known ? time(position * 1000) : "";
  $("remaining").textContent = known ? `-${time(Math.max(0, playing.duration - position) * 1000)}` : "";
  $("seek").ariaValueText = known ? `${time(position * 1000)} of ${time(playing.duration * 1000)}` : "";
}

/** Pauses or resumes. If nothing is playing, goes on with Up Next, or else
 *  starts the selected track. */
async function playPause() {
  if (playing.track) return control(playing.paused ? "resume" : "pause");
  try {
    if (await invoke("play_queue")) return;
  } catch (e) { return playFailed(e); }
  if (!songs()) albumList.playSelected();
  else if (total) tracks.open(picked.size ? Math.min(...picked) : 0);
}
$("play").addEventListener("click", playPause);
$("previous").addEventListener("click", () => control("previous"));
$("next").addEventListener("click", () => control("next"));
$("seek").addEventListener("input", () => { seeking = true; showTimes(Number($("seek").value)); });
$("seek").addEventListener("change", () => {
  control({ seek: Number($("seek").value) }).finally(() => (seeking = false));
});
$("volume").value = view.volume;
$("volume").addEventListener("input", () => { view.volume = Number($("volume").value); control({ volume: view.volume }); });
$("volume").addEventListener("change", save);
addEventListener("keydown", (e) => {
  if (e.key !== " " || e.defaultPrevented || /^(INPUT|BUTTON|SELECT)$/.test(e.target.tagName) || $("sign-in").open || $("artwork").open) return;
  e.preventDefault();
  playPause();
});
showPlaying(playing);

queue = new QueuePanel({ cover, time, drag, fail, menu: openMenu });

const levellings = { album: "By album", track: "By track", off: "Off" };

// ---- menus

let menuBack;
function openMenu(items, x, y) {
  const back = (menuBack = document.activeElement);
  $("menu").replaceChildren(...items.map((item) => {
    if (!item) return document.createElement("hr");
    if (item.heading) {
      const h = document.createElement("div");
      h.className = "heading";
      h.textContent = item.heading;
      return h;
    }
    const b = document.createElement("button");
    b.textContent = item.label;
    b.setAttribute("role", item.checked === undefined ? "menuitem" : "menuitemcheckbox");
    if (item.checked !== undefined) b.ariaChecked = item.checked;
    b.addEventListener("click", () => { closeMenu(); back?.focus(); item.run(); });
    return b;
  }));
  $("menu").hidden = false;
  const { width: w, height: h } = $("menu").getBoundingClientRect();
  $("menu").style.left = `${Math.max(4, Math.min(x, innerWidth - w - 4))}px`;
  $("menu").style.top = `${Math.max(4, Math.min(y, innerHeight - h - 4))}px`;
  $("menu").querySelector("button").focus();
}
const closeMenu = () => ($("menu").hidden = true);
addEventListener("pointerdown", (e) => { if (!$("menu").contains(e.target)) closeMenu(); }, true);
addEventListener("blur", closeMenu);
$("menu").addEventListener("keydown", (e) => {
  const b = [...$("menu").querySelectorAll("button")], i = b.indexOf(document.activeElement);
  if (e.key === "Escape") { closeMenu(); menuBack?.focus(); }
  else if (e.key === "ArrowDown") b[(i + 1) % b.length].focus();
  else if (e.key === "ArrowUp") b[(i + b.length - 1) % b.length].focus();
  else return;
  e.preventDefault();
});

const columnItems = () => Object.entries(COLUMNS).map(([c, { label: text }]) => ({
  label: text,
  checked: view.columns.includes(c),
  run() {
    if (!view.columns.includes(c)) view.columns.push(c);
    else if (view.columns.length > 1) view.columns = view.columns.filter((o) => o !== c);
    save();
    drawColumns();
  },
}));
$("columns").addEventListener("contextmenu", (e) => { e.preventDefault(); openMenu(columnItems(), e.clientX, e.clientY); });
addEventListener("contextmenu", (e) => { if (e.target.tagName !== "INPUT") e.preventDefault(); });

$("view-button").addEventListener("click", () => {
  const box = $("view-button").getBoundingClientRect();
  const account = status.phase === "signed_out"
    ? { label: "Sign in…", run: openSignIn }
    : { label: "Sign out", run: () => { if (confirm("Sign out and remove the local copy of your library?")) invoke("sign_out").catch(fail); } };
  openMenu([
    ...Object.entries(SHOWS).map(([v, s]) => ({ label: s.label, checked: view.show === v, run: () => show(v) })),
    ...(view.show !== "albums" ? [] : [null, { heading: "Sort albums by" }, ...Object.entries(ALBUM_SORTS).map(([by, text]) => ({
      label: text, checked: view.albumSort === by, run: () => sortAlbums(by),
    }))]),
    null, { label: "Sidebar", checked: view.sidebar, run() { view.sidebar = !view.sidebar; save(); sizeSidebar(); } },
    { label: "Composer dates", checked: view.dates, run() { view.dates = !view.dates; save(); panes.forEach((p) => p.list.render()); tracks.render(); } },
    { label: "Album artwork", checked: artwork(), run: toggleArtwork },
    null, { heading: "Volume levelling (from the next track)" },
    ...Object.entries(levellings).map(([l, text]) => ({
      label: text, checked: view.levelling === l, run() { view.levelling = l; save(); control({ levelling: l }); },
    })),
    null, { heading: "Browser columns" },
    ...Object.entries(FIELDS).map(([f, [, many]]) => ({
      label: many, checked: panes.some((p) => p.field === f), run: () => togglePane(f),
    })),
    null, { heading: "Track list columns" }, ...columnItems(), null, account,
    null, { label: "About MyTunes", run: showAbout },
  ], box.right - 190, box.bottom + 4);
});

async function showAbout() {
  try {
    const { version, mpv, project } = await invoke("about");
    $("about-version").textContent = `Version ${version}`;
    $("about-mpv").textContent = mpv ?? "";
    $("about-project").textContent = project;
    if (!$("about").open) $("about").showModal();
  } catch (e) {
    fail(e);
  }
}
$("about-project").addEventListener("click", (e) => { e.preventDefault(); invoke("open_project").catch(fail); });

// ---- search, splitter, sign-in

let searching;
$("search").addEventListener("input", () => {
  clearTimeout(searching);
  searching = setTimeout(() => refresh({ top: true }), 120);
});
$("search").addEventListener("keydown", (e) => { if (e.key === "ArrowDown") focusView(); });
addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key === "f") { e.preventDefault(); $("search").select(); }
});

function sizeSidebar(width = view.side) {
  view.side = Math.round(Math.max(110, Math.min(400, width)));
  $("sidebar").style.width = `${view.side}px`;
  $("sidebar").hidden = $("side-grip").hidden = !view.sidebar;
}
sizeSidebar();
$("side-grip").addEventListener("pointerdown", (e) => drag($("side-grip"), e, (m) => sizeSidebar(m.clientX)));
$("side-grip").addEventListener("keydown", (e) => {
  const step = { ArrowLeft: -10, ArrowRight: 10 }[e.key];
  if (step) { e.preventDefault(); sizeSidebar(view.side + step); save(); }
});
$("sidebar").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) show(b.dataset.view); });
$("playlists").addEventListener("contextmenu", (e) => {
  const b = e.target.closest("button");
  if (!b) return;
  const add = (first) => invoke("queue_playlist", { playlist: b.dataset.view.slice(LIST.length), first }).then(() => queue.added(), fail);
  openMenu([{ label: "Play Next", run: () => add(true) }, { label: "Add to Up Next", run: () => add(false) }], e.clientX, e.clientY);
});
$("sidebar").addEventListener("keydown", (e) => {
  const step = { ArrowUp: -1, ArrowDown: 1 }[e.key], all = [...$("sidebar").querySelectorAll("button")];
  if (step) { e.preventDefault(); all[all.indexOf(document.activeElement) + step]?.focus(); }
});

const setHeight = (h) => {
  view.height = Math.max(0.12, Math.min(0.8, h));
  $("browser").style.height = `${view.height * 100}%`;
};
setHeight(view.height);
$("splitter").addEventListener("pointerdown", (e) => drag($("splitter"), e, (m) => {
  const box = $("library").getBoundingClientRect();
  setHeight((m.clientY - box.top) / box.height);
}));
$("splitter").addEventListener("keydown", (e) => {
  const step = { ArrowUp: -0.03, ArrowDown: 0.03 }[e.key];
  if (step) { e.preventDefault(); setHeight(view.height + step); save(); }
});

const form = $("sign-in").querySelector("form");
function openSignIn() {
  $("sign-in-error").textContent = "";
  if (!$("sign-in").open) $("sign-in").showModal();
}
$("sign-in-again").addEventListener("click", openSignIn);
$("sign-in-cancel").addEventListener("click", () => $("sign-in").close());
form.addEventListener("submit", async (e) => {
  e.preventDefault();
  const submit = form.querySelector("[type=submit]");
  submit.disabled = true;
  submit.textContent = "Signing in…";
  $("sign-in-error").textContent = "";
  try {
    await invoke("sign_in", Object.fromEntries(new FormData(form)));
    $("sign-in").close();
  } catch (error) {
    $("sign-in-error").textContent = String(error);
  } finally {
    form.elements.password.value = "";
    submit.disabled = false;
    submit.textContent = "Sign in";
  }
});

// ---- start

arrange();
await listen("status", (e) => {
  const first = e.payload.phase === "signed_out" && status.phase !== "signed_out" && !total && !e.payload.message;
  showStatus(e.payload);
  if (first) openSignIn();
});
await listen("library-changed", () => {
  loadPlaylists().then(() => refresh());
  invoke("tidy_queue").catch(() => {}).then(() => queue.libraryChanged());
});
await listen("history", () => queue.historyChanged());
await listen("player", (e) => showPlaying(e.payload));
control({ volume: view.volume });
control({ levelling: view.levelling });
try {
  const s = await invoke("start");
  form.elements.server.value = s.settings.server;
  form.elements.alternate.value = s.settings.alternate;
  total = s.tracks;
  showStatus(s.status);
  if (s.status.phase === "signed_out" && !s.tracks) openSignIn();
  await loadPlaylists();
  await refresh();
} catch (e) {
  fail(e);
}
