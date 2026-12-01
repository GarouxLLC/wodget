// Wodget site search. The header's search button opens a dialog; the
// index (search-index.json, built with the site) is fetched on first use.
// Press / or Ctrl+K anywhere outside a text field to open it. The site works
// without this script; the button stays hidden.
(function () {
  "use strict";

  var button = document.querySelector(".search-button");
  if (!button || !window.fetch || typeof HTMLDialogElement === "undefined") {
    return;
  }
  var root = button.getAttribute("data-root") || "";
  var index = null;
  var loading = null;
  var dialog = null;
  var input = null;
  var list = null;
  var status = null;
  var LIMIT = 20;

  function load() {
    if (!loading) {
      loading = fetch(root + "search-index.json")
        .then(function (response) {
          if (!response.ok) {
            throw new Error("status " + response.status);
          }
          return response.json();
        })
        .then(function (data) {
          index = data.entries.map(function (entry) {
            return {
              entry: entry,
              kind: entry.k,
              title: entry.t.toLowerCase(),
              section: entry.s.toLowerCase(),
              text: entry.x.toLowerCase()
            };
          });
        });
    }
    return loading;
  }

  function terms(query) {
    return query.toLowerCase().split(/\s+/).filter(function (term) {
      return term.length > 0;
    });
  }

  // A diagnostic code's name repeats words such as "flow" and "contract", so
  // codes rank below guide text unless the query looks like a code.
  function looksLikeCode(query) {
    return query.indexOf("_") !== -1 || /^[A-Z][A-Z0-9_]+$/.test(query.trim());
  }

  function score(item, words, phrase, codeQuery) {
    var total = 0;
    for (var i = 0; i < words.length; i++) {
      var word = words[i];
      var points = 0;
      if (item.title === word) {
        points += 30;
      } else if (item.title.indexOf(word) !== -1) {
        points += 12;
      }
      if (item.section.indexOf(word) !== -1) {
        points += 8;
      }
      if (item.text.indexOf(word) !== -1) {
        points += 2;
      }
      if (points === 0) {
        return 0;
      }
      total += points;
    }
    // A several-word query found as a phrase.
    if (words.length > 1) {
      if (item.title.indexOf(phrase) !== -1) {
        total += 20;
      }
      if (item.section.indexOf(phrase) !== -1) {
        total += 16;
      }
      if (item.text.indexOf(phrase) !== -1) {
        total += 10;
      }
    }
    if (item.kind === "code" && !codeQuery) {
      total = Math.ceil(total * 0.4);
    }
    return total;
  }

  // Text around the first match, with each query word marked.
  function snippet(text, words) {
    var lower = text.toLowerCase();
    var at = -1;
    for (var i = 0; i < words.length && at === -1; i++) {
      at = lower.indexOf(words[i]);
    }
    var start = Math.max(0, at - 60);
    var end = Math.min(text.length, (at === -1 ? 0 : at) + 140);
    var part = (start > 0 ? "…" : "") + text.slice(start, end) + (end < text.length ? "…" : "");
    var fragment = document.createDocumentFragment();
    var partLower = part.toLowerCase();
    var position = 0;
    while (position < part.length) {
      var next = -1;
      var length = 0;
      for (var j = 0; j < words.length; j++) {
        var found = partLower.indexOf(words[j], position);
        if (found !== -1 && (next === -1 || found < next)) {
          next = found;
          length = words[j].length;
        }
      }
      if (next === -1) {
        fragment.appendChild(document.createTextNode(part.slice(position)));
        break;
      }
      fragment.appendChild(document.createTextNode(part.slice(position, next)));
      var mark = document.createElement("mark");
      mark.textContent = part.slice(next, next + length);
      fragment.appendChild(mark);
      position = next + length;
    }
    return fragment;
  }

  function render() {
    var words = terms(input.value);
    list.replaceChildren();
    if (words.length === 0) {
      status.textContent = "Search the guide, the Why page, diagnostic codes, components and playground examples.";
      return;
    }
    if (!index) {
      status.textContent = "Loading the search index…";
      return;
    }
    var matches = [];
    var phrase = words.join(" ");
    var codeQuery = looksLikeCode(input.value);
    for (var i = 0; i < index.length; i++) {
      var points = score(index[i], words, phrase, codeQuery);
      if (points > 0) {
        matches.push({ item: index[i], points: points, order: i });
      }
    }
    matches.sort(function (a, b) {
      return b.points - a.points || a.order - b.order;
    });
    var shown = matches.slice(0, LIMIT);
    status.textContent =
      matches.length === 0
        ? "No results. Try a diagnostic code such as CAP_DENIED, or a word from the guide."
        : matches.length > LIMIT
          ? "The first " + LIMIT + " of " + matches.length + " results."
          : matches.length === 1
            ? "1 result."
            : matches.length + " results.";
    shown.forEach(function (match) {
      var entry = match.item.entry;
      var item = document.createElement("li");
      var link = document.createElement("a");
      link.className = "search-result";
      link.href = root + entry.u;
      var title = document.createElement("span");
      title.className = "search-result-title";
      title.textContent = entry.s ? entry.t + " › " + entry.s : entry.t;
      var text = document.createElement("span");
      text.className = "search-result-text";
      text.appendChild(snippet(entry.x, words));
      link.appendChild(title);
      link.appendChild(text);
      link.addEventListener("click", function () {
        dialog.close();
      });
      item.appendChild(link);
      list.appendChild(item);
    });
  }

  function results() {
    return Array.prototype.slice.call(list.querySelectorAll(".search-result"));
  }

  function build() {
    dialog = document.createElement("dialog");
    dialog.className = "search-dialog";
    dialog.setAttribute("aria-label", "Search this site");
    var field = document.createElement("div");
    field.className = "search-field";
    input = document.createElement("input");
    input.type = "search";
    input.className = "search-input";
    input.setAttribute("aria-label", "Search this site");
    input.setAttribute("placeholder", "Search the guide, codes and examples");
    input.setAttribute("autocomplete", "off");
    input.setAttribute("spellcheck", "false");
    var close = document.createElement("button");
    close.type = "button";
    close.className = "search-close";
    close.textContent = "Close";
    close.addEventListener("click", function () {
      dialog.close();
    });
    field.appendChild(input);
    field.appendChild(close);
    status = document.createElement("p");
    status.className = "search-status";
    status.setAttribute("role", "status");
    list = document.createElement("ul");
    list.className = "search-results";
    list.setAttribute("aria-label", "Results");
    dialog.appendChild(field);
    dialog.appendChild(status);
    dialog.appendChild(list);
    document.body.appendChild(dialog);

    input.addEventListener("input", render);
    dialog.addEventListener("keydown", function (event) {
      // The browser closes a modal dialog on Escape only in some states, so
      // close it here too.
      if (event.key === "Escape") {
        event.preventDefault();
        dialog.close();
        return;
      }
      if (event.key !== "ArrowDown" && event.key !== "ArrowUp") {
        return;
      }
      var links = results();
      if (links.length === 0) {
        return;
      }
      event.preventDefault();
      var at = links.indexOf(document.activeElement);
      var next = event.key === "ArrowDown" ? at + 1 : at - 1;
      if (next < 0) {
        input.focus();
      } else {
        links[Math.min(next, links.length - 1)].focus();
      }
    });
    input.addEventListener("keydown", function (event) {
      if (event.key === "Enter") {
        var first = results()[0];
        if (first) {
          event.preventDefault();
          window.location.href = first.href;
        }
      }
    });
    // A click on the backdrop closes the dialog.
    dialog.addEventListener("click", function (event) {
      if (event.target === dialog) {
        dialog.close();
      }
    });
    dialog.addEventListener("close", function () {
      button.focus();
    });
  }

  function open() {
    if (!dialog) {
      build();
    }
    if (!dialog.open) {
      dialog.showModal();
    }
    input.focus();
    input.select();
    render();
    load().then(render, function () {
      status.textContent = "The search index could not be loaded.";
    });
  }

  function typing(target) {
    return (
      target &&
      (target.isContentEditable ||
        /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName))
    );
  }

  button.hidden = false;
  button.setAttribute("aria-haspopup", "dialog");
  button.setAttribute("aria-keyshortcuts", "/ Control+K");
  button.addEventListener("click", open);
  document.addEventListener("keydown", function (event) {
    var shortcut =
      (event.key === "/" && !event.ctrlKey && !event.metaKey && !event.altKey) ||
      ((event.ctrlKey || event.metaKey) && (event.key === "k" || event.key === "K"));
    if (!shortcut || event.defaultPrevented || (dialog && dialog.open)) {
      return;
    }
    if (event.key === "/" && typing(event.target)) {
      return;
    }
    event.preventDefault();
    open();
  });
})();
