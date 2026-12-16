import { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { BrowserRouter, Link, Navigate, Route, Routes, useParams } from 'react-router-dom';

// 5. Client-side routing under /router/: deep links must work (the server
// falls back to index.html), data is fetched per route, and /private
// redirects to /login on the client.
function Home() {
  return (
    <section>
      <h2>Router home</h2>
      <Link to="/router/articles/1">First article link</Link>
    </section>
  );
}
function Article() {
  const { id } = useParams();
  const [article, setArticle] = useState(null);
  useEffect(() => {
    fetch(`/api/articles/${id}?ms=1000`).then((r) => r.json()).then(setArticle);
  }, [id]);
  if (!article) return <p>Loading article...</p>;
  return (
    <article>
      <h2>{article.title}</h2>
      <p>{article.body}</p>
    </article>
  );
}
function Login() {
  return <h2>Please sign in to continue</h2>;
}
function App() {
  return (
    <BrowserRouter>
      <h1>Router heading</h1>
      <Routes>
        <Route path="/router/" element={<Home />} />
        <Route path="/router/articles/:id" element={<Article />} />
        <Route path="/router/private" element={<Navigate to="/router/login" replace />} />
        <Route path="/router/login" element={<Login />} />
      </Routes>
    </BrowserRouter>
  );
}
createRoot(document.getElementById('root')).render(<App />);
