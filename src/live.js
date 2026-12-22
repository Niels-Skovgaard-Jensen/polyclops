'use strict';
// Joins the player to the polyclops window. `live.rs` runs next to this: it
// gets short messages from here and calls `polyclops.update` after a reload.
const polyclops = (() => {
  // An embed can load this page in a frame, which must not steer the window.
  if (window !== top) return null;
  const send = (message) => window.ipc.postMessage(message);

  const status = document.createElement('pre');
  status.id = 'status';
  document.body.append(status);

  const actions = { q: 'quit', Escape: 'quit', r: 'reload', F11: 'fullscreen' };
  player.fullscreen = () => send('fullscreen');
  player.otherKey = (name) => {
    const action = actions[name.length === 1 ? name.toLowerCase() : name];
    if (action) send(action);
    return Boolean(action);
  };

  // The window has no menu, so these would do nothing.
  addEventListener('keydown', (e) => {
    if (e.metaKey && !e.altKey && !e.ctrlKey && /^[qw]$/i.test(e.key)) {
      e.preventDefault();
      send('quit');
    }
  });

  // Links open in the browser, not here. This comes before the player's click.
  addEventListener('click', (e) => {
    const link = e.target.closest?.('svg a[href]');
    if (!link) return;
    e.preventDefault();
    e.stopPropagation();
    send('open ' + link.getAttribute('href'));
  }, true);

  return {
    ready: () => send('ready'),
    // `slides` lists every slide by key; `html` is only there if it is new.
    update({ slides, page, again, error }) {
      const known = new Map(player.templates().map((t) => [t.dataset.key, t]));
      player.replace(slides.map(({ key, ratio, html }) => {
        if (!known.has(key)) {
          const template = document.createElement('template');
          template.dataset.key = key;
          template.dataset.ratio = ratio;
          template.innerHTML = html;
          known.set(key, template);
        }
        return known.get(key);
      }), page, again);
      status.textContent = error ?? '';
    },
  };
})();
polyclops?.ready();
