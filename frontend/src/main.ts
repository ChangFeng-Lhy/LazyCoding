import { createApp } from 'vue'
import '@xterm/xterm/css/xterm.css'
import App from './App.vue'
import RemoteTerminal from './components/RemoteTerminal.vue'
import './style.scss'

createApp(location.pathname === '/remote' ? RemoteTerminal : App).mount('#app')
