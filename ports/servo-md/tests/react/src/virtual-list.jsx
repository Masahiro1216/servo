import { useState } from 'react';
import { createRoot } from 'react-dom/client';

// 10. A windowed list: 10,000 rows, but only the rows in the scroll
// viewport exist in the DOM (what react-window and friends do).
const ROWS = 10000;
const ROW_HEIGHT = 24;
const VIEW = 480;
function App() {
  const [top, setTop] = useState(0);
  const first = Math.floor(top / ROW_HEIGHT);
  const count = Math.ceil(VIEW / ROW_HEIGHT) + 1;
  const rows = [];
  for (let i = first; i < Math.min(ROWS, first + count); i++) {
    rows.push(
      <div key={i} style={{ position: 'absolute', top: i * ROW_HEIGHT, height: ROW_HEIGHT }}>
        Virtual row {i + 1}
      </div>,
    );
  }
  return (
    <main>
      <h1>Virtual list heading</h1>
      <div style={{ height: VIEW, overflow: 'auto', position: 'relative' }} onScroll={(e) => setTop(e.currentTarget.scrollTop)}>
        <div style={{ height: ROWS * ROW_HEIGHT }}>{rows}</div>
      </div>
    </main>
  );
}
createRoot(document.getElementById('root')).render(<App />);
