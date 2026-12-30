// Header: surface separation once scrolled.
const header = document.querySelector('.site-header');
const onScroll = () => header.classList.toggle('is-scrolled', window.scrollY > 8);
onScroll();
window.addEventListener('scroll', onScroll, { passive: true });

// Facsimile: draw detection boxes around the visible text columns.
const frame = document.getElementById('facsimile-frame');
const page = document.getElementById('sample-page');
const overlay = document.getElementById('detect-overlay');
const tabs = [...document.querySelectorAll('.segmented button')];
const SVG_NS = 'http://www.w3.org/2000/svg';

function drawBoxes() {
  if (!frame || !page || !overlay) return;
  overlay.replaceChildren();
  const frameRect = frame.getBoundingClientRect();
  const mixed = page.dataset.mode === 'mixed';
  const targets = page.querySelectorAll('.vcol, .hline');

  targets.forEach((el, index) => {
    if (el.closest('.hblock') && !mixed) return;
    const rect = el.getBoundingClientRect();
    if (rect.width < 2 || rect.height < 2) return;

    const pad = 5;
    const box = document.createElementNS(SVG_NS, 'rect');
    box.setAttribute('x', rect.left - frameRect.left - pad);
    box.setAttribute('y', rect.top - frameRect.top - pad);
    box.setAttribute('width', rect.width + pad * 2);
    box.setAttribute('height', rect.height + pad * 2);
    box.setAttribute('class', el.classList.contains('vcol') ? 'box-v' : 'box-h');
    box.style.setProperty('--i', index);
    overlay.appendChild(box);
  });
}

if (document.fonts && document.fonts.ready) {
  document.fonts.ready.then(drawBoxes);
} else {
  drawBoxes();
}
window.addEventListener('resize', drawBoxes);

tabs.forEach((tab) => {
  tab.addEventListener('click', () => {
    tabs.forEach((t) => t.setAttribute('aria-pressed', String(t === tab)));
    page.dataset.mode = tab.dataset.mode;
    drawBoxes();
  });
});

// Benchmarks: grow the bars when each benchmark section enters the viewport.
const benches = document.querySelectorAll('.bench');
if (benches.length && 'IntersectionObserver' in window) {
  const observer = new IntersectionObserver(
    (entries) => {
      entries.forEach((entry) => {
        if (entry.isIntersecting) {
          entry.target.classList.add('is-visible');
          observer.unobserve(entry.target);
        }
      });
    },
    { threshold: 0.3 },
  );
  benches.forEach((bench) => observer.observe(bench));
} else {
  benches.forEach((bench) => bench.classList.add('is-visible'));
}
