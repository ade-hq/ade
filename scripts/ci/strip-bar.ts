
// Probe only.
async function probeBar(page: Page, name: string) {
  const bar = await page.evaluate(() => {
    const box = (of: string) => {
      const found = document.querySelector(of)?.getBoundingClientRect();
      if (!found) return null;
      return [found.x, found.y, found.width, found.height].map(Math.round);
    };
    const words = document.querySelector(".topbar-search-text");
    const actions = document.querySelector(".topbar-actions")?.getBoundingClientRect();
    const search = document.querySelector(".topbar-search")?.getBoundingClientRect();
    return {
      cut: words ? words.scrollWidth - words.clientWidth : null,
      iconsBelow: Math.round((actions?.y ?? 0) - (search?.y ?? 0)),
      search: box(".topbar-search"),
      strip: box("[data-core]"),
      actions: box(".topbar-actions"),
      header: box(".topbar"),
      between: (() => {
        const [first, second] = [...document.querySelectorAll('[data-core="waiting-for-previous"] p')].map((p) =>
          p.getBoundingClientRect(),
        );
        return first && second && first.y === second.y ? Math.round(second.x - first.right) : null;
      })(),
      lines: [...document.querySelectorAll("[data-core] p, p[data-core]")].map((p) =>
        Math.round(p.getBoundingClientRect().height / parseFloat(getComputedStyle(p).lineHeight)),
      ),
    };
  });
  console.log(`BAR ${name} ${JSON.stringify(bar)}`);
}
const probeWidths = [800, 1024, 1200, 1407, 1408, 1440];
