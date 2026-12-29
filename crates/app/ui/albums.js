// Albums with their covers, in one of two ways: a grid where one album at a time
// opens below its row, or a list with the tracks of every album. Only what is in
// view is drawn. The albums are parts of the current track list, so a track is
// known by its row number in that list.

import { ROW } from "./list.js";

const PAD = 14;
const COVER = 150;
const CELL = { cover: 142, most: 220, gap: 18, text: 50 }; // covers in the grid grow to fill the width
const PANEL = { head: 58, foot: 22 };
const BLOCK = { head: 44, gap: 26, side: COVER + 22 };
const LINE = 400; // the least width of a column of tracks
const EXTRA = 300; // pixels drawn above and below the view

const plain = (s) => s.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase();
const element = (tag, className, text) => {
  const e = document.createElement(tag);
  if (className) e.className = className;
  if (text !== undefined) e.textContent = text;
  return e;
};

export class Albums {
  /** `track(i)` gives a row, or nothing until it is there; `cover(track, size)`
   *  gives a picture; `play(i, start, count)` plays from a row, within a part of
   *  the list; `isPlaying(track)`; `time(ms)`; `menu(start, count, play, x, y)`
   *  opens the menu for some rows. */
  constructor(box, { track, cover, play, isPlaying, time, menu }) {
    Object.assign(this, { box, track, cover, play, isPlaying, time, menu });
    this.space = element("div", "space");
    this.layer = element("div");
    box.append(this.space, this.layer);
    this.drawn = new Map();
    this.clear(true);
    box.addEventListener("scroll", () => this.schedule(false));
    new ResizeObserver(() => { this.#layout(); this.schedule(); }).observe(box);
    box.addEventListener("click", (e) => this.#click(e));
    box.addEventListener("dblclick", (e) => {
      const row = e.target.closest(".line");
      if (row) this.#playRow(Number(row.dataset.row));
    });
    box.addEventListener("contextmenu", (e) => this.#context(e));
    box.addEventListener("keydown", (e) => this.#key(e));
    this.typed = "";
  }

  /** `by` is the field that the albums are sorted by, for finding by typing. */
  clear(grid, by = "album") {
    this.grid = grid;
    this.by = by;
    this.albums = [];
    this.total = 0;
    this.open = -1; // the album whose tracks are shown, in the grid
    this.cursor = 0; // the album that the keyboard is on, in the grid
    this.picked = -1; // the selected track
    this.#layout();
    this.render();
  }

  /** Shows albums that start at the rows `starts`, of which `first` are the
   *  first tracks. The open album stays open if it is still there. */
  set(starts, first, total, top) {
    const key = (a) => a && `${a.first?.album_artist}\n${a.first?.album}`;
    const [open, cursor] = [key(this.albums[this.open]), key(this.albums[this.cursor])];
    this.albums = starts.map((start, n) => ({ start, count: (starts[n + 1] ?? total) - start, first: first[n] }));
    this.total = total;
    const find = (k) => (k === undefined ? -1 : this.albums.findIndex((a) => key(a) === k));
    this.open = top ? -1 : find(open);
    this.cursor = top ? 0 : Math.max(0, find(cursor));
    this.picked = -1;
    this.#layout();
    if (top) this.box.scrollTop = 0;
    this.render();
  }

  // ---- places

  #layout() {
    this.width = this.box.clientWidth;
    const inside = this.width - 2 * PAD;
    this.columns = Math.max(1, Math.floor(inside / (CELL.cover + CELL.gap)));
    this.size = Math.max(40, Math.min(CELL.most, Math.floor(inside / this.columns) - CELL.gap));
    this.cell = this.size + CELL.text;
    this.lines = Math.max(1, Math.min(3, Math.floor((this.grid ? inside - 32 : inside - BLOCK.side) / LINE)));
    let height;
    if (this.grid) {
      this.panel = this.open < 0 ? 0 : PANEL.head + this.#height(this.albums[this.open]) + PANEL.foot;
      height = Math.ceil(this.albums.length / this.columns) * this.cell + this.panel;
    } else {
      height = 0;
      for (const a of this.albums) {
        a.top = PAD + height;
        a.height = Math.max(COVER, BLOCK.head + this.#height(a)) + BLOCK.gap;
        height += a.height;
      }
    }
    this.space.style.height = `${this.albums.length ? height + 2 * PAD : 0}px`;
  }

  /** How high the tracks of an album are. */
  #height = (a) => Math.ceil(a.count / this.lines) * ROW;
  #gridRow = (n) => Math.floor(n / this.columns);
  #cellTop(n) {
    const row = this.#gridRow(n);
    return PAD + row * this.cell + (this.open >= 0 && row > this.#gridRow(this.open) ? this.panel : 0);
  }
  #panelTop = () => this.#cellTop(this.open) + this.cell;

  /** The album that a track belongs to. */
  #albumOf(i) {
    let low = 0, high = this.albums.length - 1;
    while (low < high) {
      const mid = (low + high + 1) >> 1;
      if (this.albums[mid].start <= i) low = mid;
      else high = mid - 1;
    }
    return low;
  }

  // ---- drawing

  /** Draws soon. `changed` is false if only the scroll position differs. */
  schedule(changed = true) {
    this.changed ||= changed;
    this.frame ??= requestAnimationFrame(() => {
      this.frame = undefined;
      this.render(this.changed);
    });
  }

  render(changed = true) {
    this.changed = false;
    const from = this.box.scrollTop - EXTRA, to = this.box.scrollTop + this.box.clientHeight + EXTRA;
    const wanted = new Map();
    this.albums.forEach((a, n) => {
      const top = this.grid ? this.#cellTop(n) : a.top;
      if (top < to && top + (this.grid ? this.cell : a.height) > from) wanted.set(`${n}`, () => (this.grid ? this.#cell(n) : this.#block(n)));
    });
    if (this.grid && this.open >= 0 && this.#panelTop() < to && this.#panelTop() + this.panel > from) wanted.set("open", () => this.#opened());
    for (const [key, e] of this.drawn) {
      if (changed || !wanted.has(key)) {
        e.remove();
        this.drawn.delete(key);
      }
    }
    for (const [key, draw] of wanted) {
      if (this.drawn.has(key)) continue;
      const e = draw();
      this.drawn.set(key, e);
      this.layer.append(e);
    }
    const current = this.grid && this.albums.length ? `album-${this.cursor}` : "";
    this.box.setAttribute("aria-activedescendant", current);
  }

  #cell(n) {
    const { first } = this.albums[n], e = element("div", "cell-album");
    e.id = `album-${n}`;
    e.dataset.album = n;
    e.setAttribute("role", "option");
    e.ariaSelected = n === this.open;
    e.ariaExpanded = n === this.open;
    e.classList.toggle("cursor", n === this.cursor && this.picked < 0);
    e.classList.toggle("open", n === this.open);
    const free = (this.width - 2 * PAD) / this.columns;
    e.style.cssText = `left:${PAD + (n % this.columns) * free}px;top:${this.#cellTop(n)}px;width:${free}px;height:${this.cell}px`;
    const picture = element("div", "picture");
    picture.style.setProperty("--cover", `${this.size}px`);
    picture.append(this.cover(first, this.size));
    e.append(picture, element("div", "name", first?.album || "No album"), element("div", "by", first?.album_artist || ""));
    e.title = [first?.album, first?.album_artist, first?.year].filter(Boolean).join("\n");
    return e;
  }

  /** The open album, below its row. */
  #opened() {
    const a = this.albums[this.open], e = element("div", "panel");
    e.dataset.album = this.open;
    e.style.cssText = `top:${this.#panelTop()}px;height:${this.panel - 8}px;--arrow:${PAD + ((this.open % this.columns) + 0.5) * ((this.width - 2 * PAD) / this.columns)}px`;
    e.append(this.#head(this.open, true), this.#tracks(a));
    return e;
  }

  #block(n) {
    const a = this.albums[n], e = element("div", "block");
    e.dataset.album = n;
    e.style.cssText = `top:${a.top}px;height:${a.height}px`;
    const picture = element("div", "picture"), rest = element("div", "rest");
    picture.append(this.cover(a.first, COVER));
    rest.append(this.#head(n, true), this.#tracks(a));
    e.append(picture, rest);
    return e;
  }

  #head(n) {
    const { first, count } = this.albums[n], e = element("div", "album-head"), text = element("div", "words");
    const play = element("button", "play-album", "▶");
    play.dataset.play = n;
    play.title = play.ariaLabel = `Play ${first?.album || "these tracks"}`;
    text.append(element("div", "name", first?.album || "No album"), element("div", "by",
      [first?.album_artist, first?.year, `${count.toLocaleString()} ${count === 1 ? "track" : "tracks"}`].filter(Boolean).join(" · ")));
    e.append(play, text);
    return e;
  }

  #tracks({ start, count }) {
    const e = element("div", "lines"), discs = this.track(start)?.disc !== this.track(start + count - 1)?.disc;
    e.style.gridTemplate = `repeat(${Math.ceil(count / this.lines)}, ${ROW}px) / repeat(${this.lines}, minmax(0, 1fr))`;
    for (let i = start; i < start + count; i++) {
      const t = this.track(i), row = element("div", "line");
      row.dataset.row = i;
      row.classList.toggle("selected", i === this.picked);
      row.classList.toggle("playing", !!t && this.isPlaying(t));
      if (t) {
        const number = t.track_no == null ? "" : discs && t.disc != null ? `${t.disc}-${t.track_no}` : t.track_no;
        const name = element("span", "what", t.name);
        if (t.artist && t.artist !== t.album_artist) name.append(element("span", "who", ` — ${t.artist}`));
        row.title = name.textContent;
        row.append(element("span", "no", number), name, element("span", "long", this.time(t.duration_ms)));
      }
      e.append(row);
    }
    return e;
  }

  // ---- opening, selecting, playing

  /** Opens an album, or closes it if it is open. Its cover stays in place. */
  toggle(n) {
    const before = this.#cellTop(n) - this.box.scrollTop;
    this.open = this.open === n ? -1 : n;
    this.cursor = n;
    this.picked = -1;
    this.#layout();
    this.box.scrollTop = this.#cellTop(n) - before;
    if (this.open >= 0) this.#reveal(this.#cellTop(n), this.cell + this.panel);
    this.render();
  }

  /** Scrolls as little as needed; if it doesn't all fit, its top is shown. */
  #reveal(top, height) {
    const { scrollTop, clientHeight } = this.box;
    if (top < scrollTop || height > clientHeight) this.box.scrollTop = top;
    else if (top + height > scrollTop + clientHeight) this.box.scrollTop = top + height - clientHeight;
  }

  #pick(i) {
    this.picked = i;
    const n = this.#albumOf(i), a = this.albums[n];
    const line = (i - a.start) % Math.ceil(a.count / this.lines);
    const top = this.grid ? this.#panelTop() + PANEL.head : a.top + BLOCK.head;
    this.#reveal(top + line * ROW, ROW);
    this.#mark();
  }

  /** Shows what is selected. The lines are kept: a new line under the mouse
   *  would lose the second click of a double-click. */
  #mark() {
    for (const e of this.layer.querySelectorAll(".line")) e.classList.toggle("selected", Number(e.dataset.row) === this.picked);
    for (const e of this.layer.querySelectorAll(".cell-album")) e.classList.toggle("cursor", Number(e.dataset.album) === this.cursor && this.picked < 0);
  }

  /** In the grid the album is played; in the list also those after it. */
  #playRow(i) {
    const a = this.albums[this.#albumOf(i)];
    if (this.grid) this.play(i, a.start, a.count);
    else this.play(i, 0, this.total);
  }

  /** Plays what is selected, or else from the beginning. */
  playSelected() {
    const a = this.albums[this.grid ? this.cursor : 0];
    if (this.picked >= 0) this.#playRow(this.picked);
    else if (a) this.#playRow(a.start);
  }

  #click(e) {
    const play = e.target.closest("[data-play]"), row = e.target.closest(".line"), cell = e.target.closest(".cell-album");
    if (play) this.#playRow(this.albums[play.dataset.play].start);
    else if (row) this.#pick(Number(row.dataset.row));
    else if (cell) this.toggle(Number(cell.dataset.album));
  }

