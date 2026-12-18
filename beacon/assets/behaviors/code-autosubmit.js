// Submits a one-time code form as soon as the input holds the full code, whether typed,
// pasted, or filled by a password manager or OS autofill.
(() => {
  const submitted = new WeakSet();

  document.addEventListener("input", (event) => {
    const input = event.target;
    if (!(input instanceof HTMLInputElement)) return;
    const length = Number(input.dataset.autosubmitLength || 0);
    if (!length || !input.form) return;

    const digits = input.value.replace(/\D/g, "");
    if (digits.length !== length) {
      submitted.delete(input.form);
      return;
    }
    if (submitted.has(input.form)) return;

    input.value = digits;
    submitted.add(input.form);
    input.form.requestSubmit();
  });
})();
