document.documentElement.dataset.dimExt = "content-script-ran";
chrome.runtime.sendMessage({hi: 1}).then(
  r => { document.documentElement.dataset.dimBg = JSON.stringify(r); },
  e => { document.documentElement.dataset.dimBg = "error: " + e; });
