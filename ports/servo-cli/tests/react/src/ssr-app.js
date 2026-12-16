// 8. Shared by the server prerender (prerender.mjs) and the client
// (ssr.jsx). Plain createElement so Node can import it without a build.
import { createElement as h, useEffect, useState } from 'react';

export default function App() {
  const [extra, setExtra] = useState(null);
  useEffect(() => {
    fetch('/api/items?ms=1500')
      .then((r) => r.json())
      .then((d) => setExtra(`Hydrated extra content, ${d.items.length} items`));
  }, []);
  return h(
    'main',
    null,
    h('h1', null, 'Server headline'),
    h('p', null, 'Server rendered paragraph.'),
    h('p', null, extra ?? 'Hydrating extra content...'),
  );
}
