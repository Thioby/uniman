const { invoke } = window.__TAURI__.core;
const element = (id) => document.getElementById(id);

const titles = {
  connected: "Połączono",
  negotiating: "Szukam konsoli…",
  handshaking: "Zestawiam tunel…",
  recovering: "Odzyskuję połączenie…",
  waiting: "Ponowię za chwilę…",
  failed: "Nie udało się połączyć",
  stopped: "Rozłączono",
};

let snapshot = null;
let problem = null;
let isBusy = false;
let isForgetting = false;

const saved = JSON.parse(localStorage.getItem("preferences") ?? "null");
const preferences = { routesEverything: false, networks: "192.168.1.0/24", domains: "", ...saved };

function size(bytes) {
  const units = ["B", "KB", "MB", "GB", "TB"];
  const power = bytes < 1 ? 0 : Math.min(Math.floor(Math.log2(bytes) / 10), units.length - 1);
  const value = bytes / 1024 ** power;
  const digits = power === 0 || value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${value.toLocaleString("pl", { maximumFractionDigits: digits })} ${units[power]}`;
}

function show(id, isVisible) {
  element(id).hidden = !isVisible;
}

function render() {
  if (!snapshot) return;
  const { service, status, is_paired: isPaired } = snapshot;
  const state = status?.state;
  const isActive = Boolean(state) && state !== "stopped" && state !== "failed";
  const isReady = service === "ready";
  const hasTunnel = state === "connected" || state === "recovering";

  document.body.dataset.look = ["connected", "failed"].includes(state) ? state : isActive ? "busy" : "idle";
  element("title").textContent = titles[state] ?? "Usługa nie działa";
  show("spinner", isBusy);

  show("install", service === "missing" || service === "outdated");
  const isOutdated = service === "outdated";
  element("install-text").textContent = isOutdated
    ? "Usługa jest w innej wersji niż aplikacja."
    : "Usługa w tle tworzy tunel. Instaluje się ją raz, hasłem administratora.";
  element("install-button").textContent = isOutdated ? "Zaktualizuj usługę" : "Zainstaluj usługę";
  show("forbidden", service === "forbidden");
  show("pairing", isReady && !isPaired && !isActive);
  show("choice", isReady && isPaired && !isActive);
  show("connection", isReady && isActive);
  show("selection", !preferences.routesEverything);
  show("details", hasTunnel);

  if (hasTunnel) {
    element("address").textContent = status.address ?? "–";
    element("endpoint").textContent = status.endpoint ?? "–";
    element("received").textContent = size(status.received_bytes);
    element("sent").textContent = size(status.sent_bytes);
    element("mtu").textContent = status.mtu;
  }

  const message = problem ?? status?.last_error;
  element("problem").textContent = message ?? "";
  show("problem", Boolean(message));

  for (const button of document.querySelectorAll(".primary")) button.disabled = isBusy;
  element("pairing").querySelector("button").disabled = isBusy || !element("invite").value.trim();
  element("choice").querySelector("button").disabled =
    isBusy || (!preferences.routesEverything && !/[^\s,]/.test(preferences.networks));

  const canForget = isReady && isPaired && !isActive;
  if (!canForget) isForgetting = false;
  show("forget", canForget && !isForgetting);
  show("confirm-forget", isForgetting);
  show("cancel-forget", isForgetting);
  show("quit", !isForgetting);
}

async function refresh() {
  snapshot = await invoke("snapshot");
  render();
}

async function perform(command, parameters) {
  isBusy = true;
  problem = null;
  render();
  try {
    await invoke(command, parameters);
  } catch (error) {
    problem = String(error);
  }
  isBusy = false;
  await refresh();
}

function change(name, value) {
  preferences[name] = value;
  localStorage.setItem("preferences", JSON.stringify(preferences));
  render();
}

element("networks").value = preferences.networks;
element("domains").value = preferences.domains;
for (const name of ["networks", "domains"]) {
  element(name).addEventListener("input", (event) => change(name, event.target.value));
}
for (const option of document.querySelectorAll("[name=traffic]")) {
  option.checked = (option.value === "everything") === preferences.routesEverything;
  option.addEventListener("change", () => change("routesEverything", option.value === "everything"));
}

element("invite").addEventListener("input", render);
element("pairing").addEventListener("submit", async (event) => {
  event.preventDefault();
  await perform("pair", { invite: element("invite").value });
  if (!problem) element("invite").value = "";
});
element("choice").addEventListener("submit", (event) => {
  event.preventDefault();
  perform("connect", { preferences });
});
element("disconnect").addEventListener("click", () => perform("disconnect"));
element("install-button").addEventListener("click", () => perform("install_service"));
element("quit").addEventListener("click", () => invoke("quit"));
element("forget").addEventListener("click", () => { isForgetting = true; render(); });
element("cancel-forget").addEventListener("click", () => { isForgetting = false; render(); });
element("confirm-forget").addEventListener("click", () => { isForgetting = false; perform("forget_pairing"); });

new ResizeObserver(() => invoke("fit", { height: element("panel").offsetHeight })).observe(element("panel"));

async function watch() {
  await refresh().catch(() => {});
  const isActive = !["stopped", "failed", undefined].includes(snapshot?.status?.state);
  setTimeout(watch, isActive ? 1000 : 3000);
}
watch();
