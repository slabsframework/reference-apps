// Bombadil UI property-based testing specification for Fizzy.
//
// Zero Node.js runtime required: run directly with the standalone `bombadil`
// binary against an ephemeral Fizzy server (see `./scripts/verify-bombadil.sh`).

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

  const isHomePage = pathname === "/";
  const isBoardPage = pathname.startsWith("/boards/");

  const main = doc.querySelector("main#board-columns, main.fz-canvas");
  const mainRect = main ? main.getBoundingClientRect() : null;
  const mainText = main ? (main as HTMLElement).innerText || "" : "";

  const hasFilterForm = Boolean(doc.querySelector("#board-filter-form"));
  const hasCardDialog = Boolean(doc.querySelector("dialog#card-dialog"));
  const isCardDialogOpen = Boolean(doc.querySelector("dialog#card-dialog[open]"));
  const hasShortcutsPopover = Boolean(doc.querySelector("#fizzy-shortcuts-popover"));
  const cardCount = doc.querySelectorAll("article.fz-card").length;
  const hasDemoSignInBtn = Boolean(
    doc.querySelector('form[action="/web/demo-sign-in"] button[type="submit"]'),
  );
  const hasMagicLinkForm = Boolean(
    doc.querySelector('form[hx-post="/web/magic-link"]'),
  );

  const leaksJoinCode = visibleText.includes("DEMO-LOCKED");

  return {
    pathname,
    title,
    visibleText,
    isHomePage,
    isBoardPage,
    dataTheme: html ? html.getAttribute("data-theme") : null,
    hasDarkClass: html ? html.classList.contains("dark") : false,
    scrollWidth: html ? html.scrollWidth : 0,
    innerWidth: win.innerWidth || 0,
    hasMain: Boolean(main),
    mainVisible: Boolean(mainRect && mainRect.width > 0 && mainRect.height > 0),
    mainTextLength: mainText.trim().length,
    hasFilterForm,
    hasCardDialog,
    isCardDialogOpen,
    hasShortcutsPopover,
    cardCount,
    hasDemoSignInBtn,
    hasMagicLinkForm,
    leaksJoinCode,
  };
});

// Exclude external links and read-only-locked / validation-failing mutation forms
// so exploration stays within Fizzy without triggering expected 403/422 responses.
const excludedClickRects = extract((state): Rect[] => {
  const selectors = [
    'a[target="_blank"]',
    'a[href^="http://"]',
    'a[href^="https://"]',
    "[hx-post]",
    "form[hx-post] button",
    'form[action="/web/sign-out"] button',
    'form[action="/support/report_bug"] button[type="submit"]',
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

// High-value interactive targets: demo sign-in, opening card detail modal, closing modal,
// expanding/collapsing Not Now & Done columns, clearing/applying filters, shortcuts popover,
// and sign-out.
const keyControls = extract((state): ClickTarget[] => {
  const dialogOpen = Boolean(state.document.querySelector("dialog#card-dialog[open]"));
  const selectors = dialogOpen
    ? ['dialog#card-dialog[open] button[data-close-dialog="card-dialog"]:not([hx-post])']
    : [
        'form[action="/web/demo-sign-in"] button[type="submit"]',
        'button[data-open-dialog="card-dialog"]',
        ".fz-col-expander",
        'button[popovertarget="fizzy-shortcuts-popover"]',
        '#board-filter-form button[hx-get^="/web/boards/"]',
        '#board-filter-form input[name="q"]',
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
  '"board_id":',
  '"column_id":',
  '"account_id":',
  '"join_code":',
  '"demo_read_only"',
];

// 2. Never leak raw API JSON or internal error objects into visible page text.
export const noRawJsonLeaked = always(() => {
  const s = pageSnapshot.current;
  return !LEAKED_JSON_PATTERNS.some((pat) => s.visibleText.includes(pat));
});

// 3. Core Fizzy shell, theme attribute, and page-level horizontal bounds stay intact.
export const coreShellAndThemeIntact = always(() => {
  const s = pageSnapshot.current;
  const themeValid = s.dataTheme === "system" || s.hasDarkClass || s.dataTheme === null;
  const noHorizontalOverflow =
    s.innerWidth === 0 || s.scrollWidth <= s.innerWidth + 2;

  if (!themeValid || !noHorizontalOverflow || !s.hasMain || !s.mainVisible || s.mainTextLength < 10) {
    return false;
  }

  if (s.isHomePage) {
    return s.hasDemoSignInBtn || s.hasMagicLinkForm;
  }

  if (s.isBoardPage) {
    return s.hasFilterForm && s.hasCardDialog && s.hasShortcutsPopover;
  }

  return true;
});

// 4. Demo and unauthenticated visitors never see workspace join secrets.
export const noAdminSecretsLeaked = always(() => {
  return !pageSnapshot.current.leaksJoinCode;
});

// ---------------------------------------------------------------------------
// Action generators
// ---------------------------------------------------------------------------

const safeClicks = clicks
  .when(() => !pageSnapshot.current.isCardDialogOpen)
  .filter((action) => {
    if (!isAction(action, "Click")) {
      return true;
    }
    const href = action.Click.fingerprint.href;
    if (href && (href.startsWith("http://") || href.startsWith("https://"))) {
      return false;
    }
    return !pointInExcludedRect(action.Click.point);
  });

const safeInputs = inputs.when(
  () => pageSnapshot.current.isBoardPage && !pageSnapshot.current.isCardDialogOpen,
);

const targetedControls = actions(() =>
  keyControls.current.map((target) => ({ Click: target })),
);

export const fizzyActions = weighted([
  [50, targetedControls],
  [20, safeClicks],
  [10, safeInputs],
  [10, scroll],
  [4, back],
  [2, forward],
  [2, reload],
  [2, waitOnce],
]);

// Open card details must stay named while loading and after HTMX replacement.
const unnamedVisibleDialogs = extract((state) => {
  const doc = state.document;
  return [...doc.querySelectorAll("dialog[open], [role='dialog'], [role='alertdialog']")]
    .filter((element) => {
      const style = state.window.getComputedStyle(element);
      return element.getClientRects().length > 0 &&
        style.visibility !== "hidden" && style.visibility !== "collapse";
    })
    .filter((element) => {
      const ids = (element.getAttribute("aria-labelledby") || "").trim().split(/\s+/).filter(Boolean);
      return !ids.some((id) => Boolean(doc.getElementById(id)?.textContent?.trim())) &&
        !element.getAttribute("aria-label")?.trim() && !element.getAttribute("title")?.trim();
    })
    .map((element) => element.id || element.tagName.toLowerCase());
});

export const visibleDialogsNamed = always(
  () => unnamedVisibleDialogs.current.length === 0,
);
