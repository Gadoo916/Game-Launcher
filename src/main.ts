import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { getVersion } from "@tauri-apps/api/app";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { check } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";

interface GameLaunch {
  source: "steam" | "epic" | "direct";
  steamAppId: string | null;
  epicAppName: string | null;
  executablePath: string | null;
  launchArgs: string | null;
}

interface Game {
  id: string;
  name: string;
  cover: string | null;
  hero: string | null;
  description: string | null;
  favorite: boolean;
  launch: GameLaunch;
  createdAt: number;
}

interface ScanResult {
  steamFound: number;
  epicFound: number;
  directFound: number;
  added: number;
}

interface Settings {
  sort: "name" | "recent";
}

interface GameState {
  id: string;
  running: boolean;
  update: "none" | "required" | "updating";
}

interface MedalClip {
  name: string;
  path: string;
  gameName: string;
  modifiedAt: number;
}

interface MedalClipList {
  folder: string | null;
  clips: MedalClip[];
}

interface SteamAccount {
  accountName: string;
  personaName: string;
  current: boolean;
  savedPassword: boolean;
  lastUsed: number;
}

let games: Game[] = [];
let settings: Settings = { sort: "name" };
let searchQuery = "";
const coverCache = new Map<string, string>();

let modalMode: "add" | "edit" | null = null;
let editingId: string | null = null;
let pendingCover: string | null = null;

let currentView: "favorite" | "library" | "clips" | "settings" = "library";
let selectedId: string | null = null;
let hintTarget: HTMLElement | null = null;
let heroToken = 0;
let isScanning = false;

let gameStates = new Map<string, GameState>();
let steamAccounts: SteamAccount[] = [];
let steamAccountsLoaded = false;
let switchingSteamAccount: string | null = null;
const launchingIds = new Set<string>();
let statusPollTimer: number | undefined;
let fastPollTimer: number | undefined;
let fastPollDeadline = 0;

let pendingExePaths: string[] = [];
let selectedExePaths: Set<string> = new Set();

const el = {
  stage: document.getElementById("stage") as HTMLElement,
  rail: document.getElementById("rail") as HTMLElement,
  hero: document.getElementById("hero") as HTMLElement,
  heroBackdrop: document.getElementById("hero-backdrop") as HTMLElement,
  heroTitle: document.getElementById("hero-title") as HTMLElement,
  heroDesc: document.getElementById("hero-desc") as HTMLElement,
  heroVersion: document.getElementById("hero-version") as HTMLElement,
  heroStatus: document.getElementById("hero-status") as HTMLElement,
  heroStatusText: document.getElementById("hero-status-text") as HTMLElement,
  heroFav: document.getElementById("hero-fav") as HTMLButtonElement,
  heroPlay: document.getElementById("hero-play") as HTMLButtonElement,
  heroPlayLabel: document.getElementById("hero-play-label") as HTMLElement,
  heroPlaySpinner: document.getElementById("hero-play-spinner") as HTMLElement,
  heroMenuBtn: document.getElementById("hero-menu-btn") as HTMLButtonElement,
  heroMenu: document.getElementById("hero-menu") as HTMLElement,
  heroEdit: document.getElementById("hero-edit") as HTMLButtonElement,
  heroDelete: document.getElementById("hero-delete") as HTMLButtonElement,
  scanStatus: document.getElementById("scan-status") as HTMLElement,
  scanStatusText: document.getElementById("scan-status-text") as HTMLElement,
  btnScan: document.getElementById("btn-scan") as HTMLButtonElement,
  btnRefreshCovers: document.getElementById("btn-refresh-covers") as HTMLButtonElement,
  empty: document.getElementById("empty") as HTMLElement,
  search: document.getElementById("search") as HTMLInputElement,
  searchWrap: document.getElementById("search-wrap") as HTMLElement,
  searchToggle: document.getElementById("search-toggle") as HTMLButtonElement,
  sort: document.getElementById("sort") as HTMLButtonElement,
  sortLabel: document.getElementById("sort-label") as HTMLElement,
  modal: document.getElementById("modal") as HTMLElement,
  modalTitle: document.getElementById("modal-title") as HTMLElement,
  form: document.getElementById("game-form") as HTMLFormElement,
  fName: document.getElementById("f-name") as HTMLInputElement,
  fSource: document.getElementById("f-source") as HTMLSelectElement,
  fieldsDirect: document.getElementById("fields-direct") as HTMLElement,
  fieldsSteam: document.getElementById("fields-steam") as HTMLElement,
  fieldsEpic: document.getElementById("fields-epic") as HTMLElement,
  fExe: document.getElementById("f-exe") as HTMLInputElement,
  fArgs: document.getElementById("f-args") as HTMLInputElement,
  fSteam: document.getElementById("f-steam") as HTMLInputElement,
  fEpic: document.getElementById("f-epic") as HTMLInputElement,
  coverPreview: document.getElementById("cover-preview") as HTMLElement,
  toast: document.getElementById("toast") as HTMLElement,
  viewLibrary: document.getElementById("view-library") as HTMLElement,
  viewClips: document.getElementById("view-clips") as HTMLElement,
  viewSettings: document.getElementById("view-settings") as HTMLElement,
  folderList: document.getElementById("folder-list") as HTMLElement,
  steamAccountList: document.getElementById("steam-account-list") as HTMLElement,
  steamAccountNote: document.getElementById("steam-account-note") as HTMLElement,
  exeModal: document.getElementById("exe-modal") as HTMLElement,
  exeList: document.getElementById("exe-list") as HTMLElement,
  clipsSection: document.getElementById("clips-section") as HTMLElement,
  clipsFolderPath: document.getElementById("clips-folder-path") as HTMLElement,
  clipsGroups: document.getElementById("clips-groups") as HTMLElement,
  clipsEmpty: document.getElementById("clips-empty") as HTMLElement,
  clipPlayerOverlay: document.getElementById("clip-player-overlay") as HTMLElement,
  clipPlayerTitle: document.getElementById("clip-player-title") as HTMLElement,
  clipPlayerVideo: document.getElementById("clip-player-video") as HTMLVideoElement,
};

let toastTimer: number | undefined;
let toastHideTimer: number | undefined;

const backdropLayers = Array.from(
  el.heroBackdrop.querySelectorAll<HTMLElement>(".stage__backdrop-layer")
);
let backdropActive = 0;
let currentBackdropSrc: string | null = null;
let clipsLoaded = false;
let clipsRequestId = 0;
let clipsLoading = false;
let clipsPreviewObserver: IntersectionObserver | null = null;
let gameFoldersLoaded = false;
let updateCheckInProgress = false;

const appWindow = getCurrentWindow();

function setFullscreenAppearance(fullscreen: boolean) {
  document.querySelector(".app")?.classList.toggle("app--fullscreen", fullscreen);
}

async function syncFullscreenAppearance() {
  try {
    setFullscreenAppearance(await appWindow.isFullscreen());
  } catch {
    /* fullscreen state is only available inside the Tauri app */
  }
}

void syncFullscreenAppearance();

