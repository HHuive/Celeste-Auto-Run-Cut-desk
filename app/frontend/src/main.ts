import { mount } from 'svelte';
import App from './App.svelte';
import './app.css';

const target = document.getElementById('app');
if (target) {
  mount(App, { target });
} else {
  document.body.textContent = '缺少 #app 挂载节点';
}
