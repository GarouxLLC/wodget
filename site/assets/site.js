// Wodget site: copy buttons on code blocks. The site works without it.
//
// There is no theme switch. Every page follows the system colour scheme,
// because the site app cannot: Wodget admits no app style that qualifies
// host structure such as a theme attribute on the root.
(function () {
  "use strict";

  function setUpCopyButtons() {
    if (!navigator.clipboard) {
      return;
    }
    var blocks = document.querySelectorAll(".code");
    Array.prototype.forEach.call(blocks, function (block) {
      var code = block.querySelector("code");
      if (!code) {
        return;
      }
      var button = document.createElement("button");
      button.type = "button";
      button.className = "copy-button";
      button.textContent = "Copy";
      button.addEventListener("click", function () {
        navigator.clipboard.writeText(code.textContent.replace(/\n$/, "")).then(
          function () {
            button.textContent = "Copied";
            window.setTimeout(function () {
              button.textContent = "Copy";
            }, 1600);
          },
          function () {
            button.textContent = "Copy unavailable";
          }
        );
      });
      block.appendChild(button);
    });
  }

  document.addEventListener("DOMContentLoaded", setUpCopyButtons);
})();
