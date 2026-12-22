// Uses what 1Password's extension does and WebKit lacks; e2e.sh reads the page
// this opens. Making the WebSocket froze it when run as a service worker.
const out = [];
chrome.webNavigation.onCreatedNavigationTarget.addListener(() => {});
chrome.storage.managed.onChanged.addListener(() => {});
new WebSocket("ws://127.0.0.1:9/").onerror = () => {};
out.push("socket");
chrome.idle.onStateChanged.addListener(() => {});
out.push(["active", "locked"].includes(await chrome.idle.queryState(1e9)) ? "idle" : "no idle");
await chrome.downloads.download({ url: "data:text/plain,from-extension", filename: "ext-saved.txt" });
out.push("download");
await chrome.notifications.create({ title: "Hello", message: "there" });
out.push("notify", String((await chrome.management.getAll()).length), String((await chrome.privacy.services.passwordSavingEnabled.get({})).value));
chrome.tabs.create({ url: chrome.runtime.getURL("popup/index.html") + "?" + out.join("+") });
