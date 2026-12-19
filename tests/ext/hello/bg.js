chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  chrome.tabs.query({}).then(tabs => reply({from: "background", tabCount: tabs.length}));
  return true;
});
