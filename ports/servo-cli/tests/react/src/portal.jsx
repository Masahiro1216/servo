import { useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { createRoot } from 'react-dom/client';

// 6. A dialog rendered through a portal straight into <body>, outside #root,
// opened 800 ms after load.
function App() {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    setTimeout(() => setOpen(true), 800);
  }, []);
  return (
    <main>
      <h1>Portal heading</h1>
      {open &&
        createPortal(
          <div role="dialog">
            <p>Dialog content rendered through a portal.</p>
          </div>,
          document.body,
        )}
    </main>
  );
}
createRoot(document.getElementById('root')).render(<App />);