function toggleAppFullscreen() {
  void (async () => {
    try {
      const fullscreen = await appWindow.isFullscreen();
      await appWindow.setFullscreen(!fullscreen);
      setFullscreenAppearance(!fullscreen);
    } catch {
      /* fullscreen control is best-effort */
    }
  })();
}

document.addEventListener(
  "keydown",
  (e) => {
    if (e.key.toLowerCase() === "f11") {
      e.preventDefault();
      e.stopPropagation();
      toggleAppFullscreen();
    }
  },
  { passive: false }
);

function errorMessage(e: unknown): string {
  if (e instanceof Error) return e.message;
  if (typeof e === "string") return e;
  return String(e);
}

function showToast(msg: string) {
  el.toast.textContent = msg;
  el.toast.hidden = false;
  el.toast.classList.remove("is-leaving");
  window.clearTimeout(toastTimer);
  window.clearTimeout(toastHideTimer);

  toastTimer = window.setTimeout(() => {
    el.toast.classList.add("is-leaving");
    toastHideTimer = window.setTimeout(() => {
      el.toast.hidden = true;
      el.toast.classList.remove("is-leaving");
    }, 200);
  }, 3000);
}

async function checkForAppUpdate(silent = false) {
  if (updateCheckInProgress) return;
  updateCheckInProgress = true;
  const button = document.getElementById("btn-check-updates") as HTMLButtonElement | null;
  const status = document.getElementById("update-status");
  if (button) button.disabled = true;
  if (status) status.textContent = "Checking…";

  try {
    const update = await check({ timeout: 20_000 });
    if (!update) {
      if (status) status.textContent = "You’re up to date.";
      if (!silent) showToast("You’re using the latest version.");
      return;
    }

    if (status) status.textContent = `Version ${update.version} is available.`;
    if (!confirm(`Game Launcher ${update.version} is available. Download and install it now?`)) return;

    if (status) status.textContent = "Downloading and installing…";
    showToast(`Installing Game Launcher ${update.version}…`);
    await update.downloadAndInstall();
    if (status) status.textContent = "Update installed. Restarting…";
    await relaunch();
  } catch (error) {
    if (status) status.textContent = "Could not check for updates.";
    if (!silent) showToast(`Update check failed: ${errorMessage(error)}`);
  } finally {
    updateCheckInProgress = false;
    if (button) button.disabled = false;
  }
}

function syncSortLabel() {
  const byName = settings.sort === "name";
  el.sortLabel.textContent = byName ? "A–Z" : "Recent";
  el.sort.setAttribute("aria-label", byName ? "Sort games by name" : "Sort games by recently added");
}

function applyHeroStatus() {
  const state = selectedId ? gameStates.get(selectedId) : undefined;
  const launching = selectedId ? launchingIds.has(selectedId) : false;
  const running = !!state?.running;
  const update = state?.update ?? "none";

  let label = "";
  let tone = "";
  if (running) {
    label = "Running";
    tone = "is-running";
  } else if (launching) {
    label = "Launching…";
    tone = "is-launching";
  } else if (update === "updating") {
    label = "Updating…";
    tone = "is-updating";
  } else if (update === "required") {
    label = "Update required";
    tone = "is-update";
  }

  el.heroStatus.hidden = label === "";
  el.heroStatusText.textContent = label;
  el.heroStatus.className = tone ? `status-chip ${tone}` : "status-chip";

  el.heroPlay.classList.toggle("is-launching", launching);
  el.heroPlay.classList.toggle("is-running", running && !launching);
  el.heroPlayLabel.textContent = launching ? "Launching" : running ? "Running" : "Play";
  el.heroPlaySpinner.hidden = !launching;
  el.heroPlay.disabled = running && !launching;
  el.heroPlay.setAttribute(
    "aria-label",
    running ? "Game is running" : launching ? "Launching game" : "Play game"
  );
}

function applyStatuses() {
  el.rail.querySelectorAll<HTMLElement>(".game-card").forEach((card) => {
    const state = gameStates.get(card.dataset.id ?? "");
    card.classList.toggle("game-card--running", !!state?.running);
    card.classList.toggle("game-card--update", state?.update === "required");
    card.classList.toggle("game-card--updating", state?.update === "updating");
  });
  applyHeroStatus();
  if (currentView === "settings") updateSteamAccountAvailability();
}

async function refreshStatuses() {
  try {
    const states = await invoke<GameState[]>("get_game_states");
    gameStates = new Map(states.map((state) => [state.id, state]));
    applyStatuses();
  } catch {
    /* status is best-effort; the next poll retries */
  }
}

function startFastPolling() {
  fastPollDeadline = Date.now() + 30_000;
  refreshStatuses();
  if (fastPollTimer !== undefined) return;

  fastPollTimer = window.setInterval(async () => {
    await refreshStatuses();
    for (const id of [...launchingIds]) {
      if (gameStates.get(id)?.running) launchingIds.delete(id);
    }

    if (Date.now() > fastPollDeadline) {
      if (launchingIds.size > 0) {
        const name = games.find((g) => g.id === [...launchingIds][0])?.name;
        showToast(name ? `Still waiting for ${name} to start.` : "Still waiting for the game to start.");
      }
      launchingIds.clear();
    }

    applyHeroStatus();
    if (launchingIds.size === 0) {
      window.clearInterval(fastPollTimer);
      fastPollTimer = undefined;
    }
  }, 800);
}

function startStatusPolling() {
  refreshStatuses();
  if (statusPollTimer !== undefined) window.clearInterval(statusPollTimer);
  statusPollTimer = window.setInterval(() => {
    if (!document.hidden) refreshStatuses();
  }, 3000);
  window.addEventListener("focus", () => refreshStatuses());
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refreshStatuses();
  });
}

async function loadGames() {
  games = await invoke<Game[]>("get_games");
  settings = await invoke<Settings>("get_settings");
  syncSortLabel();
  render();
  refreshStatuses();
}

async function handleSortChange() {
  settings.sort = settings.sort === "name" ? "recent" : "name";
  syncSortLabel();
  try {
    await invoke("set_settings", { settings });
  } catch {
    /* ignore */
  }
  await loadGames();
}

function filteredGames(): Game[] {
  let list = games;
  if (currentView === "favorite") {
    list = list.filter((g) => g.favorite);
  }
  const q = searchQuery.trim().toLowerCase();
  if (q) {
    list = list.filter((g) => g.name.toLowerCase().includes(q));
  }
  return list;
}

function badgeClass(source: string): string {
  if (source === "steam") return "badge badge--steam";
  if (source === "epic") return "badge badge--epic";
  return "badge badge--direct";
}

function badgeLabel(source: string): string {
  if (source === "steam") return "Steam";
  if (source === "epic") return "Epic";
  return "Direct";
}

async function getCoverSrc(path: string | null): Promise<string | null> {
  if (!path) return null;
  if (coverCache.has(path)) return coverCache.get(path)!;
  try {
    const dataUrl = await invoke<string>("read_image_base64", { path });
    coverCache.set(path, dataUrl);
    return dataUrl;
  } catch {
    return null;
  }
}

/** Decodes the image before it is swapped in, so the fade never reveals a blank layer. */
function preloadImage(src: string): Promise<boolean> {
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = () => resolve(true);
    img.onerror = () => resolve(false);
    img.src = src;
  });
}

