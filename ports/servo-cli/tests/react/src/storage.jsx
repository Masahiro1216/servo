import { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';

// 12. What is shown depends on stored state: localStorage and a cookie.
// Without any stored state the page shows the guest view.
function App() {
  const [user, setUser] = useState(null);
  useEffect(() => {
    const fromStorage = localStorage.getItem('fixture-user');
    const fromCookie = document.cookie.split('; ').find((c) => c.startsWith('fixture-user='));
    setUser(fromStorage || (fromCookie && fromCookie.split('=')[1]) || 'Guest');
  }, []);
  return (
    <main>
      <h1>Storage heading</h1>
      <p>{user ? `Signed in view for ${user}` : 'Reading stored state...'}</p>
    </main>
  );
}
createRoot(document.getElementById('root')).render(<App />);
