// Loads a stylesheet of the page again when it did not arrive. 1Password's
// box on a web page once came up without one, with its layout gone.
(() => {
  const waits = [100, 500, 2000, 5000];
  const again = (link, n) => {
    if (n >= waits.length || !link.isConnected) return;
    setTimeout(() => {
      if (!link.isConnected) return;
      const fresh = link.cloneNode();
      delete fresh.dataset.dimMissing;
      fresh.dataset.dimTry = n + 1;
      fresh.href = link.href.split("?")[0] + "?try=" + (n + 1);
      link.replaceWith(fresh);
    }, waits[n]);
  };
  const missing = link => {
    if (link.dataset.dimMissing) return;
    link.dataset.dimMissing = 1;
    again(link, Number(link.dataset.dimTry || 0));
  };
  const isSheet = e => e.tagName === "LINK" && e.relList.contains("stylesheet");
  document.addEventListener("error", e => { if (isSheet(e.target)) missing(e.target); }, true);
  addEventListener("load", () => {
    for (const l of document.querySelectorAll("link[rel~=stylesheet]")) if (!l.sheet || !l.sheet.cssRules.length) missing(l);
  });
})();
