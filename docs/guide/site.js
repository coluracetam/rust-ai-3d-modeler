// The guide works without this file: clips then have the browser's own controls and wait for a click.
{
  const calm = matchMedia("(prefers-reduced-motion: reduce)");

  // ---- Clips: play while on screen, with the steps underneath as buttons.
  const play = (v) => v.play().catch(() => {});
  const watch = new IntersectionObserver((seen) => {
    for (const { target: v, isIntersecting } of seen) {
      if (!isIntersecting) v.pause();
      else if (!calm.matches && !v.dataset.stopped) play(v);
    }
  }, { threshold: 0.35 });

  const button = (text, label) => {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = text;
    if (label) b.setAttribute("aria-label", label);
    return b;
  };

  for (const figure of document.querySelectorAll(".clip")) {
    const v = figure.querySelector("video");
    const what = v.getAttribute("aria-label");
    v.controls = false;

    // Below the picture, so that they never cover what a clip shows.
    const tools = document.createElement("div");
    tools.className = "tools";
    const toggle = button("Play", "Play: " + what);
    const large = button("Enlarge", "Enlarge: " + what);
    tools.append(toggle, large);
    v.after(tools);

    const flip = () => {
      if (v.paused) {
        delete v.dataset.stopped;
        play(v);
      } else {
        v.dataset.stopped = "yes";
        v.pause();
      }
    };
    const show = () => {
      const word = v.paused ? "Play" : "Pause";
      toggle.textContent = word;
      toggle.setAttribute("aria-label", word + ": " + what);
    };
    v.addEventListener("play", show);
    v.addEventListener("pause", show);
    v.addEventListener("click", flip);
    toggle.addEventListener("click", flip);
    if (v.requestFullscreen || v.webkitEnterFullscreen) {
      large.addEventListener("click", () => {
        play(v);
        if (v.requestFullscreen) v.requestFullscreen().catch(() => {});
        else v.webkitEnterFullscreen();
      });
    } else {
      large.remove();
    }

    const steps = [...figure.querySelectorAll("li[data-t]")];
    for (const li of steps) {
      const b = button(li.textContent);
      b.addEventListener("click", () => {
        // A little later than the mark, so that the step is the current one.
        v.currentTime = Number(li.dataset.t) + 0.03;
        delete v.dataset.stopped;
        play(v);
      });
      li.replaceChildren(b);
    }
    const mark = () => {
      const now = steps.findLast((li) => Number(li.dataset.t) <= v.currentTime);
      for (const li of steps) li.classList.toggle("now", li === now);
    };
    v.addEventListener("timeupdate", mark);
    v.addEventListener("seeked", mark);
    watch.observe(v);
  }

  // ---- Copy buttons
  for (const pre of document.querySelectorAll("pre")) {
    const box = document.createElement("div");
    box.className = "code";
    pre.replaceWith(box);
    const copy = button("Copy");
    copy.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(pre.textContent);
        copy.textContent = "Copied";
      } catch {
        getSelection().selectAllChildren(pre);
        copy.textContent = "Selected";
      }
      setTimeout(() => (copy.textContent = "Copy"), 1800);
    });
    box.append(pre, copy);
  }

  // ---- Contents: folded on small screens, and showing where you are.
  const toc = document.querySelector(".toc");
  const small = matchMedia("(max-width: 900px)");
  const fold = () => (toc.open = !small.matches);
  small.addEventListener("change", fold);
  fold();
  toc.addEventListener("click", (e) => {
    if (small.matches && e.target.closest("a")) toc.open = false;
  });

  const links = [...toc.querySelectorAll('a[href^="#"]')];
  const sections = links.map((a) => document.querySelector(a.getAttribute("href")));
  let current;
  const spy = () => {
    const end = innerHeight + scrollY >= document.documentElement.scrollHeight - 4;
    const at = end ? sections.length - 1 : sections.findLastIndex((s) => s.getBoundingClientRect().top < innerHeight * 0.3);
    if (at === current) return;
    links[current]?.removeAttribute("aria-current");
    links[at]?.setAttribute("aria-current", "true");
    // Only the list itself scrolls here, never the page.
    if (!small.matches && links[at]) {
      const list = toc.getBoundingClientRect();
      const link = links[at].getBoundingClientRect();
      if (link.top < list.top || link.bottom > list.bottom) toc.scrollTop += link.top - list.top - list.height / 2;
    }
    current = at;
  };
  let waiting = false;
  addEventListener("scroll", () => {
    if (waiting) return;
    waiting = true;
    requestAnimationFrame(() => { waiting = false; spy(); });
  }, { passive: true });
  spy();
}
