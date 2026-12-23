// Counts its starts in a database and says whether the database stays open.
// WebKit's tracking prevention would delete it about 5 seconds after launch,
// once the extension has talked to a server, as this does.
chrome.storage.local.set({ note: "x".repeat(2000) });
fetch("SERVER/two").catch(() => {});
const open = indexedDB.open("keeper", 1);
open.onupgradeneeded = () => open.result.createObjectStore("starts", { autoIncrement: true });
open.onsuccess = () => {
  const db = open.result;
  let closed = "kept";
  db.onclose = () => { closed = "wiped"; };
  db.transaction("starts", "readwrite").objectStore("starts").add(1);
  setTimeout(() => {
    const show = n => chrome.tabs.create({ url: chrome.runtime.getURL("page.html") + "?" + n + "-" + closed });
    try {
      const count = db.transaction("starts").objectStore("starts").count();
      count.onsuccess = () => show(count.result);
      count.onerror = () => show("lost");
    } catch { show("lost"); }
  }, 8000);
};
