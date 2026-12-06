// Settings screen: library folders, artwork key, Plex, and scanning.
// Only reachable inside the desktop app.

import { h, toast, confirmDialog, dropdown } from "./dom.js";

const DEFAULT_PLEX_URL = "http://localhost:32400";
const DEFAULT_PROWLARR_URL = "http://localhost:9696";
const invoke = window.__TAURI__?.core.invoke;
const dialog = window.__TAURI__?.dialog;
let scanStatus = "";

async function call(command, args) {
  try {
    return await invoke(command, args);
  } catch (error) {
    toast(String(error));
    throw error;
  }
}

export function onScanProgress({ stage, detail }) {
  scanStatus = stage === "metadata" ? `Fetching artwork: ${detail}` : `Scanning ${detail}`;
  const line = document.querySelector("#scan-status");
  if (line) line.textContent = scanStatus;
}

export function settingsScreen(libraryChanged) {
  const folderList = h("div", {});
  const scanLine = h("div", { class: "status-line", id: "scan-status", role: "status" }, scanStatus);
  const plexLine = h("div", { class: "status-line", role: "status" });
  const tmdbKey = h("input", { id: "tmdb-key", type: "password", autocomplete: "off", spellcheck: "false" });
  const plexUrl = h("input", { id: "plex-url", type: "url", placeholder: DEFAULT_PLEX_URL, autocomplete: "off", spellcheck: "false" });
  const plexToken = h("input", { id: "plex-token", type: "password", autocomplete: "off", spellcheck: "false" });
  const scanButton = h("button", { class: "btn primary", onclick: scan }, "Scan library");

  async function loadFolders() {
    const folders = await call("list_folders");
    const rows = folders.map((folder) =>
      h(
        "div",
        { class: "folder" },
        h("span", { class: "kind" }, folder.kind === "show" ? "Shows" : "Films"),
        h("span", { class: "path" }, folder.path),
        h("button", { class: "btn small danger", onclick: () => removeFolder(folder) }, "Remove"),
      ),
    );
    folderList.replaceChildren(...(rows.length ? rows : [h("p", { class: "hint" }, "No folders added yet.")]));
  }

  async function addFolder(kind) {
    const path = await dialog.open({ directory: true, title: kind === "show" ? "Choose a shows folder" : "Choose a films folder" });
    if (!path) return;
    await call("add_folder", { path, kind });
    await loadFolders();
    await scan();
  }

  async function removeFolder(folder) {
    const sure = await confirmDialog({
      title: "Remove folder",
      message: `Remove ${folder.path} from Voxreel? Its titles, list entries and watch progress are forgotten. No files are deleted.`,
      okLabel: "Remove folder",
      cancelLabel: "Keep folder",
    });
    if (!sure) return;
    await call("remove_folder", { id: folder.id });
    await loadFolders();
    libraryChanged();
  }

  async function scan() {
    scanButton.disabled = true;
    scanStatus = "Scanning…";
    scanLine.textContent = scanStatus;
    try {
      await call("set_setting", { key: "tmdb_key", value: tmdbKey.value });
      const s = await call("scan_library");
      const parts = [`${s.files} files found`, `${s.added} new`, `${s.removed} removed`, `${s.matched} matched with artwork`];
      if (s.missing_folders.length) parts.push(`not reachable: ${s.missing_folders.join(", ")}`);
      if (s.metadata_error) parts.push(`artwork lookup stopped: ${s.metadata_error}`);
      scanStatus = `${parts.join(" · ")}.`;
    } catch {
      scanStatus = "Scan did not finish.";
    }
    scanLine.textContent = scanStatus;
    scanButton.disabled = false;
    libraryChanged();
  }

  async function savePlex() {
    await call("set_setting", { key: "plex_url", value: plexUrl.value || DEFAULT_PLEX_URL });
    await call("set_setting", { key: "plex_token", value: plexToken.value });
  }

  async function syncPlex() {
    plexLine.textContent = "Syncing with Plex…";
    try {
      await savePlex();
      const s = await call("plex_sync");
      plexLine.textContent = `${s.linked} files newly linked · ${s.pulled} updated from Plex · ${s.pushed} sent to Plex.`;
      libraryChanged();
    } catch {
      plexLine.textContent = "Sync did not finish. Check the address and token.";
    }
  }

  async function importPlexFolders() {
    plexLine.textContent = "Reading Plex libraries…";
    try {
      await savePlex();
      const result = await call("plex_import_folders");
      const parts = [`${result.added.length} folders added`];
      if (result.unreachable.length) parts.push(`not found on this computer: ${result.unreachable.join(", ")}`);
      plexLine.textContent = `${parts.join(" · ")}.`;
      await loadFolders();
      if (result.added.length) await scan();
    } catch {
      plexLine.textContent = "Could not read Plex libraries. Check the address and token.";
    }
  }

  const vpnTunnels = h("div", {});
  const vpnApps = h("div", {});
  const vpnLine = h("div", { class: "status-line", role: "status" });
  const vpnImport = h("button", { class: "btn small primary", onclick: importVpn }, "Import a VPN config file");

  async function vpnAction(waiting, work) {
    vpnLine.textContent = waiting;
    try {
      const status = await work();
      vpnLine.textContent = "";
      if (status) showVpnSetup(status);
      else showVpnSetup(await invoke("vpn_setup_status"));
    } catch (error) {
      vpnLine.textContent = String(error);
    }
    showVpn();
  }

  function showVpnSetup(status) {
    vpnImport.hidden = !status.canImport;
    vpnTunnels.replaceChildren(
      ...status.tunnels.map((tunnel) =>
        h(
          "div",
          { class: "folder" },
          h("span", { class: "kind" }, tunnel.active ? "Connected" : tunnel.kind),
          h("span", { class: "path" }, tunnel.name),
          h(
            "button",
            { class: `btn small${tunnel.active ? "" : " primary"}`, onclick: () => vpnAction(tunnel.active ? "Disconnecting…" : "Connecting…", () => invoke("vpn_switch", { name: tunnel.name, on: !tunnel.active })) },
            tunnel.active ? "Disconnect" : "Connect",
          ),
          !tunnel.active && h("button", { class: "btn small danger", onclick: () => removeVpn(tunnel) }, "Remove"),
        ),
      ),
    );
    vpnApps.replaceChildren(
      ...status.apps.map((app) =>
        h(
          "div",
          { class: "folder" },
          h("span", { class: "kind" }, app.installed ? "Installed" : "App"),
          h("span", { class: "path" }, h("strong", {}, app.name), ` · ${app.note}`),
          app.installed && h("button", { class: "btn small", onclick: () => call("vpn_app_open", { id: app.id }) }, `Open ${app.name}`),
          app.canInstall &&
            h("button", { class: "btn small", onclick: () => vpnAction(`Installing ${app.name}… your system will ask you to approve it.`, () => invoke("vpn_app_install", { id: app.id })) }, `Install ${app.name}`),
          !app.installed && !app.canInstall && h("span", { class: "hint", style: "margin:0" }, "Get it from the provider's website"),
        ),
      ),
    );
  }

  async function importVpn() {
    const path = await dialog.open({ title: "Choose your VPN provider's config file", filters: [{ name: "VPN config", extensions: ["conf", "ovpn"] }] });
    if (!path) return;
    await vpnAction("Importing…", async () => {
      const name = await invoke("vpn_import", { path });
      toast(`${name} was added. Press Connect to switch it on.`);
      return null;
    });
  }

  async function removeVpn(tunnel) {
    const sure = await confirmDialog({ title: "Remove VPN connection", message: `Remove the VPN connection ${tunnel.name} from this computer?`, okLabel: "Remove connection", cancelLabel: "Keep it" });
    if (sure) await vpnAction("Removing…", () => invoke("vpn_remove", { name: tunnel.name }));
  }

  call("vpn_setup_status").then(showVpnSetup);

  const indexerLine = h("div", { class: "status-line", role: "status" });
  const indexerInstall = h("button", { class: "btn small primary", hidden: true, onclick: installIndexer }, "Install Prowlarr for me");
  const indexerAdopt = h("button", { class: "btn small", hidden: true, onclick: adoptIndexer }, "Use the Prowlarr on this computer");
  const indexerOpen = h("button", { class: "btn small", hidden: true, onclick: () => call("indexer_open") }, "Open Prowlarr to add indexers");
  const indexerChoose = h("button", { class: "btn small primary", hidden: true, onclick: openChooser }, "Choose indexers");
  const chooser = h("div", { class: "chooser", hidden: true });

  async function openChooser() {
    chooser.hidden = false;
    chooser.replaceChildren(h("p", { class: "hint" }, "Reading Prowlarr's list…"));
    let catalogue;
    try {
      catalogue = await invoke("indexer_catalogue");
    } catch (error) {
      chooser.replaceChildren(h("p", { class: "hint" }, String(error)));
      return;
    }
    const picked = new Set();
    const result = h("div", { class: "status-line", role: "status" });
    const addButton = h("button", { class: "btn small primary", disabled: true, onclick: addPicked }, "Add selected");
    const filter = h("input", { id: "indexer-filter", type: "search", autocomplete: "off", spellcheck: "false" });
    const rows = catalogue.choices.map((choice, i) => {
      const box = h("input", { type: "checkbox", id: `indexer-${i}`, checked: choice.added, disabled: choice.added });
      box.addEventListener("change", () => {
        if (box.checked) picked.add(choice.name);
        else picked.delete(choice.name);
        addButton.disabled = picked.size === 0;
        addButton.textContent = picked.size ? `Add ${picked.size} selected` : "Add selected";
      });
      const row = h(
        "label",
        { class: "chooser-row", for: `indexer-${i}` },
        box,
        h("span", {}, h("strong", {}, choice.name), choice.added && h("em", {}, " · already added"), h("span", { class: "chooser-note" }, [choice.language, choice.description].filter(Boolean).join(" · "))),
      );
      row.dataset.find = `${choice.name} ${choice.language} ${choice.description}`.toLowerCase();
      return row;
    });
    filter.addEventListener("input", () => {
      const wanted = filter.value.trim().toLowerCase();
      for (const row of rows) row.hidden = Boolean(wanted) && !row.dataset.find.includes(wanted);
    });

    async function addPicked() {
      addButton.disabled = true;
      result.textContent = "Adding… Prowlarr tries each one first, which can take a moment.";
      try {
        const outcomes = await invoke("indexer_add", { names: [...picked] });
        const failed = outcomes.filter((o) => !o.ok);
        const added = outcomes.length - failed.length;
        await openChooser();
        const line = chooser.querySelector(".status-line");
        const vpn = await call("vpn_status");
        const advice = failed.length && !vpn.active
          ? " No VPN is connected: internet providers often block these sites, and Prowlarr can only add an indexer it can reach. Connect your VPN and try again."
          : "";
        line.replaceChildren(
          h("strong", {}, `${added} added.`),
          advice,
          ...(failed.length ? [h("ul", { class: "chooser-failed" }, failed.map((o) => h("li", {}, `${o.name}: ${o.error}`)))] : []),
        );
      } catch (error) {
        result.textContent = String(error);
        addButton.disabled = false;
      }
    }

    chooser.replaceChildren(
      h("p", { class: "hint" }, `This is Prowlarr's own list of ${catalogue.choices.length} indexers for films and shows that need no account. Voxreel does not check, rank or recommend any of them: choose the ones you want to search. What you download through them is your responsibility. ${catalogue.needAccount} more need an account and are added in Prowlarr itself.`),
      h("div", { class: "field" }, h("label", { for: "indexer-filter" }, "Filter by name or language"), filter),
      h("div", { class: "chooser-list" }, rows),
      h("div", { class: "welcome-actions" }, addButton, h("button", { class: "btn small", onclick: () => { chooser.hidden = true; } }, "Close list")),
      result,
    );
  }

  const INSTALL_STAGES = { looking: "Finding the latest Prowlarr release…", checking: "Checking the download…", unpacking: "Unpacking…", starting: "Starting Prowlarr…" };

  async function fillIndexerFields() {
    const settings = await call("get_settings");
    prowlarrUrl.value = settings.prowlarr_url ?? "";
    prowlarrKey.value = settings.prowlarr_key ?? "";
  }

  function showIndexer(status, note = "") {
    indexerInstall.hidden = status.configured || status.installed || status.found;
    indexerAdopt.hidden = status.configured || !(status.found || status.installed);
    indexerOpen.hidden = !status.configured;
    indexerChoose.hidden = !(status.configured && status.running);
    if (note) indexerLine.textContent = note;
    else if (status.configured && status.running) indexerLine.textContent = `Connected to Prowlarr at ${status.address}. Add your indexers in Prowlarr's own page.`;
    else if (status.configured) indexerLine.textContent = `Prowlarr at ${status.address} is not answering right now.`;
    else if (status.found || status.installed) indexerLine.textContent = "A Prowlarr was found on this computer. Voxreel can read its address and key for you.";
    else indexerLine.textContent = "Prowlarr is the free program that searches your indexers. Voxreel can download the official release, keep it in its own folder and run it while Voxreel is open.";
  }

  async function installIndexer() {
    const sure = await confirmDialog({
      title: "Install Prowlarr",
      message: "Download Prowlarr from its official GitHub releases (about 100 MB) and run it in the background while Voxreel is open? It is kept in Voxreel's own folder and needs no administrator password.",
      okLabel: "Download and install",
      cancelLabel: "Not now",
    });
    if (!sure) return;
    indexerInstall.disabled = true;
    indexerLine.textContent = INSTALL_STAGES.looking;
    try {
      const status = await invoke("indexer_install");
      await fillIndexerFields();
      showIndexer(status, "Prowlarr is installed and connected. It starts with no indexers: choose the ones you want next.");
    } catch (error) {
      indexerLine.textContent = String(error);
    }
    indexerInstall.disabled = false;
  }

  async function adoptIndexer() {
    try {
      const status = await invoke("indexer_adopt");
      await fillIndexerFields();
      showIndexer(status);
    } catch (error) {
      indexerLine.textContent = String(error);
    }
  }

  window.__TAURI__.event.listen("indexer-setup", ({ payload }) => {
    if (!indexerLine.isConnected) return;
    indexerLine.textContent = payload.stage === "downloading" ? `Downloading Prowlarr… ${payload.percent}%` : (INSTALL_STAGES[payload.stage] ?? "");
  });
  call("indexer_status").then((status) => showIndexer(status));

  const supportLine = h("div", { class: "status-line", role: "status" });
  const supportButton = h("button", { class: "btn small", hidden: true, onclick: installSupport }, "Install video support");

  function showSupport(status) {
    supportButton.hidden = status.ready || !status.canInstall;
    if (status.ready) supportLine.textContent = "Video support for trailers is installed.";
    else if (status.canInstall) supportLine.textContent = `Trailers need two system packages (${status.packages.join(", ")}). Your system will ask you to approve the install.`;
    else supportLine.textContent = "Trailers need GStreamer's extra decoders (the \"bad\" and \"libav\" plugin sets), which Voxreel cannot install on this system.";
  }

  async function installSupport() {
    supportButton.disabled = true;
    supportLine.textContent = "Waiting for the install to finish…";
    try {
      showSupport(await invoke("install_video_support"));
      supportLine.textContent = "Installed. Close and reopen Voxreel for trailers to start playing.";
    } catch (error) {
      supportLine.textContent = String(error);
    }
    supportButton.disabled = false;
  }

  call("video_support").then(showSupport);

  const prowlarrUrl = h("input", { id: "prowlarr-url", type: "url", placeholder: DEFAULT_PROWLARR_URL, autocomplete: "off", spellcheck: "false" });
  const prowlarrKey = h("input", { id: "prowlarr-key", type: "password", autocomplete: "off", spellcheck: "false" });
  const vpnInterface = h("input", { id: "vpn-interface", type: "text", placeholder: "Detect automatically", autocomplete: "off", spellcheck: "false" });
  const requireVpn = h("input", { id: "require-vpn", type: "checkbox" });
  const startVpn = h("input", { id: "start-vpn", type: "checkbox" });
  const fastResume = h("input", { id: "fast-resume", type: "checkbox" });
  const hoverTrailers = h("input", {
    id: "hover-trailers",
    type: "checkbox",
    onchange: () => call("set_setting", { key: "hover_trailers", value: hoverTrailers.checked ? "1" : "0" }),
  });
  const downloadLine = h("div", { class: "status-line", role: "status" });

  /* ----- Quality, schedule, subtitles, phone page, backup ----- */
  const hours = [{ value: "", label: "Any time" }, ...Array.from({ length: 24 }, (_, hour) => ({ value: String(hour), label: `${String(hour).padStart(2, "0")}:00` }))];
  const chosen = { prefer_resolution: "", download_from: "", download_until: "" };
  const picker = (key, label, options) => dropdown({ label, options, value: "", onChange: (value) => (chosen[key] = value) });
  const resolutions = [{ value: "", label: "No preference" }, { value: "2160", label: "4K (2160p)" }, { value: "1080", label: "1080p" }, { value: "720", label: "720p" }];
  const resolutionPick = picker("prefer_resolution", "Preferred picture quality", resolutions);
  const fromPick = picker("download_from", "Download from", hours);
  const untilPick = picker("download_until", "Download until", hours);
  const number = (id, placeholder) => h("input", { id, type: "number", min: "0", step: "any", inputmode: "decimal", placeholder, autocomplete: "off" });
  const maxFilm = number("max-film-gb", "No limit");
  const maxEpisode = number("max-episode-gb", "No limit");
  const speedLimit = number("speed-limit", "No limit");
  const autoLine = h("div", { class: "status-line", role: "status" });
  const subtitleKey = h("input", { id: "subtitle-key", type: "password", autocomplete: "off", spellcheck: "false" });
  const subtitleLanguage = h("input", { id: "subtitle-language", type: "text", placeholder: "en", autocomplete: "off", spellcheck: "false", maxlength: "8" });
  const subtitleLine = h("div", { class: "status-line", role: "status" });
  const remoteOn = h("input", { id: "remote-on", type: "checkbox" });
  const remoteLine = h("div", { class: "status-line", role: "status" });
  const remoteCode = h("div", { class: "remote-code", hidden: true });
  const backupLine = h("div", { class: "status-line", role: "status" });

  async function saveAutomatic() {
    const plain = (input) => (Number(input.value) > 0 ? String(Number(input.value)) : "");
    const oneSided = Boolean(chosen.download_from) !== Boolean(chosen.download_until);
    if (oneSided) {
      autoLine.textContent = "Choose both a start and an end hour, or leave both on Any time.";
      return;
    }
    for (const [key, value] of [
      ["prefer_resolution", chosen.prefer_resolution], ["max_film_gb", plain(maxFilm)], ["max_episode_gb", plain(maxEpisode)],
      ["download_from", chosen.download_from], ["download_until", chosen.download_until], ["speed_limit_kb", plain(speedLimit) && String(Math.round(Number(speedLimit.value) * 1024))],
    ]) await call("set_setting", { key, value });
    autoLine.textContent = "Saved.";
  }

  async function saveSubtitles() {
    await call("set_setting", { key: "opensubtitles_key", value: subtitleKey.value });
    await call("set_setting", { key: "subtitle_language", value: subtitleLanguage.value.trim().toLowerCase() });
    subtitleLine.textContent = "Saved. While something is playing, open Subtitles and choose Find online.";
  }

  async function showRemote() {
    const status = await call("remote_status");
    remoteOn.checked = status.enabled;
    remoteLine.textContent = !status.enabled
      ? "Off."
      : status.address
        ? ""
        : `On, but this computer's home network address could not be worked out. The page is on port 8765 and the PIN is ${status.pin}.`;
    remoteCode.hidden = !(status.enabled && status.address);
    if (remoteCode.hidden) return;
    const typed = status.named ?? status.address;
    remoteCode.replaceChildren(
      status.qr ? h("img", { class: "remote-qr", alt: "QR code that opens your library on a phone", src: `data:image/svg+xml;utf8,${encodeURIComponent(status.qr)}` }) : "",
      h(
        "div",
        {},
        h("p", { class: "remote-lead" }, status.qr ? "Point your phone's camera at the code." : "Open this on a phone or tablet on the same network."),
        h("p", { class: "hint" }, status.qr ? "It opens your library with the PIN already filled in. The phone has to be on the same Wi-Fi. Or type it in:" : ""),
        h("p", { class: "remote-address" }, typed.replace("http://", "")),
        status.named && h("p", { class: "hint" }, `If that name is not found, use ${status.address.replace("http://", "")} instead.`),
        h("p", { class: "remote-pin" }, "PIN ", h("strong", {}, status.pin)),
        status.firewall && h("p", { class: "hint" }, "If the phone shows a blank page, this computer's firewall is probably blocking it. Run this once in a terminal:"),
        status.firewall && h("code", { class: "phone-command" }, status.firewall),
        h("p", { class: "hint" }, "Once it is open, add it to the phone's home screen from the browser's menu and it behaves like an app."),
      ),
    );
  }

  async function toggleRemote() {
    await call("set_setting", { key: "remote_enabled", value: remoteOn.checked ? "1" : "0" });
    await showRemote();
  }

  const hiddenLine = h("div", { class: "status-line", role: "status" });
  const countHidden = async () => {
    const count = await call("hidden_count").catch(() => 0);
    hiddenLine.textContent = count === 0 ? "Nothing is hidden." : `${count} hidden.`;
  };
  countHidden();
  async function showHiddenAgain() {
    const count = await call("unhide_all");
    hiddenLine.textContent = count === 0 ? "Nothing was hidden." : `${count} brought back. They reappear the next time the rows refresh.`;
  }

  async function exportBackup() {
    const path = await dialog.save({ title: "Save a Voxreel backup", defaultPath: `voxreel-backup-${new Date().toISOString().slice(0, 10)}.json`, filters: [{ name: "Voxreel backup", extensions: ["json"] }] });
    if (!path) return;
    const count = await call("backup_export", { path });
    backupLine.textContent = `Saved watch history, lists and ratings for ${count} titles to ${path}. API keys and folders are not in the file.`;
  }

  async function importBackup() {
    const path = await dialog.open({ title: "Choose a Voxreel backup", filters: [{ name: "Voxreel backup", extensions: ["json"] }] });
    if (!path) return;
    const result = await call("backup_import", { path });
    backupLine.textContent = `Restored ${result.titles} titles.${result.absent ? ` ${result.absent} in the backup are not in this library, so they were skipped.` : ""}`;
    libraryChanged();
  }

  remoteOn.addEventListener("change", toggleRemote);
  showRemote();

  async function showVpn(prefix = "") {
    const vpn = await call("vpn_status");
    const found = vpn.active ? `VPN detected on ${vpn.interface} (${vpn.kind}).` : "No VPN detected.";
    const effect = vpn.blocked ? " Downloads are blocked until one is connected." : "";
    downloadLine.textContent = `${prefix}${found}${effect}`;
  }

  async function saveDownloads() {
    await call("set_setting", { key: "prowlarr_url", value: prowlarrUrl.value });
    await call("set_setting", { key: "prowlarr_key", value: prowlarrKey.value });
    await call("set_setting", { key: "vpn_interface", value: vpnInterface.value });
    await call("set_setting", { key: "require_vpn", value: requireVpn.checked ? "1" : "0" });
    await call("set_setting", { key: "vpn_autostart", value: startVpn.checked ? "1" : "0" });
    await call("set_setting", { key: "fast_resume", value: fastResume.checked ? "1" : "0" });
    await showVpn("Saved. ");
  }

  loadFolders();
  showVpn();
  call("get_settings").then((settings) => {
    prowlarrUrl.value = settings.prowlarr_url ?? "";
    prowlarrKey.value = settings.prowlarr_key ?? "";
    vpnInterface.value = settings.vpn_interface ?? "";
    requireVpn.checked = settings.require_vpn !== "0";
    startVpn.checked = settings.vpn_autostart === "1";
    fastResume.checked = settings.fast_resume !== "0";
    for (const [key, pick, options] of [["prefer_resolution", resolutionPick, resolutions], ["download_from", fromPick, hours], ["download_until", untilPick, hours]]) {
      chosen[key] = settings[key] ?? "";
      pick.setOptions(options, chosen[key]);
    }
    maxFilm.value = settings.max_film_gb ?? "";
    maxEpisode.value = settings.max_episode_gb ?? "";
    speedLimit.value = settings.speed_limit_kb ? String(Number(settings.speed_limit_kb) / 1024) : "";
    subtitleKey.value = settings.opensubtitles_key ?? "";
    subtitleLanguage.value = settings.subtitle_language ?? "";
    hoverTrailers.checked = settings.hover_trailers !== "0";
    tmdbKey.value = settings.tmdb_key ?? "";
    plexUrl.value = settings.plex_url ?? "";
    plexToken.value = settings.plex_token ?? "";
  });

  return h(
    "div",
    { class: "page settings" },
    h("h1", { class: "page-title" }, "Settings"),
    h(
      "section",
      {},
      h("h2", {}, "Library folders"),
      h("p", { class: "hint" }, "Voxreel only reads these folders. It never moves or deletes your files."),
      folderList,
      h(
        "div",
        { class: "actions", style: "margin-top:16px" },
        h("button", { class: "btn small", onclick: () => addFolder("movie") }, "Add films folder"),
        h("button", { class: "btn small", onclick: () => addFolder("show") }, "Add shows folder"),
      ),
    ),
    h(
      "section",
      {},
      h("h2", {}, "Scan"),
      h("p", { class: "hint" }, "Looks for new and removed files, then fetches missing artwork."),
      scanButton,
      scanLine,
    ),
    h(
      "section",
      {},
      h("h2", {}, "VPN"),
      h("p", { class: "hint" }, "A VPN hides your downloads from your internet provider. Voxreel does not come with one: you need an account with a provider. Either use the provider's own app, or download a WireGuard (.conf) or OpenVPN (.ovpn) file from your account page and import it here. Signing in always happens in the provider's app or website."),
      vpnTunnels,
      h("div", { class: "welcome-actions" }, vpnImport),
      vpnApps,
      vpnLine,
    ),
    h(
      "section",
      {},
      h("h2", {}, "Downloads"),
      h("p", { class: "hint" }, "Voxreel has no sources of its own. It searches the indexers you have set up in your own Prowlarr, and saves downloads into your library folders. What you download is your responsibility."),
      indexerLine,
      h("div", { class: "welcome-actions" }, indexerInstall, indexerAdopt, indexerChoose, indexerOpen),
      chooser,
      h("div", { class: "field" }, h("label", { for: "prowlarr-url" }, "Prowlarr address"), prowlarrUrl),
      h("div", { class: "field" }, h("label", { for: "prowlarr-key" }, "Prowlarr API key"), prowlarrKey),
      h("label", { class: "check", for: "require-vpn" }, requireVpn, "Block downloads unless a VPN is connected"),
      h("label", { class: "check", for: "start-vpn" }, startVpn, "Start the VPN automatically when something is waiting to download"),
      h("p", { class: "hint" }, "Switches on the first VPN connection listed above. If there is none, it opens your VPN provider's app instead, which connects by itself only if you turned on auto-connect in that app."),
      h("label", { class: "check", for: "fast-resume" }, fastResume, "Skip the full file check when the app restarts"),
      h("p", { class: "hint" }, "Unfinished downloads carry on within seconds: the app remembers which parts it already has and spot-checks them, instead of reading every file again. Turn it off to have everything checked in full on each start, which is slower but catches damage after a crash or power cut. Takes effect the next time the app starts."),
      h("div", { class: "field" }, h("label", { for: "vpn-interface" }, "VPN network interface (optional)"), vpnInterface),
      h("p", { class: "hint" }, "Leave empty to detect WireGuard and OpenVPN-style tunnels automatically. Name one, such as wg0, if you also run another tunnel like Tailscale."),
      h("button", { class: "btn small", onclick: saveDownloads }, "Save download settings"),
      downloadLine,
    ),
    h(
      "section",
      {},
      h("h2", {}, "Quality, schedule and speed"),
      h("p", { class: "hint" }, "Your preferred quality is listed first when you look for sources, and it decides what is picked for the shows you follow: a release must match it, stay under the size limit, look trustworthy and have at least 3 seeders."),
      h("div", { class: "inline-fields" }, h("div", { class: "field" }, h("label", {}, "Preferred picture quality"), resolutionPick), h("div", { class: "field" }, h("label", { for: "max-film-gb" }, "Largest film (GB)"), maxFilm), h("div", { class: "field" }, h("label", { for: "max-episode-gb" }, "Largest episode (GB)"), maxEpisode)),
      h("p", { class: "hint", style: "margin-top:16px" }, "Outside the hours below, downloads wait. Leave both on Any time to download whenever. The speed limit applies to all downloads together."),
      h("div", { class: "inline-fields" }, h("div", { class: "field" }, h("label", {}, "Download from"), fromPick), h("div", { class: "field" }, h("label", {}, "Download until"), untilPick), h("div", { class: "field" }, h("label", { for: "speed-limit" }, "Speed limit (MB per second)"), speedLimit)),
      h("div", { class: "actions", style: "margin-top:16px" }, h("button", { class: "btn small", onclick: saveAutomatic }, "Save")),
      autoLine,
    ),
    h(
      "section",
      {},
      h("h2", {}, "Subtitles"),
      h("p", { class: "hint" }, "Voxreel can look up subtitles on OpenSubtitles and save them beside the video. That needs your own free account there: sign in at opensubtitles.com, create an API consumer under your profile, and paste its key here. The service limits how many you can download a day."),
      h("div", { class: "inline-fields" }, h("div", { class: "field" }, h("label", { for: "subtitle-key" }, "OpenSubtitles API key"), subtitleKey), h("div", { class: "field" }, h("label", { for: "subtitle-language" }, "Language code (en, fr, pt-br…)"), subtitleLanguage)),
      h("div", { class: "actions", style: "margin-top:16px" }, h("button", { class: "btn small", onclick: saveSubtitles }, "Save")),
      subtitleLine,
    ),
    h(
      "section",
      {},
      h("h2", {}, "Watch on a phone or tablet"),
      h("p", { class: "hint" }, "Puts a small web page on your home network with your library on it, protected by a PIN. Anyone on your network who has the PIN can watch. Files are sent as they are, so a device plays only what its browser can decode: MP4 with H.264 works almost everywhere, MKV and HEVC often do not. Some VPN kill switches block home-network access while connected."),
      h("label", { class: "check", for: "remote-on" }, remoteOn, "Share my library on my home network"),
      remoteCode,
      remoteLine,
    ),
    h(
      "section",
      {},
      h("h2", {}, "Hidden titles"),
      h("p", { class: "hint" }, "Titles you marked Not interested are left out of Discover and the new-release rows."),
      h("div", { class: "actions" }, h("button", { class: "btn small", onclick: showHiddenAgain }, "Show them all again")),
      hiddenLine,
    ),
    h(
      "section",
      {},
      h("h2", {}, "Backup"),
      h("p", { class: "hint" }, "Saves what you have watched, where you stopped, your Want to watch list, your ratings, the titles you follow and your preferences to one file. Restoring adds to what is here and never un-watches anything."),
      h("div", { class: "actions" }, h("button", { class: "btn small", onclick: exportBackup }, "Save a backup"), h("button", { class: "btn small", onclick: importBackup }, "Restore from a backup")),
      backupLine,
    ),
    h(
      "section",
      {},
      h("h2", {}, "Artwork and descriptions"),
      h("p", { class: "hint" }, "Optional. With a free TMDB API key, scans send each title's name and year to TMDB to fetch posters, genres and descriptions."),
      h("div", { class: "field" }, h("label", { for: "tmdb-key" }, "TMDB API key"), tmdbKey),
      h("label", { class: "check", for: "hover-trailers" }, hoverTrailers, "Play a muted trailer when the pointer rests on a card"),
      supportLine,
      supportButton,
      h("p", { class: "hint" }, "Trailers are found through TMDB and played from YouTube, so resting on a card contacts YouTube. Suggestions for titles you do not have also come from TMDB."),
      h("p", { class: "hint", style: "margin:0" }, "This product uses the TMDB API but is not endorsed or certified by TMDB."),
    ),
    h(
      "section",
      {},
      h("h2", {}, "Plex"),
      h("p", { class: "hint" }, "Optional. Keeps watched and in-progress state the same in Voxreel and Plex, and can import your Plex library folders. Whichever app you used most recently wins."),
      h("div", { class: "field" }, h("label", { for: "plex-url" }, "Plex server address"), plexUrl),
      h("div", { class: "field" }, h("label", { for: "plex-token" }, "Plex token"), plexToken),
      h(
        "div",
        { class: "actions" },
        h("button", { class: "btn small", onclick: syncPlex }, "Sync watch status"),
        h("button", { class: "btn small", onclick: importPlexFolders }, "Import folders from Plex"),
      ),
      plexLine,
    ),
  );
}