async function resolveBackdrop(
  game: Game
): Promise<{ src: string | null; fallback: boolean }> {
  if (game.hero) {
    const src = await getCoverSrc(game.hero);
    if (src && (await preloadImage(src))) return { src, fallback: false };
  }
  if (game.cover) {
    const src = await getCoverSrc(game.cover);
    if (src && (await preloadImage(src))) return { src, fallback: true };
  }
  return { src: null, fallback: false };
}

async function setBackdrop(game: Game) {
  const token = ++heroToken;
  const { src, fallback } = await resolveBackdrop(game);
  if (token !== heroToken) return;
  // Re-rendering the same game (favourite, sort, search) must not re-flash the art.
  if (src && src === currentBackdropSrc) return;

  const current = backdropLayers[backdropActive];
  if (!src) {
    currentBackdropSrc = null;
    current.classList.remove("is-active");
    current.style.backgroundImage = "";
    return;
  }
  currentBackdropSrc = src;

  const next = backdropLayers[backdropActive ^ 1];
  next.style.backgroundImage = `url("${src}")`;
  next.classList.toggle("is-fallback", fallback);
  // Commit the incoming layer at opacity 0 before fading it in.
  void next.offsetWidth;
  current.classList.remove("is-active");
  next.classList.add("is-active");
  backdropActive ^= 1;
}

function closeClipPlayer() {
  el.clipPlayerVideo.pause();
  el.clipPlayerVideo.removeAttribute("src");
  el.clipPlayerVideo.load();
  el.clipPlayerOverlay.hidden = true;
}

function openClipPlayer(clip: MedalClip) {
  el.clipPlayerTitle.textContent = clip.name;
  el.clipPlayerVideo.src = convertFileSrc(clip.path);
  el.clipPlayerOverlay.hidden = false;
  el.clipPlayerVideo.load();
  void el.clipPlayerVideo.play().catch(() => {
    /* The native controls remain available if autoplay is blocked. */
  });
}

async function renderMedalClips(force = false) {
  if (!force && (clipsLoaded || clipsLoading)) return;
  const requestId = ++clipsRequestId;
  clipsLoading = true;
  clipsPreviewObserver?.disconnect();
  clipsPreviewObserver = null;
  el.clipsSection.hidden = false;
  el.clipsFolderPath.textContent = "Loading Medal clips…";
  el.clipsGroups.replaceChildren();
  el.clipsEmpty.hidden = true;

  try {
    const result = await invoke<MedalClipList>("get_medal_clips");
    if (requestId !== clipsRequestId) return;
    clipsLoaded = true;

    el.clipsFolderPath.textContent = result.folder ?? "No Medal folder selected";
    const folderButton = document.getElementById("btn-medal-folder") as HTMLButtonElement;
    folderButton.textContent = result.folder ? "Change Medal folder" : "Choose Medal folder";

    if (result.clips.length === 0) {
      el.clipsEmpty.textContent = result.folder
        ? "No video clips found in this folder."
        : "Choose your Medal capture folder to see your clips here.";
      el.clipsEmpty.hidden = false;
      return;
    }

    const grouped = new Map<string, MedalClip[]>();
    for (const clip of result.clips) {
      const group = grouped.get(clip.gameName) ?? [];
      group.push(clip);
      grouped.set(clip.gameName, group);
    }

    const observer = typeof IntersectionObserver !== "undefined"
      ? new IntersectionObserver((entries) => {
          for (const entry of entries) {
            if (!entry.isIntersecting) continue;
            const preview = entry.target as HTMLVideoElement;
            const src = preview.dataset.src;
            if (!src) continue;
            preview.src = src;
            preview.preload = "metadata";
            preview.load();
            observer?.unobserve(preview);
          }
        }, { root: el.viewClips, rootMargin: "240px 0px" })
      : null;
    clipsPreviewObserver = observer;

    for (const [gameName, clips] of grouped) {
      const groupSection = document.createElement("section");
      groupSection.className = "clip-group";
      const heading = document.createElement("h2");
      heading.className = "clip-group__title";
      heading.textContent = gameName;
      groupSection.appendChild(heading);
      const grid = document.createElement("div");
      grid.className = "clips-grid";
      for (const clip of clips) {
        const card = document.createElement("button");
        card.type = "button";
        card.className = "clip-card";
        card.setAttribute("aria-label", `Play ${clip.name}`);
        card.addEventListener("click", () => openClipPlayer(clip));

        const preview = document.createElement("video");
        preview.className = "clip-card__preview";
        preview.dataset.src = convertFileSrc(clip.path);
        preview.muted = true;
        preview.preload = "none";
        preview.playsInline = true;
        preview.addEventListener("loadedmetadata", () => {
          if (preview.duration > 0) preview.currentTime = Math.min(0.25, preview.duration / 2);
        }, { once: true });
        preview.addEventListener("seeked", () => preview.pause(), { once: true });
        card.appendChild(preview);

        const playMark = document.createElement("span");
        playMark.className = "clip-card__play";
        playMark.setAttribute("aria-hidden", "true");
        playMark.textContent = "▶";
        card.appendChild(playMark);

        const title = document.createElement("span");
        title.className = "clip-card__title";
        title.textContent = clip.name;
        card.appendChild(title);
        grid.appendChild(card);
        if (observer) observer.observe(preview);
        else {
          preview.src = preview.dataset.src ?? "";
          preview.preload = "metadata";
        }
      }
      groupSection.appendChild(grid);
      el.clipsGroups.appendChild(groupSection);
    }
  } catch (error) {
    if (requestId !== clipsRequestId) return;
    clipsLoaded = false;
    el.clipsFolderPath.textContent = "Could not load Medal clips";
    el.clipsEmpty.textContent = String(error);
    el.clipsEmpty.hidden = false;
  } finally {
    if (requestId === clipsRequestId) clipsLoading = false;
  }
}

async function chooseMedalClipsFolder() {
  try {
    const folder = await invoke<string | null>("pick_folder");
    if (!folder) return;
    await invoke("set_medal_clips_folder", { folder });
    await renderMedalClips(true);
  } catch (error) {
    showToast(`Failed to set Medal folder: ${error}`);
  }
}

