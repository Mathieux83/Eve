import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from './App';
import { captureIphoneFragment, watchIphoneFragment } from "./lib/iphone-mode";
import './styles.css';

captureIphoneFragment();
watchIphoneFragment();
createRoot(document.getElementById('root')!).render(
  <StrictMode><App /></StrictMode>,
);
