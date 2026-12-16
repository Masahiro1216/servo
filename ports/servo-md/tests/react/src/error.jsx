import { Component, useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';

// 3. Failure paths: a failed request shows a message, and a render error is
// caught by an error boundary. Both messages are the page's real content.
class Boundary extends Component {
  state = { error: null };
  static getDerivedStateFromError(error) {
    return { error };
  }
  render() {
    return this.state.error ? <p>Boundary caught: {this.state.error.message}</p> : this.props.children;
  }
}
function Broken({ data }) {
  if (!data) return <p>Loading broken widget...</p>;
  throw new Error('widget data was malformed');
}
function App() {
  const [status, setStatus] = useState('Loading request...');
  const [data, setData] = useState(null);
  useEffect(() => {
    fetch('/api/fail?ms=800').then((r) => setStatus(r.ok ? 'unexpected ok' : `Request failed with status ${r.status}`));
    setTimeout(() => setData({}), 1200);
  }, []);
  return (
    <main>
      <h1>Error states heading</h1>
      <p>{status}</p>
      <Boundary><Broken data={data} /></Boundary>
    </main>
  );
}
createRoot(document.getElementById('root')).render(<App />);
