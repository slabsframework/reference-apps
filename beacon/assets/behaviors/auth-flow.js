// Single-card progressive authentication flow on /login:
// Email step -> Password step <-> Sign-in code step (triggers POST /auth/magic-link),
// plus Sign-in <-> Sign-up card toggle and #create-account deep-link support.
(() => {
  function initAuthFlow(root) {
    if (!root || root.dataset.authBound === "true") return;
    root.dataset.authBound = "true";

    const magicLinkUrl = root.getAttribute("data-magic-link-url") || "/auth/magic-link";

    const signinHeader = root.querySelector('[data-auth-header="signin"]');
    const signupHeader = root.querySelector('[data-auth-header="signup"]');
    const subtitleEl = root.querySelector("[data-auth-subtitle]");
    const signinPanel = root.querySelector('[data-auth-panel="signin"]');
    const signupPanel = root.querySelector('[data-auth-panel="signup"]');
    const signinFooter = root.querySelector('[data-auth-footer="signin"]');
    const signupFooter = root.querySelector('[data-auth-footer="signup"]');

    const codeForm = root.querySelector("#magic-verify-form");
    const codeEmailInput = root.querySelector("#magic-verify-email");
    const codeEmailDisplay = root.querySelector("[data-auth-code-email-display]");
    const codeInput = root.querySelector("#magic-verify-code");
    const codeStatus = root.querySelector("[data-auth-code-status]");
    const resendBtn = root.querySelector("[data-auth-resend-code]");

    const altSlot = root.querySelector("[data-auth-alt-slot]");
    const useCodeBtn = root.querySelector("[data-auth-use-code]");
    const usePasswordBtn = root.querySelector("[data-auth-use-password]");

    const signupName = root.querySelector("#signup-name");
    const signupEmail = root.querySelector("#signup-email");

    let mode = window.location.hash === "#create-account" ? "signup" : "signin";
    let step = "email";
    let currentEmail = "";
    let sendingCode = false;

    function getLoginEls() {
      const form = root.querySelector("#login-form");
      return {
        form,
        emailSummary: form ? form.querySelector("[data-auth-email-summary]") : null,
        emailDisplay: form ? form.querySelector("[data-auth-email-display]") : null,
        emailGroup: form ? form.querySelector("[data-auth-email-group]") : null,
        emailInput: form ? form.querySelector("#login-email") : null,
        continueBtn: form ? form.querySelector("[data-auth-continue]") : null,
        passwordGroup: form ? form.querySelector("[data-auth-password-group]") : null,
        passwordInput: form ? form.querySelector("#login-password") : null,
      };
    }

    function readInitialLoginState() {
      const els = getLoginEls();
      if (!els.form) return;
      const formStep = els.form.getAttribute("data-auth-step");
      const val = els.emailInput ? els.emailInput.value.trim() : "";
      if (val) currentEmail = val;
      if (formStep === "password") {
        step = "password";
      }
    }

    function syncDom() {
      const isSignup = mode === "signup";
      if (signinHeader) signinHeader.hidden = isSignup;
      if (signupHeader) signupHeader.hidden = !isSignup;
      if (signinPanel) signinPanel.hidden = isSignup;
      if (signupPanel) signupPanel.hidden = !isSignup;
      if (signinFooter) signinFooter.hidden = isSignup;
      if (signupFooter) signupFooter.hidden = !isSignup;

      if (isSignup) return;

      const els = getLoginEls();
      const inEmail = step === "email";
      const inPassword = step === "password";
      const inCode = step === "code";

      if (subtitleEl) {
        if (inEmail) {
          subtitleEl.textContent = "Enter your email to continue.";
        } else if (inPassword) {
          subtitleEl.textContent = "Enter your password to sign in.";
        } else {
          subtitleEl.textContent = "Enter the 6-character sign-in code sent to your email.";
        }
      }

      if (els.form) {
        els.form.hidden = inCode;
        els.form.setAttribute("data-auth-step", inEmail ? "email" : "password");
      }
      if (els.emailInput && currentEmail && els.emailInput.value.trim() !== currentEmail) {
        els.emailInput.value = currentEmail;
      }
      if (els.emailDisplay) els.emailDisplay.textContent = currentEmail;
      if (els.emailSummary) els.emailSummary.hidden = !inPassword;
      if (els.emailGroup) els.emailGroup.hidden = !inEmail;
      if (els.continueBtn) els.continueBtn.hidden = !inEmail;
      if (els.passwordGroup) els.passwordGroup.hidden = !inPassword;
      if (els.passwordInput) {
        els.passwordInput.disabled = !inPassword;
        els.passwordInput.required = inPassword;
      }

      if (codeForm) codeForm.hidden = !inCode;
      if (codeEmailInput) codeEmailInput.value = currentEmail;
      if (codeEmailDisplay) codeEmailDisplay.textContent = currentEmail;

      if (altSlot) altSlot.hidden = inEmail;
      if (useCodeBtn) useCodeBtn.hidden = !inPassword;
      if (usePasswordBtn) usePasswordBtn.hidden = !inCode;
    }

    function advanceFromEmail() {
      const els = getLoginEls();
      if (!els.emailInput) return;
      if (!els.emailInput.reportValidity()) {
        els.emailInput.focus();
        return;
      }
      const trimmed = els.emailInput.value.trim();
      if (!trimmed) {
        els.emailInput.focus();
        return;
      }
      currentEmail = trimmed;
      step = "password";
      syncDom();
      if (els.passwordInput) els.passwordInput.focus();
    }

    async function sendSignInCode(email) {
      if (!email || sendingCode) return;
      sendingCode = true;
      if (codeStatus) {
        codeStatus.textContent = `Sending a 6-character sign-in code to ${email}...`;
      }
      if (resendBtn) resendBtn.disabled = true;

      try {
        const res = await fetch(magicLinkUrl, {
          method: "POST",
          headers: {
            "Content-Type": "application/x-www-form-urlencoded",
            Accept: "application/json",
          },
          body: new URLSearchParams({ email }).toString(),
          credentials: "same-origin",
        });

        if (res.ok) {
          let message =
            "If an account exists for that email address, we sent a sign-in code.";
          try {
            const payload = await res.json();
            if (payload && typeof payload.message === "string" && payload.message.trim()) {
              message = payload.message;
            }
          } catch (_) {
            // Keep default confirmation copy.
          }
          if (codeStatus) codeStatus.textContent = message;
        } else if (res.status === 429) {
          if (codeStatus) {
            codeStatus.textContent = "Too many code requests. Wait a few minutes and try again.";
          }
        } else if (codeStatus) {
          codeStatus.textContent =
            "Could not send a sign-in code. Sign in with your password instead.";
        }
      } catch (_) {
        if (codeStatus) {
          codeStatus.textContent =
            "Network error while sending code. Check your connection and try again.";
        }
      } finally {
        sendingCode = false;
        if (resendBtn) resendBtn.disabled = false;
      }
    }

    // Intercept submit in capture phase so pressing Enter in the email field advances
    // cleanly to the password step without triggering HTMX POST /login.
    root.addEventListener(
      "submit",
      (event) => {
        const target = event.target;
        if (target && target.id === "login-form" && step === "email") {
          event.preventDefault();
          event.stopImmediatePropagation();
          advanceFromEmail();
        }
      },
      true,
    );

    // Extra safeguard against HTMX issuing a request during the email step.
    root.addEventListener("htmx:beforeRequest", (event) => {
      const target = event.target;
      if (target && target.id === "login-form" && step === "email") {
        event.preventDefault();
      }
    });

    // Re-sync UI after HTMX swaps #login-form on validation errors.
    root.addEventListener("htmx:afterSwap", (event) => {
      const target = event.target;
      if (target && target.id === "login-form") {
        readInitialLoginState();
        syncDom();
        const els = getLoginEls();
        if (step === "password" && els.passwordInput) {
          els.passwordInput.focus();
        }
      }
    });

    root.addEventListener("click", (event) => {
      const btn = event.target.closest("button");
      if (!btn || !root.contains(btn)) return;

      if (btn.hasAttribute("data-auth-continue")) {
        event.preventDefault();
        advanceFromEmail();
        return;
      }

      if (btn.hasAttribute("data-auth-edit-email")) {
        event.preventDefault();
        step = "email";
        syncDom();
        const els = getLoginEls();
        if (els.emailInput) {
          els.emailInput.focus();
          els.emailInput.select();
        }
        return;
      }

      if (btn.hasAttribute("data-auth-use-code")) {
        event.preventDefault();
        if (!currentEmail) {
          const els = getLoginEls();
          currentEmail = els.emailInput ? els.emailInput.value.trim() : "";
        }
        if (!currentEmail) {
          step = "email";
          syncDom();
          return;
        }
        step = "code";
        syncDom();
        if (codeInput) {
          codeInput.value = "";
          codeInput.focus();
        }
        sendSignInCode(currentEmail);
        return;
      }

      if (btn.hasAttribute("data-auth-resend-code")) {
        event.preventDefault();
        sendSignInCode(currentEmail);
        return;
      }

      if (btn.hasAttribute("data-auth-use-password")) {
        event.preventDefault();
        step = "password";
        syncDom();
        const els = getLoginEls();
        if (els.passwordInput) els.passwordInput.focus();
        return;
      }

      const switchTarget = btn.getAttribute("data-auth-switch");
      if (switchTarget === "signup") {
        event.preventDefault();
        const els = getLoginEls();
        const typedEmail = currentEmail || (els.emailInput ? els.emailInput.value.trim() : "");
        if (signupEmail && !signupEmail.value.trim() && typedEmail) {
          signupEmail.value = typedEmail;
        }
        mode = "signup";
        syncDom();
        if (signupName) signupName.focus();
        return;
      }

      if (switchTarget === "signin") {
        event.preventDefault();
        const els = getLoginEls();
        const typedSignupEmail = signupEmail ? signupEmail.value.trim() : "";
        if (!currentEmail && typedSignupEmail) {
          currentEmail = typedSignupEmail;
          if (els.emailInput) els.emailInput.value = typedSignupEmail;
        }
        mode = "signin";
        syncDom();
        if (step === "email" && els.emailInput) {
          els.emailInput.focus();
        } else if (step === "password" && els.passwordInput) {
          els.passwordInput.focus();
        } else if (step === "code" && codeInput) {
          codeInput.focus();
        }
      }
    });

    window.addEventListener("hashchange", () => {
      if (window.location.hash === "#create-account" && mode !== "signup") {
        mode = "signup";
        syncDom();
      }
    });

    readInitialLoginState();
    syncDom();
  }

  function boot() {
    document.querySelectorAll("[data-auth-flow]").forEach(initAuthFlow);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot);
  } else {
    boot();
  }
})();
