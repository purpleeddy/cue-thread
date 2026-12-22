'use strict';

function createWelcome({ $, modalOpen, reducedMotion }) {
  document.querySelector('.welcome-wave').innerHTML = `
    <defs>
      <linearGradient id="wave-blue" gradientUnits="userSpaceOnUse" x1="0" x2="198">
        <stop stop-color="var(--wave-azure)" stop-opacity="0"/>
        <stop offset=".15" stop-color="var(--wave-sky)"/>
        <stop offset=".44" stop-color="var(--mark-sky)"/>
        <stop offset=".72" stop-color="var(--wave-azure)"/>
        <stop offset="1" stop-color="var(--wave-azure)" stop-opacity="0"/>
      </linearGradient>
      <linearGradient id="wave-purple" gradientUnits="userSpaceOnUse" x1="0" x2="198">
        <stop stop-color="var(--mark-tail-end)" stop-opacity="0"/>
        <stop offset=".15" stop-color="var(--wave-orchid)"/>
        <stop offset=".52" stop-color="var(--wave-violet)"/>
        <stop offset=".77" stop-color="var(--wave-iris)"/>
        <stop offset="1" stop-color="var(--mark-tail-end)" stop-opacity="0"/>
      </linearGradient>
      <linearGradient id="wave-loop" gradientUnits="userSpaceOnUse" x1="0" y1="-32" x2="-5" y2="31">
        <stop stop-color="var(--wave-sky)"/>
        <stop offset=".34" stop-color="var(--wave-azure)"/>
        <stop offset=".65" stop-color="var(--wave-violet)"/>
        <stop offset="1" stop-color="var(--wave-orchid)"/>
      </linearGradient>
    </defs>
    <g transform="translate(240 82)">
      <path id="wave-dust" stroke="var(--signal-indigo)" opacity=".36" stroke-width=".7"/>
      <use href="#wave-art" class="wave-glow"/>
      <g id="wave-art" stroke-width=".48">
        <g id="wave-input" transform="translate(-42 0) scale(-1 1)" stroke="url(#wave-blue)"></g>
        <g id="wave-output" transform="translate(42 0)" stroke="url(#wave-purple)"></g>
        <g id="wave-mark" stroke="url(#wave-loop)">
          <g transform="translate(24 -12)" stroke="var(--wave-violet)" stroke-width=".8">
            <circle r="6" stroke="var(--wave-orchid)"/>
            <circle r="4.5"/>
            <circle r="3" opacity=".75"/>
          </g>
        </g>
      </g>
    </g>
  `;

  // Use the site's thread geometry. The static drawing is also the last frame.
  const input = $('wave-input'), output = $('wave-output'), mark = $('wave-mark');
  const welcomePaths = [];
  function drawWelcome(t = 0) {
    const first = !welcomePaths.length;
    let index = 0;
    const { sin, cos, sqrt, PI } = Math;
    const fibers = 96, steps = 52;
    function thread(group, opacity, point) {
      let path = welcomePaths[index++];
      if (!path) {
        path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
        group.append(path);
        welcomePaths.push(path);
      }
      const points = [];
      for (let i = 0; i <= steps; i++) {
        const [x, y] = point(i / steps);
        points.push(x.toFixed(2) + ' ' + y.toFixed(2));
      }
      path.setAttribute('d', 'M' + points.join(' '));
      path.setAttribute('opacity', opacity);
    }
    const dust = [];
    const sway = .42 * sin(t);
    for (let n = 1; n <= fibers; n++) {
      const fraction = n / fibers;
      const strand = 2 * fraction - 1;
      // Scatter the highlights deterministically so theme changes keep the same silhouette.
      const phase = 2 * PI * ((n + n * n * .1) * .618034 % 1);
      if (first) dust.push('M' + Math.round((n * n * .75488 % 1 - .5) * 450) + ' ' + Math.round(106 * fraction - 64) + 'h.1');
      for (const side of [-1, 1]) {
        const turn = .65 * side + .52 * (sin(t + side) - sin(side));
        const jitter = sin(phase + t);
        thread(side < 0 ? input : output, .215 + .16 * cos(phase + t * side * 1.6), u => {
          const angle = 8.5 * u + turn;
          const rise = 36 * u * u + 14 * sin(6.6 * u + 2.55 + .32 * side + .14 * t) * u;
          const width = (1.8 + 36 * u - 10 * u ** 6) * (.84 + .16 * sin(16 * u + side + t));
          const twist = n % 3 === 0
            ? sin(angle - .9 + strand * .81 + side + t * .38) * .91 + strand * .33
            : sin(1.375 * angle + strand * 1.25 + .8 * side + sway) * .73 + strand * .22;
          return [198 * u, -(rise + width * twist + jitter * (1 + 4 * u))];
        });
      }
      // The mark is an open braided ring viewed slightly from the side.
      thread(mark, .385 + .25 * sin(phase + t), u => {
        const angle = .96 + 4.65 * u;
        const spin = phase + u * 9 + .9 * t;
        const width = 9 * sqrt(fraction);
        const radius = 28 + width * cos(spin);
        const depth = width * sin(spin);
        return [radius * cos(angle) + depth * .45, -(radius * sin(angle) + depth * .32)];
      });
    }
    if (first) $('wave-dust').setAttribute('d', dust.join(''));
  }

  let welcomeFrame = null, welcomeVisible = false;
  function stopWelcome() {
    // Freeze an interrupted ribbon in place, without jumping to the last frame.
    if (welcomeFrame === null) return;
    cancelAnimationFrame(welcomeFrame);
    welcomeFrame = null;
  }
  function syncWelcome(visible, animate) {
    const entering = visible && !welcomeVisible;
    welcomeVisible = visible;
    if (!visible || !animate) stopWelcome();
    if (!entering) return;

    // Play once per visit. Repeated native snapshots and input changes must not restart it.
    if (!animate || reducedMotion.matches ||
        document.hidden || !document.hasFocus() || modalOpen()) {
      drawWelcome();
      return;
    }
    const start = performance.now();
    let last = -Infinity;
    function frame(now) {
      if (modalOpen()) { stopWelcome(); return; }
      const progress = Math.min(1, Math.max(0, now - start) / 3600);
      if (progress === 1 || now - last >= 32) {
        // Integrated smoothstep velocity. Both speed and acceleration reach zero at rest.
        drawWelcome(-1.45 * (1 - progress) ** 3 * (1 + progress));
        last = now;
      }
      welcomeFrame = progress < 1 ? requestAnimationFrame(frame) : null;
    }
    frame(start);
  }
  window.addEventListener('blur', stopWelcome);
  reducedMotion.addEventListener('change', stopWelcome);
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) stopWelcome();
  });
  return syncWelcome;
}
