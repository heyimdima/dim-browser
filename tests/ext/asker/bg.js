chrome.runtime.onMessage.addListener((m, s, reply) => { chrome.permissions.getAll().then(all => reply(all.permissions.sort().join(" "))); return true; });
