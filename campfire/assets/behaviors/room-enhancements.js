// Progressive enhancements for the ONCE Campfire room view:
// - Auto-aligns live SSE messages from the current user (.cf-msg-me) and threads
//   consecutive same-author, same-day bubbles (.cf-msg-threaded).
// - Keeps the message feed pinned to the latest message on load and SSE arrival.
// - Connects the composer's circular Search button to the sidebar search input.
(() => {
  function scrollFeedToBottom(feed) {
    if (!feed) return;
    feed.scrollTop = feed.scrollHeight;
  }

  function isSearchView(feed) {
    return Boolean(feed && feed.querySelector(".cf-search-banner"));
  }

  function enhanceStreamedMessage(feed, article, searchMode) {
    if (!feed || !article || article.dataset.cfEnhanced === "true") return;
    article.dataset.cfEnhanced = "true";

    const currentUserId = feed.dataset.currentUserId || "";
    const authorId = article.dataset.authorId || "";
    if (currentUserId && authorId && currentUserId === authorId) {
      article.classList.add("cf-msg-me");
    }

    if (searchMode) return;

    const prev = article.previousElementSibling;
    if (prev && prev.classList && prev.classList.contains("cf-msg")) {
      const prevAuthor = prev.dataset.authorId || "";
      const prevDay = prev.dataset.msgDay || "";
      const curDay = article.dataset.msgDay || "";
      if (authorId && prevAuthor === authorId && curDay && prevDay === curDay) {
        article.classList.add("cf-msg-threaded");
      }
    }
  }

  function initRoom() {
    const feed = document.getElementById("feed");
    if (!feed) return;

    scrollFeedToBottom(feed);

    if (typeof MutationObserver !== "undefined" && !feed.dataset.cfObserverBound) {
      feed.dataset.cfObserverBound = "true";
      const observer = new MutationObserver((mutations) => {
        const searchMode = isSearchView(feed);
        let addedMsg = false;
        let addedSearchBanner = false;
        for (const mutation of mutations) {
          for (const node of mutation.addedNodes) {
            if (!(node instanceof HTMLElement)) continue;
            if (node.classList.contains("cf-search-banner")) {
              addedSearchBanner = true;
            }
            if (node.classList.contains("cf-msg")) {
              enhanceStreamedMessage(feed, node, searchMode);
              addedMsg = true;
            }
          }
        }
        if (addedSearchBanner) {
          feed.scrollTop = 0;
        } else if (addedMsg && !searchMode) {
          scrollFeedToBottom(feed);
        }
      });
      observer.observe(feed, { childList: true });
    }

    document.querySelectorAll("[data-focus-search]").forEach((btn) => {
      if (btn.dataset.cfSearchBound === "true") return;
      btn.dataset.cfSearchBound = "true";
      btn.addEventListener("click", () => {
        window.dispatchEvent(new CustomEvent("cf:open-sidebar"));
        const input = document.getElementById("cf-sidebar-search");
        if (input) {
          window.setTimeout(() => {
            input.focus();
            input.select();
          }, 40);
        }
      });
    });
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", initRoom);
  } else {
    initRoom();
  }

  document.addEventListener("htmx:sseAfterMessage", () => {
    const feed = document.getElementById("feed");
    if (!isSearchView(feed)) {
      scrollFeedToBottom(feed);
    }
  });
})();
