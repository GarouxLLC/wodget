// Wodget site chrome: collapsible mobile navigation menu.
// Without JavaScript the menu button stays hidden and CSS wraps the links
// into a visible second row so all destinations remain accessible.
(function () {
  "use strict";

  var header = document.querySelector(".site-header");
  var button = document.querySelector(".menu-button");
  var nav = document.getElementById("site-nav");
  if (!header || !button || !nav) {
    return;
  }

  function isOpen() {
    return header.classList.contains("nav-open");
  }

  function setOpen(open, restoreFocus) {
    header.classList.toggle("nav-open", open);
    button.setAttribute("aria-expanded", open ? "true" : "false");
    if (!open && restoreFocus) {
      button.focus();
    }
  }

  header.classList.add("nav-ready");
  button.hidden = false;

  button.addEventListener("click", function () {
    setOpen(!isOpen(), false);
  });

  // Close when navigating (including SPA route switches inside the site app).
  nav.addEventListener("click", function (event) {
    if (event.target && event.target.closest("a")) {
      setOpen(false, false);
    }
  });

  // Close when clicking outside the header.
  document.addEventListener("click", function (event) {
    if (!isOpen()) {
      return;
    }
    if (!header.contains(event.target)) {
      setOpen(false, false);
    }
  });

  // Close if the user opens Search while the menu is expanded.
  var searchButton = document.querySelector(".search-button");
  if (searchButton) {
    searchButton.addEventListener("click", function () {
      if (isOpen()) {
        setOpen(false, false);
      }
    });
  }

  document.addEventListener("keydown", function (event) {
    if (!isOpen()) {
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      setOpen(false, true);
      return;
    }
    if (
      (event.key === "/" && !event.ctrlKey && !event.metaKey && !event.altKey) ||
      ((event.ctrlKey || event.metaKey) && (event.key === "k" || event.key === "K"))
    ) {
      setOpen(false, false);
    }
  });

  window.addEventListener("popstate", function () {
    if (isOpen()) {
      setOpen(false, false);
    }
  });

  if (window.matchMedia) {
    var desktop = window.matchMedia("(min-width: 761px)");
    var onBreakpoint = function (event) {
      if (event.matches && isOpen()) {
        setOpen(false, false);
      }
    };
    if (typeof desktop.addEventListener === "function") {
      desktop.addEventListener("change", onBreakpoint);
    } else if (typeof desktop.addListener === "function") {
      desktop.addListener(onBreakpoint);
    }
  }
})();
