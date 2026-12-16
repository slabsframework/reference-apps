// Bombadil UI property-based testing specification for Writebook.
//
// Zero Node.js runtime required: run directly with the standalone `bombadil`
// binary against an ephemeral Writebook server (see `./scripts/verify-bombadil.sh`).

import { always } from "@antithesishq/bombadil";
import { isAction, type Range } from "@antithesishq/bombadil/actions";
import {
  actions,
  extract,
  getFingerprint,
  weighted,
  type Point,
} from "@antithesishq/bombadil/browser";
import {
  back,
  clicks,
  forward,
  inputs,
  reload,
  scroll,
  waitOnce,
} from "@antithesishq/bombadil/browser/defaults/actions";

// Built-in Bombadil safety invariants:
// - zero uncaught browser exceptions
// - zero console.error logs
// - zero HTTP 4xx/5xx responses across page loads & assets
export {
  noConsoleErrors,
  noHttpErrorCodes,
  noUncaughtExceptions,
} from "@antithesishq/bombadil/browser/defaults/properties";

// Enforce zero unhandled promise rejections from application or library code,
// excluding Chromium's stackless `:0:0` engine-internal cross-document
// `@view-transition` abort in headless Linux/macOS browsers.
const appUnhandledPromiseRejections = extract((state) =>
  state.errors.uncaughtExceptions
    .filter((e) => {
      if (!(e.text || "").startsWith("Uncaught (in promise)")) return false;
      const detail = String(
        e.remote_object?.description ?? e.remote_object?.value ?? e.text ?? "",
      );
      const isBrowserViewTransitionAbort =
        e.line === 0 &&
        e.column === 0 &&
        (!e.stacktrace || e.stacktrace.length === 0) &&
        detail.includes("ViewTransition opt-in disabled");
      return !isBrowserViewTransitionAbort;
    })
    .map((e) =>
      `${e.text ?? ""} ${e.remote_object?.description ?? e.remote_object?.value ?? ""}`.trim(),
    ),
);

export const noUnhandledPromiseRejections = always(
  () => appUnhandledPromiseRejections.current.length === 0,
);

type Rect = {
  left: number;
  top: number;
  right: number;
  bottom: number;
};

type ClickTarget = {
  fingerprint: ReturnType<typeof getFingerprint>;
  point: { x: number; y: number };
};

const pageSnapshot = extract((state) => {
  const doc = state.document;
  const win = state.window;
  const html = doc.documentElement;
  const body = doc.body;
  const pathname = win.location.pathname || "/";
  const visibleText = body ? body.innerText || "" : "";
  const title = doc.title || "";

  const segments = pathname.split("/").filter(Boolean);
  const isBookshelf = pathname === "/";
  const isBookOverview = segments.length === 3 && segments[0] === "b";
  const isLeafPage = segments.length === 5 && segments[0] === "b";

  const main = doc.querySelector("main#main, main");
  const mainRect = main ? main.getBoundingClientRect() : null;
  const mainText = main ? (main as HTMLElement).innerText || "" : "";

  const hasLibraryGrid = Boolean(doc.querySelector(".wb-library"));
  const bookCoverCount = doc.querySelectorAll('.wb-library a[href^="/b/"]').length;
  const hasBookToc = Boolean(doc.querySelector("ul#book-toc"));
  const hasTocToggle =
    Boolean(doc.querySelector("#toc-grid")) && Boolean(doc.querySelector("#toc-list"));
  const hasReaderHeader = Boolean(doc.querySelector("header#header"));
  const hasReaderSidebar = Boolean(doc.querySelector("aside#sidebar"));

  // Guest/demo reader must never see admin join secrets or editor-only create modals.
  const leaksSecretsOrEditorUi =
    visibleText.includes("DEMO-LOCKED") ||
    doc.querySelector("#new-book-dialog") !== null ||
    doc.querySelector("#new-page-dialog") !== null ||
    doc.querySelector("#new-section-dialog") !== null ||
    doc.querySelector("#new-picture-dialog") !== null;

  return {
    pathname,
    title,
    visibleText,
    isBookshelf,
    isBookOverview,
    isLeafPage,
    dataTheme: html ? html.getAttribute("data-theme") : null,
    hasDarkClass: html ? html.classList.contains("dark") : false,
    scrollWidth: html ? html.scrollWidth : 0,
    innerWidth: win.innerWidth || 0,
    hasMain: Boolean(main),
    mainVisible: Boolean(mainRect && mainRect.width > 0 && mainRect.height > 0),
    mainTextLength: mainText.trim().length,
    hasLibraryGrid,
    bookCoverCount,
    hasBookToc,
    hasTocToggle,
    hasReaderHeader,
    hasReaderSidebar,
    leaksSecretsOrEditorUi,
  };
});

// Exclude external links, file downloads, manifest JSON, and read-only-locked mutation submits.
const excludedClickRects = extract((state): Rect[] => {
  const selectors = [
    'a[target="_blank"]',
    'a[href^="http://"]',
    'a[href^="https://"]',
    'a[href*="/markdown"]',
    'a[href="/manifest.webmanifest"]',
    'dialog#sign-in-dialog button[type="submit"]:not([aria-label="Close"])',
    'dialog#new-book-dialog button[type="submit"]:not([aria-label="Close"]):not([form="close-new-book-dialog"])',
    'form[action="/api/first_run"] button[type="submit"]',
  ];
  const rects: Rect[] = [];
  for (const sel of selectors) {
    state.document.querySelectorAll(sel).forEach((el) => {
      const r = el.getBoundingClientRect();
      if (r.width > 0 && r.height > 0) {
        rects.push({
          left: r.left,
          top: r.top,
          right: r.right,
          bottom: r.bottom,
        });
      }
    });
  }
  return rects;
});

