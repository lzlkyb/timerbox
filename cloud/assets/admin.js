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
});
