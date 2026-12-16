import { lazy, Suspense } from 'react';
import { createRoot } from 'react-dom/client';

// 4. React.lazy + Suspense: the panel lives in its own chunk, loaded after
// an artificial 1.5 s delay. The fallback must not be what gets printed.
const LazyPanel = lazy(() =>
  new Promise((resolve) => setTimeout(resolve, 1500)).then(() => import('./lazy-panel.jsx')),
);
function App() {
  return (
    <main>
      <h1>Lazy heading</h1>
      <Suspense fallback={<p>Loading panel...</p>}>
        <LazyPanel />
      </Suspense>
    </main>
  );
}
createRoot(document.getElementById('root')).render(<App />);