function pointInExcludedRect({ x, y }: Point<Range>): boolean {
  if (typeof x !== "number" || typeof y !== "number") {
    return false;
  }
  return excludedClickRects.current.some(
    (r) => x >= r.left && x <= r.right && y >= r.top && y <= r.bottom,
  );
}

// High-value interactive targets: book covers, TOC Grid/List toggle, TOC leaf links,
// reading room sidebar toggle, breadcrumbs, next/prev chapter pills, and search dialogs.
const keyControls = extract((state): ClickTarget[] => {
  const selectors = [
    ".wb-library a[href^='/b/']",
    'label[for="toc-list"]',
    'label[for="toc-grid"]',
    "ul#book-toc a[href^='/b/']",
    ".wb-breadcrumbs a",
    ".wb-book-nav a",
    'header#header button[aria-label="Toggle table of contents"]',
    'button[aria-label="Search library"]',
    'button[aria-label="Search this book"]',
    'dialog[open] button[aria-label="Close"]',
    'form[action="/web/demo-sign-in"] button[type="submit"]',
  ];
  const targets: ClickTarget[] = [];
  const winW = state.window.innerWidth;
  const winH = state.window.innerHeight;
  for (const sel of selectors) {
    state.document.querySelectorAll(sel).forEach((el) => {
      const r = el.getBoundingClientRect();
      if (
        r.width > 0 &&
        r.height > 0 &&
        r.left >= 0 &&
        r.top >= 0 &&
        r.right <= winW &&
        r.bottom <= winH
      ) {
        targets.push({
          fingerprint: getFingerprint(el),
          point: {
            x: r.left + r.width / 2,
            y: r.top + r.height / 2,
          },
        });
      }
    });
  }
  return targets;
});

// ---------------------------------------------------------------------------
// Properties (LTL invariants)
// ---------------------------------------------------------------------------

const SERVER_ERROR_PATTERNS = [
  "internal server error",
  "500 internal",
  "something went wrong on our side",
  "panicked at",
  "rust_backtrace",
  "application error",
  "service unavailable",
];

// 1. Never render an HTTP 500, panic, or blank page.
export const noServerErrorPages = always(() => {
  const s = pageSnapshot.current;
  const lowerBody = s.visibleText.toLowerCase();
  const lowerTitle = s.title.toLowerCase();
  if (s.visibleText.trim().length === 0) {
    return false;
  }
  return !SERVER_ERROR_PATTERNS.some(
    (pat) => lowerBody.includes(pat) || lowerTitle.includes(pat),
  );
});

const LEAKED_JSON_PATTERNS = [
  '"book_id":',
  '"leaf_id":',
  '"fingerprint":',
  '"join_code":',
  '"demo_read_only"',
];

// 2. Never leak raw API JSON or internal error objects into visible page text.
export const noRawJsonLeaked = always(() => {
  const s = pageSnapshot.current;
  return !LEAKED_JSON_PATTERNS.some((pat) => s.visibleText.includes(pat));
});

// 3. Core Writebook bookshelf, book overview, reading room, theme, and layout stay intact.
export const coreShellAndThemeIntact = always(() => {
  const s = pageSnapshot.current;
  const themeValid = s.dataTheme === "system" || s.hasDarkClass || s.dataTheme === null;
  const noHorizontalOverflow =
    s.innerWidth === 0 || s.scrollWidth <= s.innerWidth + 2;

  if (!themeValid || !noHorizontalOverflow || !s.hasMain || !s.mainVisible || s.mainTextLength < 5) {
    return false;
  }

  if (s.isBookshelf) {
    return s.hasLibraryGrid && s.bookCoverCount >= 1;
  }

  if (s.isBookOverview) {
    return s.hasBookToc && s.hasTocToggle;
  }

  if (s.isLeafPage) {
    return s.hasReaderHeader && s.hasReaderSidebar;
  }

  return true;
});

// 4. Guests and read-only demo readers never see join codes or editor creation dialogs.
export const noAdminSecretsLeaked = always(() => {
  return !pageSnapshot.current.leaksSecretsOrEditorUi;
});

// ---------------------------------------------------------------------------
// Action generators
// ---------------------------------------------------------------------------

const safeClicks = clicks.filter((action) => {
  if (!isAction(action, "Click")) {
    return true;
  }
  const href = action.Click.fingerprint.href;
  if (
    href &&
    (href.startsWith("http://") ||
      href.startsWith("https://") ||
      href.includes("/markdown") ||
      href === "/manifest.webmanifest")
  ) {
    return false;
  }
  return !pointInExcludedRect(action.Click.point);
});

const safeInputs = inputs.when(
  () => pageSnapshot.current.isBookshelf || pageSnapshot.current.isBookOverview,
);

const targetedControls = actions(() =>
  keyControls.current.map((target) => ({ Click: target })),
);

export const writebookActions = weighted([
  [55, targetedControls],
  [18, safeClicks],
  [7, safeInputs],
  [10, scroll],
  [4, back],
  [2, forward],
  [2, reload],
  [2, waitOnce],
]);