const TMDB_KEY_PAGE = "themoviedb.org/settings/api";

/** First-run screen: choose folders, optionally add an artwork key, done. */
export function welcomeScreen(libraryChanged) {
  const chosen = h("div", { class: "welcome-folders" });
  const status = h("div", { class: "status-line", role: "status" });
  const tmdbKey = h("input", { id: "welcome-tmdb", type: "password", autocomplete: "off", spellcheck: "false" });
  const finish = h("button", { class: "btn primary", disabled: true, onclick: scan }, "Open my library");

  async function showFolders() {
    const folders = await call("list_folders");
    finish.disabled = folders.length === 0;
    chosen.replaceChildren(
      ...folders.map((f) => h("div", { class: "folder" }, h("span", { class: "kind" }, f.kind === "show" ? "Shows" : "Films"), h("span", { class: "path" }, f.path))),
    );
  }

  async function choose(kind) {
    const path = await dialog.open({ directory: true, title: kind === "show" ? "Choose your shows folder" : "Choose your films folder" });
    if (!path) return;
    await call("add_folder", { path, kind });
    await showFolders();
  }

  async function scan() {
    finish.disabled = true;
    status.textContent = "Reading your folders…";
    try {
      if (tmdbKey.value.trim()) await call("set_setting", { key: "tmdb_key", value: tmdbKey.value.trim() });
      const summary = await call("scan_library");
      if (summary.metadata_error) toast(`Artwork lookup stopped: ${summary.metadata_error}`);
    } catch {
      status.textContent = "The folders could not be read.";
    }
    finish.disabled = false;
    libraryChanged();
  }

  showFolders();
  call("get_settings").then((settings) => {
    tmdbKey.value = settings.tmdb_key ?? "";
  });

  return h(
    "div",
    { class: "page welcome" },
    h("h1", { class: "page-title" }, "Welcome to Voxreel"),
    h("p", { class: "welcome-lead" }, "Two steps and your library is ready. Nothing is moved or changed in your folders."),
    h(
      "section",
      {},
      h("h2", {}, "1. Where are your films and shows?"),
      h(
        "div",
        { class: "welcome-actions" },
        h("button", { class: "btn", onclick: () => choose("movie") }, "Choose films folder"),
        h("button", { class: "btn", onclick: () => choose("show") }, "Choose shows folder"),
      ),
      chosen,
    ),
    h(
      "section",
      {},
      h("h2", {}, "2. Posters and descriptions (optional)"),
      h("p", { class: "hint" }, `Artwork, suggestions and trailers come from TMDB, which needs your own free key. Create an account, then copy the API key shown at ${TMDB_KEY_PAGE}. You can skip this and add it later in Settings.`),
      h("div", { class: "field" }, h("label", { for: "welcome-tmdb" }, "TMDB API key"), tmdbKey),
    ),
    h("div", { class: "welcome-actions" }, finish),
    status,
  );
}