function updateSelectionUI(opts: { scroll?: boolean } = {}) {
  const list = filteredGames();
  const game = list.find((g) => g.id === selectedId) ?? null;

  el.rail.querySelectorAll<HTMLElement>(".game-card").forEach((card) => {
    const selected = card.dataset.id === selectedId;
    card.classList.toggle("game-card--selected", selected);
    card.setAttribute("aria-selected", String(selected));
  });

  if (!game) {
    el.hero.hidden = true;
    heroToken += 1;
    currentBackdropSrc = null;
    backdropLayers.forEach((layer) => {
      layer.classList.remove("is-active", "is-fallback");
      layer.style.backgroundImage = "";
    });
    updateControlHints();
    return;
  }

  el.hero.hidden = false;
  el.heroTitle.textContent = game.name;
  el.heroTitle.title = game.name;
  const nameLength = game.name.length;
  el.heroTitle.style.fontSize =
    nameLength > 40
      ? "clamp(28px, 3.2vw, 42px)"
      : nameLength > 26
        ? "clamp(32px, 4vw, 52px)"
        : "";
  el.heroDesc.textContent =
    game.description?.trim() ||
    "No description available yet. Run Refresh metadata in Settings to fetch game details.";
  el.heroFav.classList.toggle("is-active", game.favorite);
  el.heroFav.setAttribute("aria-pressed", String(game.favorite));

  setBackdrop(game);
  applyHeroStatus();
  void renderMedalClips();

  const selectedCard = Array.from(
    el.rail.querySelectorAll<HTMLElement>(".game-card")
  ).find((card) => card.dataset.id === game.id);
  if (selectedCard) {
    const railRect = el.rail.getBoundingClientRect();
    const selectedRect = selectedCard.getBoundingClientRect();
    const leftPadding = Number.parseFloat(getComputedStyle(el.rail).paddingLeft) || 0;
    const targetLeft =
      el.rail.scrollLeft +
      selectedRect.left -
      railRect.left -
      el.rail.clientLeft -
      leftPadding;
    if (opts.scroll === false) el.rail.scrollLeft = targetLeft;
    else el.rail.scrollTo({ left: targetLeft, behavior: "smooth" });
  }
  updateControlHints();
}

function selectGame(id: string) {
  selectedId = id;
  updateSelectionUI({ scroll: true });
  focusSelectedGameCard();
}

function moveSelection(delta: number) {
  const list = filteredGames();
  if (list.length === 0) return;
  let idx = list.findIndex((g) => g.id === selectedId);
  if (idx === -1) idx = 0;
  const next = Math.max(0, Math.min(list.length - 1, idx + delta));
  selectedId = list[next].id;
  updateSelectionUI({ scroll: true });
}

function focusSelectedGameCard() {
  if (!selectedId) return;
  const card = Array.from(el.rail.querySelectorAll<HTMLElement>(".game-card")).find(
    (item) => item.dataset.id === selectedId
  );
  card?.focus();
}

function focusPageElement(element: HTMLElement | null | undefined) {
  if (!element || element.hidden) return;
  element.focus();
  element.scrollIntoView({ behavior: "smooth", block: "nearest", inline: "nearest" });
}

function moveClipFocus(direction: "left" | "right" | "up" | "down"): boolean {
  const active = document.activeElement;
  if (!(active instanceof HTMLElement) || !active.classList.contains("clip-card")) return false;

  const activeRect = active.getBoundingClientRect();
  const activeX = activeRect.left + activeRect.width / 2;
  const activeY = activeRect.top + activeRect.height / 2;
    const candidates = Array.from(el.clipsGroups.querySelectorAll<HTMLElement>(".clip-card"))
    .filter((card) => card !== active)
    .map((card) => {
      const rect = card.getBoundingClientRect();
      const dx = rect.left + rect.width / 2 - activeX;
      const dy = rect.top + rect.height / 2 - activeY;
      const primary = direction === "left" ? -dx : direction === "right" ? dx : direction === "up" ? -dy : dy;
      const cross = direction === "left" || direction === "right" ? Math.abs(dy) : Math.abs(dx);
      return { card, primary, cross };
    })
    .filter((item) => item.primary > 0);

  candidates.sort((a, b) => a.primary + a.cross * 2 - (b.primary + b.cross * 2));
  const next = candidates[0]?.card;
  if (!next) return false;
  focusPageElement(next);
  return true;
}

function handleWASD(key: "w" | "a" | "s" | "d") {
  const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const actions = [el.heroPlay, el.heroFav, el.heroMenuBtn];
  const actionIndex = active ? actions.indexOf(active as HTMLButtonElement) : -1;
  const isClipCard = Boolean(active?.classList.contains("clip-card"));
  const folderButton = document.getElementById("btn-medal-folder") as HTMLElement;
  const navTabs = Array.from(document.querySelectorAll<HTMLElement>(".nav__item"));
  const navIndex = active ? navTabs.indexOf(active) : -1;

  if (navIndex >= 0 && (key === "a" || key === "d")) {
    const delta = key === "a" ? -1 : 1;
    focusPageElement(navTabs[Math.max(0, Math.min(navTabs.length - 1, navIndex + delta))]);
    return;
  }

  if (currentView === "clips") {
    if (key === "a" || key === "d") {
      if (isClipCard) moveClipFocus(key === "a" ? "left" : "right");
      else if (active === folderButton) {
        const cards = Array.from(el.clipsGroups.querySelectorAll<HTMLElement>(".clip-card"));
        focusPageElement(key === "d" ? cards[0] : cards[cards.length - 1]);
      } else {
        focusPageElement(folderButton);
      }
      return;
    }

    if (key === "w") {
      if (isClipCard && moveClipFocus("up")) return;
      if (isClipCard) {
        setView("library");
        focusSelectedGameCard();
      } else if (active === folderButton) {
        focusPageElement(navTabs.find((tab) => tab.dataset.view === "clips"));
      } else {
        focusPageElement(folderButton);
      }
      return;
    }

    if (isClipCard) moveClipFocus("down");
    else if (active === folderButton || navIndex >= 0) {
      focusPageElement(el.clipsGroups.querySelector<HTMLElement>(".clip-card") ?? folderButton);
    } else focusPageElement(folderButton);
    return;
  }

  if (key === "a" || key === "d") {
    const delta = key === "a" ? -1 : 1;
    if (actionIndex >= 0) {
      focusPageElement(actions[Math.max(0, Math.min(actions.length - 1, actionIndex + delta))]);
      return;
    }
    if (isClipCard) {
      moveClipFocus(key === "a" ? "left" : "right");
      return;
    }
    moveSelection(delta);
    focusSelectedGameCard();
    return;
  }

  if (key === "w") {
    if (isClipCard && moveClipFocus("up")) return;
    if (actionIndex >= 0) {
      focusSelectedGameCard();
    } else {
      focusPageElement(el.heroPlay);
    }
    return;
  }

  focusSelectedGameCard();
}

