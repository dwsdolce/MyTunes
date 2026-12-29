// The panel with Up Next, which has only what the user put there, and History.
// The places in Up Next have numbers, which stay the same while the queue moves
// on. The details of a track are fetched when it comes into view.

import { List } from "./list.js";

const $ = (id) => document.getElementById(id);
const { invoke } = window.__TAURI__.core;
const HEIGHT = 46; // of a row; also in the style sheet
const COVER = 36;
const element = (tag, className, text) => {
  const e = document.createElement(tag);
  e.className = className;
  if (text !== undefined) e.textContent = text;
  return e;
};

export class QueuePanel {
  /** `cover(track, size, copy)` gives a picture; `time(ms)`; `menu(items, x, y)`;
   *  `drag(element, event, move, done)`; `fail(error)`. */
  constructor(helpers) {
    Object.assign(this, helpers);
    this.tab = "next";
    this.version = -1;
    this.numbers = [];
    this.details = new Map(); // null while they are being fetched
    this.wanted = new Set();
    this.played = [];
    this.picked = new Set(); // places in Up Next, or rows of History
    this.latest = 0;
    this.list = new List($("queue-list"), {
      height: HEIGHT,
      draw: (row, i) => this.#draw(row, i),
      select: (i, how) => this.#select(i, how),
      selected: (i) => this.picked.has(this.#key(i)),
      open: (i) => this.#play(i),
      menu: (x, y) => this.menu(this.#items(), x, y),
      grab: (i, e) => this.#grab(i, e),
    });
    $("queue-button").addEventListener("click", () => (this.shown ? this.close() : this.open()));
    $("queue-tabs").addEventListener("click", (e) => { if (e.target.dataset.tab) this.show(e.target.dataset.tab); });
    $("queue-tabs").addEventListener("keydown", (e) => {
      if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
      e.preventDefault();
      this.show(this.tab === "next" ? "history" : "next");
      $("queue-tabs").querySelector("[aria-selected=true]").focus();
    });
    $("queue-play").addEventListener("click", () => { if (this.numbers.length) this.#play(0); });
    $("queue-clear").addEventListener("click", () => this.#edit(this.tab === "next" ? "clear" : "clear_history").then(() => $("queue-list").focus()));
    $("queue-list").addEventListener("keydown", (e) => {
      if (this.tab !== "next" || (e.key !== "Delete" && e.key !== "Backspace")) return;
      e.preventDefault();
      this.#remove();
    });
    addEventListener("pointerdown", (e) => {
      if (this.shown && !["queue", "toolbar", "menu"].some((id) => $(id).contains(e.target))) this.close(false);
    }, true);
    addEventListener("keydown", (e) => {
      if (e.key === "Escape" && this.shown && !e.defaultPrevented && !this.dragging && !document.querySelector("dialog[open]")) this.close();
    });
    addEventListener("resize", () => { if (this.shown) this.#place(); });
  }

  get shown() { return !$("queue").hidden; }

  open() {
    $("queue").hidden = false;
    $("queue-button").ariaExpanded = true;
    this.#place();
    return this.show(this.tab).then(() => $("queue-list").focus());
  }

  close(focus = true) {
    $("queue").hidden = true;
    $("queue-button").ariaExpanded = false;
    if (focus) $("queue-button").focus();
  }

  /** Below the button, as far as there is room. */
  #place() {
    const button = $("queue-button").getBoundingClientRect(), box = $("queue"), middle = button.left + button.width / 2;
    const left = Math.max(6, Math.min(middle - box.offsetWidth / 2, innerWidth - box.offsetWidth - 6));
    box.style.left = `${left}px`;
    box.style.top = `${button.bottom + 9}px`;
    box.style.setProperty("--arrow", `${middle - left}px`);
  }

  show(tab) {
    this.tab = tab;
    this.picked.clear();
    this.list.cursor = this.list.anchor = 0;
    for (const b of $("queue-tabs").children) {
      b.ariaSelected = b.dataset.tab === tab;
      b.tabIndex = b.dataset.tab === tab ? 0 : -1;
    }
    $("queue-play").hidden = tab !== "next";
    $("queue-list").ariaLabel = tab === "next" ? "Up Next" : "History";
    $("queue-list").scrollTop = 0;
    this.list.setCount(0);
    return this.refresh();
  }

  /** Fetches what the open tab shows. Only the newest answer is used. */
  async refresh() {
    if (!this.shown) return;
    const mine = ++this.latest, next = this.tab === "next";
    try {
      const r = await invoke(next ? "up_next" : "history");
      if (mine !== this.latest) return;
      if (next) {
        this.version = r.version;
        this.numbers = r.numbers;
        const still = new Set(r.numbers);
        this.picked = new Set([...this.picked].filter((n) => still.has(n)));
      } else {
        this.played = r;
        this.picked.clear();
      }
    } catch (e) { return this.#failed(e); }
    const count = this.#count();
    $("queue-empty").hidden = count > 0;
    $("queue-empty").textContent = next ? "Up Next is empty. Right-click a track to add it." : "Nothing has been played yet.";
    $("queue-count").textContent = count ? `${count.toLocaleString()} ${count === 1 ? "track" : "tracks"}` : "";
    $("queue-clear").disabled = $("queue-play").disabled = !count;
    this.list.setCount(count);
  }

  /** Follows the player, whose state says when the queue has changed. */
  playerChanged(version) {
    if (this.tab === "next" && version !== undefined && version !== this.version) this.refresh();
  }

  historyChanged() { if (this.tab === "history") this.refresh(); }

  libraryChanged() {
    this.details.clear();
    this.list.rows.replaceChildren();
    this.refresh();
  }

  /** Shows that something was added, also if the panel is closed. */
  added() {
    this.refresh();
    $("queue-button").animate([{ transform: "scale(1)" }, { transform: "scale(1.25)" }, { transform: "scale(1)" }], 280);
  }

  // ---- drawing

  #count = () => (this.tab === "next" ? this.numbers.length : this.played.length);
  #key = (i) => (this.tab === "next" ? this.numbers[i] : i);

  #track(i) {
    if (this.tab !== "next") return this.played[i]?.track;
    const n = this.numbers[i];
    if (!this.details.has(n)) {
      this.details.set(n, null);
      if (!this.wanted.size) setTimeout(() => this.#fetch());
      this.wanted.add(n);
    }
    return this.details.get(n);
  }

  async #fetch() {
    const numbers = [...this.wanted], { details } = this;
    this.wanted.clear();
    try {
      for (const [n, t] of await invoke("up_next_rows", { numbers })) details.set(n, t);
      this.list.schedule();
    } catch (e) {
      for (const n of numbers) details.delete(n);
      this.#failed(e);
    }
  }

  #draw(row, i) {
    const t = this.#track(i), at = this.played[i]?.at;
    row.classList.add("queued");
    row.classList.toggle("selected", this.picked.has(this.#key(i)));
    const key = `${this.tab} ${this.tab === "next" ? this.numbers[i] : `${at} ${t.id}`} ${!!t}`;
    if (row.dataset.key === key) return;
    row.dataset.key = key;
    const words = element("div", "words");
    if (t) words.append(element("div", "name", t.name), element("div", "by", [t.artist, t.album].filter(Boolean).join(" — ")));
    const thumb = element("div", "thumb");
    if (t) thumb.append(this.cover(t, COVER, key));
    row.replaceChildren(thumb, words, element("span", "long", t ? this.time(t.duration_ms) : ""));
    row.title = !t ? "" : [t.name, t.artist, t.album, this.tab === "history" && `Played ${new Date(at * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" })}`].filter(Boolean).join("\n");
  }

  // ---- selecting and changing

  #select(i, { toggle, from }) {
    const key = this.#key(i);
    if (toggle) this.picked.delete(key) || this.picked.add(key);
    else {
      this.picked.clear();
      for (let n = Math.min(i, from); n <= Math.max(i, from); n++) this.picked.add(this.#key(n));
    }
  }

  #failed(e) { this.fail(e); }

  #edit(edit) {
    return invoke("edit_queue", { edit }).catch((e) => this.#failed(e)).then(() => this.refresh());
  }

  #play(i) {
    if (this.tab === "next") return this.#edit({ play: this.numbers[i] });
    return this.#edit({ play_one: this.played[i].track.id });
  }

  /** Removes what is selected, and selects what comes after it. */
  async #remove() {
    if (!this.picked.size) return;
    const first = this.numbers.findIndex((n) => this.picked.has(n));
    await this.#edit({ remove: [...this.picked] });
    if (this.numbers.length) this.list.go(Math.min(first, this.numbers.length - 1));
  }

  #items() {
    const i = this.list.cursor;
    if (this.tab === "history") {
      const tracks = [...this.picked].sort((a, b) => a - b).map((n) => this.played[n].track.id);
      const add = () => invoke("queue_tracks", { tracks }).then(() => this.added(), (e) => this.#failed(e));
      return [{ label: "Play", run: () => this.#play(i) }, { label: "Add to Up Next", run: add }];
    }
    const n = this.numbers[i], album = this.details.get(n)?.album;
    return [
      { label: "Play from Here", run: () => this.#play(i) },
      { label: "Move to Top", run: () => this.#move(0) },
      null, { label: "Remove", run: () => this.#remove() },
      ...(album ? [{ label: `Remove Album “${album}”`, run: () => this.#edit({ remove_album: n }) }] : []),
    ];
  }

  /** Moves what is selected to before the row `to`. */
  #move(to) {
    return this.#edit({ move: { numbers: [...this.picked], before: this.numbers[to] ?? null } });
  }

  /** Lets rows be dragged to another place. Says whether it takes care of the
   *  click: several selected rows stay selected until the button is released. */
  #grab(i, e) {
    const several = this.picked.size > 1 && this.picked.has(this.#key(i));
    if (this.tab !== "next") return false;
    const box = $("queue-list"), start = e.clientY, mark = element("div", "drop-line");
    let to = null, y = start, scrolling;
    const point = () => {
      const r = box.getBoundingClientRect();
      const step = y < r.top + 24 ? -12 : y > r.bottom - 24 ? 12 : 0;
      if (step) box.scrollTop += step;
      to = Math.max(0, Math.min(this.numbers.length, Math.round((Math.max(r.top, Math.min(y, r.bottom)) - r.top + box.scrollTop) / HEIGHT)));
      mark.style.top = `${Math.max(0, to * HEIGHT - 1)}px`;
      // The number is kept, as the queue may move on meanwhile.
      this.target = this.numbers[to];
    };
    this.drag(box, e, (m) => {
      y = m.clientY;
      if (!this.dragging && Math.abs(y - start) < 5) return;
      if (!this.dragging) {
        this.dragging = true;
        box.append(mark);
        box.classList.add("moving");
        scrolling = setInterval(point, 40);
      }
      point();
    }, (cancelled) => {
      const moved = this.dragging;
      clearInterval(scrolling);
      mark.remove();
      box.classList.remove("moving");
      this.dragging = false;
      if (!moved) { if (several) this.list.go(i); } else if (!cancelled && this.picked.size) {
        this.#edit({ move: { numbers: [...this.picked], before: this.target ?? null } });
      }
    });
    return several;
  }
}
