const $ = (id) => document.getElementById(id);
const { boards, clips } = JSON.parse($("journeys").textContent);
const stage = $("stage"),
  topic = $("topic"),
  query = $("query"),
  hits = $("hits");
function setAddress(hash, push = false) {
  if (location.protocol === "about:") return;
  if (push && location.hash !== hash) history.pushState({ journey: true }, "", hash);
  else history.replaceState(history.state, "", hash);
}
// Keep the download usable after a temporary preview server stops.
if (location.protocol === "file:") {
  $("download").hidden = true;
} else {
  const page = "<!doctype html>\n" + document.documentElement.outerHTML;
  $("download").href = URL.createObjectURL(new Blob([page], { type: "text/html;charset=utf-8" }));
}
let section,
  current,
  mode,
  board,
  nodes,
  selected,
  zoom,
  x,
  y,
  drag,
  hit = 0,
  clipIndex = 0;
const esc = (s) =>
  String(s ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
const keys = (s) =>
  s
    ? s
        .split(" · ")
        .map((k) => "<kbd>" + esc(k) + "</kbd>")
        .join(" ")
    : "";
const events = Object.values(boards)
  .filter((b) => b.group !== "Routes")
  .flatMap((b) => b.nodes.filter((n) => n.trigger));
const eventId = (n) => n.event || n.id;
const href = (url, label) =>
  url && url.startsWith("https://")
    ? '<a target="_blank" rel="noopener" href="' + esc(url) + '">' + esc(label) + " ↗</a>"
    : "";
for (const label of ["Player", "Plugins", "Routes"]) {
  const group = document.createElement("optgroup");
  group.label = label;
  for (const [k, b] of Object.entries(boards).sort(([a], [b]) => a.localeCompare(b)))
    if (b.group === label) group.append(new Option(b.title, k));
  topic.append(group);
}
const icons = {
  start: "M9 5l11 7-11 7z M4 5v14",
  files: "M3 7V5h7l2 2h9v12H3z M3 10h18",
  library: "M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z",
  search: "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0 M15 15l6 6",
  playlists: "M3 5h11M3 10h8M3 15h5 M17 17V5l4 2 M17 17a3 3 0 1 1-6 0 3 3 0 0 1 6 0",
  queue: "M3 5h18 M3 11h18 M3 17h9 M17 14l4 3-4 3z",
  playback: "M3 10v4M7 6v12M12 2v20M17 8v8M21 5v14",
  lyrics: "M3 5h18M6 10h12M3 15h18M9 20h6",
  window: "M3 4h18v16H3z M3 9h18 M9 9v11",
  settings:
    "M3 7h3m5 0h10 M3 17h10m5 0h3 M11 7a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0 M18 17a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0",
  plugins: "M8 3v5m8-5v5M5 8h14v3a7 7 0 0 1-14 0zM12 18v4",
  service: "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0 M3 12h18 M12 3q-8 9 0 18 8-9 0-18",
  automation: "M4 6l6 6-6 6m9 0h7",
  yandex: "M12 2v20M2 12h20M5 5l14 14M5 19L19 5",
};
const tones = [
  "#ffcf74",
  "#f9a47e",
  "#a6b0ff",
  "#82cdfb",
  "#bda2ff",
  "#85d8ca",
  "#ffcc70",
  "#f6a4bd",
  "#94bfff",
  "#c8aeff",
  "#80d7c7",
  "#a1d1ff",
  "#ffbf70",
  "#b5c3dc",
];
let indexKey = "start",
  indexPage = "topics";
const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");
const motions = new WeakMap();
let mapEntrance;

// A critically damped spring keeps its velocity when key repeat changes the target.
function glide(layer, start, target, paint, rate = 26) {
  const active = motions.get(layer);
  if (reduceMotion.matches) {
    motions.delete(layer);
    paint(...target);
    return;
  }
  if (active) {
    active.target = target;
    active.rate = rate;
    return;
  }
  if (start.every((value, i) => value === target[i])) return;
  const motion = { target, rate };
  motions.set(layer, motion);
  const velocity = start.map(() => 0);
  let last = performance.now();
  function tick(now) {
    if (!layer.isConnected || motions.get(layer) !== motion) return;
    const dt = Math.max(0, (now - last) / 1000);
    last = Math.max(now, last);
    const rate = motion.rate;
    const decay = Math.exp(-rate * dt);
    let moving = false;
    for (let i = 0; i < start.length; i++) {
      const gap = start[i] - motion.target[i];
      const step = (velocity[i] + rate * gap) * dt;
      start[i] = motion.target[i] + (gap + step) * decay;
      velocity[i] = (velocity[i] - rate * step) * decay;
      if (Math.abs(start[i] - motion.target[i]) > 0.15 || Math.abs(velocity[i]) > 4) moving = true;
    }
    if (moving && !reduceMotion.matches) {
      paint(...start);
      requestAnimationFrame(tick);
    } else {
      motions.delete(layer);
      paint(...motion.target);
    }
  }
  requestAnimationFrame(tick);
}

function revealRow(container, row, inset = 0) {
  const bounds = row.getBoundingClientRect();
  const view = container.getBoundingClientRect();
  const top = bounds.top - view.top + container.scrollTop - inset - 7;
  const bottom = bounds.bottom - view.bottom + container.scrollTop + 7;
  const goal = Math.max(0, Math.min(top, Math.max(bottom, container.scrollTop)));
  glide(container, [container.scrollTop], [goal], (value) => (container.scrollTop = value));
}

function moveCursor(tile, rate) {
  const layer = tile.parentElement;
  const fixed = layer.id === "plane";
  const target = fixed
    ? [parseFloat(tile.style.left), parseFloat(tile.style.top), 213, 108]
    : [tile.offsetLeft, tile.offsetTop, tile.offsetWidth, tile.offsetHeight];
  let ring = layer.querySelector(".ring");
  if (!ring) {
    ring = document.createElement("span");
    ring.className = "ring";
    layer.append(ring);
    layer.classList.add("cursor");
  }
  function paint(left, top, width, height) {
    ring.style.transform = "translate(" + left + "px," + top + "px)";
    if (!fixed || !ring.style.width) {
      ring.style.width = width + "px";
      ring.style.height = height + "px";
    }
  }
  if (!ring.style.transform) return paint(...target);
  const { e, f } = new DOMMatrix(ring.style.transform);
  glide(ring, [e, f, parseFloat(ring.style.width), parseFloat(ring.style.height)], target, paint, rate);
}
// Measure only on view changes. Keyboard movement within a map never enters this path.
const barAnimations = new Map();
function measureBars() {
  if (!mode || reduceMotion.matches) return;
  const controls = document.querySelectorAll("header > *, footer > :not(#zoom, #searchKeys)");
  const layout = Array.from(controls, (el) => {
    const style = getComputedStyle(el);
    return { el, rect: el.getBoundingClientRect(), display: style.display, opacity: style.opacity };
  });
  for (const animation of barAnimations.values()) animation.cancel();
  barAnimations.clear();
  return layout;
}

function animateBars(layout) {
  if (!layout) return;
  const after = layout.map(({ el }) => el.getBoundingClientRect());
  layout.forEach(({ el, rect, display, opacity }, i) => {
    const dest = after[i];
    if (!rect.width && !dest.width) return;
    let frames;
    if (!dest.width) {
      // Fading controls must not reserve space or intercept clicks in the new view.
      const fixed = {
        display, position: "fixed", left: rect.x + "px", top: rect.y + "px",
        width: rect.width + "px", height: rect.height + "px", margin: "0", pointerEvents: "none",
      };
      frames = [{ ...fixed, opacity }, { ...fixed, opacity: 0 }];
    } else if (!rect.width) {
      frames = [{ opacity: 0, translate: "0 4px" }, { opacity: 1, translate: "0 0" }];
    } else {
      const dx = rect.x - dest.x, dy = rect.y - dest.y;
      if (!dx && !dy && rect.width === dest.width && opacity === "1") return;
      frames = [
        { opacity, transformOrigin: "left center", transform: `translate(${dx}px,${dy}px) scaleX(${rect.width / dest.width})` },
        { opacity: 1, transformOrigin: "left center", transform: "none" },
      ];
    }
    barAnimations.set(el, el.animate(frames, { duration: dest.width ? 210 : 120, easing: "ease-out" }));
  });
}

function showIndex(page = "topics", restore = false) {
  clearTimeout(addressTimer);
  mapView = null;
  const bars = mode !== "index" && measureBars();
  mapEntrance?.cancel();
  motions.delete(stage);
  const previous = mode === "index" ? indexPage : null;
  if (section && boards[section]) {
    indexKey = section;
    page = boards[section].group === "Routes" ? "routes" : "topics";
  }
  section = null;
  current = null;
  mode = "index";
  indexPage = page;

  clearSearch();
  document.querySelector("main").className = "landing";
  document.title = "Journey index · honeyamp";
  stage.className = "directory";
  $("count").textContent = events.length + " events";
  $("hint").innerHTML =
    keys("h j k l") + " / " + keys("← ↓ ↑ →") +
    " Select &nbsp; " +
    keys("Enter") +
    (page === "routes" ? " Open route &nbsp; " : " Open map &nbsp; ") +
    keys("/") +
    " Search";
  $("zoom").inert = true;
  $("back").disabled = true;
  const list = Object.entries(boards),
    routes = list.filter(([, b]) => b.group === "Routes").sort(([a], [b]) => a.localeCompare(b)),
    topics = list.filter(([, b]) => b.group !== "Routes");
  const isRoute = page === "routes",
    entries = isRoute ? routes : topics;
  if (!entries.some(([k]) => k === indexKey)) indexKey = entries[0][0];
  if (!previous) {
    stage.innerHTML =
      '<div class="wrap"><div class="indexHeading"><div><h1>User journeys</h1><p></p></div>' +
      '<div class="tabs"><button id="topicsTab" title="Browse maps (1)">Maps <span>' +
      topics.length + '</span> <kbd>1</kbd></button>' +
      '<button id="routesTab" title="Follow end-to-end routes (2)">Routes <span>' +
      routes.length + '</span> <kbd>2</kbd></button></div></div><div id="grid"></div></div>';
  } else {
    stage.querySelector('[role="alert"]')?.remove();
    $("grid").replaceChildren();
    $("grid").className = "";
  }
  stage.querySelector(".indexHeading p").textContent = isRoute
    ? "Follow a task across screens, including alternate paths."
    : "Explore player behavior by feature.";
  $("topicsTab").setAttribute("aria-pressed", String(!isRoute));
  $("routesTab").setAttribute("aria-pressed", String(isRoute));
  if (previous && previous !== page && !reduceMotion.matches) {
    const grid = $("grid");
    const active = grid.getAnimations();
    const style = getComputedStyle(grid);
    const from = active.length
      ? { opacity: style.opacity, translate: style.translate }
      : { opacity: 0, translate: isRoute ? "24px 0" : "-24px 0" };
    for (const animation of active) animation.cancel();
    grid.animate([from, { opacity: 1, translate: "0 0" }], { duration: 210, easing: "ease-out" });
  }
  for (const [i, [k, b]] of entries.entries()) {
    const btn = document.createElement("button");
    btn.className = "entry";
    btn.dataset.key = k;
    btn.style.setProperty("--tone", tones[i % tones.length]);
    const symbol = isRoute
      ? k.slice(-2)
      : '<svg width="21" height="21" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="' +
        icons[k] +
        '"/></svg>';
    const count = b.nodes.filter((n) => n.trigger).length;
    const description = b.nodes[0].response;
    btn.innerHTML =
      '<span class="symbol">' +
      symbol +
      '</span><span class="entrytext"><b>' +
      esc(b.title.replace(/^\d+ \/ /, "")) +
      "</b><span>" +
      esc(description) +
      '</span></span><span class="metric">' +
      (b.group === "Plugins" ? "<em>Plugin</em>" : "") +
      count +
      " " +
      (isRoute ? "steps" : "events") +
      '</span><span class="jump">↗</span>';
    btn.onclick = () => go(k, null, "map");
    btn.onfocus = () => {
      indexKey = k;
      moveCursor(btn);
      revealRow(stage, btn, stage.querySelector(".indexHeading").offsetHeight);
    };
    $("grid").append(btn);
  }
  $("routesTab").onclick = () => showIndex("routes", true);
  $("topicsTab").onclick = () => showIndex("topics", true);
  stage.scrollTop = 0;
  setAddress("#" + page);
  if (!restore) stage.focus({ preventScroll: true });
  if (restore)
    $("grid")
      .querySelector('[data-key="' + indexKey + '"]')
      .focus();
  animateBars(bars);
}
function indexMove(dir) {
  const tiles = Array.from($("grid").querySelectorAll(".entry"));
  const cols = getComputedStyle($("grid")).gridTemplateColumns.split(" ").length;
  const i = tiles.indexOf(document.activeElement);
  const offset = { Left: -1, Right: 1, Up: -cols, Down: cols }[dir];
  tiles[Math.max(0, Math.min(tiles.length - 1, i < 0 ? 0 : i + offset))].focus({ preventScroll: true });
}
$("home").onclick = $("indexBtn").onclick = () => showIndex(indexPage, mode !== "index");

function go(k, i, m = "focus", save = true) {
  if (save && addressTimer) flushSelection();
  clearTimeout(addressTimer);
  addressTimer = null;
  mapView = null;
  motions.delete(stage);
  const b = boards[k];
  if (!b) return;
  const bars = measureBars();
  if (save && mode === "map" && !narrow.matches) {
    history.replaceState({ ...history.state, camera: [x, y, zoom] }, "");
  }
  if (save && mode === "focus") {
    const active = document.activeElement === query ? beforeSearch : document.activeElement;
    const focus = {
      branch: active?.closest(".lane")?.classList.contains("previous") ? ".previous" : ".next",
      id: active?.dataset.id,
      scroll: ["flow", "card"].map((id) => $(id).scrollTop),
      previous: stage.querySelector(".previous").scrollTop,
      next: stage.querySelector(".next").scrollTop,
      checks: !$("checks").inert,
    };
    history.replaceState({ ...history.state, focus }, "");
  }
  const entry = b.edges.find((e) => e.fromNode === k && e.label === "Start");
  const n =
    b.nodes.find((a) => a.id === i) ||
    b.nodes.find((a) => a.id === entry?.toNode) ||
    b.nodes.find((a) => a.trigger) ||
    b.nodes[0];
  document.querySelector("main").classList.remove("landing");
  stage.scrollTop = 0;
  board = b;
  section = k;
  mode = m;
  current = n;
  selected = n;
  nodes = new Map(b.nodes.map((a) => [a.id, a]));
  clipIndex = 0;
  topic.value = k;
  topic.title = b.title;
  clearSearch();
  $("back").disabled = false;
  document.querySelector("main").classList.toggle("external", b.group === "Plugins");
  $("count").textContent = b.nodes.filter((a) => a.trigger).length + " events";
  $("hint").innerHTML =
    m === "map"
      ? keys("h j k l") + " / " + keys("← ↓ ↑ →") + " Move &nbsp; " + keys("Enter") + " Open"
      : keys("h l") + " Branch &nbsp; " + keys("j k") + " Choose &nbsp; " + keys("Enter") + " Open";
  $("hint").innerHTML =
    '<span class="desktopHelp">' +
    $("hint").innerHTML +
    '</span><span class="linkHelp">' + keys("h l") + " Links &nbsp; " + keys("Enter") +
    " Open &nbsp; " + keys("Esc") + ' Close</span><span class="touchHelp">' +
    (m === "map" ? "↵ Open details" : "Esc Go back") +
    "</span>";
  $("zoom").inert = m !== "map";
  stage.className = m === "map" ? "map" : "";
  for (const v of ["focus", "map"]) {
    const btn = $(v + "Btn");
    btn.classList.toggle("on", m === v);
    btn.setAttribute("aria-pressed", String(m === v));
  }
  if (m === "map") {
    drawMap();
    if (narrow.matches || reduceMotion.matches) mapEntrance?.cancel();
    else if (mapEntrance?.playState !== "running") {
      mapEntrance = stage.animate([{ opacity: 0, scale: ".97" }, { opacity: 1, scale: "1" }],
        { duration: 230, easing: "ease-out" });
    }
  } else {
    mapEntrance?.cancel();
    drawFocus();
  }
  document.title = n.title + " · " + b.title + " · honeyamp";
  setAddress("#" + [k, n.id, m].map(encodeURIComponent).join("/"), save);
  stage.focus({ preventScroll: true });
  animateBars(bars);
}
function tile(n, label = "", style = "") {
  const key = n.trigger ? eventId(n) : n.clip ? "CLIP" : "PATH";
  return (
    '<button class="node ' +
    (style ? "tile " : "") +
    (n.clip ? "sample " : "") +
    (style && n.keys?.includes(" / ") && n.keys.length > 21 && !n.keys.includes(" · ") ? "dual " : "") +
    (n === current ? "on" : "") +
    '" tabindex="' + (style && n !== current ? "-1" : "0") + '" style="' +
    style +
    '" data-id="' +
    esc(n.id) +
    '" title="' +
    esc(n.title) +
    '"><span class="row"><span class="tag">' +
    esc(key) +
    "</span>" +
    (n.clips?.length ? '<span class="movie">▶ ' + (n.demo ? "DEMO" : "GIF") + "</span>" : "") +
    '</span><span class="name">' +
    esc(n.title) +
    '</span><span class="keys">' +
    (label && label !== n.keys ? '<span class="branch">' + esc(label) + "</span>" : "") +
    (n.keys ? '<span class="playerKeys">In player </span>' : "") +
    keys(style && !n.keys?.includes(" · ") && n.keys?.length > 21 ? n.keys.replace(" / ", " · ") : n.keys) +
    "</span></button>"
  );
}
const svg =
  '<svg id="wires" aria-hidden="true" style="overflow:visible"><defs><marker id="arrow" markerWidth="6" markerHeight="6" refX="5" refY="3" orient="auto"><path d="M0 0L6 3L0 6Z" fill="currentColor"/></marker></defs>';
function line(a, b, from = "right", to = "left", arrow = true) {
  const offsets = { left: [-1, 0], right: [1, 0], top: [0, -1], bottom: [0, 1] };
  const size = Math.min(160, Math.hypot(b[0] - a[0], b[1] - a[1]) * 0.48);
  const handle = (p, d) => p.map((v, i) => v + offsets[d][i] * size);
  return (
    '<path d="M' +
    a +
    " C" +
    handle(a, from) +
    " " +
    handle(b, to) +
    " " +
    b +
    '" stroke="currentColor" stroke-width="1.5" fill="none" ' +
    (arrow ? 'marker-end="url(#arrow)"' : "") +
    "/>"
  );
}
function connect() {
  if (mode === "map" || !$("card")) return;
  const b = stage.getBoundingClientRect(),
    a = $("card").getBoundingClientRect();
  let s = svg;
  for (const el of stage.querySelectorAll(".node")) {
    const p = el.getBoundingClientRect(),
      left = p.left < a.left,
      lane = el.parentElement.getBoundingClientRect();
    if (p.top + p.height / 2 < lane.top || p.top + p.height / 2 > lane.bottom) continue;
    const u = left ? p : a,
      v = left ? a : p;
    s += line(
      [u.right - b.left, u.top + u.height / 2 - b.top],
      [v.left - b.left, v.top + v.height / 2 - b.top],
    );
  }
  $("wires").outerHTML = s + "</svg>";
}
function drawFocus() {
  const n = current;
  function lane(incoming, label) {
    const items = board.edges
      .filter((e) => (incoming ? e.toNode : e.fromNode) === n.id)
      .map((e) => {
        const other = nodes.get(incoming ? e.fromNode : e.toNode);
        const label =
          e.label && !other.keys?.split(" · ").includes(e.label)
            ? (incoming ? "Via " : "On ") + e.label
            : "";
        return tile(other, label);
      });
    return (
      '<section class="lane ' + (incoming ? "previous" : "next") + '"><small>' +
      label +
      " · " +
      items.length +
      "</small>" +
      items.join("") +
      "</section>"
    );
  }
  let links = "";
  if (n.trigger) {
    links +=
      href(
        "https://github.com/archhaze24/honeyamp/blob/main/journeys/" +
          n.topic +
          ".md#" +
          eventId(n).toLowerCase(),
        "Event",
      ) +
      href(n.guide, "Docs") +
      href(n.source, "Code");
    if (n.event)
      links +=
        '<button data-topic="' +
        esc(n.topic) +
        '" data-event="' +
        esc(n.event) +
        '">Open in ' +
        esc(boards[n.topic].title) +
        "</button>";
    for (const [k, b] of Object.entries(boards))
      if (b.group === "Routes" && k !== section) {
        const step = b.nodes.find((a) => a.event === eventId(n));
        if (step)
          links +=
            '<button data-topic="' +
            esc(k) +
            '" data-event="' +
            esc(step.id) +
            '">Route ' +
            esc(k.slice(-2)) +
            "</button>";
      }
  }
  for (const k of n.see || [])
    if (boards[k]) links += '<button data-topic="' + esc(k) + '">' + esc(boards[k].title) + "</button>";
  stage.innerHTML =
    svg +
    '</svg><div id="flow">' +
    (narrow.matches ? "" : lane(true, "Previous")) +
    '<article id="card"><div class="row"><span class="tag">' +
    esc(n.trigger ? eventId(n) : board.title) +
    '</span><div style="margin-left:auto">' +
    (n.keys ? '<span class="playerKeys">In player </span>' : "") +
    keys(n.keys) +
    "</div></div><h2>" +
    esc(n.title) +
    "</h2>" +
    (n.trigger ? "<p>" + esc(n.trigger) + "</p>" : "") +
    (n.response ? "<small>Response</small><p>" + esc(n.response) + "</p>" : "") +
    '<div id="recording"></div>' +
    (n.motion ? "<p>" + esc(n.motion) + "</p>" : "") +
    '<div class="checks"><button id="checkToggle" aria-expanded="false" aria-controls="checks">Checks &amp; links <kbd>c</kbd></button>' +
    '<div id="checks" inert><div>' +
    (n.state ? "<p>" + esc(n.state) + "</p>" : "") +
    "<p>" +
    esc(n.check) +
    '</p><div class="links">' +
    links +
    "</div></div></div></div></article>" +
    lane(false, "Next") +
    (narrow.matches ? lane(true, "Previous") : "") +
    "</div>";
  recording();
  const card = $("card");
  let followFrame;
  function followMotion() {
    if (!card.isConnected || narrow.matches) return;
    cancelAnimationFrame(followFrame);
    connect();
    if (card.getAnimations({ subtree: true }).some((a) => a.playState === "running"))
      followFrame = requestAnimationFrame(followMotion);
  }
  followMotion();
  const checks = $("checks"), toggle = $("checkToggle");
  toggle.onclick = () => {
    checks.inert = !checks.inert;
    toggle.setAttribute("aria-expanded", String(!checks.inert));
    $("hint").querySelector(".touchHelp").textContent = checks.inert ? "Esc Go back" : "Esc Close links";
    if (!checks.inert) checks.querySelector("a, button")?.focus({ preventScroll: true });
    followMotion();
    const behavior = reduceMotion.matches ? "instant" : "smooth";
    if (checks.inert && !narrow.matches) card.scrollTo({ top: 0, behavior });
    if (!checks.inert) {
      Promise.allSettled(checks.getAnimations().map((a) => a.finished)).then(() => {
        if (checks.isConnected && !checks.inert) checks.scrollIntoView({ block: "nearest", behavior });
      });
    }
  };
  for (const el of stage.querySelectorAll(".lane")) el.onscroll = connect;
}
function recording() {
  const names = current.clips || [];
  if (!names.length) return;
  const name = names[clipIndex],
    [revision, caption, [width, height]] = clips[name];
  $("recording").innerHTML =
    '<div class="row"><small class="movie">▶ ' +
    (current.demo ? "Demo" : "Recording") +
    "</small>" +
    (names.length > 1
      ? '<button id="cycle">Next · ' + (clipIndex + 1) + "/" + names.length + "</button>"
      : "") +
    '<span style="margin-left:auto">' +
    '<span class="expand">Enlarge ↗ </span>' +
    keys("Space") +
    '</span></div><button class="clip" title="Enlarge recording"><img alt="' +
    esc(caption) +
    '" src="https://raw.githubusercontent.com/archhaze24/honeyamp-media/' +
    encodeURIComponent(revision) +
    "/clips/" +
    encodeURIComponent(name) +
    '"></button>';
  if ($("cycle"))
    $("cycle").onclick = () => {
      clipIndex = (clipIndex + 1) % names.length;
      recording();
      connect();
      $("cycle").focus();
    };
  const button = stage.querySelector(".clip");
  button.classList.toggle("portrait", height > width);
  button.firstChild.width = width;
  button.firstChild.height = height;
  button.firstChild.onerror = () => {
    button.textContent = "Recording unavailable. Retry";
    button.onclick = recording;
  };
  button.onclick = () => {
    const dialog = $("media");
    dialog.querySelector("img").src = button.firstChild.src;
    dialog.querySelector("p").textContent = caption;
    dialog.showModal();
  };
}
$("media").querySelector("img").onclick = () => $("media").close();
$("media").onclose = async () => {
  const dialog = $("media");
  await Promise.allSettled(dialog.getAnimations().map((a) => a.finished));
  if (!dialog.open) dialog.querySelector("img").removeAttribute("src");
};

const pos = (n) => [n.box[0] * 0.49, n.box[1] * 0.44];
function port(n, side) {
  const [l, u] = pos(n);
  return { left: [l, u + 54], right: [l + 213, u + 54], top: [l + 106, u], bottom: [l + 106, u + 108] }[
    side
  ];
}
const narrow = matchMedia("(max-width: 710px)");
function drawSteps() {
  stage.className = "steps";
  const list = board.nodes
    .filter((n) => (!n.header && !n.route) || n === current)
    .sort((a, b) => Number(!!a.clip) - Number(!!b.clip));
  const contents = list
    .map((n) => {
      const edges = board.edges.filter((e) => e.fromNode === n.id && list.some((a) => a.id === e.toNode));
      const choices = edges
        .map((e) => {
          const target = nodes.get(e.toNode);
          return (
            '<button class="pathLink" data-target="' +
            esc(target.id) +
            '">' +
            (e.label ? '<span class="condition">' + esc(e.label) + "</span>" : "") +
            " → " +
            esc(target.trigger ? eventId(target) + " · " + target.title : target.title) +
            "</button>"
          );
        })
        .join("");
      return (
        "<section>" +
        tile(n) +
        '<div class="branches">' +
        (choices || "<small>No outgoing links</small>") +
        "</div></section>"
      );
    })
    .join("");
  stage.innerHTML = '<div class="stepsBody">' + contents + "</div>";
  const active = stage.querySelector(".node.on");
  if (active) stage.scrollTop = Math.max(0, active.parentElement.offsetTop - stage.clientHeight * 0.2);
}
function stepMove(key) {
  const buttons = Array.from(stage.querySelectorAll(".node"));
  const i = buttons.findIndex((b) => b.dataset.id === selected.id);
  const j = i + (["Left", "Up"].includes(key) ? -1 : 1);
  buttons[Math.min(buttons.length - 1, Math.max(0, j))]?.focus({ preventScroll: true });
}
function placeLabels() {
  const occupied = board.nodes.map((n) => [...pos(n), 213, 108]);
  const labels = [...stage.querySelectorAll("#wires text")].map((el) => [
    el,
    el.getComputedTextLength() + 8,
  ]);
  for (const [el, w] of labels) {
    const path = el.previousElementSibling,
      len = path.getTotalLength();
    for (const t of [0.5, 0.42, 0.58, 0.34, 0.66, 0.25, 0.75, 0.16, 0.84]) {
      const p = path.getPointAtLength(t * len),
        l = p.x - w / 2,
        u = p.y - 10;
      if (occupied.some(([a, b, c, d]) => l < a + c && l + w > a && u < b + d && u + 20 > b)) continue;
      el.setAttribute("x", p.x);
      el.setAttribute("y", p.y);
      occupied.push([l, u, w, 20]);
      break;
    }
  }
}
let mapView, addressTimer;
function flushSelection() {
  clearTimeout(addressTimer);
  addressTimer = null;
  if (mode !== "map") return;
  document.title = selected.title + " · " + board.title + " · honeyamp";
  setAddress("#" + [section, selected.id, mode].map(encodeURIComponent).join("/"));
}

function drawMap() {
  if (narrow.matches) return drawSteps();
  let wires = svg;
  for (const e of board.edges) {
    const a = e.fromSide || "right",
      b = e.toSide || "left";
    const start = port(nodes.get(e.fromNode), a);
    const end = port(nodes.get(e.toNode), b);
    const active = e.fromNode === current.id || e.toNode === current.id;
    wires += '<g class="' + (active ? "linked" : "") + '">';
    wires += line(start, end, a, b, e.toEnd !== "none");
    if (e.label) {
      const midX = (start[0] + end[0]) / 2;
      const midY = (start[1] + end[1]) / 2;
      wires += `<text x="${midX}" y="${midY}" dy=".35em" text-anchor="middle">${esc(e.label)}</text>`;
    }
    wires += "</g>";
  }
  stage.innerHTML =
    '<div id="plane">' +
    wires +
    "</svg>" +
    board.nodes
      .map((n) => {
        const [l, u] = pos(n);
        return tile(n, "", "left:" + l + "px;top:" + u + "px");
      })
      .join("") +
    "</div>";
  placeLabels();
  const tiles = Array.from(stage.querySelectorAll(".tile"));
  const wiresById = new Map(board.nodes.map((n) => [n.id, []]));
  stage.querySelectorAll("#wires g").forEach((group, i) => {
    const edge = board.edges[i];
    wiresById.get(edge.fromNode).push(group);
    wiresById.get(edge.toNode).push(group);
  });
  mapView = { tiles, wiresById, lastStep: -Infinity };
  moveCursor(stage.querySelector(".tile.on"));
  zoom =
    board.group === "Routes"
      ? Math.min(1.15, Math.max(0.8, (stage.clientWidth - 65) / 1270))
      : Math.min(1.1, Math.max(0.75, stage.clientWidth / 910));
  miniMap();
  if (board.group === "Routes") routeStrip();
  center(current);
  // Frame the first three rows of a topic, excluding the title above the graph.
  if (board.group !== "Routes" && current.box[0] === 0 && current.box[1] === 0) {
    const cols = Math.max(2, Math.floor((stage.clientWidth + 40) / 300));
    const width = (cols - 1) * 640 * 0.49 + 213;
    zoom = Math.max(
      0.78,
      Math.min(1.18, (stage.clientHeight - 64) / 584, (stage.clientWidth - 64) / width),
    );
    x = (stage.clientWidth - width * zoom) / 2;
    y = Math.max(22, (stage.clientHeight - 584 * zoom) / 2);
    transform();
  }
}
$("overview").onclick = () => {
  const btn = $("overview");
  btn.setAttribute("aria-pressed", String(btn.getAttribute("aria-pressed") !== "true"));
  if (mapView) {
    const matrix = new DOMMatrix($("plane").style.transform);
    updateViewport(matrix.e, matrix.f, matrix.a);
  }
};
function routeStrip() {
  const steps = board.nodes.filter((n) => n.event);
  const bar = document.createElement("div");
  bar.id = "routeStrip";
  bar.setAttribute("aria-label", "Route steps");
  for (const branch of ["a", "b"]) {
    const row = document.createElement("div");
    row.className = "row";
    row.innerHTML = "<small>" + (branch === "a" ? "Main" : "Branch") + "</small>";
    for (const n of steps.filter((n) => n.id.includes("-" + branch + "-"))) {
      const item = document.createElement("button");
      item.textContent = n.event;
      item.title = n.title;
      item.dataset.step = n.id;
      item.classList.toggle("on", n === current);
      item.onclick = () =>
        Array.from(stage.querySelectorAll(".tile"))
          .find((b) => b.dataset.id === n.id)
          ?.focus({ preventScroll: true });
      row.append(item);
    }
    bar.append(row);
  }
  bar.onpointerdown = (e) => e.stopPropagation();
  stage.append(bar);
}
function miniMap() {
  const locations = board.nodes.map(pos),
    xs = locations.map((p) => p[0]),
    ys = locations.map((p) => p[1]);
  const l = Math.min(...xs) - 60,
    u = Math.min(...ys) - 60,
    w = Math.max(...xs) + 273 - l,
    h = Math.max(...ys) + 168 - u;
  const dots = locations
    .map(
      ([a, b], i) =>
        '<rect x="' +
        a +
        '" y="' +
        b +
        '" width="213" height="108" rx="19" fill="' +
        (board.nodes[i] === selected ? "#ffd277" : "#636775") +
        '"/>',
    )
    .join("");
  stage.insertAdjacentHTML(
    "beforeend",
    '<svg id="mini" aria-hidden="true" viewBox="' +
      [l, u, w, h].join(" ") +
      '">' +
      dots +
      '<rect id="viewport" stroke="#ffd277" stroke-width="1.5" vector-effect="non-scaling-stroke" fill="#ffd27716"/></svg>',
  );
  $("mini").onpointerdown = (e) => {
    e.stopPropagation();
    const point = new DOMPoint(e.clientX, e.clientY).matrixTransform($("mini").getScreenCTM().inverse());
    x = stage.clientWidth / 2 - point.x * zoom;
    y = stage.clientHeight / 2 - point.y * zoom;
    transform(true);
  };
}
function center(n, smooth = false, rate) {
  const [l, u] = pos(n);
  const strip = $("routeStrip");
  const top = strip ? strip.offsetHeight + 26 : 0;
  const fitAxis = (start, size, axis, extent, point) => {
    const starts = board.nodes.map((node) => pos(node)[axis]);
    const min = Math.min(...starts) * zoom,
      max = (Math.max(...starts) + extent) * zoom;
    if (max - min <= size - 60) return start + (size - min - max) / 2;
    if (smooth) {
      const origin = axis === 0 ? x : y;
      const margin = Math.min(50, Math.max(0, (size - extent * zoom) / 2));
      return Math.min(
        start + size - margin - (point + extent) * zoom,
        Math.max(origin, start + margin - point * zoom),
      );
    }
    return Math.min(
      start + 30 - min,
      Math.max(start + size - 30 - max, start + size / 2 - (point + extent / 2) * zoom),
    );
  };
  x = fitAxis(0, stage.clientWidth, 0, 213, l);
  y = fitAxis(top, stage.clientHeight - top, 1, 108, u);
  if (strip)
    for (const btn of strip.querySelectorAll("button"))
      btn.classList.toggle("on", btn.dataset.step === n.id);
  transform(smooth, rate);
}
function updateViewport(left, top, level) {
  if ($("overview").getAttribute("aria-pressed") !== "true") return;
  const view = $("viewport");
  view.setAttribute("x", -left / level);
  view.setAttribute("y", -top / level);
  view.setAttribute("width", stage.clientWidth / level);
  view.setAttribute("height", stage.clientHeight / level);
}
function transform(smooth = false, rate) {
  const plane = $("plane");
  function paint(left, top, thousandths) {
    const level = thousandths / 1000;
    updateViewport(left, top, level);
    plane.style.transform = "translate(" + left + "px," + top + "px) scale(" + level + ")";
  }
  const label = Math.round(zoom * 100) + "% · Fit ";
  if ($("fit").firstChild.data !== label) $("fit").innerHTML = label + "<kbd>0</kbd>";
  if (smooth) {
    const { e, f, a } = new DOMMatrix(plane.style.transform);
    glide(plane, [e, f, a * 1000], [x, y, zoom * 1000], paint, rate);
  } else {
    motions.delete(plane);
    paint(x, y, zoom * 1000);
  }
}
function scale(f, a = stage.clientWidth / 2, b = stage.clientHeight / 2, smooth = true) {
  let v = Math.min(2, Math.max(0.02, zoom * f));
  x = a - ((a - x) * v) / zoom;
  y = b - ((b - y) * v) / zoom;
  zoom = v;
  transform(smooth);
}
$("fit").onclick = () => {
  let xx = board.nodes.map((n) => pos(n)[0]),
    yy = board.nodes.map((n) => pos(n)[1]),
    l = Math.min(...xx),
    u = Math.min(...yy),
    w = Math.max(...xx) - l + 213,
    h = Math.max(...yy) - u + 108;
  const top = $("routeStrip") ? $("routeStrip").offsetHeight + 26 : 0;
  zoom = Math.min((stage.clientWidth - 32) / w, (stage.clientHeight - top - 32) / h);
  x = (stage.clientWidth - w * zoom) / 2 - l * zoom;
  y = (stage.clientHeight + top - h * zoom) / 2 - u * zoom;
  transform(true);
};
$("plus").onclick = () => scale(1.3);
$("minus").onclick = () => scale(1 / 1.3);
stage.onwheel = (e) => {
  motions.delete(stage);
  motions.delete(e.target.closest(".lane"));
  if (mode === "map" && !narrow.matches) {
    e.preventDefault();
    const b = stage.getBoundingClientRect();
    scale(Math.exp(-e.deltaY * 0.002), e.clientX - b.left, e.clientY - b.top, false);
  }
};
stage.onpointerdown = (e) => {
  motions.delete(stage);
  if (mode === "map" && !narrow.matches && e.isPrimary && e.button === 0) {
    const plane = $("plane");
    if (motions.delete(plane)) {
      const matrix = new DOMMatrix(plane.style.transform);
      x = matrix.e;
      y = matrix.f;
      zoom = matrix.a;
      transform();
    }
    e.preventDefault();
    drag = [e.clientX - x, e.clientY - y, e.clientX, e.clientY, e.target.closest("button")];
    stage.setPointerCapture(e.pointerId);
  }
};
stage.onpointermove = (e) => {
  if (drag && e.isPrimary) {
    x = e.clientX - drag[0];
    y = e.clientY - drag[1];
    transform();
  }
};
stage.onpointercancel = () => (drag = null);
stage.onpointerup = (e) => {
  if (!drag || !e.isPrimary) return;
  const [, , a, b, btn] = drag;
  drag = null;
  if (btn && Math.hypot(e.clientX - a, e.clientY - b) < 5) go(section, btn.dataset.id);
};
stage.onclick = (e) => {
  const b = e.target.closest("button");
  if (!b || !b.isConnected) return;
  if (b.dataset.target) {
    const next = Array.from(stage.querySelectorAll(".node")).find((n) => n.dataset.id === b.dataset.target);
    if (next && next.dataset.id !== selected.id) {
      history.replaceState({ ...history.state, stepScroll: stage.scrollTop }, "");
      setAddress("#" + [section, next.dataset.id, "map"].map(encodeURIComponent).join("/"), true);
    }
    next?.focus({ preventScroll: true });
    if (next) revealRow(stage, next.parentElement);
    return;
  }
  if (b.dataset.topic) go(b.dataset.topic, b.dataset.event);
  else if (b.dataset.id && (mode !== "map" || narrow.matches || !e.detail)) go(section, b.dataset.id);
};
$("back").onclick = () => {
  if (history.state?.journey) history.back();
  else if (mode === "focus") go(section, current.id, "map", false);
  else showIndex(indexPage, true);
};
$("mapBtn").onclick = () => go(section, selected.id, "map");
$("focusBtn").onclick = () => go(section, selected.id);
topic.onchange = () => go(topic.value, null, "map");
let beforeSearch;
query.onfocus = (event) => {
  beforeSearch = stage.contains(event.relatedTarget) ? event.relatedTarget : stage;
};
function clearSearch() {
  if (hits.hasChildNodes() && !hits.inert) {
    hits.inert = true;
    Promise.allSettled(hits.getAnimations().map((a) => a.finished)).then(() => {
      if (hits.inert) hits.replaceChildren();
    });
  }
  query.value = "";
  query.setAttribute("aria-expanded", "false");
  query.removeAttribute("aria-activedescendant");
}
function mark(index) {
  if (hits.inert) return;
  const rows = hits.children;
  if (!rows.length) return;
  if (index < 0) appendMatches(remaining.length);
  else if (index >= rows.length) appendMatches();
  const previous = rows[hit];
  previous?.classList.remove("active");
  previous?.setAttribute("aria-selected", "false");
  hit = (index + rows.length) % rows.length;
  rows[hit].classList.add("active");
  rows[hit].setAttribute("aria-selected", "true");
  query.setAttribute("aria-activedescendant", rows[hit].id);
  rows[hit].scrollIntoView({ block: "nearest" });
}
query.oninput = () => {
  const q = query.value.toLowerCase().trim();
  if (!q) {
    clearSearch();
    return;
  }
  hits.inert = false;
  hits.replaceChildren();
  for (const [k, b] of Object.entries(boards))
    if (b.title.toLowerCase().includes(q)) {
      const option = document.createElement("button");
      option.id = "result-" + k;
      option.setAttribute("role", "option");
      option.tabIndex = -1;
      option.textContent = (b.group === "Routes" ? "Route" : "Map") + "  /  " + b.title;
      option.onclick = () => go(k, null, "map");
      hits.append(option);
    }
  const matches = events.filter((n) => searchText.get(n).includes(q));
  function score(n) {
    return n.id.toLowerCase() === q
      ? 4
      : n.keys?.split(" · ").includes(query.value.trim())
        ? 3
        : n.keys?.toLowerCase().split(" · ").includes(q)
          ? 2
          : n.title.toLowerCase().includes(q)
            ? 1
            : 0;
  }
  matches.sort((a, b) => score(b) - score(a));
  if (section && board.group === "Routes") {
    for (const step of board.nodes.filter((n) => n.event?.toLowerCase() === q)) {
      const option = document.createElement("button");
      option.id = "route-step-" + step.id;
      option.setAttribute("role", "option");
      option.tabIndex = -1;
      const branch = step.id.includes("-a-") ? "Main" : "Branch";
      option.textContent = step.event + " · " + step.title + " / " + branch + " · " + board.title;
      option.onclick = () => go(section, step.id);
      hits.append(option);
    }
  }
  remaining = matches;
  appendMatches();
  if (!hits.children.length) hits.textContent = "No matches";
  query.setAttribute("aria-expanded", "true");
  mark(0);
};
let remaining = [];
const searchText = new Map(events.map((n) => [
  n, [n.id, n.title, n.keys, n.trigger, n.response, ...(n.commands || [])].join(" ").toLowerCase(),
]));
function appendMatches(count = 20) {
  for (const n of remaining.splice(0, count)) {
    const btn = document.createElement("button");
    btn.id = "match-" + n.id;
    btn.setAttribute("role", "option");
    btn.tabIndex = -1;
    btn.innerHTML =
      '<span class="result"><span class="tag">' +
      esc(n.id) +
      '</span><span class="resultName">' +
      esc(n.title) +
      "<span>" +
      esc(boards[n.topic].title) +
      "</span></span>" +
      (n.keys ? keys(n.keys.split(" · ")[0]) : "") +
      "</span>";
    btn.onclick = () => go(n.topic, n.id, "map");
    hits.append(btn);
  }
}
hits.onscroll = () => {
  if (!hits.inert && hits.scrollTop + hits.clientHeight >= hits.scrollHeight - 100) appendMatches();
};
document.addEventListener("pointerdown", (e) => {
  if (!e.target.closest("#hits,#searchbox")) clearSearch();
});
function move(key) {
  if (mode === "index") return indexMove(key);
  if (mode === "map") {
    if (narrow.matches) return stepMove(key);
    const [l, u] = pos(selected),
      horizontal = ["Left", "Right"].includes(key),
      sign = ["Up", "Left"].includes(key) ? -1 : 1;
    let best = Infinity,
      target;
    for (const n of board.nodes) {
      const [a, b] = pos(n),
        dx = a - l,
        dy = b - u,
        along = (horizontal ? dx : dy) * sign,
        across = Math.abs(horizontal ? dy : dx);
      const distance = along + across * 2;
      if (along > 0 && distance < best) {
        best = distance;
        target = n;
      }
    }
    if (target) {
      mapView.tiles[board.nodes.indexOf(target)].focus({ preventScroll: true });
    }
    return;
  }
  const left = stage.querySelector(".previous"), right = stage.querySelector(".next"),
    active = document.activeElement.closest(".lane");
  const lane =
    key === "Left"
      ? left
      : key === "Right"
        ? right
        : active || (right.querySelector("button") ? right : left);
  const buttons = Array.from(lane.querySelectorAll("button"));
  if (!buttons.length) return;
  let i = buttons.indexOf(document.activeElement);
  if (key === "Down") i++;
  else if (key === "Up") i = i < 0 ? buttons.length - 1 : i - 1;
  else i = 0;
  buttons[(i + buttons.length) % buttons.length].focus({ preventScroll: !narrow.matches });
}
stage.addEventListener("focusin", (e) => {
  if (mode === "focus" && e.target.matches(".lane .node") && !narrow.matches) {
    moveCursor(e.target);
    revealRow(e.target.parentElement, e.target);
  }
  if (mode === "map" && e.target.dataset.id) {
    const previous = selected;
    selected = nodes.get(e.target.dataset.id);
    if (narrow.matches) {
      flushSelection();
      if (e.target.matches(":focus-visible"))
        revealRow(stage, e.target);
      for (const b of stage.querySelectorAll(".node")) b.classList.toggle("on", b === e.target);
      return;
    }
    // Both auto-repeat and rapid taps retarget the same two springs.
    const now = performance.now();
    const elapsed = now - mapView.lastStep;
    mapView.lastStep = now;
    const rate = 26 + 34 * Math.max(0, 1 - elapsed / 160);
    if (elapsed < 160) {
      clearTimeout(addressTimer);
      addressTimer = setTimeout(flushSelection, 100);
    } else flushSelection();
    const old = mapView.tiles[board.nodes.indexOf(previous)];
    if (old !== e.target) {
      old.classList.remove("on");
      old.tabIndex = -1;
      e.target.classList.add("on");
      e.target.tabIndex = 0;
    }
    moveCursor(e.target, rate);
    const linked = mapView.wiresById.get(selected.id);
    for (const group of mapView.wiresById.get(previous.id)) {
      if (!linked.includes(group)) group.classList.remove("linked");
    }
    for (const group of linked) group.classList.add("linked");
    if (old !== e.target) {
      const dots = $("mini").children;
      dots[board.nodes.indexOf(nodes.get(old.dataset.id))].setAttribute("fill", "#636775");
      dots[board.nodes.indexOf(selected)].setAttribute("fill", "#ffd277");
    }
    center(selected, true, rate);
  }
});
for (const [action, combo] of [
  ["Journey index", "i"],
  ["Maps / routes on the index", "1 · 2"],
  ["Find an event or key", "/"],
  ["Choose a section", "s"],
  ["Move between cards", "← ↓ ↑ → · h j k l"],
  ["Open selected card", "Enter"],
  ["Map / focus", "m"],
  ["Toggle minimap", "n"],
  ["Fit / zoom", "0 · + · −"],
  ["Recording", "Space"],
  ["Checks and links", "c"],
  ["Go back or close", "Esc"],
  ["Keyboard shortcuts", "?"],
]) {
  $("guide").insertAdjacentHTML(
    "beforeend",
    '<div class="row">' + action + "<span>" + keys(combo) + "</span></div>",
  );
}
$("help").onclick = () => $("guide").showModal();
document.addEventListener("keydown", (e) => {
  if (e.altKey || e.ctrlKey || e.metaKey || e.isComposing || document.querySelector("dialog[open]")) return;
  const key = e.key;
  if (e.target === query) {
    if (key === "Tab") {
      clearSearch();
      return;
    }
    if (key === "Escape") {
      clearSearch();
      const previous = beforeSearch?.isConnected ? beforeSearch : stage;
      previous.focus({ preventScroll: true });
    } else if (key === "ArrowDown" || key === "ArrowUp") mark(hit + (key === "ArrowUp" ? -1 : 1));
    else if (key === "Enter" && !hits.inert) hits.children[hit]?.click();
    else return;
  } else if (e.target === topic && key !== "Escape" && key !== "/") return;
  else if (key === "/") {
    query.focus();
    query.select();
  } else if (key === "?") $("help").click();
  else if (key === "i") showIndex(indexPage, true);
  else if (mode === "index" && ["1", "2"].includes(key)) showIndex(key === "1" ? "topics" : "routes", true);
  else if (key === "s" && mode !== "index") topic.focus();
  else if (mode === "focus" && (key === "c" || (key === "Escape" && !$("checks").inert))) {
    if (!e.repeat) {
      $("checkToggle").click();
      if ($("checks").inert || !$("checks").querySelector("a, button")) stage.focus({ preventScroll: true });
    }
  } else if (e.target.closest(".links") && ["h", "l", "ArrowLeft", "ArrowRight"].includes(key)) {
    const links = Array.from(e.target.closest(".links").querySelectorAll("a, button"));
    const step = key === "h" || key === "ArrowLeft" ? -1 : 1;
    links[(links.indexOf(e.target) + step + links.length) % links.length].focus();
  }
  else if (key === "Escape") {
    if (e.target === topic) stage.focus();
    else $("back").click();
  } else if (key === "m" && mode !== "index") $(mode === "map" ? "focusBtn" : "mapBtn").click();
  else if (key === " " && mode === "focus" && !e.target.closest("button:not(.node),summary,a"))
    stage.querySelector(".clip")?.click();
  else if (mode === "map" && !narrow.matches && key === "n") $("overview").click();
  else if (mode === "map" && !narrow.matches && ["0", "-", "+", "="].includes(key))
    $(key === "0" ? "fit" : key === "-" ? "minus" : "plus").click();
  else if (key === "Enter" && mode === "map" && !e.target.closest("button")) go(section, selected.id);
  else {
    const dir = {
      h: "Left",
      j: "Down",
      k: "Up",
      l: "Right",
      ArrowUp: "Up",
      ArrowDown: "Down",
      ArrowLeft: "Left",
      ArrowRight: "Right",
    }[key];
    if (!dir) return;
    move(dir);
  }
  e.preventDefault();
});
window.onresize = () => {
  if (mode === "index") {
    if (document.activeElement.matches(".entry")) moveCursor(document.activeElement);
    return;
  }
  if (mode === "focus") {
    if (narrow.matches !== ($("flow").firstElementChild === $("card"))) return drawFocus();
    if (document.activeElement.matches(".lane .node")) moveCursor(document.activeElement);
    return connect();
  }
  if (stage.classList.contains("steps") !== narrow.matches) return go(section, selected.id, mode, false);
  if (!narrow.matches) center(selected);
};
function loadHash(event) {
  const [k, i, m] = location.hash.slice(1).split("/");
  if (k && !["topics", "routes"].includes(k) &&
      (!Object.hasOwn(boards, k) || (i && !boards[k].nodes.some((n) => n.id === i)))) {
    const address = location.hash;
    showIndex("topics");
    setAddress(address);
    const notice = document.createElement("div");
    notice.setAttribute("role", "alert");
    notice.textContent = "Journey not found: " + [k, i].filter(Boolean).join("/") + ". Choose a map, pick a route or search.";
    $("grid").before(notice);
    stage.scrollTop = 0;
    return;
  }
  if (Object.hasOwn(boards, k)) {
    go(k, i, m === "focus" ? "focus" : "map", false);
    if (mode === "map" && narrow.matches && Number.isFinite(event?.state?.stepScroll)) {
      stage.scrollTop = event.state.stepScroll;
    }
    const focus = event?.state?.focus;
    if (focus && mode === "focus") {
      if (focus.checks) $("checkToggle").click();
      const branch = stage.querySelector(focus.branch);
      Array.from(branch.querySelectorAll(".node")).find((el) => el.dataset.id === focus.id)
        ?.focus({ preventScroll: true });
      for (const name of ["previous", "next"]) {
        const lane = stage.querySelector("." + name);
        motions.delete(lane);
        lane.scrollTop = focus[name];
      }
      [$("flow").scrollTop, $("card").scrollTop] = focus.scroll;
    }
    if (event?.state?.camera && mode === "map" && !narrow.matches) {
      [x, y, zoom] = event.state.camera;
      transform();
    }
  } else showIndex(k === "routes" ? "routes" : "topics", !!event);
}
history.scrollRestoration = "manual";
window.onpopstate = loadHash;
loadHash();
