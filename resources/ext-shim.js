// What Chrome offers extensions and WebKit does not, filled in by Dim. Only
// missing pieces are added. Loaded before the extension's own code.
(() => {
  const event = () => {
    const all = new Set();
    return { addListener: f => all.add(f), removeListener: f => all.delete(f), hasListener: f => all.has(f), hasListeners: () => all.size > 0, fire: (...a) => all.forEach(f => f(...a)) };
  };
  // Chrome's calls answer with a promise, or through a last callback.
  const call = make => (...args) => {
    const back = typeof args[args.length - 1] === "function" ? args.pop() : null;
    const result = Promise.resolve().then(() => make(...args));
    if (!back) return result;
    result.then(back, () => back());
  };
  const value = v => call(() => v);
  const dim = (name, data) => chrome.runtime.sendNativeMessage("", { name, data: JSON.stringify(data) });

  // Idle state comes from the Mac; no answer counts as locked.
  const idle = { onStateChanged: event(), setDetectionInterval() {}, queryState: call(n => dim("query-active-status", { maximumIdleTimeInSeconds: n }).catch(() => "locked")) };
  let port;
  const listen = idle.onStateChanged.addListener;
  idle.onStateChanged.addListener = f => {
    listen(f);
    if (port) return;
    port = chrome.runtime.connectNative("");
    port.onMessage.addListener(m => { if (m && m.name === "lockMonitorNotification") idle.onStateChanged.fire("locked"); });
    port.onDisconnect.addListener(() => { port = null; });
  };

  const downloads = { onChanged: event(), next: 1 };
  downloads.download = call(async ({ url, filename }) => {
    const bytes = new Uint8Array(await (await fetch(url)).arrayBuffer());
    let text = "";
    for (let i = 0; i < bytes.length; i += 32768) text += String.fromCharCode(...bytes.subarray(i, i + 32768));
    await dim("save-download", { base64Blob: btoa(text), filename: filename || "download" });
    const id = downloads.next++;
    setTimeout(() => downloads.onChanged.fire({ id, filename: { current: filename }, state: { current: "complete" } }), 0);
    return id;
  });

  let count = 0;
  const notifications = { onClicked: event(), onClosed: event(), onButtonClicked: event(), clear: value(true), update: value(true), getAll: value({}) };
  notifications.create = call(async (id, options) => {
    if (typeof id !== "string") [id, options] = ["dim-" + ++count, id];
    await dim("show-notification", { title: options.title || "", message: options.message || "" });
    return id;
  });

  const setting = () => ({ get: value({ value: false, levelOfControl: "not_controllable" }), set: value(), clear: value(), onChange: event() });
  const add = {
    idle, downloads, notifications,
    management: { getAll: value([]), getSelf: call(() => ({ id: chrome.runtime.id, installType: "normal", enabled: true })), setEnabled: value(), onEnabled: event(), onDisabled: event(), onInstalled: event(), onUninstalled: event() },
    privacy: { services: { passwordSavingEnabled: setting(), autofillEnabled: setting(), autofillAddressEnabled: setting(), autofillCreditCardEnabled: setting() } },
  };
  const parts = {
    webNavigation: { onCreatedNavigationTarget: event() },
    runtime: { onSuspend: event(), onMessageExternal: event() },
    // Company policies; there are none here.
    storage: { managed: { get: value({}), getBytesInUse: value(0), onChanged: event() } },
  };
  // WebKit makes these objects anew once nothing refers to them, which would
  // lose the additions.
  const keep = (globalThis.__dimKeep = []);
  for (const root of new Set([globalThis.chrome, globalThis.browser])) {
    if (!root) continue;
    for (const name in add) if (!root[name]) root[name] = add[name];
    for (const name in parts) {
      const object = root[name];
      if (!object) continue;
      for (const key in parts[name]) if (!object[key]) object[key] = parts[name][key];
      keep.push(object);
      Object.defineProperty(root, name, { value: object, configurable: true, writable: true });
    }
    keep.push(root);
  }
})();
