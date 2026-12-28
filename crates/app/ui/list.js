// A list that only draws the visible rows. The owner supplies `draw(element,
// index)`; the list handles scrolling, the mouse and the keyboard. Rows can form
// groups with something beside them, for which short groups are made taller.

export const ROW = 21;
const EXTRA = 8;

export class List {
  constructor(element, { draw, select, type, open, beside }) {
    Object.assign(this, { element, draw, select, type, open, beside });
    this.groups = [];
    this.starts = [];
    this.count = 0;
    this.cursor = 0;
    this.anchor = 0;
    this.space = document.createElement("div");
    this.space.className = "space";
    this.rows = document.createElement("div");
    element.append(this.space, this.rows);
    element.addEventListener("scroll", () => this.schedule());
    new ResizeObserver(() => this.schedule()).observe(element);
    element.addEventListener("mousedown", (e) => this.#mouse(e));
    element.addEventListener("dblclick", (e) => {
      const g = this.#groupAt(e), i = g ? g.start : this.#indexAt(e);
      if (i !== undefined) this.open?.(i);
    });
    element.addEventListener("keydown", (e) => this.#key(e));
    this.typed = "";
  }

  setCount(count, { top = false } = {}) {
    this.count = count;
    this.#layout();
    this.cursor = Math.max(0, Math.min(this.cursor, count - 1));
    this.anchor = Math.max(0, Math.min(this.anchor, count - 1));
    if (top) this.element.scrollTop = 0;
    this.render();
  }

  /** Sets `starts`, the first row of each group, `least`, how many rows a group
   *  takes up at least, and `side`, the width of what is beside them. Keeps the
   *  same rows in view. */
  setGroups(groups) {
    const at = this.element.scrollTop && this.count ? this.#rowAt(this.element.scrollTop, true) : 0;
    Object.assign(this, groups);
    this.#layout();
    if (at) this.element.scrollTop = this.top(at);
    this.render();
  }

  #layout() {
    let line = 0;
    this.groups = this.starts.filter((s) => s < this.count).map((start, n, all) => {
      const end = all[n + 1] ?? this.count, group = { start, end, line, lines: Math.max(this.least, end - start) };
      line += group.lines;
      return group;
    });
    this.space.style.height = `${(this.groups.length ? line : this.count) * ROW}px`;
  }

  /** The last group whose `key` is not above `value`. */
  #group(key, value) {
    let low = 0, high = this.groups.length - 1;
    while (low < high) {
      const mid = (low + high + 1) >> 1;
      if (this.groups[mid][key] <= value) low = mid;
      else high = mid - 1;
    }
    return this.groups[low];
  }

  /** How far down a row is, in pixels. */
  top(i) {
    const g = this.#group("start", i);
    return (g ? g.line + i - g.start : i) * ROW;
  }

  /** The row at a height, or, below the rows of a short group, its last one if `near`. */
  #rowAt(y, near) {
    const line = Math.max(0, Math.floor(y / ROW)), g = this.#group("line", line);
    const i = g ? g.start + line - g.line : line, end = g ? g.end : this.count;
    return i < end ? i : near ? end - 1 : undefined;
  }

  schedule() {
    this.frame ??= requestAnimationFrame(() => {
      this.frame = undefined;
      this.render();
    });
  }

  visible() {
    if (!this.count) return [0, 0];
    const { scrollTop, clientHeight } = this.element;
    const first = Math.max(0, this.#rowAt(scrollTop, true) - EXTRA);
    return [first, Math.min(this.count, this.#rowAt(scrollTop + clientHeight, true) + 1 + EXTRA)];
  }

  render() {
    const [first, last] = this.visible();
    while (this.rows.childElementCount > Math.max(0, last - first)) this.rows.lastChild.remove();
    for (let i = first; i < last; i++) {
      let row = this.rows.children[i - first];
      if (!row) {
        row = document.createElement("div");
        row.setAttribute("role", "option");
        this.rows.append(row);
      }
      row.className = `row${i % 2 ? " odd" : ""}${i === this.cursor ? " cursor" : ""}`;
      row.style.top = `${this.top(i)}px`;
      row.ariaPosInSet = i + 1;
      row.ariaSetSize = this.count;
      this.draw(row, i);
      row.ariaSelected = row.classList.contains("selected");
    }
    this.beside?.(this.groups.length ? this.#groupsInView() : []);
  }

  #groupsInView() {
    const { scrollTop, clientHeight } = this.element;
    const [first, last] = [scrollTop, scrollTop + clientHeight].map((y) => this.groups.indexOf(this.#group("line", Math.floor(y / ROW))));
    return this.groups.slice(first, last + 1);
  }

  reveal(i) {
    const { scrollTop, clientHeight } = this.element, top = this.top(i);
    if (top < scrollTop) this.element.scrollTop = top;
    else if (top + ROW > scrollTop + clientHeight) this.element.scrollTop = top + ROW - clientHeight;
  }

  /** Moves to a row and selects it: alone, added to the selection, or as a range. */
  go(i, { toggle = false, range = false } = {}) {
    if (!this.count) return;
    this.cursor = Math.max(0, Math.min(i, this.count - 1));
    if (!range) this.anchor = this.cursor;
    this.reveal(this.cursor);
    this.select(this.cursor, { toggle, from: range ? this.anchor : this.cursor });
    this.render();
  }

  /** Selects all rows of a group. */
  goGroup({ start, end }) {
    this.cursor = this.anchor = start;
    this.select(end - 1, { toggle: false, from: start });
    this.render();
  }

  /** The group whose side is under the mouse, if any. */
  #groupAt(e) {
    const box = this.element.getBoundingClientRect(), x = e.clientX - box.left, y = e.clientY - box.top;
    if (!this.groups.length || x >= this.element.clientWidth || y >= this.element.clientHeight) return undefined;
    if (x + this.element.scrollLeft >= this.side) return undefined;
    const line = Math.max(0, Math.floor((y + this.element.scrollTop) / ROW)), g = this.#group("line", line);
    return line < g.line + g.lines ? g : undefined;
  }

  /** The row under the mouse, if any. */
  #indexAt(e) {
    const box = this.element.getBoundingClientRect(), x = e.clientX - box.left, y = e.clientY - box.top;
    // Leave the scroll bars alone.
    if (x >= this.element.clientWidth || y >= this.element.clientHeight) return undefined;
    // With display scaling, the mouse can be a fraction of a pixel above the first row.
    return this.#rowAt(y + this.element.scrollTop, false);
  }

  #mouse(e) {
    const g = this.#groupAt(e), i = this.#indexAt(e);
    if (g) {
      if (!e.button) this.goGroup(g);
    } else if (!e.button && i !== undefined) this.go(i, { toggle: e.ctrlKey || e.metaKey, range: e.shiftKey });
  }

  #key(e) {
    const page = Math.max(1, Math.floor(this.element.clientHeight / ROW) - 1);
    const to = {
      ArrowUp: this.cursor - 1, ArrowDown: this.cursor + 1, PageUp: this.cursor - page, PageDown: this.cursor + page,
      Home: 0, End: this.count - 1,
    }[e.key];
    if (to !== undefined) {
      e.preventDefault();
      this.go(to, { range: e.shiftKey });
    } else if (e.key === "Enter") {
      this.open?.(this.cursor);
    } else if (this.type && e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey && (e.key !== " " || this.typed)) {
      e.preventDefault();
      clearTimeout(this.typing);
      this.typing = setTimeout(() => (this.typed = ""), 900);
      this.typed += e.key;
      const i = this.type(this.typed.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase());
      if (i >= 0) this.go(i);
    }
  }
}
