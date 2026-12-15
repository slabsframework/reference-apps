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

  function enhanceStreamedMessage(feed, article) {
    if (!feed || !article || article.dataset.cfEnhanced === "true") return;
    article.dataset.cfEnhanced = "true";

    const currentUserId = feed.dataset.currentUserId || "";
    const authorId = article.dataset.authorId || "";
    if (currentUserId && authorId && currentUserId === authorId) {
      article.classList.add("cf-msg-me");
    }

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
        let added = false;
        for (const mutation of mutations) {
          for (const node of mutation.addedNodes) {
            if (node instanceof HTMLElement && node.classList.contains("cf-msg")) {
              enhanceStreamedMessage(feed, node);
              added = true;
            }
          }
        }
        if (added) {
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

  // A cached page keeps its DOM, so HTMX never sees the room being removed.
  // Ask the SSE extension to close even a still-connecting source on navigation.
  window.addEventListener("pagehide", () => {
    const room = document.querySelector("#main-content[sse-connect]");
    if (room) window.htmx?.trigger(room, "htmx:beforeCleanupElement");
  });

  function refreshRoomFeed() {
    window.htmx.trigger("#cf-sidebar-search", "cf:room-restored");
  }

  window.addEventListener("pageshow", (event) => {
    if (!event.persisted || !window.htmx) return;
    const room = document.querySelector("#main-content[sse-connect]");
    if (!room) return;

    // Resume both subscriptions, then refresh the current feed or search to
    // catch up on missed messages without replacing the composer or its draft.
    room.addEventListener("htmx:sseOpen", refreshRoomFeed, { once: true });
    window.htmx.trigger(room, "htmx:afterProcessNode");
    room.querySelectorAll("[sse-swap]").forEach((listener) => {
      window.htmx.trigger(listener, "htmx:afterProcessNode");
    });
  });

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", initRoom);
  } else {
    initRoom();
  }

  document.addEventListener("htmx:sseAfterMessage", () => {
    scrollFeedToBottom(document.getElementById("feed"));
  });
})();
