import { createRoot } from 'react-dom/client';

// 1. Plain client render: everything is in the first commit.
function App() {
  return (
    <main>
      <h1>Basic heading</h1>
      <p>First paragraph rendered by React.</p>
      <ul>
        <li>Apple entry</li>
        <li>Banana entry</li>
      </ul>
    </main>
  );
}
createRoot(document.getElementById('root')).render(<App />);