async function render() {
  const list = filteredGames();
  el.rail.innerHTML = "";
  const isEmpty = list.length === 0;
  el.viewLibrary.classList.toggle("view--empty", isEmpty);

  if (isEmpty) {
    el.hero.hidden = true;
    el.rail.hidden = true;
    el.empty.hidden = false;
    const title = el.empty.querySelector(".empty__title") as HTMLElement;
    const desc = el.empty.querySelector(".empty__desc") as HTMLElement;
    const addBtn = document.getElementById("btn-add-empty") as HTMLElement;
    if (searchQuery.trim()) {
      title.textContent = "No matches";
      desc.textContent = "Try a different search term.";
      addBtn.hidden = true;
    } else if (currentView === "favorite") {
      title.textContent = "No favorites yet";
      desc.textContent = "Select a game and press ☆ Favorite to pin it here.";
      addBtn.hidden = true;
    } else {
      title.textContent = "No games yet";
      desc.textContent = "Add your first game or scan for installed games.";
      addBtn.hidden = false;
    }
    return;
  }

  el.empty.hidden = true;
  el.hero.hidden = false;
  el.rail.hidden = false;

  if (!selectedId || !list.some((g) => g.id === selectedId)) {
    selectedId = list[0].id;
  }

  for (const g of list) {
    const card = document.createElement("article");
    card.className = "game-card";
    card.dataset.id = g.id;
    card.tabIndex = -1;
    card.setAttribute("role", "option");
    card.setAttribute("aria-selected", String(g.id === selectedId));

    const cover = document.createElement("div");
    cover.className = "game-card__cover";

    const badge = document.createElement("span");
    badge.className = badgeClass(g.launch.source);
    badge.textContent = badgeLabel(g.launch.source);

    const signal = document.createElement("span");
    signal.className = "game-card__signal";
    signal.setAttribute("aria-hidden", "true");

    const img = document.createElement("img");
    img.alt = g.name;
    img.loading = "lazy";
    getCoverSrc(g.cover).then((src) => {
      if (!card.isConnected) return;
      if (src) {
        img.src = src;
        cover.prepend(img);
      } else {
        const letter = document.createElement("span");
        letter.className = "game-card__cover-letter";
        letter.textContent = (g.name.charAt(0) || "?").toUpperCase();
        cover.prepend(letter);
        cover.classList.add("game-card__cover--placeholder");
      }
    });
    cover.appendChild(signal);
    cover.appendChild(badge);
    card.appendChild(cover);

    const body = document.createElement("div");
    body.className = "game-card__body";

    const title = document.createElement("h3");
    title.className = "game-card__title";
    title.textContent = g.name;
    body.appendChild(title);

    card.appendChild(body);
    card.addEventListener("click", () => selectGame(g.id));
    card.addEventListener("dblclick", () => launchGame(g.id));
    el.rail.appendChild(card);
  }

  updateSelectionUI({ scroll: false });
  applyStatuses();
}

async function launchGame(id: string) {
  if (launchingIds.has(id) || gameStates.get(id)?.running) return;
  const game = games.find((g) => g.id === id);
  launchingIds.add(id);
  applyHeroStatus();

  try {
    await invoke("launch_game", { id });
    if (game) showToast(`Launching ${game.name}…`);
    startFastPolling();
  } catch (e) {
    launchingIds.delete(id);
    applyHeroStatus();
    showToast(`Failed to launch: ${e}`);
  }
}

async function deleteGame(id: string) {
  if (!confirm("Delete this game?")) return;
  try {
    await invoke("delete_game", { id });
    await loadGames();
  } catch (e) {
    showToast(`Failed to delete: ${e}`);
  }
}

function updateSourceFields() {
  const src = el.fSource.value;
  el.fieldsDirect.hidden = src !== "direct";
  el.fieldsSteam.hidden = src !== "steam";
  el.fieldsEpic.hidden = src !== "epic";
}

function resetForm() {
  el.fName.value = "";
  el.fExe.value = "";
  el.fArgs.value = "";
  el.fSteam.value = "";
  el.fEpic.value = "";
  pendingCover = null;
  el.fSource.value = "direct";
  updateSourceFields();
  renderCoverPreview();
}

function renderCoverPreview() {
  el.coverPreview.innerHTML = "";
  if (pendingCover) {
    const img = document.createElement("img");
    img.src = pendingCover.startsWith("data:") ? pendingCover : "";
    if (!pendingCover.startsWith("data:")) {
      getCoverSrc(pendingCover).then((src) => {
        if (src) img.src = src;
      });
    }
    el.coverPreview.appendChild(img);
  } else {
    el.coverPreview.textContent = "No cover";
  }
}

function openAddModal() {
  modalMode = "add";
  editingId = null;
  el.modalTitle.textContent = "Add game";
  resetForm();
  el.modal.hidden = false;
}

function openEditModal(id: string) {
  const g = games.find((x) => x.id === id);
  if (!g) return;
  modalMode = "edit";
  editingId = id;
  el.modalTitle.textContent = "Edit game";
  resetForm();
  el.fName.value = g.name;
  pendingCover = g.cover;
  el.fSource.value = g.launch.source;
  el.fExe.value = g.launch.executablePath ?? "";
  el.fArgs.value = g.launch.launchArgs ?? "";
  el.fSteam.value = g.launch.steamAppId ?? "";
  el.fEpic.value = g.launch.epicAppName ?? "";
  updateSourceFields();
  renderCoverPreview();
  el.modal.hidden = false;
}

function closeModal() {
  el.modal.hidden = true;
  modalMode = null;
  editingId = null;
}

async function handlePickCover() {
  try {
    const path = await invoke<string | null>("pick_image");
    if (path) {
      pendingCover = path;
      renderCoverPreview();
    }
  } catch (e) {
    showToast(`Failed to pick image: ${e}`);
  }
}

async function handlePickExe() {
  try {
    const path = await invoke<string | null>("pick_executable");
    if (path) {
      el.fExe.value = path;
    }
  } catch (e) {
    showToast(`Failed to pick executable: ${e}`);
  }
}

function collectLaunch(): GameLaunch {
  const source = el.fSource.value as GameLaunch["source"];
  return {
    source,
    steamAppId: source === "steam" ? el.fSteam.value.trim() || null : null,
    epicAppName: source === "epic" ? el.fEpic.value.trim() || null : null,
    executablePath: source === "direct" ? el.fExe.value.trim() || null : null,
    launchArgs: source === "direct" ? el.fArgs.value.trim() || null : null,
  };
}

async function handleSave(e: Event) {
  e.preventDefault();
  const name = el.fName.value.trim();
  if (!name) {
    showToast("Name is required");
    return;
  }
  const launch = collectLaunch();
  if (launch.source === "steam" && !launch.steamAppId) {
    showToast("Steam App ID is required");
    return;
  }
  if (launch.source === "epic" && !launch.epicAppName) {
    showToast("Epic app name is required");
    return;
  }
  if (launch.source === "direct" && !launch.executablePath) {
    showToast("Executable path is required");
    return;
  }

  try {
    if (modalMode === "add") {
      const created = await invoke<Game>("add_game", {
        name,
        cover: pendingCover,
        launch,
      });
      selectedId = created.id;
    } else if (modalMode === "edit" && editingId) {
      await invoke("update_game", {
        id: editingId,
        name,
        cover: pendingCover,
        launch,
      });
    }
    await loadGames();
    closeModal();
  } catch (e) {
    showToast(`Failed to save: ${e}`);
  }
}

// ---------- Views ----------

function setView(view: "favorite" | "library" | "clips" | "settings") {
  currentView = view;
  el.viewLibrary.hidden = view === "settings" || view === "clips";
  el.viewClips.hidden = view !== "clips";
  el.viewSettings.hidden = view !== "settings";
  el.stage.classList.toggle("stage--settings", view === "settings");
  el.stage.classList.toggle("stage--clips", view === "clips");
  setMenuOpen(false);
  document.querySelectorAll(".nav__item").forEach((btn) => {
    btn.classList.toggle("nav__item--active", (btn as HTMLElement).dataset.view === view);
  });
  updateControlHints();
  if (view === "settings") {
    loadFolders();
    loadSteamAccounts();
  } else if (view === "clips") {
    void renderMedalClips();
  } else {
    render();
  }
}

const pageViews = ["favorite", "library", "clips", "settings"] as const;

