# React fixtures for servo-cli

React pages that each exercise one way a React app gets its content on
screen, plus a runner that checks servo-cli prints the finished content
(and never a loading state) without page-specific `--wait` hints.

| Case | What it covers |
|---|---|
| basic | plain `createRoot` render |
| slow-fetch, slow-fetch-5s | `useEffect` + `fetch` from a slow API (2.5 s / 5 s) |
| error | failed request message, error boundary |
| lazy | `React.lazy` + `Suspense`, separate chunk loaded late |
| router-* | React Router: home, deep link, client-side redirect |
| portal | dialog rendered into `<body>` through a portal |
| transition | `useDeferredValue` + `startTransition` |
| ssr-hydration | server-rendered markup + `hydrateRoot`, no duplication |
| visibility (limit) | content loaded on scroll — absent, as in Chrome |
| virtual-list (limit) | windowed list — only visible rows, as in Chrome |
| live | never idle (clock, polling, SSE); must still finish |
| storage | view depends on localStorage / cookie |

```bash
node run.mjs              # check target/release/servo-cli
node run.mjs --chrome     # check the expectations themselves against Chrome
ONLY=lazy node run.mjs    # one case
```

`dist/` is committed so running the tests needs only Node. To change a
page, edit `src/` and rebuild with `npm install && npm run build`; the
build also regenerates `dist/THIRD_PARTY_LICENSES.txt` (React and its
runtime dependencies are MIT-licensed).
