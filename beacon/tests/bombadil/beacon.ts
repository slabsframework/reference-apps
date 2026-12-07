// Bombadil UI property-based testing specification for Beacon Probes.
//
// Zero Node.js runtime required: run directly with the standalone `bombadil`
// binary against an ephemeral Beacon Probes server (see `./scripts/verify-bombadil.sh`).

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

const PUBLIC_ROUTES = new Set(["/", "/dashboard", "/incidents", "/login", "/password/forgot"]);

const pageSnapshot = extract((state) => {
  const doc = state.document;
  const win = state.window;
  const html = doc.documentElement;
  const body = doc.body;
  const pathname = win.location.pathname || "/";
  const visibleText = body ? body.innerText || "" : "";
  const title = doc.title || "";

  const hasFaviconIcoLink = Boolean(
    doc.querySelector('head link[rel="icon"][href="/favicon.ico"]'),
  );
  const hasFaviconSvgLink = Boolean(
    doc.querySelector('head link[rel="icon"][type="image/svg+xml"]'),
  );
  const hasAppleTouchIconLink = Boolean(
    doc.querySelector('head link[rel="apple-touch-icon"]'),
  );

  const nav = doc.querySelector('header nav[aria-label="Primary"]');
  const navRect = nav ? nav.getBoundingClientRect() : null;
  const hasStatusLink = Boolean(nav?.querySelector('a[href="/dashboard"]'));
  const hasIncidentsLink = Boolean(nav?.querySelector('a[href="/incidents"]'));
  const hasLoginLink = Boolean(nav?.querySelector('a[href="/login"]'));

  const main = doc.querySelector("main#main-content");
  const mainRect = main ? main.getBoundingClientRect() : null;
  const mainText = main ? (main as HTMLElement).innerText || "" : "";

  const probeTerminal = doc.querySelector("section#probe-terminal[data-probe-terminal]");
  const probeRect = probeTerminal ? probeTerminal.getBoundingClientRect() : null;
  const hasTerminalBody = Boolean(probeTerminal?.querySelector("[data-terminal-body]"));
  const hasTerminalWaiting = Boolean(probeTerminal?.querySelector("[data-terminal-waiting]"));

  const liveBadge = doc.querySelector("[data-live-badge]");
  const liveBadgeText = liveBadge ? (liveBadge as HTMLElement).innerText || "" : null;
  const liveBadgeLabelEl = doc.querySelector("[data-live-badge-label]");
  const liveBadgeLabel = liveBadgeLabelEl
    ? (liveBadgeLabelEl as HTMLElement).innerText || ""
    : null;

  const themeForm = doc.querySelector('form[action="/prefs"][aria-label="Theme preference"]');
  const themeToggle = doc.querySelector("#theme-toggle");
  const themePref = themeToggle ? themeToggle.getAttribute("data-theme-pref") : null;

  const adminSelectors = [
    'a[href="/account"]',
    'a[href="/settings"]',
    'a[href="/docs"]',
    'form[action="/settings"]',
    'form[action="/settings/logo"]',
    'form[action="/account/profile"]',
    'form[action^="/account/subscriptions/"]',
    'form[action="/api/webhooks"]',
    'form[action="/api/tokens"]',
    'form[action^="/account/tokens/"]',
    "#token-edit-dialog",
    'form[action="/support/report_bug"]',
    "#site-name",
    "#brand-logo",
    "#account-name",
    "#incident-subscriptions-card",
    "#webhook-name",
    "#token-description",
    "#subscribers-card",
    "#password-card",
    "#change-password-dialog",
    'form[action="/account/password"]',
    "#delete-account-card",
    'form[action="/settings/account/delete"]',
    "#delete-organization-card",
    'form[action="/organization/delete"]',
    'form[action="/logout"]',
    'form[action^="/organization/members/"]',
  ];
  const adminMatches = adminSelectors.filter((sel) => doc.querySelector(sel) !== null);

  const externalLinksMissingNewTab: string[] = [];
  doc.querySelectorAll("a[href]").forEach((el) => {
    const rawHref = (el.getAttribute("href") || "").trim();
    if (!rawHref) return;
    let isExternal = rawHref.startsWith("/go/");
    if (!isExternal && /^https?:\/\//i.test(rawHref)) {
      try {
        isExternal = new URL(rawHref, win.location.href).origin !== win.location.origin;
      } catch {
        isExternal = true;
      }
    }
    if (!isExternal) return;
    const target = el.getAttribute("target");
    const relTokens = (el.getAttribute("rel") || "")
      .toLowerCase()
      .split(/\s+/)
      .filter(Boolean);
    if (
      target !== "_blank" ||
      !relTokens.includes("noopener") ||
      !relTokens.includes("noreferrer")
    ) {
      externalLinksMissingNewTab.push(rawHref);
    }
  });

  return {
    pathname,
    title,
    visibleText,
    dataTheme: html ? html.getAttribute("data-theme") : null,
    hasDarkClass: html ? html.classList.contains("dark") : false,
    scrollWidth: html ? html.scrollWidth : 0,
    innerWidth: win.innerWidth || 0,
    hasNav: Boolean(nav),
    navVisible: Boolean(navRect && navRect.width > 0 && navRect.height > 0),
    hasFaviconIcoLink,
    hasFaviconSvgLink,
    hasAppleTouchIconLink,
    hasStatusLink,
    hasIncidentsLink,
    hasLoginLink,
    hasMain: Boolean(main),
    mainVisible: Boolean(mainRect && mainRect.width > 0 && mainRect.height > 0),
    mainTextLength: mainText.trim().length,
    hasProbeTerminal: Boolean(probeTerminal),
    probeTerminalVisible: Boolean(probeRect && probeRect.width > 0 && probeRect.height > 0),
    hasTerminalBody,
    hasTerminalWaiting,
    liveBadgeText,
    liveBadgeLabel,
    hasThemeForm: Boolean(themeForm),
    themePref,
    hasIncidentSearch: Boolean(doc.querySelector("#incident-search")),
    hasLoginForm: Boolean(doc.querySelector("#login-form")),
    hasForgotPasswordForm: Boolean(doc.querySelector("#forgot-password-form")),
    adminMatches,
    externalLinksMissingNewTab,
  };
});

