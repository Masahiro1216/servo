import { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';

// 11. A page that never goes idle: a clock ticking every 100 ms, polling
// every 300 ms and a server-sent event stream. The real content arrives
// after 1 s; a reader must print it and stop, not wait forever.
function App() {
  const [now, setNow] = useState(Date.now());
  const [data, setData] = useState(null);
  const [polls, setPolls] = useState(0);
  const [events, setEvents] = useState(0);
  useEffect(() => {
    const clock = setInterval(() => setNow(Date.now()), 100);
    const poll = setInterval(() => fetch('/api/items?ms=50').then(() => setPolls((n) => n + 1)), 300);
    const es = new EventSource('/api/sse');
    es.onmessage = () => setEvents((n) => n + 1);
    fetch('/api/items?ms=1000').then((r) => r.json()).then((d) => setData(d.items.length));
    return () => {
      clearInterval(clock);
      clearInterval(poll);
      es.close();
    };
  }, []);
  return (
    <main>
      <h1>Live heading</h1>
      <p>{data == null ? 'Loading initial data...' : `Initial data count ${data}`}</p>
      <p>Clock {now % 100000}, polls {polls}, events {events}</p>
    </main>
  );
}
createRoot(document.getElementById('root')).render(<App />);
