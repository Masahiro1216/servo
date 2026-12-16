import { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';

// 2. Data fetched in useEffect from a slow API (?ms= delay, default 2500).
// The loading text must never be what gets printed.
const ms = new URLSearchParams(location.search).get('ms') ?? '2500';
function App() {
  const [items, setItems] = useState(null);
  useEffect(() => {
    fetch(`/api/items?ms=${ms}`)
      .then((r) => r.json())
      .then((d) => setItems(d.items));
  }, []);
  return (
    <main>
      <h1>Slow fetch heading</h1>
      {items ? (
        <ul>{items.map((i) => <li key={i.id}>{i.title}</li>)}</ul>
      ) : (
        <p>Loading items...</p>
      )}
    </main>
  );
}
createRoot(document.getElementById('root')).render(<App />);