const physicalNavigationKeys: Record<string, "q" | "e" | "w" | "a" | "s" | "d"> = {
  KeyQ: "q",
  KeyE: "e",
  KeyW: "w",
  KeyA: "a",
  KeyS: "s",
  KeyD: "d",
};

function stepView(delta: number) {
  const currentIndex = pageViews.indexOf(currentView);
  const nextIndex = (currentIndex + delta + pageViews.length) % pageViews.length;
  setView(pageViews[nextIndex]);
}

function updateControlHints() {
  const hints = document.getElementById("control-hints");
  if (!hints) return;

  const target = hintTarget?.isConnected ? hintTarget : document.activeElement;
  const card = target instanceof HTMLElement ? target.closest<HTMLElement>(".game-card") : null;
  const clip = target instanceof HTMLElement ? target.closest<HTMLElement>(".clip-card") : null;
  const game = card?.dataset.id ? games.find((item) => item.id === card.dataset.id) : games.find((item) => item.id === selectedId);
  const rows: Array<[string[], string]> = [];

  if (currentView === "library" || currentView === "favorite") {
    rows.push([["W", "A", "S", "D"], "Navigate games"]);
    if (target === el.heroFav && game) {
      rows.push([["Enter"], game.favorite ? "Remove from favorites" : "Add to favorites"]);
    } else if (target === el.heroMenuBtn) {
      rows.push([["Enter"], "Open game menu"]);
    } else if (target === el.heroPlay) {
      rows.push([["Enter"], "Start game"]);
    } else if (card && game) {
      rows.push([["Enter"], `Start ${game.name}`]);
    } else if (game) {
      rows.push([["Enter"], `Start ${game.name}`]);
    }
  } else if (currentView === "clips") {
    rows.push([["W", "A", "S", "D"], "Navigate clips"]);
    if (clip) rows.push([["Enter"], "Play clip"]);
  }

  const nav = document.createElement("div");
  nav.className = "control-hints__row";
  for (const [key, label] of [["Q", "Previous page"], ["E", "Next page"]]) {
    const keycap = document.createElement("kbd");
    keycap.textContent = key;
    const text = document.createElement("span");
    text.textContent = label;
    nav.append(keycap, text);
  }
  hints.replaceChildren(nav);

  for (const [keys, label] of rows) {
    const row = document.createElement("div");
    row.className = "control-hints__row";
    const keyGroup = document.createElement("span");
    keyGroup.className = "control-hints__keys";
    for (const key of keys) {
      const keycap = document.createElement("kbd");
      keycap.textContent = key;
      keyGroup.append(keycap);
    }
    const text = document.createElement("span");
    text.textContent = label;
    row.append(keyGroup, text);
    hints.append(row);
  }
}

function setMenuOpen(open: boolean) {
  el.heroMenu.hidden = !open;
  el.heroMenuBtn.setAttribute("aria-expanded", String(open));
}

function setSearchOpen(open: boolean, clear = false) {
  el.searchWrap.classList.toggle("search--open", open);
  el.searchToggle.setAttribute("aria-expanded", String(open));
  if (open) {
    el.search.focus();
    return;
  }
  if (clear && el.search.value) {
    el.search.value = "";
    searchQuery = "";
    if (currentView !== "settings") render();
  }
  el.search.blur();
}

async function toggleFavorite() {
  if (!selectedId) return;
  try {
    const favorite = await invoke<boolean>("toggle_favorite", { id: selectedId });
    const game = games.find((g) => g.id === selectedId);
    if (game) game.favorite = favorite;
    render();
    showToast(favorite ? "Added to favorites." : "Removed from favorites.");
  } catch (e) {
    showToast(`Failed to update favorite: ${e}`);
  }
}

// ---------- Scan ----------

function setScanning(scanning: boolean, label = "Scanning...") {
  isScanning = scanning;
  el.scanStatus.hidden = !scanning;
  el.scanStatusText.textContent = label;
  el.btnScan.disabled = scanning;
  el.btnRefreshCovers.disabled = scanning;
}

async function handleScan(arg?: boolean | Event) {
  const silent = arg === true;
  if (isScanning) return;
  setScanning(true, "Scanning for games...");
  try {
    const platform = await invoke<ScanResult>("scan_platform_games");
    const manual = await invoke<ScanResult>("scan_manual_game_folders");
    const steam = platform.steamFound;
    const epic = platform.epicFound;
    const direct = manual.directFound + (platform.directFound || 0);
    const added = platform.added + manual.added;
    if (!silent || added > 0) {
      showToast(`Found ${steam} Steam games, ${epic} Epic games, ${direct} direct games. Added ${added} new games.`);
    }
    await loadGames();
    if (currentView === "settings") loadFolders(true);
  } catch (e) {
    if (!silent) showToast(`Scan failed: ${e}`);
  } finally {
    setScanning(false);
  }
}

// ---------- Settings / folders ----------

async function loadFolders(force = false) {
  if (!force && gameFoldersLoaded) return;
  try {
    const folders = await invoke<string[]>("get_game_folders");
    gameFoldersLoaded = true;
    el.folderList.innerHTML = "";
    if (folders.length === 0) {
      const p = document.createElement("p");
      p.className = "settings__desc";
      p.textContent = "No folders saved yet.";
      el.folderList.appendChild(p);
      return;
    }
    for (const f of folders) {
      const item = document.createElement("div");
      item.className = "folder-item";
      const pathEl = document.createElement("span");
      pathEl.className = "folder-item__path";
      pathEl.textContent = f;
      item.appendChild(pathEl);
      const removeBtn = document.createElement("button");
      removeBtn.className = "btn btn--danger";
      removeBtn.textContent = "Remove";
      removeBtn.addEventListener("click", async () => {
        try {
          await invoke("remove_game_folder", { path: f });
          await loadFolders(true);
        } catch (e) {
          showToast(`Failed to remove: ${e}`);
        }
      });
      item.appendChild(removeBtn);
      el.folderList.appendChild(item);
    }
  } catch (e) {
    showToast(`Failed to load folders: ${e}`);
  }
}

// ---------- Steam accounts ----------

function runningSteamGameName(): string | null {
  for (const [id, state] of gameStates) {
    if (!state.running) continue;
    const game = games.find((entry) => entry.id === id);
    if (game?.launch.source === "steam") return game.name;
  }
  return null;
}

function updateSteamAccountAvailability() {
  const running = runningSteamGameName();
  el.steamAccountNote.hidden = !running;
  if (running) {
    el.steamAccountNote.textContent =
      `${running} is still running. Close it first — switching accounts will not close a running game.`;
  }

  el.steamAccountList
    .querySelectorAll<HTMLButtonElement>("button[data-switch]")
    .forEach((button) => {
      button.disabled = !!running || switchingSteamAccount !== null;
    });
}