  /** The menu for a track, or for an album if its cover or title is clicked. */
  #context(e) {
    const row = e.target.closest(".line"), album = e.target.closest(".cell-album, .picture, .album-head")?.closest("[data-album]");
    if (row) {
      const i = Number(row.dataset.row);
      this.#pick(i);
      this.menu(i, 1, () => this.#playRow(i), e.clientX, e.clientY);
    } else if (album) {
      const { start, count } = this.albums[album.dataset.album];
      this.menu(start, count, () => this.#playRow(start), e.clientX, e.clientY);
    }
  }

  /** Opens the menu with the keyboard. */
  #contextKey() {
    const e = this.layer.querySelector(this.picked >= 0 ? ".line.selected" : ".cell-album.cursor"), box = e?.getBoundingClientRect();
    if (box) this.#context({ target: e, clientX: box.left + 40, clientY: Math.min(box.bottom, innerHeight - 90) });
  }

  #key(e) {
    if (e.target !== this.box || !this.albums.length) return;
    const { key } = e, inTracks = !this.grid || this.picked >= 0;
    const page = Math.max(1, Math.floor(this.box.clientHeight / (inTracks ? ROW : this.cell)) - (inTracks ? 2 : 0));
    if (key === "ContextMenu" || (key === "F10" && e.shiftKey)) {
      this.#contextKey();
    } else if (key === "Enter") {
      if (inTracks) this.playSelected();
      else this.toggle(this.cursor);
    } else if (key === "Escape" && this.grid && (this.picked >= 0 || this.open >= 0)) {
      if (this.picked >= 0) { this.picked = -1; this.#mark(); } else this.toggle(this.open);
    } else if (inTracks) {
      const { start, count } = this.grid ? this.albums[this.open] : { start: 0, count: this.total };
      const step = { ArrowUp: -1, ArrowDown: 1, PageUp: -page, PageDown: page, Home: -Infinity, End: Infinity }[key];
      if (step === undefined) return this.#type(e);
      this.#pick(this.picked < 0 ? start : Math.max(start, Math.min(start + count - 1, this.picked + step)));
    } else {
      const c = this.columns;
      const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -c, ArrowDown: c, PageUp: -page * c, PageDown: page * c, Home: -Infinity, End: Infinity }[key];
      if (step === undefined) return this.#type(e);
      this.#goTo(Math.max(0, Math.min(this.albums.length - 1, this.cursor + step)));
    }
    e.preventDefault();
  }

  #goTo(n) {
    this.cursor = n;
    this.#reveal(this.#cellTop(n), this.cell);
    this.render();
  }

  /** Goes to the album whose title, or artist if sorted so, starts with what is typed. */
  #type(e) {
    if (e.key.length !== 1 || e.ctrlKey || e.metaKey || e.altKey || (e.key === " " && !this.typed)) return;
    e.preventDefault();
    clearTimeout(this.typing);
    this.typing = setTimeout(() => (this.typed = ""), 900);
    this.typed += plain(e.key);
    // "The Beatles" is sorted under B, so that comes first.
    const names = this.albums.map((a) => plain(a.first?.[this.by] ?? ""));
    let n = names.findIndex((s) => s.replace(/^(the|an?) /, "").startsWith(this.typed));
    if (n < 0) n = names.findIndex((s) => s.startsWith(this.typed));
    if (n < 0) return;
    if (this.grid) {
      this.picked = -1;
      this.#goTo(n);
    } else this.#pick(this.albums[n].start);
  }
}
