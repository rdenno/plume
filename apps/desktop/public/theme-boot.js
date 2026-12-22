// Applies the saved theme before first paint. A plain script (not a module) so it blocks rendering;
// it is a file rather than inline so the app's CSP (`default-src 'self'`) allows it.
(function () {
  var theme = "graphite";
  try {
    if (localStorage.getItem("plume.theme") === "classic") theme = "classic";
  } catch (e) {
    /* storage unavailable: keep the default */
  }
  document.documentElement.dataset.theme = theme;
  // Touch layout (themes/mobile.css). Set before first paint; the app confirms it at start.
  if (/Android/.test(navigator.userAgent)) document.documentElement.dataset.mobile = "";
})();
