import { hydrateRoot } from 'react-dom/client';
import App from './ssr-app.js';

hydrateRoot(document.getElementById('root'), <App />);