// Elements whose clicks should be excluded from unauthenticated exploration:
// - `/go/*` links redirect to external origins
// - Auth/signup/password reset/subscribe submit buttons either create an authenticated admin
//   session (violating unauthenticated exploration) or intentionally return 422
//   validation errors on random fuzz strings.
const excludedClickRects = extract((state): Rect[] => {
  const selectors = [
    'a[href^="/go/"]',
    'a[target="_blank"]',
    'form[action="/signup"] button[type="submit"]',
    'form[action="/login"] button[type="submit"]',
    'form[action="/auth/magic-link"] button[type="submit"]',
    'form[action="/auth/magic-link/verify"] button[type="submit"]',
    'form[action="/password/forgot"] button[type="submit"]',
    'form[action="/password/code"] button[type="submit"]',
    'form[action="/password/new"] button[type="submit"]',
    'form[action="/subscribe"] button[type="submit"]',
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

// High-value interactive targets (nav links, theme toggle, expandable service cards,
// and probe terminal controls) extracted for focused exploration alongside
// Bombadil's general DOM clicker.
const keyControls = extract((state): ClickTarget[] => {
  const selectors = [
    'header a[href="/"]',
    'header nav[aria-label="Primary"] a[href="/dashboard"]',
    'header nav[aria-label="Primary"] a[href="/incidents"]',
    'header nav[aria-label="Primary"] a[href="/login"]',
    "#theme-toggle",
    "details[data-service-card] > summary",
    "#probe-terminal [data-terminal-pause]",
    "#probe-terminal [data-terminal-clear]",
    "#incident-search",
    'form[role="search"] button[type="submit"]',
    'nav[aria-label="Filter incidents"] a',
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

// 1. Never render an HTTP 500, panic, or internal error page.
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
  '"overall_status":',
  '"overall_label":',
  '"generated_at":',
  '"active_incidents":',
  '"monitor_id":',
  '"status_code":',
  '"checked_at":',
  '"latency_ms":',
  '"monitors":[',
];

// 2. No raw JSON leaked into the hero Live badge or visible page body.
// Note: `<script type="application/json" id="beacon-status-data">` is excluded
// because `innerText` only reflects visible rendered DOM text.
export const noRawJsonLeaked = always(() => {
  const s = pageSnapshot.current;
  if (s.liveBadgeText !== null) {
    if (
      s.liveBadgeText.includes("{") ||
      s.liveBadgeText.includes("}") ||
      s.liveBadgeText.includes('":')
    ) {
      return false;
    }
    if (s.liveBadgeLabel !== null && s.liveBadgeLabel.trim() !== "Live") {
      return false;
    }
  }
  return !LEAKED_JSON_PATTERNS.some((pat) => s.visibleText.includes(pat));
});

// 3. Public pages (`/`, `/dashboard`, `/incidents`, `/login`, `/password/forgot`) always preserve primary
// navigation, `#main-content`, and `#probe-terminal` on `/dashboard`.
export const publicPagesPreserveCoreShell = always(() => {
  const s = pageSnapshot.current;
  if (!PUBLIC_ROUTES.has(s.pathname)) {
    return true;
  }

  const coreShellOk =
    s.hasNav &&
    s.navVisible &&
    s.hasFaviconIcoLink &&
    s.hasFaviconSvgLink &&
    s.hasAppleTouchIconLink &&
    s.hasStatusLink &&
    s.hasIncidentsLink &&
    s.hasLoginLink &&
    s.hasMain &&
    s.mainVisible &&
    s.mainTextLength > 20;

  if (!coreShellOk) {
    return false;
  }

  if (s.pathname === "/") {
    return !s.hasProbeTerminal;
  }

  if (s.pathname === "/dashboard") {
    return (
      s.hasProbeTerminal &&
      s.probeTerminalVisible &&
      s.hasTerminalBody &&
      s.hasTerminalWaiting &&
      s.liveBadgeText !== null
    );
  }

  if (s.pathname === "/incidents") {
    return s.hasIncidentSearch;
  }

  if (s.pathname === "/login") {
    return s.hasLoginForm;
  }

  if (s.pathname === "/password/forgot") {
    return s.hasForgotPasswordForm;
  }

  return true;
});

// 4. Theme toggle (`#theme-toggle` cycling `system` / `light` / `dark`) always
// results in a valid `data-theme` / `dark` class state without breaking layout.
export const validThemeAndLayout = always(() => {
  const s = pageSnapshot.current;
  if (!s.hasThemeForm || !s.themePref) {
    return false;
  }

  const activeTheme = s.themePref;
  let themeStateValid = false;
  if (activeTheme === "system") {
    themeStateValid = s.dataTheme === "system" && !s.hasDarkClass;
  } else if (activeTheme === "dark") {
    themeStateValid = s.dataTheme === null && s.hasDarkClass;
  } else if (activeTheme === "light") {
    themeStateValid = s.dataTheme === null && !s.hasDarkClass;
  }

  const layoutIntact =
    s.mainVisible &&
    s.navVisible &&
    s.mainTextLength > 20 &&
    (s.innerWidth === 0 || s.scrollWidth <= s.innerWidth + 2);

  return themeStateValid && layoutIntact;
});

// 5. Unauthenticated exploration never renders admin-only Settings controls.
export const noAdminSettingsWhenUnauthenticated = always(() => {
  return pageSnapshot.current.adminMatches.length === 0;
});

// 6. Every link that opens an external website opens in a new tab with noopener noreferrer.
export const externalLinksOpenInNewTab = always(() => {
  return pageSnapshot.current.externalLinksMissingNewTab.length === 0;
});

// ---------------------------------------------------------------------------
// Action generators
// ---------------------------------------------------------------------------

const safeClicks = clicks.filter((action) => {
  if (!isAction(action, "Click")) {
    return true;
  }
  const href = action.Click.fingerprint.href;
  if (href && (href.startsWith("/go/") || href.startsWith("http://") || href.startsWith("https://"))) {
    return false;
  }
  return !pointInExcludedRect(action.Click.point);
});

const safeInputs = inputs.when(() => pageSnapshot.current.pathname === "/incidents");

const targetedControls = actions(() =>
  keyControls.current.map((target) => ({ Click: target })),
);

export const beaconActions = weighted([
  [45, targetedControls],
  [25, safeClicks],
  [10, safeInputs],
  [10, scroll],
  [4, back],
  [2, forward],
  [2, reload],
  [2, waitOnce],
]);
