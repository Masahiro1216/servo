import { startTransition, useDeferredValue, useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';

// 7. Concurrent rendering: a slow list behind useDeferredValue, and a result
// committed later through startTransition.
function SlowList({ query }) {
  // Simulate an expensive render. Counted, not timed: a timed loop never
  // ends under Chrome's virtual time, which the --chrome check uses.
  let x = 0;
  for (let i = 0; i < 30_000_000; i++) x = (x + i) % 9973;
  return <p data-x={x}>Deferred list for {query}</p>;
}
function App() {
  const [query, setQuery] = useState('initial');
  const deferred = useDeferredValue(query);
  const [result, setResult] = useState(null);
  useEffect(() => {
    setTimeout(() => {
      setQuery('updated');
      startTransition(() => setResult('Transition result committed'));
    }, 1000);
  }, []);
  return (
    <main>
      <h1>Transition heading</h1>
      <SlowList query={deferred} />
      <p>{result ?? 'Waiting for transition...'}</p>
    </main>
  );
}
createRoot(document.getElementById('root')).render(<App />);
