chrome.runtime.sendMessage("what").then(can => { document.documentElement.dataset.can = can; });
