// (No answer: the background script is not listening yet.)
const ask = () => chrome.runtime.sendMessage("what").catch(() => {}).then(can => { if (can === undefined) setTimeout(ask, 100); else document.documentElement.dataset.can = can; });
ask();