function renderSteamAccounts() {
  const running = runningSteamGameName();
  updateSteamAccountAvailability();
  el.steamAccountList.innerHTML = "";

  if (steamAccounts.length === 0) {
    const empty = document.createElement("p");
    empty.className = "account-empty";
    empty.textContent = "No saved Steam accounts were found on this PC.";
    el.steamAccountList.appendChild(empty);
    return;
  }

  for (const account of steamAccounts) {
    const row = document.createElement("div");
    row.className = "folder-item account-item";
    row.classList.toggle("is-current", account.current);

    const avatar = document.createElement("span");
    avatar.className = "account-item__avatar";
    avatar.setAttribute("aria-hidden", "true");
    avatar.textContent = (account.personaName.charAt(0) || "?").toUpperCase();

    const meta = document.createElement("div");
    meta.className = "account-item__meta";

    const name = document.createElement("span");
    name.className = "account-item__name";
    name.textContent = account.personaName;

    const id = document.createElement("span");
    id.className = "account-item__id";
    id.textContent = account.accountName;
    if (!account.savedPassword) {
      const warn = document.createElement("span");
      warn.className = "account-item__warn";
      warn.textContent = "password not saved";
      id.append(" · ", warn);
    }

    meta.append(name, id);

    const side = document.createElement("div");
    side.className = "account-item__side";

    if (account.current) {
      const badge = document.createElement("span");
      badge.className = "account-item__badge";
      badge.textContent = "Current";
      side.appendChild(badge);
    } else {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "btn btn--ghost btn--sm";
      button.dataset.switch = account.accountName;
      button.textContent =
        switchingSteamAccount === account.accountName ? "Switching…" : "Switch";
      button.disabled = !!running || switchingSteamAccount !== null;
      button.addEventListener("click", () => switchSteamAccount(account));
      side.appendChild(button);
    }

    row.append(avatar, meta, side);
    el.steamAccountList.appendChild(row);
  }
}

async function loadSteamAccounts(force = false) {
  if (switchingSteamAccount || (!force && steamAccountsLoaded)) return;
  try {
    steamAccounts = await invoke<SteamAccount[]>("get_steam_accounts");
    steamAccountsLoaded = true;
    renderSteamAccounts();
  } catch (e) {
    showToast(`Failed to load Steam accounts: ${e}`);
  }
}

function wait(ms: number) {
  return new Promise<void>((resolve) => window.setTimeout(resolve, ms));
}

async function waitForSteamAccount(account: SteamAccount) {
  for (let attempt = 0; attempt < 15; attempt++) {
    await wait(2000);
    try {
      const accounts = await invoke<SteamAccount[]>("get_steam_accounts");
      steamAccounts = accounts;
      renderSteamAccounts();
      const current = accounts.find((entry) => entry.current);
      if (current?.accountName.toLowerCase() === account.accountName.toLowerCase()) {
        showToast(`Steam is now signed in as ${current.personaName}.`);
        return;
      }
    } catch {
      /* Steam is mid-restart; keep waiting. */
    }
  }
  showToast("Steam is still starting. Finish the sign-in in the Steam window if it asks.");
}

async function switchSteamAccount(account: SteamAccount) {
  if (switchingSteamAccount) return;

  const running = runningSteamGameName();
  if (running) {
    showToast(`Close ${running} first — switching accounts won't close a running game.`);
    return;
  }

  const confirmed = confirm(
    `Switch Steam to ${account.personaName} (${account.accountName})?\n\n` +
      "Steam will sign out and reopen on that account. No running game will be closed."
  );
  if (!confirmed) return;

  switchingSteamAccount = account.accountName;
  renderSteamAccounts();

  try {
    await invoke("switch_steam_account", { account: account.accountName });
    showToast(`Opening Steam as ${account.personaName}…`);
    await waitForSteamAccount(account);
  } catch (e) {
    showToast(errorMessage(e));
  } finally {
    switchingSteamAccount = null;
    await loadSteamAccounts(true);
    renderSteamAccounts();
  }
}

async function handleAddFolder() {
  try {
    const folder = await invoke<string | null>("pick_folder");
    if (!folder) return;
    const candidates = await invoke<string[]>("scan_folder_candidates", { path: folder });
    if (candidates.length === 0) {
      await invoke("add_game_folder", { path: folder });
      showToast("No executables found in folder.");
      await loadFolders(true);
      return;
    }
    // save folder
    await invoke("add_game_folder", { path: folder });
    if (candidates.length === 1) {
      const name = candidates[0].split(/[\\/]/).pop()?.replace(/\.exe$/i, "") || "Game";
      await invoke("add_game", {
        name,
        cover: null,
        launch: {
          source: "direct",
          steamAppId: null,
          epicAppName: null,
          executablePath: candidates[0],
          launchArgs: null,
        },
      });
      showToast(`Added 1 game.`);
      await loadGames();
      await loadFolders(true);
    } else {
      pendingExePaths = candidates;
      selectedExePaths = new Set(candidates);
      openExePicker();
    }
  } catch (e) {
    showToast(`Failed to add folder: ${e}`);
  }
}

function openExePicker() {
  el.exeList.innerHTML = "";
  for (const p of pendingExePaths) {
    const item = document.createElement("label");
    item.className = "exe-item";
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = true;
    cb.addEventListener("change", () => {
      if (cb.checked) selectedExePaths.add(p);
      else selectedExePaths.delete(p);
    });
    item.appendChild(cb);
    const span = document.createElement("span");
    span.textContent = p;
    item.appendChild(span);
    el.exeList.appendChild(item);
  }
  el.exeModal.hidden = false;
}

function closeExePicker() {
  el.exeModal.hidden = true;
  pendingExePaths = [];
  selectedExePaths = new Set();
}

async function handleExeConfirm() {
  try {
    let added = 0;
    for (const p of selectedExePaths) {
      const name = p.split(/[\\/]/).pop()?.replace(/\.exe$/i, "") || "Game";
      await invoke("add_game", {
        name,
        cover: null,
        launch: {
          source: "direct",
          steamAppId: null,
          epicAppName: null,
          executablePath: p,
          launchArgs: null,
        },
      });
      added++;
    }
    showToast(`Added ${added} game${added === 1 ? "" : "s"}.`);
    closeExePicker();
    await loadGames();
  } catch (e) {
    showToast(`Failed to add: ${e}`);
  }
}

async function handleScanFolders() {
  if (isScanning) {
    showToast("A scan is already running.");
    return;
  }
  setScanning(true, "Scanning folders...");
  showToast("Scanning game folders...");
  try {
    const res = await invoke<ScanResult>("scan_manual_game_folders");
    showToast(`Found ${res.directFound} direct games. Added ${res.added} new games.`);
    await loadGames();
  } catch (e) {
    showToast(`Scan failed: ${e}`);
  } finally {
    setScanning(false);
  }
}

async function handleRefreshCovers() {
  if (isScanning) {
    showToast("A scan is already running.");
    return;
  }
  setScanning(true, "Refreshing metadata...");
  try {
    const filled = await invoke<number>("refresh_missing_covers");
    showToast(`Updated ${filled} game${filled === 1 ? "" : "s"}.`);
    await loadGames();
  } catch (e) {
    showToast(`Refresh failed: ${e}`);
  } finally {
    setScanning(false);
  }
}

