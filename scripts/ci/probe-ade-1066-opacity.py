# Probe only: says how opaque the project cards are when the window has just become wide, and later.
name = "ui/e2e/letters-held.spec.ts"
text = open(name, encoding="utf8").read()
at = """      for (const width of [390, 1200]) {
        await page.setViewportSize({ width, height: 844 });
"""
assert text.count(at) == 1, text.count(at)
probe = """        if (width === 1200) {
          const read = (when: string) =>
            page.evaluate((when) => {
              const all = [...document.querySelectorAll(".project-item")].map((card) => {
                let seen = 1;
                const playing: string[] = [];
                for (let one: Element | null = card; one; one = one.parentElement) {
                  seen *= Number(getComputedStyle(one).opacity);
                  for (const each of one.getAnimations())
                    playing.push(`${(each as CSSAnimation).animationName} ${each.playState} ${String(Math.round(Number(each.currentTime)))} ms`);
                }
                return `${seen.toFixed(3)} [${playing.join(", ")}]`;
              });
              return `OPACITY ${when}: ${all.join(" | ")}`;
            }, when);
          console.log(await read("at once"));
          await page.evaluate(() => Promise.all(document.getAnimations().filter((one) => one.effect?.getComputedTiming().endTime !== Infinity).map((one) => one.finished)));
          console.log(await read("after the animation"));
          await page.waitForTimeout(1000);
          console.log(await read("a second later"));
        }
"""
open(name, "w", encoding="utf8").write(text.replace(at, at + probe))
