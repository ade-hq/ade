export default `
        const undo = [];
        let inspecting = false;
        const pane = () => document.querySelector(".pane");
        const parts = () => [...document.querySelectorAll(".roster .saved-role-start")].map((item) => ({
          role: item.closest("[data-role-key]")?.dataset.roleKey,
          children: item.childElementCount,
          text: text(item).slice(0, 100),
        }));
        const position = () => {
          const view = pane();
          if (!view) return null;
          return {
            pane: view.scrollTop,
            max: view.scrollHeight - view.clientHeight,
            list: view.querySelector(".roster")?.getBoundingClientRect().height,
            card: bounds(view.querySelector(selector)),
          };
        };
        const invoke = (name, subject, args, run, layout = false) => {
          if (inspecting) return run();
          const pending = parts();
          const gap = pending.some((item) => item.children < 2);
          if (layout && !gap) return run();
          const started = Math.round(performance.now());
          const caller = new Error().stack;
          inspecting = true;
          try {
            // Read only after the native operation in a gap. A diagnostic
            // layout read before it could cause the very clamp under study.
            const before = layout || gap ? null : position();
            const result = run();
            record(name, {
              started, subject: subject instanceof Element ? element(subject) : "window",
              args, before, after: position(), parts: pending, caller,
            });
            return result;
          } finally {
            inspecting = false;
          }
        };
        const descriptor = (prototype, name, decorate) => {
          let owner = prototype;
          while (owner && !Object.hasOwn(owner, name)) owner = Object.getPrototypeOf(owner);
          if (!owner) return;
          const original = Object.getOwnPropertyDescriptor(owner, name);
          if (!original.configurable) return;
          Object.defineProperty(owner, name, decorate(original));
          undo.push(() => Object.defineProperty(owner, name, original));
        };
        const method = (prototype, name, layout = false) => {
          descriptor(prototype, name, (original) => ({
            ...original,
            value: function (...args) {
              return invoke(name, this, args, () => original.value.apply(this, args), layout);
            },
          }));
        };
        const mutation = (prototype, name) => {
          descriptor(prototype, name, (original) => ({
            ...original,
            value: function (...args) {
              const card = this instanceof Element && this.closest(".saved-role-start");
              if (!card || inspecting) return original.value.apply(this, args);
              const before = card.childElementCount;
              const result = original.value.apply(this, args);
              if (before !== card.childElementCount)
                record(name, { before, parts: parts(), caller: new Error().stack });
              return result;
            },
          }));
        };
        const scrollEvent = (event) => {
          if (event.target !== pane() && event.target !== document) return;
          inspecting = true;
          try {
            record("scroll event", { after: position(), parts: parts() });
          } finally {
            inspecting = false;
          }
        };
        if (width === 800) {
          for (const name of ["scrollTo", "scrollBy", "scrollIntoView"])
            method(Element.prototype, name);
          for (const name of ["scrollTo", "scrollBy"]) method(window, name);
          method(HTMLElement.prototype, "focus");
          for (const name of ["getBoundingClientRect", "getClientRects"])
            method(Element.prototype, name, true);
          descriptor(Element.prototype, "scrollTop", (original) => ({
            ...original,
            set: function (value) {
              invoke("scrollTop =", this, [value], () => original.set.call(this, value));
            },
          }));
          for (const [prototype, names] of [
            [HTMLElement.prototype, ["offsetWidth", "offsetHeight"]],
            [Element.prototype, ["clientWidth", "clientHeight", "scrollWidth", "scrollHeight"]],
          ]) {
            for (const name of names)
              descriptor(prototype, name, (original) => ({
                ...original,
                get: function () {
                  return invoke(name, this, [], () => original.get.call(this), true);
                },
              }));
          }
          for (const name of ["remove", "replaceChildren", "append", "prepend"])
            mutation(Element.prototype, name);
          for (const name of ["removeChild", "insertBefore", "replaceChild", "appendChild"])
            mutation(Node.prototype, name);
          addEventListener("scroll", scrollEvent, { capture: true, passive: true });
          undo.push(() => removeEventListener("scroll", scrollEvent, true));
          globalThis.__adeRosterProbe = record;
        }
`;