window.addEventListener("DOMContentLoaded", () => {
  el.search.addEventListener("input", () => {
    searchQuery = el.search.value;
    if (currentView === "settings") {
      setView("library");
    } else {
      render();
    }
  });
  el.sort.addEventListener("click", handleSortChange);
  document.getElementById("btn-add")!.addEventListener("click", openAddModal);
  document.getElementById("btn-add-empty")!.addEventListener("click", openAddModal);
  el.btnScan.addEventListener("click", handleScan);
  el.btnRefreshCovers.addEventListener("click", handleRefreshCovers);
  el.heroPlay.addEventListener("click", () => {
    if (selectedId) launchGame(selectedId);
  });
  el.heroFav.addEventListener("click", toggleFavorite);
  document.getElementById("btn-medal-folder")!.addEventListener("click", chooseMedalClipsFolder);
  document.getElementById("btn-refresh-clips")!.addEventListener("click", () => void renderMedalClips(true));
  document.getElementById("clip-player-close")!.addEventListener("click", closeClipPlayer);
  el.clipPlayerOverlay.addEventListener("click", (event) => {
    if (event.target === el.clipPlayerOverlay) closeClipPlayer();
  });
  el.searchToggle.addEventListener("click", () => {
    setSearchOpen(!el.searchWrap.classList.contains("search--open"), true);
  });
  el.heroMenuBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    setMenuOpen(el.heroMenu.hasAttribute("hidden"));
  });
  el.heroEdit.addEventListener("click", () => {
    setMenuOpen(false);
    if (selectedId) openEditModal(selectedId);
  });
  el.heroDelete.addEventListener("click", () => {
    setMenuOpen(false);
    if (selectedId) deleteGame(selectedId);
  });
  document.addEventListener("click", (e) => {
    if (el.heroMenu.hidden) return;
    const target = e.target as Node;
    if (!el.heroMenu.contains(target) && !el.heroMenuBtn.contains(target)) {
      setMenuOpen(false);
    }
  });
  el.rail.addEventListener(
    "wheel",
    (e) => {
      if (Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
      e.preventDefault();
      el.rail.scrollLeft += e.deltaY;
    },
    { passive: false }
  );
  el.viewClips.addEventListener("wheel", (event) => {
    if (event.deltaY === 0) return;
    event.preventDefault();
    el.viewClips.scrollTop += event.deltaY;
  }, { passive: false });
  document.getElementById("modal-close")!.addEventListener("click", closeModal);
  document.getElementById("modal-cancel")!.addEventListener("click", closeModal);
  document.getElementById("btn-pick-cover")!.addEventListener("click", handlePickCover);
  document.getElementById("btn-clear-cover")!.addEventListener("click", () => {
    pendingCover = null;
    renderCoverPreview();
  });
  document.getElementById("btn-pick-exe")!.addEventListener("click", handlePickExe);
  el.fSource.addEventListener("change", updateSourceFields);
  el.form.addEventListener("submit", handleSave);
  el.modal.addEventListener("click", (e) => {
    if (e.target === el.modal) closeModal();
  });

  // nav
  document.querySelectorAll(".nav__item").forEach((btn) => {
    btn.addEventListener("click", () => setView((btn as HTMLElement).dataset.view as any));
  });
  document.querySelectorAll<HTMLElement>("[data-nav-step]").forEach((btn) => {
    btn.addEventListener("click", () => stepView(Number(btn.dataset.navStep)));
  });
  document.addEventListener("focusin", (event) => {
    hintTarget = event.target instanceof HTMLElement ? event.target : null;
    updateControlHints();
  });
  document.addEventListener("pointerover", (event) => {
    const target = event.target instanceof HTMLElement
      ? event.target.closest<HTMLElement>(".game-card, .clip-card, #hero-play, #hero-fav, #hero-menu-btn")
      : null;
    if (target) {
      hintTarget = target;
      updateControlHints();
    }
  });
  updateControlHints();

  // window controls (custom title bar)
  try {
    const appWindow = getCurrentWindow();
    document.getElementById("win-min")!.addEventListener("click", () => appWindow.minimize());
    document.getElementById("win-max")!.addEventListener("click", () => appWindow.toggleMaximize());
    document.getElementById("win-close")!.addEventListener("click", () => appWindow.close());
  } catch {
    /* running outside Tauri (browser preview) */
  }

  getVersion()
    .then((version) => (el.heroVersion.textContent = `v${version}`))
    .catch(() => {
      /* ignore */
    });

  // settings
  document.getElementById("btn-check-updates")!.addEventListener("click", () => {
    void checkForAppUpdate(false);
  });
  document.getElementById("btn-add-folder")!.addEventListener("click", handleAddFolder);
  document.getElementById("btn-scan-folders")!.addEventListener("click", handleScanFolders);

  // exe picker
  document.getElementById("exe-modal-close")!.addEventListener("click", closeExePicker);
  document.getElementById("exe-cancel")!.addEventListener("click", closeExePicker);
  document.getElementById("exe-confirm")!.addEventListener("click", handleExeConfirm);
  el.exeModal.addEventListener("click", (e) => {
    if (e.target === el.exeModal) closeExePicker();
  });

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      if (!el.clipPlayerOverlay.hidden) closeClipPlayer();
      else if (!el.modal.hidden) closeModal();
      else if (!el.exeModal.hidden) closeExePicker();
      else if (!el.heroMenu.hidden) setMenuOpen(false);
      else if (el.searchWrap.classList.contains("search--open")) setSearchOpen(false, true);
      else {
        void appWindow.setFullscreen(false).then(() => setFullscreenAppearance(false)).catch(() => {});
      }
      return;
    }

    if (
      !el.modal.hidden ||
      !el.exeModal.hidden ||
      !el.clipPlayerOverlay.hidden
    ) return;

    const target = e.target as HTMLElement | null;
    const tag = target?.tagName;
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target?.isContentEditable) {
      return;
    }

    if (e.code === "KeyQ" || e.code === "KeyE") {
      e.preventDefault();
      stepView(e.code === "KeyQ" ? -1 : 1);
      return;
    }

    if (currentView === "settings") return;

    const navigationKey = physicalNavigationKeys[e.code];
    if (navigationKey === "w" || navigationKey === "a" || navigationKey === "s" || navigationKey === "d") {
      e.preventDefault();
      handleWASD(navigationKey);
      return;
    }

    if (tag === "BUTTON") return;

    if (e.key === "ArrowLeft") {
      e.preventDefault();
      moveSelection(-1);
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      moveSelection(1);
    } else if (e.key === "Home") {
      e.preventDefault();
      const list = filteredGames();
      if (list.length > 0) {
        selectedId = list[0].id;
        updateSelectionUI({ scroll: true });
      }
    } else if (e.key === "End") {
      e.preventDefault();
      const list = filteredGames();
      if (list.length > 0) {
        selectedId = list[list.length - 1].id;
        updateSelectionUI({ scroll: true });
      }
    } else if (e.key === "Enter" && selectedId) {
      e.preventDefault();
      launchGame(selectedId);
    }
  });

  // Live running/update state, independent from the heavier platform scan.
  startStatusPolling();
  window.setTimeout(() => void checkForAppUpdate(true), 8000);

  // Paint the saved library first, then run the heavy scan in the background.
  loadGames()
    .then(() => {
      window.setTimeout(() => void handleScan(true), 1200);
    })
    .catch((e) => showToast(`Failed to load: ${e}`));
});
