import './styles.css';
import { mount } from 'svelte';
import App from './App.svelte';
import IdManager from './lib/IdManager.svelte';

// The same page serves the main window and the ID Manager window (index.html#idmanager).
const target = document.getElementById('app')!;
const app = location.hash === '#idmanager' ? mount(IdManager, { target }) : mount(App, { target });

export default app;
