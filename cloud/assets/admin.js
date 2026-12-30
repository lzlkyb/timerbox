const search = document.querySelector('#tenant-search');
const rows = [...document.querySelectorAll('[data-tenant-email]')];
const empty = document.querySelector('#tenant-empty');
search?.addEventListener('input', () => {
  const value = search.value.trim().toLocaleLowerCase();
  let visible = 0;
  for (const row of rows) {
    const show = row.dataset.tenantEmail.toLocaleLowerCase().includes(value);
    row.hidden = !show;
    if (show) visible += 1;
  }
  if (empty) empty.hidden = visible !== 0;
  TB.enter(visible ? rows[0].closest('tbody') : empty);
});

document.querySelector(".install-stats select")?.addEventListener("change", event => {
  const chart = event.target.closest(".install-stats");
  chart.classList.toggle("month", event.target.value === "30");
  chart.querySelector(".admin-bar-row:last-child").click();
});

document.querySelectorAll(".admin-bar-row").forEach(bar => {
  bar.addEventListener("click", () => {
    const chart = bar.closest(".admin-chart");
    chart.querySelector("output").textContent = bar.title;
    TB.enter(chart.querySelector('output'));
    chart.querySelectorAll("button").forEach(b => b.setAttribute("aria-pressed", b === bar));
  });
});
