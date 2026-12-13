document.addEventListener("click", async (event) => {
  const target = event.target;
  if (!(target instanceof Element)) return;

  const button = target.closest("[data-copy-pairing-code]");
  if (!(button instanceof HTMLButtonElement)) return;

  const code = document.getElementById("pairing-code")?.textContent?.trim();
  const status = document.getElementById("pairing-copy-status");
  if (!code || !status) return;

  try {
    await navigator.clipboard.writeText(code);
    status.textContent = "配对码已复制";
  } catch {
    status.textContent = "复制失败，请手动选中配对码复制。";
  }
});
