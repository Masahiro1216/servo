import { useEffect, useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';

// 9. Content that loads only once scrolled into view (IntersectionObserver),
// placed far below the first screen. Chrome does not load it without
// scrolling either; the test records the same limit.
function LazySection() {
  const ref = useRef(null);
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const io = new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting)) setShown(true);
    });
    io.observe(ref.current);
    return () => io.disconnect();
  }, []);
  return <section ref={ref}>{shown ? <p>Below the fold content loaded</p> : <p>Below the fold placeholder</p>}</section>;
}
function App() {
  return (
    <main>
      <h1>Visibility heading</h1>
      <p>Above the fold text.</p>
      <div style={{ height: 4000 }} />
      <LazySection />
    </main>
  );
}
createRoot(document.getElementById('root')).render(<App />);
