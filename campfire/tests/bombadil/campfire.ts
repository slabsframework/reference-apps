// Bombadil UI property-based testing specification for Campfire.
//
// Zero Node.js runtime required: run directly with the standalone `bombadil`
// binary against an ephemeral Campfire server (see `./scripts/verify-bombadil.sh`).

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

  const isRoomPage = pathname.startsWith("/rooms/");
  const isHomePage = pathname === "/";

  const main = doc.querySelector("main#main-content, main.cf-auth-shell");
  const mainRect = main ? main.getBoundingClientRect() : null;
  const mainText = main ? (main as HTMLElement).innerText || "" : "";

  const nav = doc.querySelector("nav#nav");
  const feed = doc.querySelector("section#feed");
  const sidebar = doc.querySelector("aside#sidebar");
  const composer = doc.querySelector(".cf-composer");
  const roomPills = doc.querySelectorAll(".cf-room-pill").length;
  const hasCurrentRoomPill = Boolean(doc.querySelector(".cf-room-current"));
  const hasDemoSignInBtn = Boolean(
    doc.querySelector('form[action="/web/demo-sign-in"] button[type="submit"]'),
  );
  const hasSignInForm = Boolean(doc.querySelector('form[hx-post="/web/sign-in"]'));

  // Non-admin demo visitor & unauthenticated users must never see admin join secrets.
  const leaksAdminJoinCode =
    visibleText.includes("DEMO-LOCKED") ||
    doc.querySelector("#campfire-info-popover") !== null;

  return {
    pathname,
    title,
    visibleText,
    isHomePage,
    isRoomPage,
    dataTheme: html ? html.getAttribute("data-theme") : null,
    hasDarkClass: html ? html.classList.contains("dark") : false,
    scrollWidth: html ? html.scrollWidth : 0,
    innerWidth: win.innerWidth || 0,
    hasMain: Boolean(main),
    mainVisible: Boolean(mainRect && mainRect.width > 0 && mainRect.height > 0),
    mainTextLength: mainText.trim().length,
    hasNav: Boolean(nav),
    hasFeed: Boolean(feed),
    hasSidebar: Boolean(sidebar),
    hasComposer: Boolean(composer),
    roomPills,
    hasCurrentRoomPill,
    hasDemoSignInBtn,
    hasSignInForm,
    leaksAdminJoinCode,
  };
});

// Exclude external links and read-only-locked / validation-failing mutation forms
// so exploration stays within Campfire without triggering expected 403/422 responses.
const excludedClickRects = extract((state): Rect[] => {
  const selectors = [
    'a[target="_blank"]',
    'a[href^="http://"]',
    'a[href^="https://"]',
    'a[href^="/uploads/"]',
    'form[hx-post="/web/setup"] button[type="submit"]',
    'form[hx-post="/web/sign-in"] button[type="submit"]',
    'form[hx-post="/web/sign-up"] button[type="submit"]',
    'form[hx-post^="/web/rooms/"] button[type="submit"]',
    'form[hx-post="/web/rooms"] button[type="submit"]',
    'form[hx-post="/web/sign-out"] button[type="submit"]',
    'button[hx-post^="/web/messages/"]',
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

// High-value interactive controls: demo sign-in, room switching pills, room info/attach
// popovers, sidebar search, and sign-out.
const keyControls = extract((state): ClickTarget[] => {
  const selectors = [
    'form[action="/web/demo-sign-in"] button[type="submit"]',
    "a.cf-room-pill",
    'button[popovertarget="campfire-room-info-popover"]',
    'button[popovertarget="campfire-attach-popover"]',
    "#cf-sidebar-search",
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
  '"room_id":',
  '"author_name":',
  '"password_hash":',
  '"join_code":',
  '"account_id":',
  '"demo_read_only"',
];

// 2. Never leak raw API JSON or internal error objects into visible page text.
export const noRawJsonLeaked = always(() => {
  const s = pageSnapshot.current;
  return !LEAKED_JSON_PATTERNS.some((pat) => s.visibleText.includes(pat));
});

// 3. Core Campfire shell, theme attribute, and horizontal layout remain intact.
export const coreShellAndThemeIntact = always(() => {
  const s = pageSnapshot.current;
  const themeValid = s.dataTheme === "system" || s.hasDarkClass || s.dataTheme === null;
  const noHorizontalOverflow =
    s.innerWidth === 0 || s.scrollWidth <= s.innerWidth + 2;

  if (!themeValid || !noHorizontalOverflow || !s.hasMain || !s.mainVisible || s.mainTextLength < 10) {
    return false;
  }

  if (s.isHomePage) {
    return s.hasDemoSignInBtn || s.hasSignInForm;
  }

  if (s.isRoomPage) {
    return (
      s.hasNav &&
      s.hasCurrentRoomPill &&
      s.hasFeed &&
      s.hasSidebar &&
      s.hasComposer &&
      s.roomPills >= 1
    );
  }

  return true;
});

// 4. Unauthenticated visitors and non-admin demo users never see workspace join codes.
export const noAdminSecretsLeaked = always(() => {
  return !pageSnapshot.current.leaksAdminJoinCode;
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
      href.startsWith("/uploads/"))
  ) {
    return false;
  }
  return !pointInExcludedRect(action.Click.point);
});

// Only type into FTS5 sidebar search on room pages (safe GET /web/search).
const safeInputs = inputs.when(() => pageSnapshot.current.isRoomPage);

const targetedControls = actions(() =>
  keyControls.current.map((target) => ({ Click: target })),
);

export const campfireActions = weighted([
  [50, targetedControls],
  [20, safeClicks],
  [10, safeInputs],
  [10, scroll],
  [4, back],
  [2, forward],
  [2, reload],
  [2, waitOnce],
]);
