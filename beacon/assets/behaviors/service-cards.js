// Expandable monitor cards: compact by default, clicking anywhere on the
// expanded card (outside links/controls) collapses it back to compact.
// Links inside <summary> navigate without toggling the disclosure state.
(function () {
  document.addEventListener("click", function (e) {
    var target = e.target;
    if (!(target instanceof Element)) return;

    // Clicking a link or button inside <summary> should follow the link, not toggle <details>.
    var interactive = target.closest("a, button, input, select, textarea, label");
    if (interactive) {
      if (interactive.closest("details[data-service-card] > summary")) {
        e.stopPropagation();
      }
      return;
    }

    // Clicking non-interactive space inside the expanded detail body collapses the card.
    var detail = target.closest("details[data-service-card] .bc-service-detail");
    if (!detail) return;

    var selection = window.getSelection && window.getSelection().toString();
    if (selection && selection.length > 0) return;

    var card = detail.closest("details[data-service-card]");
    if (card && card.hasAttribute("open")) {
      card.removeAttribute("open");
    }
  });
})();
