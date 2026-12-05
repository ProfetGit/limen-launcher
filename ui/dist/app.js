const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (s) => document.querySelector(s);

let seq = 0;
let remoteTimer = 0;

async function swap(target, cmd, args) {
  const html = await invoke(cmd, args || {});
  const el = $(target);
  if (!el) return;
  el.innerHTML = html;
  const auto = el.querySelector("[data-auto]");
  if (auto) {
    const next = auto.dataset.auto;
    auto.removeAttribute("data-auto");
    invoke(next)
      .then((result) => {
        if (auto.isConnected) el.innerHTML = result;
      })
      .catch(showError);
  }
}

function closeOverlay() {
  seq++;
  clearTimeout(remoteTimer);
  $("#overlay").innerHTML = "";
  const s = $("#search");
  if (s) s.value = "";
}

function showError(err) {
  invoke("view_error", { message: String(err) }).then((html) => {
    $("#overlay").innerHTML = html;
  });
}

document.addEventListener("click", async (e) => {
  const copy = e.target.closest("[data-copy]");
  if (copy) {
    const face = copy.querySelector(".f") || copy;
    navigator.clipboard.writeText(copy.dataset.copy).then(
      () => (face.textContent = "Copied"),
      () => (face.textContent = "Select it by hand"),
    );
    return;
  }
  const el = e.target.closest("[data-act]");
  if (!el) return;
  e.preventDefault();
  const act = el.dataset.act;
  if (act === "close") return closeOverlay();
  if (el.dataset.confirm && !el.dataset.armed) {
    const face = el.querySelector(".f") || el;
    const before = face.textContent;
    el.dataset.armed = "1";
    face.textContent = el.dataset.confirm;
    setTimeout(() => {
      if (el.isConnected) {
        delete el.dataset.armed;
        face.textContent = before;
      }
    }, 3000);
    return;
  }
  const args = el.dataset.args ? JSON.parse(el.dataset.args) : {};
  if (el.dataset.input) args.value = $(el.dataset.input).value;
  const target = el.dataset.target || "#overlay";
  if (el.dataset.busy) {
    const face = el.querySelector(".f") || el;
    face.textContent = el.dataset.busy;
  }
  try {
    if (target === "none") await invoke(act, args);
    else await swap(target, act, args);
  } catch (err) {
    showError(err);
  }
});

document.addEventListener("input", (e) => {
  if (e.target.id !== "search") return;
  const query = e.target.value;
  const mine = ++seq;
  clearTimeout(remoteTimer);
  if (!query.trim()) {
    $("#overlay").innerHTML = "";
    return;
  }
  invoke("view_search_local", { query }).then((html) => {
    if (mine === seq) $("#overlay").innerHTML = html;
  });
  remoteTimer = setTimeout(() => {
    invoke("view_search_remote", { query })
      .then((html) => {
        const slot = $("#remote");
        if (mine === seq && slot) slot.innerHTML = html;
      })
      .catch((err) => {
        const slot = $("#remote");
        if (mine === seq && slot) slot.textContent = "Could not reach Modrinth: " + err;
      });
  }, 140);
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") return closeOverlay();
  const typing = e.target.tagName === "INPUT";
  if ((e.key === "/" && !typing) || (e.key === "k" && e.ctrlKey)) {
    e.preventDefault();
    const s = $("#search");
    if (s) s.focus();
  }
});

document.addEventListener("contextmenu", (e) => e.preventDefault());

listen("library-changed", () => swap("#main", "view_home"));
listen("account-changed", () => swap("#account", "view_account_chip"));
listen("fix", ({ payload: p }) => {
  if (p.stage === "error") return showError(p.message);
  if (p.stage === "ready") return ($("#overlay").innerHTML = p.message);
  const status = $("#fix-status");
  if (status) status.textContent = p.message;
});
listen("play", ({ payload: p }) => {
  if (p.stage === "error") return showError(p.message);
  if (p.stage === "failed") {
    $("#overlay").innerHTML = p.message;
    return swap("#main", "view_home");
  }
  const status = $("#play-status");
  const bar = $("#play-bar");
  if (status && p.stage !== "ended") status.textContent = p.message;
  if (bar && p.total) bar.style.width = Math.round((100 * p.done) / p.total) + "%";
  if (p.stage === "running") {
    swap("#main", "view_home");
    setTimeout(() => {
      if ($("#play-status")) closeOverlay();
    }, 2500);
  }
  if (p.stage === "ended") swap("#main", "view_home");
});

swap("#app", "view_shell").then(async () => {
  const auto = await invoke("dev_auto");
  if (!auto) return;
  if (auto.startsWith("search ")) {
    const s = $("#search");
    s.value = auto.slice(7);
    s.dispatchEvent(new Event("input", { bubbles: true }));
    return;
  }
  const cut = auto.indexOf(" ");
  const act = cut < 0 ? auto : auto.slice(0, cut);
  const args = cut < 0 ? {} : JSON.parse(auto.slice(cut + 1));
  swap("#overlay", act, args).catch(showError);
});
